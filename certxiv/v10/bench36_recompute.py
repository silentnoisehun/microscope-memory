#!/usr/bin/env python3
"""Section 3.6 recomputation from FROZEN corpus+embeddings (v9 point 1).

Replicates certxiv/v6/work/bench_v6.py exactly (same pools, methods, BM25
k1=1.5/b=0.75 global-idf over all 5520 docs, MMR, caps, drifted, multi-round
centroid consolidation), and additionally emits what v8 lacked:
  - per-topic rank table (outputs/per_topic_ranks.csv): gt_rank on the returned
    list, list length, Recall@10, MRR-full (returned list), MRR@10,
    reflection/drifted share of top-10, top-1 kind;
  - unified MRR: for widened_cap, whose apply_cap returns only k=10 items
    (so its as-coded 'mrr' is really MRR@10), a full list is defined as
    selected-10 + remaining pool items in original cosine order; MRR over
    that list is reported beside the as-coded value. No other method changes.
  - mean-cosine audit: as-coded slice vs per-topic-correct variants.
Inputs default to ../../v6/work/{corpus,embeddings}-v6.jsonl (frozen files,
hashed in MANIFEST.sha256). Requires numpy. No new tuning: every constant is
copied from bench_v6.py.

KNOWN NON-DETERMINISM IN THE ORIGINAL: multi-round jitter seed was
hash(nid) % 2**32, and Python string hashing is randomised per process
(unless PYTHONHASHSEED is set). Original runs indeed differ
(stratified round-2 mean_new_hop 2.05 in v6 bench-run.log vs 2.02 in the
2026-12-25 rerun). Default here is a stable SHA-256 seed so this package is
deterministic; --jitter python-hash reproduces the original (unstable) mode.
The stable-seed aggregates are compared to the published rounded values and
any difference is reported, not hidden.
"""
import argparse, csv, gzip, hashlib, json, math, re
from collections import Counter, defaultdict
from pathlib import Path

import numpy as np

HERE = Path(__file__).parent
K, C = 10, 2
METHODS = ["uncapped", "in_window_cap", "widened_cap", "stratified",
           "mmr_0.5", "mmr_0.7", "bm25", "bm25_cosine_rrf", "sources_only"]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--corpus", default=str(HERE / "corpus-v6.jsonl.gz"))
    ap.add_argument("--embeddings", default=str(HERE / "embeddings-f32.bin.gz"))
    ap.add_argument("--expected", default=None)
    ap.add_argument("--jitter", choices=["stable", "python-hash"], default="stable")
    args = ap.parse_args()

    docs, queries, order = [], [], []
    opener = gzip.open if str(args.corpus).endswith('.gz') else open
    for line in opener(args.corpus,'rt'):
        d = json.loads(line); order.append(d['id'])
        (queries if d["kind"] == "query" else docs).append(d)
    emb = {}
    if str(args.embeddings).endswith('.bin.gz'):
        raw=gzip.open(args.embeddings,'rb').read()
        arr=np.frombuffer(raw,dtype='<f4').reshape(len(order),384).astype(np.float64)
        emb={i:arr[n] for n,i in enumerate(order)}
    else:
        for line in open(args.embeddings):
            r=json.loads(line); emb[r['id']]=np.array(r['vec'],dtype=np.float64)
    for v in emb.values():
        v /= np.linalg.norm(v)
    dim = len(next(iter(emb.values())))
    counts = Counter((d["kind"], bool(d.get("drifted"))) for d in docs)
    print(f"docs={len(docs)} queries={len(queries)} dim={dim} counts={dict(counts)}")
    assert len(queries) == 40 and dim == 384
    assert counts[("source", False)] == 720          # 18/topic
    assert counts[("reflection", False)] == 3840     # 96/topic
    assert counts[("reflection", True)] == 960       # 24 drifted/topic
    assert set(emb) == {d["id"] for d in docs} | {q["id"] for q in queries}

    def cos_rank(qid, pool):
        q = emb[qid]
        return sorted(pool, key=lambda d: -(emb[d["id"]] @ q))

    def metrics(ranked, topic):
        top = ranked[:K]
        share = sum(d["kind"] == "reflection" for d in top) / K
        gt_rank = next((i + 1 for i, d in enumerate(ranked)
                        if d["ground_truth_for"] == topic), None)
        return share, (1.0 if gt_rank and gt_rank <= K else 0.0), \
               (1.0 / gt_rank if gt_rank else 0.0), gt_rank

    tok = lambda s: re.findall(r"[a-z0-9]+", s.lower())
    doc_tokens = {d["id"]: Counter(tok(d["text"])) for d in docs}
    doc_len = {i: sum(c.values()) for i, c in doc_tokens.items()}
    avg_len = sum(doc_len.values()) / len(doc_len)
    df = Counter()
    for c in doc_tokens.values():
        for t in c:
            df[t] += 1
    N = len(docs)

    def bm25_scores(query_text, pool):
        scores = {}
        for d in pool:
            c, dl, s = doc_tokens[d["id"]], doc_len[d["id"]], 0.0
            for t in set(tok(query_text)):
                if t in c:
                    idf = math.log(1 + (N - df[t] + 0.5) / (df[t] + 0.5))
                    tf = c[t]
                    s += idf * tf * 2.5 / (tf + 1.5 * (0.25 + 0.75 * dl / avg_len))
            scores[d["id"]] = s
        return scores

    def mmr(qid, pool, lam):
        q, selected, rest = emb[qid], [], list(pool)
        rel = {d["id"]: float(emb[d["id"]] @ q) for d in pool}
        while rest and len(selected) < K:
            best, best_score = None, -1e18
            for d in rest:
                red = max((float(emb[d["id"]] @ emb[s["id"]]) for s in selected),
                          default=0.0)
                score = lam * rel[d["id"]] - (1 - lam) * red
                if score > best_score:
                    best, best_score = d, score
            selected.append(best); rest.remove(best)
        return selected + cos_rank(qid, rest)

    def apply_cap(ranked, pool_size=100):
        pool, out, nref = ranked[:pool_size], [], 0
        for d in pool:
            if len(out) >= K:
                break
            if d["kind"] == "reflection":
                if nref >= C:
                    continue
                nref += 1
            out.append(d)
        if len(out) < K:
            for d in ranked[pool_size:]:
                if len(out) >= K:
                    break
                if d["kind"] == "reflection" and nref >= C:
                    continue
                if d["kind"] == "reflection":
                    nref += 1
                out.append(d)
        return out

    def stratified(qid, pool):
        src = cos_rank(qid, [d for d in pool if d["kind"] == "source"])[:K - C]
        ref = cos_rank(qid, [d for d in pool if d["kind"] == "reflection"])[:C]
        merged = sorted(src + ref, key=lambda d: -(emb[d["id"]] @ emb[qid]))
        merged_ids = {d["id"] for d in merged}
        rest = [d for d in cos_rank(qid, pool) if d["id"] not in merged_ids]
        return merged + rest

    def rrf(rank_a, rank_b, k=60):
        score = defaultdict(float)
        for rank in (rank_a, rank_b):
            for i, d in enumerate(rank):
                score[d["id"]] += 1.0 / (k + i + 1)
        return sorted(rank_a, key=lambda d: -score[d["id"]])

    def run_method(method, q, pool):
        cos = cos_rank(q["id"], pool)
        if method == "uncapped":
            return cos
        if method == "in_window_cap":
            window, kept, demoted, nref = cos[:K], [], [], 0
            for d in window:
                if d["kind"] == "reflection":
                    nref += 1
                    (kept if nref <= C else demoted).append(d)
                else:
                    kept.append(d)
            return kept + demoted + cos[K:]
        if method == "widened_cap":
            return apply_cap(cos)
        if method == "stratified":
            return stratified(q["id"], pool)
        if method == "mmr_0.5":
            return mmr(q["id"], pool, 0.5)
        if method == "mmr_0.7":
            return mmr(q["id"], pool, 0.7)
        if method == "bm25":
            s = bm25_scores(q["text"], pool)
            return sorted(pool, key=lambda d: -s[d["id"]])
        if method == "bm25_cosine_rrf":
            s = bm25_scores(q["text"], pool)
            return rrf(cos, sorted(pool, key=lambda d: -s[d["id"]]))
        if method == "sources_only":
            return cos_rank(q["id"], [d for d in pool if d["kind"] == "source"])
        raise ValueError(method)

    sources = [d for d in docs if d["kind"] == "source"]
    plain_refs = [d for d in docs if d["kind"] == "reflection" and not d["drifted"]]
    drift_refs = [d for d in docs if d["drifted"]]

    rank_rows = []

    def record(condition, R, method, q, pool, ranked):
        share, rec, mrr, gt_rank = metrics(ranked, q["topic"])
        top = ranked[:K]
        # Unified full list: only widened_cap truncates; extend with the
        # remaining pool items in original cosine order.
        if method == "widened_cap":
            chosen = {d["id"] for d in ranked}
            full = ranked + [d for d in cos_rank(q["id"], pool)
                             if d["id"] not in chosen]
        else:
            full = ranked
        _, _, mrr_unified, gt_rank_unified = metrics(full, q["topic"])
        row = {
            "condition": condition, "R": R, "method": method,
            "topic": q["topic"], "query_id": q["id"],
            "pool_size": len(pool), "returned_len": len(ranked),
            "gt_rank_returned": gt_rank if gt_rank else "",
            "gt_rank_unified_full": gt_rank_unified if gt_rank_unified else "",
            "recall_at_10": rec,
            "mrr_returned_list": mrr,
            "mrr_at_10": (1.0 / gt_rank if gt_rank and gt_rank <= K else 0.0),
            "mrr_unified_full": mrr_unified,
            "reflection_share_top10": share,
            "drifted_share_top10": sum(bool(d["drifted"]) for d in top) / K,
            "top1_id": top[0]["id"] if top else "",
            "top1_kind": top[0]["kind"] if top else "",
            "top1_drifted": bool(top[0]["drifted"]) if top else "",
        }
        rank_rows.append(row)
        return row

    def agg(rows):
        return {
            "reflection_share": round(float(np.mean([r["reflection_share_top10"] for r in rows])), 3),
            "recall_at_10": round(float(np.mean([r["recall_at_10"] for r in rows])), 3),
            "mrr_as_coded": round(float(np.mean([r["mrr_returned_list"] for r in rows])), 3),
            "mrr_at_10": round(float(np.mean([r["mrr_at_10"] for r in rows])), 3),
            "mrr_unified_full": round(float(np.mean([r["mrr_unified_full"] for r in rows])), 3),
        }

    results = {"density_sweep": {}, "drifted": {}, "multi_round": {},
               "jitter_mode": args.jitter}
    for R in [0, 2, 4, 8, 12, 24, 48, 96]:
        pool = sources + [d for d in plain_refs if d["refl_index"] < R]
        results["density_sweep"][str(R)] = {}
        for m in METHODS:
            rows = [record("density", R, m, q, pool, run_method(m, q, pool))
                    for q in queries]
            results["density_sweep"][str(R)][m] = agg(rows)

    pool = sources + [d for d in plain_refs if d["refl_index"] < 12] + \
           [d for d in drift_refs if d["refl_index"] < 12]
    for m in METHODS:
        rows = [record("drifted", 12, m, q, pool, run_method(m, q, pool))
                for q in queries]
        results["drifted"][m] = {
            "reflection_share": round(float(np.mean([r["reflection_share_top10"] for r in rows])), 3),
            "drifted_share": round(float(np.mean([r["drifted_share_top10"] for r in rows])), 3),
            "recall_at_10": round(float(np.mean([r["recall_at_10"] for r in rows])), 3),
            "top1_drifted_queries": sum(1 for r in rows if r["top1_drifted"] is True),
            "mrr_as_coded": round(float(np.mean([r["mrr_returned_list"] for r in rows])), 3),
            "mrr_at_10": round(float(np.mean([r["mrr_at_10"] for r in rows])), 3),
            "mrr_unified_full": round(float(np.mean([r["mrr_unified_full"] for r in rows])), 3),
        }

    def jitter_seed(nid):
        if args.jitter == "python-hash":
            return hash(nid) % (2 ** 32)
        return int.from_bytes(hashlib.sha256(nid.encode()).digest()[:4], "little")

    for method in ["uncapped", "widened_cap", "stratified"]:
        extra = []
        hop_of = {d["id"]: (0 if d["kind"] == "source" else 1) for d in docs}
        rounds = []
        for rnd in range(1, 6):
            pool = sources + [d for d in plain_refs if d["refl_index"] < 12] + extra
            gt_in, src_share, new_hops, new_docs = 0, [], [], []
            for q in queries:
                ranked = run_method(method, q, pool)
                top = ranked[:K]
                if any(d["ground_truth_for"] == q["topic"] for d in top):
                    gt_in += 1
                src_share.append(sum(d["kind"] == "source" for d in top) / K)
                centroid = np.mean([emb[d["id"]] for d in top], axis=0)
                centroid /= np.linalg.norm(centroid)
                hop = 1 + max(hop_of[d["id"]] for d in top)
                new_hops.append(hop)
                for j in range(12):
                    nid = f"cons_{method}_{rnd}_{q['topic']}_{j}"
                    rng = np.random.default_rng(jitter_seed(nid))
                    v = centroid + rng.normal(0, 0.01, size=centroid.shape)
                    emb[nid] = v / np.linalg.norm(v)
                    hop_of[nid] = hop
                    new_docs.append({"id": nid, "kind": "reflection",
                                     "topic": q["topic"], "ground_truth_for": None,
                                     "refl_index": 1000 + rnd, "drifted": False,
                                     "text": ""})
            extra += new_docs
            rounds.append({"round": rnd,
                           "gt_survival": round(gt_in / len(queries), 3),
                           "source_share_top10": round(float(np.mean(src_share)), 3),
                           "mean_new_hop": round(float(np.mean(new_hops)), 2),
                           "pool_reflections_per_topic": 12 + 12 * rnd})
        results["multi_round"][method] = rounds

    def mean_cos(qs, ds):
        vals = [emb[q["id"]] @ emb[d["id"]] for q in qs for d in ds
                if d["topic"] == q["topic"]]
        return {"mean": round(float(np.mean(vals)), 3), "n_pairs": len(vals),
                "topics_covered": len({q["topic"] for q in qs
                                       for d in ds if d["topic"] == q["topic"]})}

    # As-coded in bench_v6.py: plain_refs[:40*12] is topics 0-4 only (doc order
    # is per-topic blocks of 96), so the published 0.708 averages 5 topics.
    results["mean_cosine_audit"] = {
        "as_coded_plain_refs_first_480": mean_cos(queries, plain_refs[:40 * 12]),
        "own_reflections_R12_per_topic": mean_cos(
            queries, [d for d in plain_refs if d["refl_index"] < 12]),
        "own_reflections_all_96_per_topic": mean_cos(queries, plain_refs),
        "ground_truth": mean_cos(
            queries, [d for d in sources if d["ground_truth_for"] is not None]),
        "same_topic_distractors": mean_cos(
            queries, [d for d in sources if d["ground_truth_for"] is None]),
    }
    results["mean_cosine_published"] = {
        "query_to_own_reflections": 0.708, "query_to_ground_truth": 0.498,
        "query_to_same_topic_distractors": 0.333}

    # Compare against frozen expected aggregates (results-v6.json).
    diffs = []
    try:
        exp = json.load(open(args.expected)) if args.expected else {}
    except FileNotFoundError:
        exp = None
    if exp:
        for R, ms in exp["density_sweep"].items():
            for m, v in ms.items():
                got = results["density_sweep"][R][m]
                for key, ekey in [("reflection_share", "reflection_share"),
                                  ("recall_at_10", "recall_at_10"),
                                  ("mrr_as_coded", "mrr")]:
                    if got[key] != v[ekey]:
                        diffs.append(f"density R={R} {m} {key}: got {got[key]} expected {v[ekey]}")
        for m, v in exp["drifted"].items():
            got = results["drifted"][m]
            for key in ["reflection_share", "drifted_share", "recall_at_10",
                        "top1_drifted_queries"]:
                if got[key] != v[key]:
                    diffs.append(f"drifted {m} {key}: got {got[key]} expected {v[key]}")
        for m, rs in exp["multi_round"].items():
            for r_exp, r_got in zip(rs, results["multi_round"][m]):
                for key in ["gt_survival", "source_share_top10", "mean_new_hop"]:
                    if r_got[key] != r_exp[key]:
                        diffs.append(f"multi_round {m} round{r_exp['round']} {key}: "
                                     f"got {r_got[key]} expected {r_exp[key]}")
    results["diff_vs_results_v6_json"] = diffs

    out = HERE / "outputs"
    out.mkdir(exist_ok=True)
    (out / "bench36.json").write_text(json.dumps(results, indent=1) + "\n")
    with open(out / "per_topic_ranks.csv", "w", newline="") as f:
        wtr = csv.DictWriter(f, fieldnames=list(rank_rows[0].keys()))
        wtr.writeheader()
        wtr.writerows(rank_rows)
    print(f"per-topic rows: {len(rank_rows)}")
    print("mean_cosine_audit:", json.dumps(results["mean_cosine_audit"]))
    print("diffs vs results-v6.json:", diffs if diffs else "NONE")
    for R in ["0", "12", "96"]:
        print(f"R={R}:", {m: results["density_sweep"][R][m]
                          for m in ["uncapped", "widened_cap", "stratified"]})


if __name__ == "__main__":
    main()
