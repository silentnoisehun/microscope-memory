#!/usr/bin/env python3
"""Parallel FAISS IndexFlatIP reference for LongMemEval-S.

Same recipe as run_faiss.py -- all-MiniLM-L6-v2, normalised embeddings,
IndexFlatIP, top-60 -- but the questions are encoded in parallel, because the
embedding of a 500-turn haystack is the expensive part of the baseline too.

The reference numbers do not depend on the order in which the questions are
processed, so this produces exactly the same output as the serial script.

Usage
-----
    python run_faiss_parallel.py longmemeval_s_cleaned.json fa500.json --workers 4
"""
import argparse
import json
import os
import time
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import faiss
import numpy as np
from sentence_transformers import SentenceTransformer

# The encoder is a CPU workload.  Left at its default it grabs every core of
# the machine, which starves any other job running next to it (the engine
# benchmark in particular).  One thread per worker is enough here, because the
# parallelism comes from running several questions at once.
_THREADS = int(os.environ.get("EVAL_TORCH_THREADS", "1"))
try:
    import torch

    torch.set_num_threads(_THREADS)
except Exception:  # noqa: BLE001 - torch is optional at this point
    pass

_MODEL = None


def get_model():
    global _MODEL
    if _MODEL is None:
        _MODEL = SentenceTransformer("sentence-transformers/all-MiniLM-L6-v2")
    return _MODEL


def score_question(q):
    m = get_model()
    turns = []
    for s_idx, (sid, sess) in enumerate(zip(q["haystack_session_ids"], q["haystack_sessions"])):
        for t_idx, turn in enumerate(sess):
            text = turn.get("content", "").strip()
            if not text:
                continue
            turns.append({"turn_key": f"{s_idx}:{t_idx}", "session_id": sid,
                          "has_answer": bool(turn.get("has_answer", False)), "text": text})
    embs = np.asarray(m.encode([t["text"] for t in turns], normalize_embeddings=True,
                               batch_size=64, show_progress_bar=False), dtype="float32")
    index = faiss.IndexFlatIP(embs.shape[1])
    index.add(embs)
    q_emb = np.asarray(m.encode([q["question"]], normalize_embeddings=True,
                                 show_progress_bar=False), dtype="float32")
    scores, idxs = index.search(q_emb, min(60, len(turns)))
    hits = []
    for score, idx in zip(scores[0], idxs[0]):
        if idx < 0:
            continue
        t = turns[int(idx)]
        hits.append({"turn_key": t["turn_key"], "session_id": t["session_id"],
                     "has_answer": t["has_answer"], "score": float(score)})
    return q["question_id"], {
        "question_id": q["question_id"],
        "question_type": q["question_type"],
        "is_abstention": str(q["question_id"]).endswith("_abs"),
        "answer_session_ids": q["answer_session_ids"],
        "gold_turns": [t["turn_key"] for t in turns if t["has_answer"]],
        "hits": hits,
    }


def main():
    ap = argparse.ArgumentParser(description="FAISS IndexFlatIP reference for LongMemEval-S (parallel)")
    ap.add_argument("dataset", type=Path)
    ap.add_argument("out", type=Path)
    ap.add_argument("--workers", type=int, default=4)
    args = ap.parse_args()

    questions = json.loads(args.dataset.read_text(encoding="utf-8"))
    results = json.loads(args.out.read_text(encoding="utf-8")) if args.out.exists() else {}
    todo = [q for q in questions if q["question_id"] not in results]
    print(f"questions to score: {len(todo)} (already scored: {len(results)}) | workers: {args.workers}",
          flush=True)
    t0 = time.perf_counter()
    with ProcessPoolExecutor(max_workers=args.workers) as pool:
        for qid, rec in pool.map(score_question, todo):
            results[qid] = rec
            args.out.write_text(json.dumps(results, ensure_ascii=False), encoding="utf-8")
            print(f"[{len(results)}/{len(questions)}] {qid} ({rec['question_type']}): "
                  f"{len(rec['hits'])} hits", flush=True)
    print(f"finished {len(results)} questions in {time.perf_counter()-t0:.0f}s", flush=True)


if __name__ == "__main__":
    main()
