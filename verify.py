#!/usr/bin/env python3
"""certXiv v3 verify (B): public neural-embedding self-echo benchmark.

Stdlib only, no network, no private data. Reads certxiv/embeddings.json:
frozen int8-quantized sentence-transformers/all-MiniLM-L6-v2 vectors
(384-dim, Apache-2.0 model) for a deterministic synthetic corpus
(40 topics; per topic 1 ground-truth source dialogue, 2 distractor source
dialogues, up to 96 reflection paraphrases; see build_corpus.py and
corpus.jsonl). Cosine is computed directly from the int8 codes
(per-vector scale cancels in cosine). Ranking is PURE COSINE throughout:
no layer weights, no access/recency boosts -- the ablation that isolates
semantic-similarity dominance from every boost.

Conditions, k=10, cap c=2, widened pool P=max(10k,k+40)=100:
  sources-only        reflections removed entirely (retrievability ceiling)
  mixed cap=0         shared pool, top-10 by cosine (self-echo condition)
  mixed cap=2         post-filter: scan pool P in rank order, at most 2
                      reflections; overflow reflections leak back only if
                      P holds fewer than k-c non-reflections (pool starvation)
  in-window cap=2     failed first fix analogue: cap inside the already
                      selected top-10 window only
  stratified cap=2    per-layer retrieval: top-(k-c) sources and top-c
                      reflections fetched separately, merged by cosine;
                      no shared pool, so no pool starvation by construction
Headline density: 12 reflections per topic. Stress sweep: reflections per
topic R in {0,2,4,8,12,24,48,96} (nested subsets), all topics at once.
Metrics vs the single ground-truth source per query: Recall@10, MRR
(within top-10), NDCG@10, reflection share of top-10, reflection share of
the top-100 pool, median uncapped rank of the ground-truth source.
"""
import base64, gzip, json, math, operator, statistics
from array import array
from pathlib import Path

HERE = Path(__file__).resolve().parent
K, CAP = 10, 2
POOL = max(10 * K, K + 40)
HEADLINE_R = 12
STRESS_R = [0, 2, 4, 8, 12, 24, 48, 96]

with open(HERE / "certxiv" / "embeddings.json", encoding="utf-8") as f:
    data = json.load(f)
meta, queries, docs = data["meta"], data["queries"], data["docs"]
print(f"model={meta['model']} snapshot={meta['model_snapshot'][:12]} "
      f"dim={meta['dim']} topics={meta['topics']} docs={len(docs)} "
      f"quant_cos_err_max={meta['quant_cosine_err_max']:.6f}")

def vec(b64):
    a = array("b"); a.frombytes(base64.b64decode(b64)); return a

doc_vecs = [vec(d["vec_b64"]) for d in docs]
doc_norms = [math.sqrt(math.fsum(map(operator.mul, v, v))) for v in doc_vecs]

# One scoring pass: pure cosine of every query against every doc.
ranked_per_query = []
for q in queries:
    qv = vec(q["vec_b64"])
    qn = math.sqrt(math.fsum(map(operator.mul, qv, qv)))
    scored = [(math.fsum(map(operator.mul, qv, dv)) / (qn * dn), i)
              for i, (dv, dn) in enumerate(zip(doc_vecs, doc_norms))]
    scored.sort(key=lambda t: (-t[0], docs[t[1]]["id"]))
    ranked_per_query.append(scored)

def at_density(ranked, r):
    return [(s, i) for s, i in ranked
            if docs[i]["kind"] == "source" or docs[i]["refl_index"] < r]

def is_refl(i): return docs[i]["kind"] == "reflection"

def sel_sources_only(f): return [x for x in f if not is_refl(x[1])][:K]
def sel_cap0(f): return f[:K]

def sel_mixed_cap(f, cap=CAP, pool=POOL):
    p, out, refs = f[:pool], [], 0
    for x in p:
        if is_refl(x[1]) and refs >= cap: continue
        out.append(x); refs += is_refl(x[1])
        if len(out) == K: break
    if len(out) < K:  # overflow leak: pool starved of non-reflections
        chosen = {i for _, i in out}
        for x in p:
            if x[1] not in chosen: out.append(x)
            if len(out) == K: break
    return out

def sel_inwindow_cap(f, cap=CAP):
    window, out, refs = f[:K], [], 0
    for x in window:
        if is_refl(x[1]) and refs >= cap: continue
        out.append(x); refs += is_refl(x[1])
    chosen = {i for _, i in out}
    out += [x for x in window if x[1] not in chosen]  # demoted, not exchanged
    return out[:K]

def sel_stratified(f, cap=CAP):
    sources = [x for x in f if not is_refl(x[1])][:K - cap]
    refls = [x for x in f if is_refl(x[1])][:cap]
    return sorted(sources + refls, key=lambda t: (-t[0], docs[t[1]]["id"]))

SELECTORS = {
    "sources-only": sel_sources_only,
    "mixed cap=0": sel_cap0,
    "mixed cap=2 (pool=100)": sel_mixed_cap,
    "in-window cap=2": sel_inwindow_cap,
    "stratified cap=2": sel_stratified,
}

def evaluate(selector, r):
    rec = mrr = ndcg = share = pool_share = 0.0
    gt_ranks = []
    for qi, q in enumerate(queries):
        f = at_density(ranked_per_query[qi], r)
        top = selector(f)
        share += sum(is_refl(i) for _, i in top) / K
        pool_share += sum(is_refl(i) for _, i in f[:POOL]) / min(POOL, len(f))
        gt_id = f"src{q['topic']}"
        ids = [docs[i]["id"] for _, i in top]
        if gt_id in ids:
            rank = ids.index(gt_id) + 1
            rec += 1; mrr += 1 / rank; ndcg += 1 / math.log2(rank + 1)
        gt_ranks.append(next(n + 1 for n, (_, i) in enumerate(f)
                             if docs[i]["id"] == gt_id))
    n = len(queries)
    return {"recall": rec / n, "mrr": mrr / n, "ndcg": ndcg / n,
            "share": share / n, "pool_share": pool_share / n,
            "gt_median_rank": statistics.median(gt_ranks)}

print(f"\nHeadline: R={HEADLINE_R} reflections/topic, pure cosine, k={K}")
print(f"{'condition':26s} {'Recall@10':>9s} {'MRR':>6s} {'NDCG@10':>8s} "
      f"{'refl_share':>10s} {'pool_refl':>9s} {'GT_med_rank':>11s}")
headline = {}
for name, sel in SELECTORS.items():
    m = evaluate(sel, HEADLINE_R); headline[name] = m
    print(f"{name:26s} {m['recall']:9.3f} {m['mrr']:6.3f} {m['ndcg']:8.3f} "
          f"{m['share']:10.3f} {m['pool_share']:9.3f} {m['gt_median_rank']:11.1f}")

print("\nPool-starvation stress: reflections/topic R (nested subsets)")
print(f"{'R':>4s} {'pool_refl':>9s} | {'cap0_share':>10s} {'cap0_R@10':>9s} | "
      f"{'mixed2_share':>12s} {'mixed2_R@10':>11s} {'mixed2_MRR':>10s} | "
      f"{'strat_share':>11s} {'strat_R@10':>10s} {'strat_MRR':>9s} | {'GT_med_rank':>11s}")
stress = {}
for r in STRESS_R:
    c0 = evaluate(sel_cap0, r); mx = evaluate(sel_mixed_cap, r)
    st = evaluate(sel_stratified, r)
    stress[r] = (c0, mx, st)
    print(f"{r:4d} {c0['pool_share']:9.3f} | {c0['share']:10.3f} {c0['recall']:9.3f} | "
          f"{mx['share']:12.3f} {mx['recall']:11.3f} {mx['mrr']:10.3f} | "
          f"{st['share']:11.3f} {st['recall']:10.3f} {st['mrr']:9.3f} | "
          f"{c0['gt_median_rank']:11.1f}")

# --- assertions: structural guarantees + measured-direction checks ---
for r, (c0, mx, st) in stress.items():
    assert st["share"] <= CAP / K + 1e-9, f"stratified share leak at R={r}"
    assert st["recall"] >= mx["recall"] - 1e-9, f"stratified < mixed at R={r}"
assert headline["sources-only"]["recall"] > 0.5, "sources not retrievable alone"
assert stress[96][0]["share"] >= stress[2][0]["share"], "dominance must not shrink with density"
assert headline["mixed cap=0"]["share"] > headline["stratified cap=2"]["share"]
print("\nVERIFIED v3-B neural self-echo benchmark (frozen MiniLM embeddings, "
      "stdlib replay, no network, no private data)")

# --- Arithmetic checks on published numbers (stdlib) ---
# Honest scope: these check the arithmetic of numbers published in the
# paper/README. They do NOT recompute the LongMemEval measurements:
# that needs the LongMemEval data and saved hit lists, which are not in
# this repository, and per-question headline scores were not archived,
# so no held-out breakdown of the headline is claimed or estimated.
print("\n== published-number arithmetic ==")
def check(name, cond):
    print(("PASS " if cond else "FAIL ") + name)
    assert cond, name
check("pool max(10k,k+40)=100", max(10*10, 10+40) == 100)
check("headline diff 58.16-52.20=5.96~+5.97", abs((58.16-52.20)-5.97) < 0.02)
check("CI contains diff", 4.11 <= 5.97 <= 7.81)
check("pilot diff 58.02-51.41=6.61", abs((58.02-51.41)-6.61) < 0.02)
nonpilot_m = (470*58.16 - 60*58.02)/410
nonpilot_f = (470*52.20 - 60*51.41)/410
check(f"non-pilot complement {nonpilot_m:.2f} vs {nonpilot_f:.2f}", abs(nonpilot_m-58.18)<0.02 and abs(nonpilot_f-52.32)<0.02)
cats_n = [72,121,56,30,64,127]
check("category n sums to 470", sum(cats_n)==470)
ndcg_deltas = [8.26,5.90,0.16,0.12,8.32,7.48]
check("NDCG ahead in 6/6 categories", all(d>0 for d in ndcg_deltas))
check("turn recall 5/6, assistant 94.6<98.2", 94.6 < 98.2)
check("tuning overlap 265+205=470", 265+205==470)
check("BM25 64.67 ahead of Microscope 58.16 by 6.51", abs((64.67-58.16)-6.51)<0.02)
check("BM25+FAISS RRF 62.60 ahead by 4.44", abs((62.60-58.16)-4.44)<0.02)
check("held-out order BM25 63.08 > RRF 60.75 > FAISS 49.24", 63.08>60.75>49.24)
check("preference exception BM25 25.50 < FAISS 52.68", 25.50<52.68)
print("all arithmetic checks passed")
