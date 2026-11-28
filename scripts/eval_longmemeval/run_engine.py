import argparse
import json
import os
import re
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

HIT_RE = re.compile(r"^\s*D(\d+)\s+L2=([-+]?\d+(?:\.\d+)?)\s+\[[^\]]+\]\s+(.*)$")


def norm_text(s: str) -> str:
    return " ".join(s.split()).lower()


def main():
    ap = argparse.ArgumentParser(description="Run microscope-mem retrieval on LongMemEval-S")
    ap.add_argument("dataset", type=Path, help="Input JSON (sub60.json or longmemeval_s_cleaned.json)")
    ap.add_argument("out", type=Path, help="Output JSON path (resumable)")
    ap.add_argument("--bin", default="microscope-mem", help="Path to microscope-mem binary")
    ap.add_argument("--k", type=int, default=60)
    ap.add_argument("--gain", type=float, default=1.5)
    ap.add_argument("--types", nargs="*", default=None)
    args = ap.parse_args()

    questions = json.loads(args.dataset.read_text(encoding="utf-8"))
    if args.types:
        allowed = set(args.types)
        questions = [q for q in questions if q["question_type"] in allowed]

    results = json.loads(args.out.read_text(encoding="utf-8")) if args.out.exists() else {}

    for i, q in enumerate(questions):
        qid = q["question_id"]
        if qid in results:
            continue

        work_dir = Path(tempfile.mkdtemp(prefix="mscope_lme_"))
        try:
            layers_dir = work_dir / "layers"
            output_dir = work_dir / "output"
            tmp_dir = work_dir / "tmp"
            layers_dir.mkdir(parents=True, exist_ok=True)
            output_dir.mkdir(parents=True, exist_ok=True)
            tmp_dir.mkdir(parents=True, exist_ok=True)

            turns = []
            text_to_turns = {}
            lines = []
            for s_idx, (sid, sess) in enumerate(zip(q["haystack_session_ids"], q["haystack_sessions"])):
                for t_idx, turn in enumerate(sess):
                    raw = " ".join(turn.get("content", "").split())
                    if not raw:
                        continue
                    t_info = {
                        "turn_key": f"{s_idx}:{t_idx}",
                        "session_id": sid,
                        "has_answer": bool(turn.get("has_answer", False)),
                        "text": raw,
                    }
                    turns.append(t_info)
                    text_to_turns.setdefault(norm_text(raw), []).append(t_info)
                    lines.append(raw)

            (layers_dir / "long_term.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")
            cfg_path = work_dir / "config.toml"
            cfg_path.write_text(
                f"""[paths]
layers_dir = "{layers_dir.as_posix()}"
output_dir = "{output_dir.as_posix()}"
temp_dir = "{tmp_dir.as_posix()}"

[index]
block_size = 256
max_depth = 3

[search]
default_k = {args.k}
semantic_weight = 0.0
semantic_rank_gain = {args.gain}

[memory_layers]
layers = ["long_term"]

[embedding]
provider = "candle"
model = "sentence-transformers/all-MiniLM-L6-v2"
dim = 384
max_depth = 3
""",
                encoding="utf-8",
            )

            env = os.environ.copy()
            env["MICROSCOPE_CONFIG"] = str(cfg_path)
            env["MICROSCOPE_NO_LEARN"] = "1"
            env["PYTHONIOENCODING"] = "utf-8"

            t_b0 = time.perf_counter()
            b_res = subprocess.run([args.bin, "build"], env=env, capture_output=True, text=True, encoding="utf-8", errors="replace")
            build_s = time.perf_counter() - t_b0
            if b_res.returncode != 0:
                raise RuntimeError(f"build failed for {qid}:\n{b_res.stdout}\n{b_res.stderr}")

            t_q0 = time.perf_counter()
            r_res = subprocess.run([args.bin, "recall", q["question"], str(args.k)], env=env, capture_output=True, text=True, encoding="utf-8", errors="replace")
            recall_ms = (time.perf_counter() - t_q0) * 1000.0
            if r_res.returncode != 0:
                raise RuntimeError(f"recall failed for {qid}:\n{r_res.stdout}\n{r_res.stderr}")

            hits = []
            for line in r_res.stdout.splitlines():
                m = HIT_RE.match(line)
                if not m:
                    continue
                depth = int(m.group(1))
                l2 = float(m.group(2))
                hit_text = norm_text(m.group(3))
                matched = text_to_turns.get(hit_text)
                if matched:
                    chosen = next((t for t in matched if t["has_answer"]), matched[0])
                    hits.append({
                        "depth": depth,
                        "l2": l2,
                        "turn_key": chosen["turn_key"],
                        "session_id": chosen["session_id"],
                        "has_answer": chosen["has_answer"],
                    })
                else:
                    hits.append({
                        "depth": depth,
                        "l2": l2,
                        "turn_key": None,
                        "session_id": None,
                        "has_answer": False,
                    })

            results[qid] = {
                "question_id": qid,
                "question_type": q["question_type"],
                "is_abstention": str(qid).endswith("_abs"),
                "answer_session_ids": q["answer_session_ids"],
                "gold_turns": [t["turn_key"] for t in turns if t["has_answer"]],
                "hits": hits,
                "build_s": build_s,
                "recall_ms": recall_ms,
            }
            args.out.write_text(json.dumps(results, ensure_ascii=False), encoding="utf-8")
            print(f"[{len(results)}/{len(questions)}] {qid} ({q['question_type']}): {len(hits)} hits, build={build_s:.1f}s, recall={recall_ms:.1f}ms", flush=True)
        finally:
            shutil.rmtree(work_dir, ignore_errors=True)


if __name__ == "__main__":
    main()
