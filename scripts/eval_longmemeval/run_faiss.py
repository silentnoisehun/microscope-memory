import json
import sys
import time
from pathlib import Path

import faiss
import numpy as np
from sentence_transformers import SentenceTransformer

SRC = Path(sys.argv[1]) if len(sys.argv) > 1 else Path("sub60.json")
OUT = Path(sys.argv[2]) if len(sys.argv) > 2 else Path("fa60.json")

questions = json.loads(SRC.read_text(encoding="utf-8"))
results = json.loads(OUT.read_text(encoding="utf-8")) if OUT.exists() else {}
model = SentenceTransformer("sentence-transformers/all-MiniLM-L6-v2")

for i, q in enumerate(questions):
    qid = q["question_id"]
    if qid in results:
        continue

    turns = []
    for s_idx, (sid, sess) in enumerate(zip(q["haystack_session_ids"], q["haystack_sessions"])):
        for t_idx, turn in enumerate(sess):
            text = turn.get("content", "").strip()
            if not text:
                continue
            turns.append({
                "turn_key": f"{s_idx}:{t_idx}",
                "session_id": sid,
                "has_answer": bool(turn.get("has_answer", False)),
                "text": text,
            })

    texts = [t["text"] for t in turns]
    embs = np.asarray(
        model.encode(texts, normalize_embeddings=True, batch_size=64, show_progress_bar=False),
        dtype="float32",
    )
    index = faiss.IndexFlatIP(embs.shape[1])
    index.add(embs)

    t0 = time.perf_counter()
    q_emb = np.asarray(model.encode([q["question"]], normalize_embeddings=True, show_progress_bar=False), dtype="float32")
    scores, idxs = index.search(q_emb, min(60, len(turns)))
    query_ms = (time.perf_counter() - t0) * 1000.0

    hits = []
    for score, idx in zip(scores[0], idxs[0]):
        if idx < 0:
            continue
        t = turns[int(idx)]
        hits.append({
            "turn_key": t["turn_key"],
            "session_id": t["session_id"],
            "has_answer": t["has_answer"],
            "score": float(score),
        })

    results[qid] = {
        "question_id": qid,
        "question_type": q["question_type"],
        "is_abstention": str(qid).endswith("_abs"),
        "answer_session_ids": q["answer_session_ids"],
        "gold_turns": [t["turn_key"] for t in turns if t["has_answer"]],
        "hits": hits,
        "query_ms": query_ms,
    }
    OUT.write_text(json.dumps(results, ensure_ascii=False), encoding="utf-8")
    print(f"[{len(results)}/{len(questions)}] {qid} ({q['question_type']}): {len(hits)} hits in {query_ms:.2f} ms", flush=True)
