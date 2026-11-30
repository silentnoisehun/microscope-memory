#!/usr/bin/env python3
"""Parallel LongMemEval-S engine runner.

Why this exists
---------------
The serial runner (run_engine.py) spends almost all of its time in the embed
build: one index per question, ~30 s for a typical LongMemEval-S haystack and
much more for the large ones.  Every question is independent -- its own index
in its own directory -- so the work parallelises exactly.  On a 12-core
machine the 500-question run drops from ~4 h to well under an hour.

The measurement itself is unchanged: same index build, same `recall` call, same
config, same output format, same `score.py`.  Only the order in which the
questions are processed differs, and that does not affect any result.

Usage
-----
    python run_engine_parallel.py longmemeval_s_cleaned.json eng500.json \
        --bin ./microscope-mem.exe --workers 6 --cache-root ./_eval_cache

    python run_engine_parallel.py sub60.json eng60.json --bin ./microscope-mem.exe

The run is resumable: a question whose id is already in the output file is
skipped, and the output file is rewritten after every finished question.
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HIT_RE = re.compile(r"^\s*D(\d+)\s+L2=([-+]?\d+(?:\.\d+)?)\s+\[[^\]]+\]\s+(.*)$")

CONFIG_TEMPLATE = """[paths]
layers_dir = "{layers}"
output_dir = "{output}"
temp_dir = "{tmp}"

[index]
block_size = 256
max_depth = 3

[search]
default_k = 60
semantic_weight = 0.0
semantic_rank_gain = 1.5

[memory_layers]
layers = ["long_term"]

[embedding]
provider = "candle"
model = "sentence-transformers/all-MiniLM-L6-v2"
dim = 384
max_depth = 3
"""


def norm_text(s: str) -> str:
    return " ".join(s.split()).lower()


class Runner:
    def __init__(self, args):
        self.args = args
        self.lock = threading.Lock()
        self.results = (json.loads(args.out.read_text(encoding="utf-8"))
                        if args.out.exists() else {})
        self.total = 0

    def build_index(self, q, q_dir: Path):
        layers_dir, output_dir, tmp_dir = q_dir / "layers", q_dir / "output", q_dir / "tmp"
        if (output_dir / "embeddings.bin").exists():
            return
        if q_dir.exists():
            shutil.rmtree(q_dir, ignore_errors=True)
        for d in (layers_dir, output_dir, tmp_dir):
            d.mkdir(parents=True, exist_ok=True)
        lines = []
        for sess in q["haystack_sessions"]:
            for turn in sess:
                raw = " ".join(turn.get("content", "").split())
                if raw:
                    lines.append(raw)
        (layers_dir / "long_term.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")
        (q_dir / "config.toml").write_text(
            CONFIG_TEMPLATE.format(layers=layers_dir.as_posix(),
                                   output=output_dir.as_posix(),
                                   tmp=tmp_dir.as_posix()), encoding="utf-8")
        env = self.env(q_dir / "config.toml")
        t0 = time.perf_counter()
        r = subprocess.run([str(self.args.bin), "build"], env=env, capture_output=True,
                           text=True, encoding="utf-8", errors="replace")
        if r.returncode != 0:
            raise RuntimeError(f"build failed for {q['question_id']}:\n{r.stdout}\n{r.stderr}")
        print(f"    built {q['question_id']} in {time.perf_counter()-t0:.0f}s", flush=True)

    def env(self, cfg: Path):
        env = os.environ.copy()
        env["MICROSCOPE_CONFIG"] = str(cfg)
        env["MICROSCOPE_NO_LEARN"] = "1"
        env["PYTHONIOENCODING"] = "utf-8"
        return env

    def recall(self, q, cfg: Path):
        text_to_turns, turns = {}, []
        for s_idx, (sid, sess) in enumerate(zip(q["haystack_session_ids"], q["haystack_sessions"])):
            for t_idx, turn in enumerate(sess):
                raw = " ".join(turn.get("content", "").split())
                if not raw:
                    continue
                t_info = {"turn_key": f"{s_idx}:{t_idx}", "session_id": sid,
                          "has_answer": bool(turn.get("has_answer", False)), "text": raw}
                turns.append(t_info)
                text_to_turns.setdefault(norm_text(raw), []).append(t_info)
        t0 = time.perf_counter()
        r = subprocess.run([str(self.args.bin), "recall", q["question"], "60"], env=self.env(cfg),
                           capture_output=True, text=True, encoding="utf-8", errors="replace")
        if r.returncode != 0:
            raise RuntimeError(f"recall failed for {q['question_id']}:\n{r.stdout}\n{r.stderr}")
        hits = []
        for line in r.stdout.splitlines():
            m = HIT_RE.match(line)
            if not m:
                continue
            matched = text_to_turns.get(norm_text(m.group(3)))
            if matched:
                chosen = next((t for t in matched if t["has_answer"]), matched[0])
                hits.append({"depth": int(m.group(1)), "l2": float(m.group(2)),
                             "turn_key": chosen["turn_key"], "session_id": chosen["session_id"],
                             "has_answer": chosen["has_answer"]})
            else:
                hits.append({"depth": int(m.group(1)), "l2": float(m.group(2)),
                             "turn_key": None, "session_id": None, "has_answer": False})
        return {
            "question_id": q["question_id"],
            "question_type": q["question_type"],
            "is_abstention": str(q["question_id"]).endswith("_abs"),
            "answer_session_ids": q["answer_session_ids"],
            "gold_turns": [t["turn_key"] for t in turns if t["has_answer"]],
            "hits": hits,
            "build_s": 0.0,
            "recall_ms": (time.perf_counter() - t0) * 1000.0,
        }

    def handle(self, q):
        qid = q["question_id"]
        with self.lock:
            if qid in self.results:
                return
        q_dir = self.args.cache_root / qid
        try:
            self.build_index(q, q_dir)
            rec = self.recall(q, q_dir / "config.toml")
            with self.lock:
                self.results[qid] = rec
                self.args.out.write_text(json.dumps(self.results, ensure_ascii=False), encoding="utf-8")
                done = len(self.results)
            print(f"[{done}/{self.total}] {qid} ({q['question_type']}) "
                  f"recall={rec['recall_ms']:.0f}ms", flush=True)
        finally:
            if not self.args.keep_index:
                shutil.rmtree(q_dir, ignore_errors=True)

    def run(self, questions):
        with ThreadPoolExecutor(max_workers=self.args.workers) as pool:
            list(pool.map(self.handle, questions))


def main():
    ap = argparse.ArgumentParser(description="Run microscope-mem retrieval on LongMemEval-S (parallel)")
    ap.add_argument("dataset", type=Path, help="Input JSON (sample file or longmemeval_s_cleaned.json)")
    ap.add_argument("out", type=Path, help="Output JSON path (resumable)")
    ap.add_argument("--bin", default="microscope-mem", help="Path to the microscope-mem binary")
    ap.add_argument("--workers", type=int, default=max(1, (os.cpu_count() or 4) // 2))
    ap.add_argument("--cache-root", type=Path, default=Path("_eval_cache"),
                    help="Where the per-question index is built; each directory is removed after scoring")
    ap.add_argument("--keep-index", action="store_true", help="Keep the per-question index directory")
    args = ap.parse_args()

    questions = json.loads(args.dataset.read_text(encoding="utf-8"))
    done = json.loads(args.out.read_text(encoding="utf-8")) if args.out.exists() else {}
    questions = [q for q in questions if q["question_id"] not in done]
    args.cache_root.mkdir(parents=True, exist_ok=True)
    print(f"questions to run: {len(questions)} (already measured: {len(done)}) | workers: {args.workers}",
          flush=True)

    runner = Runner(args)
    runner.total = len(questions)
    t0 = time.perf_counter()
    runner.run(questions)
    print(f"finished {len(runner.results)} questions in {time.perf_counter()-t0:.0f}s", flush=True)


if __name__ == "__main__":
    main()
