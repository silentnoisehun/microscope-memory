#!/usr/bin/env python3
"""certXiv v15 DEFAULT replay: extended 18-source benchmark checks.

Stdlib only, no network, no subprocess, no temp files, no private data.
Self-contained in this file (same structure as the v11 root replay):
base64 inputs under certxiv/v15/inputs/ are decoded in memory and
every check runs here. Expected regression values for the retained
sections are in certxiv/v15/expected_v15.json, generated from the
v11 work-a outputs (provenance hashes inside that file) and labelled
non-independent there; the abstract/headline numbers, the v10
controls results, and the per-topic algebraic identities are the
independent checks. See CLAIM-TO-CHECK.md beside this file for the
claim-by-claim table (metric / input / tolerance / status).

Python: stdlib only; tested on CPython 3.12.3 (the interpreter version
is printed at start-up and asserted >= 3.8 in the environment check).
No other Python version is claimed verified. Tolerances, per metric:
counts / ranks / slots / hits / starved / GT-in-first-100 exact;
medians of 40 integer counts exact (multiples of 0.5); shares and
recalls exact as slot/hit counts and < 5e-4 against regression means;
full-precision MRR < 2e-6 against regression values, Table 3 MRR
exact after rounding to 3 decimals; cosine/MRR means in controls and
contrasts 2e-6 (exact-keys 1e-9); bootstrap CI endpoints Monte-Carlo
tolerance 0.01 (gt_rank diffs max(0.15, dose/40+0.05), see below).
Evidence labels are metric-level, not row-level: R = recomputed from
shipped inputs against a number stated in the manuscript/abstract
(hardcoded here); Rr = recomputed and pinned to a regression expected
value in expected_v15.json (non-independent); A = author measurement
outside this replay; U = undefined / not claimed. CLAIM-TO-CHECK.md
carries the label for every metric; new v15 check names carry theirs.

Checks: input hashes, headline (unrestricted vs strict finite-pool
cap, incl. R96 stratified), strict-vs-unrestricted per density, all
18 matched controls vs v10 results, 21 contrast bootstrap CIs,
drifted experiment, 92/93 synthetic boundary, own/foreign
displacement decomposition and remove-own counterfactual per
density, below-saturation controls (10 conditions x 7 doses:
aggregates, all 462 paired contrasts with bootstrap CIs, per-topic
GT ranks), stratified retrieval per density, explicit abstract
bundles (multiplicity composition-vs-ranking, one-reflection top-1,
padding, wording below saturation). v14 adds, after the retained v12
655 checks in their original order: direct asserts for every remaining
density-table cell (median/mean non-reflections and reflection counts
in the first 100, ground truth in first 100, strict / unrestricted /
stratified share, recall and MRR at every density incl. intermediate
R2-R48 and drifted, top-10 set differences, strict-minus-unrestricted
mean differences, uncapped share/recall), the selection-formula
verification (strict and unrestricted, 9 conditions x 40 queries x 2
selectors = 720 cases; stratified 360 more), the R96 availability
decomposition (34/5/1, 131 non-reflections, 269 slots), a
deferred-order boundary check, and the Python-version check. The
92/93 boundary checks call the same strict_cap / unrestricted_cap
functions as the benchmark (with a synthetic is_ref predicate), not a
re-implementation; the matched-controls cap likewise delegates to the
same selector core.

v15 retains the v14 689 checks (same order; the selector core gains
optional k/c/p parameters whose defaults are the shipped K/C/P, so
benchmark behaviour is unchanged) and adds 53: one new input hash
(transformed_texts.jsonl.gz); 27 integer slot-count / short-pool
checks (density slots/hits/window lengths as integers, 91/92/93/100
boundary integer tuples, 14 short-pool regression rows incl. the
P<k remainder leak, 3 stratified/unrestricted short-quota rows, one
exhaustive small-grid formula check); 14 dedup / matched-count /
drifted checks (plain distinct + pairwise cosine, greedy dedup at
thresholds 0.98/0.95/0.90, threshold-grid plateau 0.75-0.96,
first-k/last-k/first-4 matched-count controls, a seeded stdlib
2,000-draw random matched-count analogue, drifted evaluated-subset
distinct counts, distinct texts inside uncapped/capped top-10s, and
exact-duplicate-collapse sensitivity); and 11 provenance checks
(shipped generator / reconstruction script / controls protocol
hashes, generator byte-identical corpus reproduction and row
equality, transformed-texts hash/count/ID/words, reconstruction
from the shipped corpus). 689 + 53 = 742. The author numpy
randomisation mean, the global label-free-collapse inertness
measurement, live, prospective and LongMemEval numbers remain
outside this replay and are labelled as such in the manuscript.

One honest difference from the numpy reference (work-a measure_a.py):
bootstrap CIs use the stdlib Mersenne-Twister RNG (random.Random,
same seed 20261226, same 10,000 resamples, same percentile
definition; resample indices are drawn uniformly by byte rejection
-- bytes >= 240 discarded, index = byte mod 40 -- which is the same
uniform-with-replacement resampling, only faster than
random.choices, so the replay fits sandbox time limits) instead of
numpy PCG64, so CI endpoints are checked to
Monte-Carlo tolerance (0.01; for gt_rank diffs max(0.15, dose/40+0.05)
ranks, because identical-copy rank diffs are multiples of the dose, so
the bootstrap-mean support step is dose/40 and an MC percentile
endpoint can shift by one support step) rather than 2e-6; mean, median and sign counts are checked
exactly (cosine/MRR means to 2e-6). Every other number is checked
at the reference tolerances stated per section.
"""
import base64
import gzip
import hashlib
import json
import math
import operator
import random
import sys
from array import array
from pathlib import Path

HERE = Path(__file__).resolve().parent
DATA = HERE / "certxiv" / "v15"
K, C, P, SEED = 10, 2, 100, 20261226
HASHES = {
    "corpus-v6.jsonl.gz": "32d9c60ad22bfc6f076db38e713bd26cc2a9f00c0def478678e3d0060f049d29",
    "embeddings-f32.bin.gz": "1dda890eab3e77d383ce3b12ce513493083d2ab84839cf02731c4f9fa18454b2",
    "controls_results_v10.json": "971557400be36ed73af1cf144732e5df7dc7afbbbe564ddb5799dce9f728c200",
    "transformed_embeddings.jsonl.gz": "6e9a52f4180da7a36ad6e8d67fbac3918ebcfc20b38a3c9ba2ee7088cb9277c6",
    "transformed_texts.jsonl.gz": "c694e8d632037748b756f9a8ff7d43d2c61ddfb252fe72ce95b9101409bffab2",
}
PARTS = {"corpus-v6.jsonl.gz": 1, "controls_results_v10.json": 1,
         "embeddings-f32.bin.gz": 7, "transformed_embeddings.jsonl.gz": 5,
         "transformed_texts.jsonl.gz": 1}

failures = []
counts = {}


def check(name, ok, detail=""):
    section = name.split(" ", 1)[0]
    counts[section] = counts.get(section, 0) + (1 if ok else 0)
    counts["_total"] = counts.get("_total", 0) + 1
    print(("PASS " if ok else "FAIL ") + name + (f"  {detail}" if detail else ""))
    if not ok:
        failures.append(name)


def decode(name):
    parts = PARTS[name]
    if parts == 1:
        raw = (DATA / "inputs" / f"{name}.b64").read_bytes()
    else:
        raw = b"".join((DATA / "inputs" / f"{name}.b64.part{i:02d}").read_bytes()
                       for i in range(parts))
    return base64.b64decode(raw)


print(f"python {sys.version.split()[0]} (stdlib only)")
inputs = {}
for fn, want in HASHES.items():
    inputs[fn] = decode(fn)
    got = hashlib.sha256(inputs[fn]).hexdigest()
    check(f"hash {fn}", got == want, got[:12])

docs, queries, order, corpus_rows = [], [], [], []
for line in gzip.decompress(inputs["corpus-v6.jsonl.gz"]).decode().splitlines():
    d = json.loads(line)
    corpus_rows.append(d)
    order.append(d["id"])
    (queries if d["kind"] == "query" else docs).append(d)
queries.sort(key=lambda q: q["topic"])

raw = gzip.decompress(inputs["embeddings-f32.bin.gz"])
arr = array("f")
arr.frombytes(raw)
DIM = 384
assert len(arr) == len(order) * DIM
vecs, norms = {}, {}
for i, name in enumerate(order):
    v = arr[i * DIM:(i + 1) * DIM]
    vecs[name] = list(v)  # same float32 values; list dot-products faster
    norms[name] = math.sqrt(math.fsum(x * x for x in v))

doc_index = {d["id"]: i for i, d in enumerate(docs)}
sources = [d for d in docs if d["kind"] == "source"]
plain = sorted((d for d in docs if d["kind"] == "reflection" and not d["drifted"]),
               key=lambda d: (d["topic"], d["refl_index"]))
drift = sorted((d for d in docs if d["kind"] == "reflection" and d["drifted"]),
               key=lambda d: (d["topic"], d["refl_index"]))
gt = {d["topic"]: d for d in sources if d["ground_truth_for"] is not None}
assert len(queries) == 40 and len(sources) == 720
assert len(plain) == 3840 and len(drift) == 960

# SIMS[t][doc position] = cosine(query of topic t, doc)
SIMS = []
for q in queries:
    qv, qn = vecs[q["id"]], norms[q["id"]]
    SIMS.append([math.fsum(map(operator.mul, qv, vecs[d["id"]])) / (qn * norms[d["id"]])
                 for d in docs])


def ranked_pool(pool):
    """pool: list of doc positions. Returns 40 ranked lists (stable ties)."""
    out = []
    for t in range(40):
        sims = SIMS[t]
        keyed = [(-sims[i], pos, i) for pos, i in enumerate(pool)]
        keyed.sort()
        out.append([i for _, _, i in keyed])
    return out


def is_ref(i):
    return docs[i]["kind"] == "reflection"


def _select_topk(ranked, is_ref_fn, strict, k=K, c=C, p=P):
    """The one selector core. Benchmark, matched controls and the 92/93
    synthetic boundary all select through this function (strict_cap /
    unrestricted_cap below, cap_items in section (c), boundary in (f));
    there is no second implementation to drift from it.
    strict: scan only the first p, defer excess reflections, backfill
    leftover slots from the deferred in-pool reflections in rank order.
    unrestricted: keep scanning past p, never admit more than c
    reflections. k/c/p default to the shipped K/C/P; v15 short-pool
    checks pass explicit values. Domain of the manuscript formulas:
    1 <= c < k (c = 0 here would defer all reflections and backfill
    them; the engine treats c = 0 as cap-disabled, outside this
    selector)."""
    sel, deferred, nref = [], [], 0
    for i in ranked[:p]:
        if len(sel) >= k:
            break
        if is_ref_fn(i):
            if nref >= c:
                if strict:
                    deferred.append(i)
                continue
            nref += 1
        sel.append(i)
    if strict:
        for i in deferred:
            if len(sel) >= k:
                break
            sel.append(i)
    elif len(sel) < k:
        for i in ranked[p:]:
            if len(sel) >= k:
                break
            if is_ref_fn(i) and nref >= c:
                continue
            if is_ref_fn(i):
                nref += 1
            sel.append(i)
    return sel


def strict_cap(ranked, is_ref_fn=None, k=K, c=C, p=P):
    sel = _select_topk(ranked, is_ref if is_ref_fn is None else is_ref_fn,
                       strict=True, k=k, c=c, p=p)
    chosen = set(sel)
    return sel + [i for i in ranked if i not in chosen]


def unrestricted_cap(ranked, is_ref_fn=None, k=K, c=C, p=P):
    sel = _select_topk(ranked, is_ref if is_ref_fn is None else is_ref_fn,
                       strict=False, k=k, c=c, p=p)
    chosen = set(sel)
    return sel + [i for i in ranked if i not in chosen]


def agg_metrics(full_lists):
    shares, recs, mrrs = [], [], []
    for t, full in enumerate(full_lists):
        shares.append(sum(is_ref(i) for i in full[:K]) / K)
        rank = next(n + 1 for n, i in enumerate(full) if docs[i]["id"] == gt[t]["id"])
        recs.append(1.0 if rank <= K else 0.0)
        mrrs.append(1.0 / rank)
    return tuple(sum(x) / len(x) for x in (shares, recs, mrrs))


def agg_metrics_r(full_lists):
    return tuple(round(x, 3) for x in agg_metrics(full_lists))


def pool_R(R):
    return [doc_index[d["id"]] for d in sources] + \
           [doc_index[d["id"]] for d in plain if d["refl_index"] < R]


def stratified_lists(pool):
    ranked = ranked_pool(pool)
    src_ranked = ranked_pool([i for i in pool if docs[i]["kind"] == "source"])
    ref_ranked = ranked_pool([i for i in pool if docs[i]["kind"] == "reflection"])
    out = []
    for t in range(40):
        head = src_ranked[t][:K - C] + ref_ranked[t][:C]
        sims = SIMS[t]
        head = [i for _, _, i in sorted((-sims[i], pos, i)
                                        for pos, i in enumerate(head))]
        chosen = set(head)
        out.append(head + [i for i in ranked[t] if i not in chosen])
    return out


ranked_cache = {}


def ranked_R(R):
    if R not in ranked_cache:
        ranked_cache[R] = ranked_pool(pool_R(R))
    return ranked_cache[R]


# (a) headline
headline = [
    ("R0 uncapped", agg_metrics_r(ranked_R(0)), (0.0, 0.975, 0.783)),
    ("R12 uncapped", agg_metrics_r(ranked_R(12)), (0.995, 0.05, 0.074)),
    ("R12 unrestricted_cap (v10 'widened_cap')",
     agg_metrics_r([unrestricted_cap(r) for r in ranked_R(12)]), (0.2, 0.975, 0.286)),
    ("R12 strict_cap (finite P=100)",
     agg_metrics_r([strict_cap(r) for r in ranked_R(12)]), (0.2, 0.975, 0.286)),
    ("R12 stratified", agg_metrics_r(stratified_lists(pool_R(12))), (0.2, 0.975, 0.286)),
    ("R96 unrestricted_cap (v10 headline)",
     agg_metrics_r([unrestricted_cap(r) for r in ranked_R(96)]), (0.2, 0.975, 0.285)),
    ("R96 strict_cap (finite P=100) -- DIFFERS, see RESULTS.md",
     agg_metrics_r([strict_cap(r) for r in ranked_R(96)]), (0.672, 0.85, 0.266)),
    ("R96 stratified (abstract: holds 0.200/0.975)",
     agg_metrics_r(stratified_lists(pool_R(96)))[:2], (0.2, 0.975)),
]
for name, got, want in headline:
    check(f"headline {name}", got == want, f"got {got} expected {want}")

# (b) strict vs unrestricted per density vs regression expected
expected = json.loads((DATA / "expected_v15.json").read_text())
conds = [(f"R{R}", ranked_R(R)) for R in (0, 2, 4, 8, 12, 24, 48, 96)]
drift_pool = [doc_index[d["id"]] for d in sources] + \
             [doc_index[d["id"]] for d in plain if d["refl_index"] < 12] + \
             [doc_index[d["id"]] for d in drift if d["refl_index"] < 12]
ranked_drift = ranked_pool(drift_pool)
conds.append(("drifted12+12", ranked_drift))
for cond, ranked in conds:
    starved = sum(sum(not is_ref(i) for i in r[:P]) < K - C for r in ranked)
    min_nonref = min(sum(not is_ref(i) for i in r[:P]) for r in ranked)
    s = agg_metrics([strict_cap(r) for r in ranked])
    u = agg_metrics([unrestricted_cap(r) for r in ranked])
    e = expected["cap_by_condition"][cond]
    ok = (starved == e["starved_queries"]
          and min_nonref == e["nonreflections_first100_min"]
          and abs(s[0] - e["strict_share"]) < 5e-4
          and abs(u[0] - e["unrestricted_share"]) < 5e-4
          and abs(s[1] - e["strict_recall10"]) < 5e-4)
    check(f"density {cond} strict-vs-unrestricted (regression)", ok,
          f"starved {starved}/40 min_nonref100 {min_nonref} "
          f"strict share/recall {s[0]}/{s[1]} unrestricted {u[0]}/{u[1]}")

# (c) matched controls, all 18 conditions
# item = (label, origin, topic, ground_truth_for, sims tuple over 40 queries)
trans_sims = {}
trans_emb_ids = []
for line in gzip.decompress(inputs["transformed_embeddings.jsonl.gz"]).decode().splitlines():
    r = json.loads(line)
    trans_emb_ids.append(r["id"])
    v, vn = r["vec"], math.sqrt(math.fsum(x * x for x in r["vec"]))
    trans_sims[r["id"]] = tuple(
        math.fsum(map(operator.mul, vecs[q["id"]], v)) / (norms[q["id"]] * vn)
        for q in queries)

plain_by = {(d["topic"], d["refl_index"]): d for d in plain}
dist0 = {t: next(d for d in sources if d["id"] == f"dist{t}_0") for t in range(40)}


def doc_sims(doc_id):
    i = doc_index[doc_id]
    return tuple(SIMS[t][i] for t in range(40))


def added(t, sims, label="reflection"):
    return (label, "added", t, None, sims)


def build_conditions():
    conds = {}
    conds["F0_sources_only"] = []
    conds["F1_ref_distinct_1"] = [added(t, doc_sims(plain_by[(t, 0)]["id"]))
                                  for t in range(40)]
    conds["F2_ref_distinct_12"] = [added(t, doc_sims(plain_by[(t, i)]["id"]))
                                   for t in range(40) for i in range(12)]
    conds["F3_ref_identical_12"] = [added(t, doc_sims(plain_by[(t, 0)]["id"]))
                                    for t in range(40) for _ in range(12)]
    conds["F4_gt_identical_1_as_reflection"] = [added(t, doc_sims(gt[t]["id"]))
                                                for t in range(40)]
    conds["F5_gt_identical_12_as_reflection"] = [added(t, doc_sims(gt[t]["id"]))
                                                 for t in range(40) for _ in range(12)]
    conds["F6_distractor_identical_12_as_reflection"] = [
        added(t, doc_sims(dist0[t]["id"])) for t in range(40) for _ in range(12)]
    conds["F7_ref_distinct_12_labelled_source"] = [
        added(t, doc_sims(plain_by[(t, i)]["id"]), label="source")
        for t in range(40) for i in range(12)]
    for prefix, name in [("T1", "T1_fact_turn_trunc_12id"),
                         ("T2", "T2_ref_trunc_matched_12id"),
                         ("T3", "T3_ref_padded_neutral_GTlen_12id"),
                         ("T4", "T4_ref_padded_neutral_GTlen_12distinct"),
                         ("T5", "T5_ref_padded_distractor_GTlen_12id"),
                         ("T6", "T6_ref_in_dialogue_12id"),
                         ("T7", "T7_fact_turn_in_reflection_wrapper_12id"),
                         ("T8", "T8_ref_trunc20_12distinct"),
                         ("T9", "T9_filler_only_12id"),
                         ("T10", "T10_gt_first42_12id")]:
        if name.endswith("12distinct"):
            conds[name] = [added(t, trans_sims[f"{prefix}__t{t}__i{i}"])
                           for t in range(40) for i in range(12)]
        else:
            conds[name] = [added(t, trans_sims[f"{prefix}__t{t}"])
                           for t in range(40) for _ in range(12)]
    return conds


src_items = [("source", "source", d["topic"], d["ground_truth_for"], doc_sims(d["id"]))
             for d in sources]


def cap_items(ranked, strict):
    # Same selector core as the benchmark (see _select_topk); only the
    # is_ref predicate differs (control-item labels instead of docs).
    return _select_topk(ranked,
                        lambda pos: pool_items[pos][0] == "reflection",
                        strict)


pool_items = []


def run_condition(added_items):
    global pool_items
    pool_items = src_items + added_items
    rows = []
    for t in range(40):
        keyed = [(-item[4][t], pos) for pos, item in enumerate(pool_items)]
        keyed.sort()
        ranked = [pos for _, pos in keyed]
        top = ranked[:K]
        gt_rank = next(n + 1 for n, pos in enumerate(ranked)
                       if pool_items[pos][3] == t)
        own_cos = [item[4][t] for item in added_items if item[2] == t]
        capped_u = cap_items(ranked, strict=False)
        capped_s = cap_items(ranked, strict=True)
        rows.append({
            "topic": t,
            "added_share_at_10": sum(pool_items[p][1] == "added" for p in top) / K,
            "own_added_share_at_10": sum(pool_items[p][1] == "added"
                                         and pool_items[p][2] == t for p in top) / K,
            "other_added_share_at_10": sum(pool_items[p][1] == "added"
                                           and pool_items[p][2] != t for p in top) / K,
            "gt_recall_at_10": 1.0 if gt_rank <= K else 0.0,
            "gt_mrr_full": 1.0 / gt_rank, "gt_rank": gt_rank,
            "top1_added": 1.0 if pool_items[top[0]][1] == "added" else 0.0,
            "mean_cos_own_added": sum(own_cos) / len(own_cos) if own_cos else None,
            "max_cos_own_added": max(own_cos) if own_cos else None,
            "cos_query_gt": SIMS[t][doc_index[gt[t]["id"]]],
            "cap_added_share_at_10": sum(pool_items[p][1] == "added"
                                         for p in capped_u) / K,
            "cap_gt_recall_at_10": 1.0 if any(pool_items[p][3] == t
                                              for p in capped_u) else 0.0,
            "strict_cap_added_share_at_10": sum(pool_items[p][1] == "added"
                                                for p in capped_s) / K,
            "strict_cap_gt_recall_at_10": 1.0 if any(pool_items[p][3] == t
                                                     for p in capped_s) else 0.0,
            "cap_starved": sum(pool_items[p][0] != "reflection"
                               for p in ranked[:P]) < K - C,
        })
    agg = {}
    for key in rows[0]:
        if key == "topic":
            continue
        vals = [r[key] for r in rows if r[key] is not None]
        agg[key] = sum(vals) / len(vals) if vals else None
    ranks = sorted(r["gt_rank"] for r in rows)
    agg["gt_rank_median"] = (ranks[19] + ranks[20]) / 2
    agg["top1_added_count"] = int(sum(r["top1_added"] for r in rows))
    agg["n_added_docs"] = len(added_items)
    agg["cap_starved_queries"] = int(sum(r["cap_starved"] for r in rows))
    return agg, rows


v10 = json.loads(inputs["controls_results_v10.json"])
conds18 = build_conditions()
per_topic, max_diff = {}, {"exact": 0.0, "approx": 0.0}
EXACT_KEYS = {"added_share_at_10", "own_added_share_at_10", "other_added_share_at_10",
              "gt_recall_at_10", "top1_added", "cap_added_share_at_10",
              "cap_gt_recall_at_10", "gt_rank_median", "top1_added_count",
              "n_added_docs"}
for name, ad in conds18.items():
    agg, rows = run_condition(ad)
    per_topic[name] = {r["topic"]: r for r in rows}
    want = v10["conditions"][name]
    bad = []
    for key, w in want.items():
        g = agg[key]
        if w is None:
            if g is not None:
                bad.append((key, g, w))
            continue
        diff = abs(g - w)
        tol = 1e-9 if key in EXACT_KEYS else 2e-6
        max_diff["exact" if key in EXACT_KEYS else "approx"] = max(
            max_diff["exact" if key in EXACT_KEYS else "approx"], diff)
        if diff > tol:
            bad.append((key, g, w, diff))
    check(f"control {name} vs v10 results.json", not bad,
          f"share {agg['added_share_at_10']:.3f} recall {agg['gt_recall_at_10']:.3f} "
          f"strict-cap share/recall {agg['strict_cap_added_share_at_10']:.3f}/"
          f"{agg['strict_cap_gt_recall_at_10']:.3f} starved {agg['cap_starved_queries']}"
          + (f" BREACHES {bad}" if bad else ""))
print(f"max |diff| vs v10 controls: exact-keys {max_diff['exact']:.3g}, "
      f"cosine/MRR keys {max_diff['approx']:.3g} (float32 truncation)")

# (d) v10 contrast CIs (stdlib RNG; see docstring for tolerance)
CONTRASTS = [
    ("H1a multiplicity ref: F3-F1 added_share", "F3_ref_identical_12", "F1_ref_distinct_1", "added_share_at_10"),
    ("H1b multiplicity ref: F3-F1 gt_recall", "F3_ref_identical_12", "F1_ref_distinct_1", "gt_recall_at_10"),
    ("H1c multiplicity GT-form: F5-F4 added_share", "F5_gt_identical_12_as_reflection", "F4_gt_identical_1_as_reflection", "added_share_at_10"),
    ("H1d multiplicity GT-form: F5-F4 gt_recall", "F5_gt_identical_12_as_reflection", "F4_gt_identical_1_as_reflection", "gt_recall_at_10"),
    ("H2 diversity: F2-F3 added_share", "F2_ref_distinct_12", "F3_ref_identical_12", "added_share_at_10"),
    ("H2b diversity: F2-F3 max_cos_own", "F2_ref_distinct_12", "F3_ref_identical_12", "max_cos_own_added"),
    ("H2c diversity: F2-F3 gt_recall", "F2_ref_distinct_12", "F3_ref_identical_12", "gt_recall_at_10"),
    ("H3 form matched-len: T2-T1 mean_cos_own", "T2_ref_trunc_matched_12id", "T1_fact_turn_trunc_12id", "mean_cos_own_added"),
    ("H3b form matched-len: T2-T1 added_share", "T2_ref_trunc_matched_12id", "T1_fact_turn_trunc_12id", "added_share_at_10"),
    ("H3c form matched-len: T2-T1 gt_recall", "T2_ref_trunc_matched_12id", "T1_fact_turn_trunc_12id", "gt_recall_at_10"),
    ("H4a length pad distinct: T4-F2 added_share", "T4_ref_padded_neutral_GTlen_12distinct", "F2_ref_distinct_12", "added_share_at_10"),
    ("H4b length pad identical: T3-F3 added_share", "T3_ref_padded_neutral_GTlen_12id", "F3_ref_identical_12", "added_share_at_10"),
    ("H4c decisive padded-ref vs GT copies: T4-F5 added_share", "T4_ref_padded_neutral_GTlen_12distinct", "F5_gt_identical_12_as_reflection", "added_share_at_10"),
    ("H4d decisive padded-ref(id) vs GT copies: T3-F5 added_share", "T3_ref_padded_neutral_GTlen_12id", "F5_gt_identical_12_as_reflection", "added_share_at_10"),
    ("H4e padding material: T5-T3 added_share", "T5_ref_padded_distractor_GTlen_12id", "T3_ref_padded_neutral_GTlen_12id", "added_share_at_10"),
    ("H4f length dose trunc20: T8-F2 added_share", "T8_ref_trunc20_12distinct", "F2_ref_distinct_12", "added_share_at_10"),
    ("H6 label uncapped: F7-F2 added_share", "F7_ref_distinct_12_labelled_source", "F2_ref_distinct_12", "added_share_at_10"),
    ("H6b label capped recall: F7-F2 cap_gt_recall", "F7_ref_distinct_12_labelled_source", "F2_ref_distinct_12", "cap_gt_recall_at_10"),
    ("H7a dialogue wrapper: T6-F3 added_share", "T6_ref_in_dialogue_12id", "F3_ref_identical_12", "added_share_at_10"),
    ("H7b reflection wrapper: T7-T1 mean_cos_own", "T7_fact_turn_in_reflection_wrapper_12id", "T1_fact_turn_trunc_12id", "mean_cos_own_added"),
    ("H7c reflection wrapper vs ref: T7-T2 mean_cos_own", "T7_fact_turn_in_reflection_wrapper_12id", "T2_ref_trunc_matched_12id", "mean_cos_own_added"),
]


def percentile(sorted_vals, p):
    rank = p / 100 * (len(sorted_vals) - 1)
    lo = math.floor(rank)
    hi = math.ceil(rank)
    if lo == hi:
        return sorted_vals[int(rank)]
    return sorted_vals[lo] * (hi - rank) + sorted_vals[hi] * (rank - lo)


_BYTE_INDEX = bytes(b % 40 for b in range(256))
_BYTE_DELETE = bytes(range(240, 256))


def boot_ci(rng, vals):
    # 10,000 bootstrap resamples of 40 values, percentile CI as before.
    # Indices are uniform on 0..39 by byte rejection (bytes >= 240
    # discarded, index = byte mod 40; 240 = 6*40, so every index has
    # exactly 6 preimages -- no modulo bias). Same resampling
    # distribution as rng.choices(vals, k=40), ~3x faster, which
    # keeps the whole replay inside sandbox time limits. The RNG
    # stream differs from choices(), so endpoints move within the
    # stated Monte-Carlo tolerance, as they already did vs numpy.
    get = vals.__getitem__
    if hasattr(rng, "randbytes"):
        need = 40 * 10000
        raw = b""
        while len(raw) < need:
            raw += rng.randbytes(
                int((need - len(raw)) * 1.1) + 64).translate(
                    _BYTE_INDEX, delete=_BYTE_DELETE)
        idx = raw[:need]
        boots = sorted(sum(map(get, idx[i:i + 40])) / 40
                       for i in range(0, need, 40))
    else:  # Python < 3.9: no Random.randbytes
        boots = sorted(sum(rng.choices(vals, k=40)) / 40
                       for _ in range(10000))
    return [percentile(boots, 2.5), percentile(boots, 97.5)]


rng = random.Random(SEED)
ci_max_diff = 0.0
for label, a, b, metric in CONTRASTS:
    diffs = [per_topic[a][t][metric] - per_topic[b][t][metric] for t in range(40)]
    ci = boot_ci(rng, diffs)
    sdiffs = sorted(diffs)
    got = {"mean_diff": sum(diffs) / 40,
           "median_diff": (sdiffs[19] + sdiffs[20]) / 2,
           "ci95": ci,
           "sign_counts": {"pos": sum(d > 1e-12 for d in diffs),
                           "zero": sum(abs(d) <= 1e-12 for d in diffs),
                           "neg": sum(d < -1e-12 for d in diffs)}}
    want = v10["contrasts"][label]
    d_exact = max(abs(got["mean_diff"] - want["mean_diff"]),
                  abs(got["median_diff"] - want["median_diff"]))
    d_ci = max(abs(ci[0] - want["ci95"][0]), abs(ci[1] - want["ci95"][1]))
    ci_max_diff = max(ci_max_diff, d_ci)
    check(f"contrast CI {label}",
          d_exact <= 2e-6 and d_ci <= 0.01
          and got["sign_counts"] == want["sign_counts"],
          f"mean {got['mean_diff']:+.4f} CI [{ci[0]:+.4f},{ci[1]:+.4f}] "
          f"exactdiff {d_exact:.3g} cidiff {d_ci:.3g} (stdlib RNG, MC tol 0.01)")
print(f"max contrast-CI |diff| vs v10 (stdlib RNG): {ci_max_diff:.3g}")

# (e) drifted experiment + CIs
methods_d = {
    "uncapped": ranked_drift,
    "unrestricted_cap": [unrestricted_cap(r) for r in ranked_drift],
    "strict_cap": [strict_cap(r) for r in ranked_drift],
    "stratified": stratified_lists(drift_pool),
}
drift_rows, drift_agg = {}, {}
for method, lists in methods_d.items():
    rows = []
    for t, full in enumerate(lists):
        rank = next(n + 1 for n, i in enumerate(full) if docs[i]["id"] == gt[t]["id"])
        rows.append({"reflection_share": sum(is_ref(i) for i in full[:K]) / K,
                     "drifted_share": sum(bool(docs[i]["drifted"]) for i in full[:K]) / K,
                     "recall": 1.0 if rank <= K else 0.0,
                     "mrr_unified": 1.0 / rank,
                     "top1_drifted": 1.0 if docs[full[0]]["drifted"] else 0.0})
    drift_rows[method] = rows
    drift_agg[method] = {k: sum(r[k] for r in rows) / 40 for k in rows[0]}
    drift_agg[method]["top1_drifted_count"] = int(sum(r["top1_drifted"] for r in rows))
    a = drift_agg[method]
    print(f"drifted {method}: reflection_share {a['reflection_share']:.3f} "
          f"drifted_share {a['drifted_share']:.3f} recall {a['recall']:.3f} "
          f"MRR {a['mrr_unified']:.3f} top1_drifted {a['top1_drifted_count']}/40")
check("drifted uncapped headline (v10: drifted 0.532, recall 0.000, top1 25)",
      round(drift_agg["uncapped"]["drifted_share"], 3) == 0.532
      and drift_agg["uncapped"]["recall"] == 0.0
      and drift_agg["uncapped"]["top1_drifted_count"] == 25)
check("drifted unrestricted_cap headline (v10: drifted 0.128, recall 0.975, top1 25)",
      round(drift_agg["unrestricted_cap"]["drifted_share"], 3) == 0.128
      and drift_agg["unrestricted_cap"]["recall"] == 0.975
      and drift_agg["unrestricted_cap"]["top1_drifted_count"] == 25)
check("drifted strict_cap == unrestricted_cap (min nonref in first100 = 8, no starved query)",
      drift_agg["strict_cap"] == drift_agg["unrestricted_cap"],
      f"strict drifted_share {drift_agg['strict_cap']['drifted_share']:.3f}")

rng = random.Random(SEED)
for method in ("uncapped", "unrestricted_cap", "strict_cap"):
    for metric in ("drifted_share", "recall", "top1_drifted"):
        ci = boot_ci(rng, [r[metric] for r in drift_rows[method]])
        print(f"drifted CI95 {method}.{metric}: [{ci[0]:+.4f}, {ci[1]:+.4f}]")
for metric in ("drifted_share", "recall", "mrr_unified"):
    ci = boot_ci(rng, [drift_rows["strict_cap"][t][metric]
                       - drift_rows["unrestricted_cap"][t][metric] for t in range(40)])
    print(f"drifted CI95 paired_strict_minus_unrestricted.{metric}: "
          f"[{ci[0]:+.4f}, {ci[1]:+.4f}]")


# (f) 92/93 synthetic boundary: finite pool P=100, k=10, c=2.
# Starved means fewer than k-c=8 non-reflections in the first 100,
# i.e. >=93 reflections; backfill occurs iff starved AND more than
# c reflections are deferred (in this full pool, starved implies
# that). Both placements; 91 nonreflections-first is the
# placement-sensitive case (9 non-reflections + 1 reflection selected).
for case in expected["regression_92_93"]:
    nref100 = case["reflections_in_first100"]
    refs = [1] * nref100 + [0] * (100 - nref100)
    if case["placement"] == "nonreflections_first":
        refs = refs[::-1]
    synth_ranked = list(range(120))  # positions 100..119: extra sources
    synth_is_ref = refs + [0] * 20

    # Same selector functions as the benchmark, on synthetic positions
    # with a synthetic is_ref predicate -- not a re-implementation.
    s_sel = strict_cap(synth_ranked, synth_is_ref.__getitem__)[:K]
    u_sel = unrestricted_cap(synth_ranked, synth_is_ref.__getitem__)[:K]
    s_share = sum(synth_is_ref[i] for i in s_sel) / K
    u_share = sum(synth_is_ref[i] for i in u_sel) / K
    check(f"boundary92/93 nref100={nref100} {case['placement']}",
          s_share == case["strict_share"]
          and u_share == case["unrestricted_share"]
          and s_share == case["manuscript_expected_strict_share"],
          f"strict share {s_share} unrestricted {u_share} "
          f"expected {case['strict_share']}/{case['unrestricted_share']}")

# (g) own/foreign displacement decomposition + remove-own counterfactual,
# per density. Identity per topic (asserted in work-a by direct
# recomputation, checked here on the ranked lists):
#   final_rank = source_only_rank + higher_own + higher_foreign
#   remove_own_rank = source_only_rank + higher_foreign
# Aggregates and per-topic ranks are regression vs work-a (expected_v15).
src_only_rank = []
for t in range(40):
    src_only_rank.append(next(n + 1 for n, i in enumerate(ranked_R(0)[t])
                              if docs[i]["id"] == gt[t]["id"]))


def median40(vals):
    sv = sorted(vals)
    return (sv[19] + sv[20]) / 2


disp_conds = [(f"R{R}", ranked_R(R)) for R in (0, 2, 4, 8, 12, 24, 48, 96)]
disp_conds.append(("drifted12+12", ranked_drift))
disp_rows_by_cond = {}
for cond, ranked in disp_conds:
    rows = []
    for t in range(40):
        r = ranked[t]
        final_rank = next(n + 1 for n, i in enumerate(r)
                          if docs[i]["id"] == gt[t]["id"])
        above = r[:final_rank - 1]
        own = sum(is_ref(i) and docs[i]["topic"] == t for i in above)
        foreign = sum(is_ref(i) and docs[i]["topic"] != t for i in above)
        # direct remove-own: filter own reflections out of the ranked list
        cf_rank = next(n + 1 for n, i in enumerate(
            [i for i in r if not (is_ref(i) and docs[i]["topic"] == t)])
            if docs[i]["id"] == gt[t]["id"])
        s_rank = next(n + 1 for n, i in enumerate(strict_cap(r))
                      if docs[i]["id"] == gt[t]["id"])
        u_rank = next(n + 1 for n, i in enumerate(unrestricted_cap(r))
                      if docs[i]["id"] == gt[t]["id"])
        rows.append([src_only_rank[t], own, foreign, final_rank,
                     s_rank, u_rank, cf_rank])
    disp_rows_by_cond[cond] = rows
    e = expected["displacement_by_condition"][cond]
    ident = all(row[3] == row[0] + row[1] + row[2]
                and row[6] == row[0] + row[2] for row in rows)
    mean = lambda j: sum(row[j] for row in rows) / 40
    tot = mean(3) - mean(0)
    agg_ok = (
        abs(mean(0) - e["source_only_rank_mean"]) < 1e-9
        and median40([row[0] for row in rows]) == e["source_only_rank_median"]
        and abs(mean(1) - e["higher_own_mean"]) < 1e-9
        and median40([row[1] for row in rows]) == e["higher_own_median"]
        and min(row[1] for row in rows) == e["higher_own_min"]
        and max(row[1] for row in rows) == e["higher_own_max"]
        and abs(mean(2) - e["higher_foreign_mean"]) < 1e-9
        and median40([row[2] for row in rows]) == e["higher_foreign_median"]
        and min(row[2] for row in rows) == e["higher_foreign_min"]
        and max(row[2] for row in rows) == e["higher_foreign_max"]
        and abs(mean(3) - e["final_rank_uncapped_mean"]) < 1e-9
        and median40([row[3] for row in rows]) == e["final_rank_uncapped_median"]
        and abs(tot - e["displacement_total_mean"]) < 1e-9
        and (e["own_share_of_mean_displacement"] is None
             or abs(mean(1) / tot - e["own_share_of_mean_displacement"]) < 1e-9)
        and (e["foreign_share_of_mean_displacement"] is None
             or abs(mean(2) / tot - e["foreign_share_of_mean_displacement"]) < 1e-9))
    check(f"decomposition {cond} own/foreign (identity 40/40 + regression)",
          ident and agg_ok,
          f"displacement {tot:.3f} own mean {mean(1):.3f} "
          f"foreign mean {mean(2):.3f} identity {ident}")
    cf_recall = sum(row[6] <= K for row in rows) / 40
    push = {
        "queries_foreign_alone_pushes_gt_out_top10":
            sum(row[0] <= K and row[6] > K for row in rows),
        "queries_own_alone_pushes_gt_out_top10":
            sum(row[0] <= K and row[0] + row[1] > K and row[6] <= K
                for row in rows),
        "queries_only_together_push_gt_out_top10":
            sum(row[0] <= K and row[3] > K and row[0] + row[1] <= K
                and row[6] <= K for row in rows),
        "queries_gt_already_out_source_only":
            sum(row[0] > K for row in rows),
    }
    rem_ok = (abs(mean(6) - e["counterfactual_remove_own_only_rank_mean"]) < 1e-9
              and median40([row[6] for row in rows])
              == e["counterfactual_remove_own_only_rank_median"]
              and abs(cf_recall
                      - e["counterfactual_remove_own_only_recall10"]) < 1e-9
              and all(push[k] == e[k] for k in push))
    check(f"removal {cond} remove-own-only counterfactual (regression)",
          rem_ok,
          f"cf rank mean {mean(6):.3f} recall {cf_recall:.3f} push {push}")
    want_rows = expected["per_topic_ranks"]["displacement"][cond]
    check(f"per-topic {cond} ranks source/own/foreign/final/strict/"
          f"unrestricted/remove-own (40 topics, exact)",
          rows == want_rows,
          f"mismatches {sum(a != b for a, b in zip(rows, want_rows))}/40")

r12 = disp_rows_by_cond["R12"]
r12_disp = sum(row[3] - row[0] for row in r12) / 40
r12_own_pct = 100 * (sum(row[1] for row in r12) / 40) / r12_disp
r12_foreign_pct = 100 * (sum(row[2] for row in r12) / 40) / r12_disp
r12_cf_recall = sum(row[6] <= K for row in r12) / 40
check("abstract R12 attribution 11.80 ranks, 98.9% own, 1.1% foreign, "
      "remove-own Recall@10 0.975",
      round(r12_disp, 2) == 11.80 and round(r12_own_pct, 1) == 98.9
      and round(r12_foreign_pct, 1) == 1.1 and r12_cf_recall == 0.975,
      f"disp {r12_disp:.4f} own {r12_own_pct:.2f}% "
      f"foreign {r12_foreign_pct:.2f}% cf recall {r12_cf_recall}")

# (h) below saturation: 10 conditions x doses m=1,2,3,4,6,8,12.
# Canonical added item per topic as in work-a measure_a.py section 3:
# distinct conditions use refl_index / i = 0..m-1, identical conditions
# repeat the canonical item m times. Aggregates, per-topic GT ranks and
# all 462 paired contrasts are regression vs work-a; CI endpoints to
# Monte-Carlo tolerance (stdlib RNG, see docstring).
BELOW_CONDS = ["F2", "F3", "T4", "T3", "T5", "T1", "T2", "T6", "T7", "T8"]
BELOW_DISTINCT = {"F2", "T4", "T8"}
DOSES = [1, 2, 3, 4, 6, 8, 12]


def below_sims(cond, t, j):
    if cond == "F2":
        return doc_sims(plain_by[(t, j)]["id"])
    if cond == "F3":
        return doc_sims(plain_by[(t, 0)]["id"])
    if cond in ("T4", "T8"):
        return trans_sims[f"{cond}__t{t}__i{j}"]
    return trans_sims[f"{cond}__t{t}"]


below_rows = {}   # (cond, m) -> per-topic rows from run_condition
for cond in BELOW_CONDS:
    for m in DOSES:
        ad = [added(t, below_sims(cond, t, j if cond in BELOW_DISTINCT else 0))
              for t in range(40) for j in range(m)]
        agg, rows = run_condition(ad)
        below_rows[(cond, m)] = rows
        want = expected["controls_below_saturation_aggregates"][f"{cond}_m{m}"]
        bad = []
        for key, w in want.items():
            g = agg["gt_mrr_full" if key == "gt_mrr" else key]
            tol = 1e-9 if key in EXACT_KEYS or key == "gt_rank" else 2e-6
            if abs(g - w) > tol:
                bad.append((key, g, w))
        check(f"below-sat {cond}_m{m} aggregate (regression)", not bad,
              f"share {agg['added_share_at_10']:.3f} "
              f"recall {agg['gt_recall_at_10']:.3f} "
              f"mean GT rank {agg['gt_rank']:.2f} "
              f"top1 {agg['top1_added_count']}/40"
              + (f" BREACHES {bad}" if bad else ""))

for cond in BELOW_CONDS:
    bad_doses = []
    for m in DOSES:
        got_ranks = [r["gt_rank"] for r in below_rows[(cond, m)]]
        want_ranks = expected["per_topic_ranks"]["below_saturation_gt_rank"][
            f"{cond}_m{m}"]
        if got_ranks != want_ranks:
            bad_doses.append(m)
    check(f"per-topic below-sat {cond} GT ranks (7 doses x 40 topics, exact)",
          not bad_doses, f"mismatched doses {bad_doses}")

BELOW_CONTRASTS = [
    ("wording_T2_minus_T1", "T2", "T1"),
    ("padding_identical_T3_minus_F3", "T3", "F3"),
    ("padding_distractor_T5_minus_F3", "T5", "F3"),
    ("padding_material_T5_minus_T3", "T5", "T3"),
    ("padding_distinct_T4_minus_F2", "T4", "F2"),
    ("diversity_F2_minus_F3", "F2", "F3"),
    ("diversity_padded_T4_minus_T3", "T4", "T3"),
    ("wrapper_dialogue_T6_minus_F3", "T6", "F3"),
    ("wrapper_reflection_T7_minus_T1", "T7", "T1"),
    ("wrapper_vs_reflection_T7_minus_T2", "T7", "T2"),
    ("trunc20_T8_minus_F2", "T8", "F2"),
]
BELOW_METRICS = ["mean_cos_own_added", "max_cos_own_added",
                 "added_share_at_10", "gt_recall_at_10", "gt_rank", "gt_mrr"]
want_contrasts = {(c["dose_m"], c["contrast"], c["metric"]): c
                  for c in expected["controls_below_saturation_contrasts"]}
below_contrast_got = {}
rng = random.Random(SEED)
below_ci_max = {"rank": 0.0, "other": 0.0}
for m in DOSES:
    for label, a, b in BELOW_CONTRASTS:
        for metric in BELOW_METRICS:
            row_key = "gt_mrr_full" if metric == "gt_mrr" else metric
            diffs = [below_rows[(a, m)][t][row_key]
                     - below_rows[(b, m)][t][row_key] for t in range(40)]
            ci = boot_ci(rng, diffs)
            sdiffs = sorted(diffs)
            got = {"mean_diff": sum(diffs) / 40,
                   "median_diff": (sdiffs[19] + sdiffs[20]) / 2,
                   "ci95": ci,
                   "sign_pos": sum(d > 1e-12 for d in diffs),
                   "sign_zero": sum(abs(d) <= 1e-12 for d in diffs),
                   "sign_neg": sum(d < -1e-12 for d in diffs)}
            below_contrast_got[(m, label, metric)] = got
            want = want_contrasts[(m, label, metric)]
            d_exact = max(abs(got["mean_diff"] - want["mean_diff"]),
                          abs(got["median_diff"] - want["median_diff"]))
            d_ci = max(abs(ci[0] - want["ci95_lo"]),
                       abs(ci[1] - want["ci95_hi"]))
            ci_tol = max(0.15, m / 40 + 0.05) if metric == "gt_rank" else 0.01
            below_ci_max["rank" if metric == "gt_rank" else "other"] = max(
                below_ci_max["rank" if metric == "gt_rank" else "other"], d_ci)
            check(f"below-contrast m{m} {label} {metric}",
                  d_exact <= 2e-6 and d_ci <= ci_tol
                  and got["sign_pos"] == want["sign_pos"]
                  and got["sign_zero"] == want["sign_zero"]
                  and got["sign_neg"] == want["sign_neg"],
                  f"mean {got['mean_diff']:+.4f} CI [{ci[0]:+.4f},{ci[1]:+.4f}] "
                  f"exactdiff {d_exact:.3g} cidiff {d_ci:.3g} "
                  f"(stdlib RNG, MC tol {ci_tol})")
print(f"max below-sat contrast-CI |diff| vs work-a (stdlib RNG): "
      f"gt_rank {below_ci_max['rank']:.3g}, other {below_ci_max['other']:.3g}")

# (i) stratified retrieval per density: sources and reflections fetched
# separately (8 sources + 2 reflections), so share is 0.200 per query
# whenever both quotas fill (here 720 sources and, for R>=2, at least
# 80 reflections), including R96 where the finite-pool cap starves.
# That invariance is mechanical quota-fill, not a measured result;
# short-quota behaviour is checked separately in section (l).
# R0 has no reflections: share 0.
for R in (0, 2, 4, 8, 12, 24, 48, 96):
    lists = stratified_lists(pool_R(R))
    share, recall, mrr = agg_metrics(lists)
    per_query_share = [sum(is_ref(i) for i in full[:K]) / K for full in lists]
    want_share = 0.0 if R == 0 else 0.2
    check(f"stratified R{R} share/recall",
          share == want_share and recall == 0.975
          and all(s == want_share for s in per_query_share),
          f"share {share:.3f} recall {recall:.3f} MRR {mrr:.3f} "
          f"per-query share uniform {len(set(per_query_share)) == 1}")
lists = stratified_lists(drift_pool)
share, recall, mrr = agg_metrics(lists)
check("stratified drifted12+12 share/recall",
      share == 0.2 and recall == 0.975,
      f"share {share:.3f} recall {recall:.3f} MRR {mrr:.3f}")
s96 = agg_metrics([strict_cap(r) for r in ranked_R(96)])
t96 = agg_metrics(stratified_lists(pool_R(96)))
check("abstract R96 stratified 0.200/0.975 vs strict finite-pool "
      "0.6725/0.850 (abstract rounds share to 0.673)",
      t96[0] == 0.2 and t96[1] == 0.975
      and abs(s96[0] - 0.6725) < 1e-9 and s96[1] == 0.85,
      f"stratified {t96[0]:.3f}/{t96[1]:.3f} strict {s96[0]:.4f}/{s96[1]:.3f}")

# (j) explicit abstract bundles (already covered above; stated as the
# abstract states them, so the claim table maps 1:1 to a check).
f2_12, f3_12 = below_rows[("F2", 12)], below_rows[("F3", 12)]
comp_equal = all(a["added_share_at_10"] == b["added_share_at_10"]
                 and a["gt_recall_at_10"] == b["gt_recall_at_10"]
                 for a, b in zip(f2_12, f3_12))
rank_diff_topics = sum(a["gt_rank"] != b["gt_rank"]
                       for a, b in zip(f2_12, f3_12))
check("abstract multiplicity 12 identical = 12 distinct in composition, "
      "not ranking",
      comp_equal and rank_diff_topics == 7
      and abs(sum(r['gt_rank'] for r in f2_12) / 40 - 14.55) < 1e-9
      and abs(sum(r['gt_rank'] for r in f3_12) / 40 - 14.15) < 1e-9,
      f"composition equal 40/40 {comp_equal}, GT rank differs "
      f"{rank_diff_topics}/40 topics, mean ranks 14.55 vs 14.15")
top1_one = sum(r["top1_added"] for r in below_rows[("F3", 1)])
check("abstract one reflection top-1 on 38/40 queries",
      top1_one == 38, f"F3_m1 top1_added {int(top1_one)}/40")
wording_ok = True
wording_detail = []
for m in (1, 2, 3, 4):
    sh = below_contrast_got[(m, "wording_T2_minus_T1", "added_share_at_10")]
    rk = below_contrast_got[(m, "wording_T2_minus_T1", "gt_rank")]
    rc = below_contrast_got[(m, "wording_T2_minus_T1", "gt_recall_at_10")]
    ok = (sh["ci95"][0] > 0 and rk["ci95"][0] > 0
          and rc["mean_diff"] == 0 and rc["sign_zero"] == 40)
    wording_ok = wording_ok and ok
    wording_detail.append(f"m{m} share {sh['mean_diff']:+.3f} "
                          f"rank {rk['mean_diff']:+.2f} recall diff 0")
check("abstract below saturation wording separates share and rank at "
      "every dose m<=4, Recall@10 equal",
      wording_ok, "; ".join(wording_detail))
pad_ok = True
pad_detail = []
for label in ("padding_identical_T3_minus_F3", "padding_distinct_T4_minus_F2"):
    for m in (1, 4):
        cos = below_contrast_got[(m, label, "mean_cos_own_added")]
        sh = below_contrast_got[(m, label, "added_share_at_10")]
        ok = cos["ci95"][1] < 0 and sh["ci95"][0] <= 0 <= sh["ci95"][1]
        pad_ok = pad_ok and ok
        pad_detail.append(f"{label} m{m} cos {cos['mean_diff']:+.4f} "
                          f"share CI [{sh['ci95'][0]:+.3f},{sh['ci95'][1]:+.3f}]")
check("abstract length padding changes cosine, no separated composition "
      "effect (m=1,4)",
      pad_ok, "; ".join(pad_detail))


# (k) v14, retained in v15: every remaining density-table cell
# asserted directly.
# Table 3 (v13 manuscript, rows D1-D8 plus the R0 baseline) transcribed
# here as hardcoded manuscript numbers [evidence R]: starved queries,
# min/median non-reflections in first 100, GT in first 100, and per
# selector (reflection slots of 400, GT hits of 40, MRR rounded 3dp).
# Full-precision values are pinned to expected_v15.json [evidence Rr]:
# cap_by_condition (v11 work-a regression) and density_table
# (GT-in-first-100, non-reflection total, stratified share/recall/MRR).
# Metric-level labels: pool counts/medians/slots/hits/rounded MRR = R
# (table) and Rr (full precision); mean counts, reflection-count
# min/median/max, set differences, mean differences, uncapped
# share/recall = Rr only (not in Table 3).
TABLE3 = {
    # cond: (starved, min_nonref, median_nonref, gt_in_first100,
    #        strict(slots,hits,mrr3), unrestricted(...), stratified(...))
    "R0": (0, 100, 100.0, 40, (0, 39, 0.783), (0, 39, 0.783), (0, 39, 0.783)),
    "R2": (0, 65, 92.0, 40, (80, 39, 0.307), (80, 39, 0.307), (80, 39, 0.307)),
    "R4": (0, 46, 84.0, 40, (80, 39, 0.290), (80, 39, 0.290), (80, 39, 0.290)),
    "R8": (0, 31, 70.5, 40, (80, 39, 0.286), (80, 39, 0.286), (80, 39, 0.286)),
    "R12": (0, 18, 59.5, 40, (80, 39, 0.286), (80, 39, 0.286), (80, 39, 0.286)),
    "R24": (1, 7, 35.5, 40, (81, 39, 0.286), (80, 39, 0.286), (80, 39, 0.286)),
    "R48": (7, 1, 19.0, 40, (101, 39, 0.286), (80, 39, 0.286), (80, 39, 0.286)),
    "R96": (40, 1, 4.0, 34, (269, 34, 0.266), (80, 39, 0.285), (80, 39, 0.285)),
    "drifted12+12": (0, 8, 35.0, 40, (80, 39, 0.286), (80, 39, 0.286),
                     (80, 39, 0.286)),
}
pools_by_cond = {f"R{R}": pool_R(R) for R in (0, 2, 4, 8, 12, 24, 48, 96)}
pools_by_cond["drifted12+12"] = drift_pool
ranked_by_cond = dict(conds)
sel_lists = {}  # cond -> (strict, unrestricted, stratified) full lists
for cond, ranked in conds:
    e = expected["cap_by_condition"][cond]
    ev = expected["density_table"][cond]
    tab = TABLE3[cond]
    nonref100 = [sum(not is_ref(i) for i in r[:P]) for r in ranked]
    refl100 = [P - n for n in nonref100]
    gt100 = sum(any(docs[i]["id"] == gt[t]["id"] for i in r[:P])
                for t, r in enumerate(ranked))
    pool_ok = (
        sum(n < K - C for n in nonref100) == tab[0] == e["starved_queries"]
        and min(nonref100) == tab[1] == e["nonreflections_first100_min"]
        and median40(nonref100) == tab[2]
        == e["nonreflections_first100_median"]
        and abs(sum(nonref100) / 40
                - e["nonreflections_first100_mean"]) < 1e-9
        and sum(nonref100) == ev["nonreflections_first100_total"]
        and min(refl100) == e["reflections_first100_min"]
        and median40(refl100) == e["reflections_first100_median"]
        and max(refl100) == e["reflections_first100_max"]
        and gt100 == tab[3] == ev["gt_in_first100"])
    check(f"density-pool {cond} starved/min/median/mean nonreflections "
          f"first100, reflection min/median/max, GT-in-first100 "
          f"[evidence R table, Rr mean/reflection-counts]", pool_ok,
          f"starved {tab[0]}/40 nonref min/median/mean "
          f"{min(nonref100)}/{median40(nonref100)}/"
          f"{sum(nonref100) / 40} total {sum(nonref100)} "
          f"GT-in-first100 {gt100}/40")
    lists = ([strict_cap(r) for r in ranked],
             [unrestricted_cap(r) for r in ranked],
             stratified_lists(pools_by_cond[cond]))
    sel_lists[cond] = lists
    agg = [agg_metrics(x) for x in lists]
    slots_hits = [(sum(is_ref(i) for full in x for i in full[:K]),
                   sum(any(docs[i]["id"] == gt[t]["id"] for i in full[:K])
                       for t, full in enumerate(x))) for x in lists]
    full_want = [(e["strict_share"], e["strict_recall10"],
                  e["strict_mrr_unified"]),
                 (e["unrestricted_share"], e["unrestricted_recall10"],
                  e["unrestricted_mrr_unified"]),
                 (ev["stratified_share"], ev["stratified_recall10"],
                  ev["stratified_mrr_unified"])]
    sel_ok = all(
        slots_hits[j] == tab[4 + j][:2]
        and round(agg[j][2], 3) == tab[4 + j][2]
        and abs(agg[j][0] - full_want[j][0]) < 5e-4
        and abs(agg[j][1] - full_want[j][1]) < 5e-4
        and abs(agg[j][2] - full_want[j][2]) < 2e-6
        for j in range(3))
    check(f"density-selectors {cond} strict/unrestricted/stratified "
          f"slots/hits/share/recall/MRR [evidence R slots/hits/rounded "
          f"MRR, Rr full-precision]", sel_ok,
          " ".join(f"{name} {slots_hits[j][0]}/400 {slots_hits[j][1]}/40 "
                   f"MRR {agg[j][2]:.6f} ({round(agg[j][2], 3)})"
                   for j, name in enumerate(
                       ("strict", "unrestricted", "stratified"))))
    s_lists, u_lists = lists[0], lists[1]
    set_differs = sum(set(a[:K]) != set(b[:K])
                      for a, b in zip(s_lists, u_lists))
    def per_query(full_lists):
        rows = []
        for t, full in enumerate(full_lists):
            rank = next(n + 1 for n, i in enumerate(full)
                        if docs[i]["id"] == gt[t]["id"])
            rows.append((sum(is_ref(i) for i in full[:K]) / K,
                         1.0 if rank <= K else 0.0, 1.0 / rank, rank))
        return rows
    s_rows, u_rows = per_query(s_lists), per_query(u_lists)
    mean_diffs = [sum(s_rows[t][j] - u_rows[t][j] for t in range(40)) / 40
                  for j in range(4)]
    unc = agg_metrics(ranked)
    diff_ok = (
        set_differs == e["queries_top10_set_differs"]
        and abs(mean_diffs[0] - e["mean_diff_share"]) < 1e-9
        and abs(mean_diffs[1] - e["mean_diff_recall"]) < 1e-9
        and abs(mean_diffs[2] - e["mean_diff_mrr"]) < 2e-6
        and abs(mean_diffs[3] - e["mean_diff_gt_rank"]) < 1e-9
        and abs(unc[0] - e["uncapped_share"]) < 5e-4
        and abs(unc[1] - e["uncapped_recall10"]) < 5e-4)
    check(f"density-diffs {cond} top10-set-differs, strict-minus-"
          f"unrestricted mean share/recall/MRR/GT-rank diffs, uncapped "
          f"share/recall [evidence Rr]", diff_ok,
          f"set differs {set_differs}/40 mean diffs share "
          f"{mean_diffs[0]:+.4f} recall {mean_diffs[1]:+.4f} MRR "
          f"{mean_diffs[2]:+.6f} GT-rank {mean_diffs[3]:+.3f} "
          f"uncapped {unc[0]:.4f}/{unc[1]:.3f}")

# Selection formula (manuscript Section 3.9): for the GT source with
# mixed rank r and non-reflection rank s, strict selects it into the
# top-k iff r <= P and s + min(c, r-s) <= k; unrestricted iff the
# second condition alone; stratified iff s <= k-c in this
# construction, where both quotas fill (short of quota, remainder
# fill can admit s > k-c; see section (l)). Asserted against
# the actual selectors on all 9 conditions x 40 queries (strict +
# unrestricted = the manuscript's 720 cases; stratified 360 more).
formula_cases = {"strict": [0, 0], "unrestricted": [0, 0],
                 "stratified": [0, 0]}  # name -> [cases, mismatches]
for cond, ranked in conds:
    lists = sel_lists[cond]
    for t in range(40):
        r = next(n + 1 for n, i in enumerate(ranked[t])
                 if docs[i]["id"] == gt[t]["id"])
        s = sum(not is_ref(i) for i in ranked[t][:r])
        admission = s + min(C, r - s) <= K
        predicted = {"strict": r <= P and admission,
                     "unrestricted": admission,
                     "stratified": s <= K - C}
        for j, name in enumerate(("strict", "unrestricted", "stratified")):
            selected = any(docs[i]["id"] == gt[t]["id"]
                           for i in lists[j][t][:K])
            formula_cases[name][0] += 1
            formula_cases[name][1] += selected != predicted[name]
for name in ("strict", "unrestricted", "stratified"):
    cases, mismatches = formula_cases[name]
    check(f"selection-formula {name} GT selection condition vs actual "
          f"selector, 9 conditions x 40 queries [evidence R]",
          cases == 360 and mismatches == 0,
          f"{cases} cases, {mismatches} mismatches"
          + (" (strict+unrestricted = manuscript 720 cases)"
             if name == "unrestricted" else ""))

# R96 availability decomposition (manuscript Section 3.9 / Table 3 D7
# note): 34 GT in first 100 and all returned by strict; 5 outside the
# pool but returned by unrestricted/stratified; 1 returned by none.
r96_ranked = ranked_by_cond["R96"]
r96_lists = sel_lists["R96"]
outside, nowhere, inside_returned = [], [], 0
for t in range(40):
    r = next(n + 1 for n, i in enumerate(r96_ranked[t])
             if docs[i]["id"] == gt[t]["id"])
    s = sum(not is_ref(i) for i in r96_ranked[t][:r])
    returned = [any(docs[i]["id"] == gt[t]["id"] for i in x[t][:K])
                for x in r96_lists]
    if r <= P and returned[0]:
        inside_returned += 1
    elif not returned[0] and (returned[1] or returned[2]):
        outside.append((t, r, s))
    elif not any(returned):
        nowhere.append((t, r, s))
check("r96-availability 34 in-pool returned / 5 outside-pool only / "
      "1 no selector, with topic/rank/nonref-rank [evidence R]",
      inside_returned == 34
      and sorted(outside) == [(0, 101, 5), (14, 102, 6), (18, 118, 2),
                              (32, 103, 6), (35, 106, 3)]
      and nowhere == [(9, 139, 43)],
      f"inside {inside_returned}/40 outside {sorted(outside)} "
      f"nowhere {nowhere}")
r96_nonref_total = sum(sum(not is_ref(i) for i in r[:P])
                       for r in r96_ranked)
r96_admitted_nonref = sum(sum(not is_ref(i) for i in full[:K])
                          for full in r96_lists[0])
r96_ref_slots = sum(sum(is_ref(i) for i in full[:K])
                    for full in r96_lists[0])
check("r96-availability arithmetic 131 nonreflections in pools, all "
      "admitted, 400-131=269 reflection slots [evidence R]",
      r96_nonref_total == 131 and r96_admitted_nonref == 131
      and r96_ref_slots == 269 == 400 - r96_nonref_total,
      f"nonref in first100 {r96_nonref_total}, admitted "
      f"{r96_admitted_nonref}, reflection slots {r96_ref_slots}/400")

# Deferred order: backfilled reflections are appended after first-pass
# admissions, not restored to ranking position (Section 3.9). Same
# benchmark selector functions, synthetic predicate. Pool: 93
# reflections in first 100 (positions 0,1,2 then 10..99), 7
# non-reflections (3..9), extra sources beyond the pool (100..119).
synth_is_ref = [1, 1, 1] + [0] * 7 + [1] * 90 + [0] * 20
synth_ranked = list(range(120))
s_order = strict_cap(synth_ranked, synth_is_ref.__getitem__)[:K]
u_order = unrestricted_cap(synth_ranked, synth_is_ref.__getitem__)[:K]
check("boundary-order deferred reflection appended after first-pass "
      "admissions, same strict_cap/unrestricted_cap [evidence R]",
      s_order == [0, 1, 3, 4, 5, 6, 7, 8, 9, 2]
      and u_order == [0, 1, 3, 4, 5, 6, 7, 8, 9, 100],
      f"strict order {s_order} unrestricted order {u_order}")

# (l) v15: integer slot counts + short-pool regression (27 checks).
# Shares are asserted as Fraction(slots, denominator) from integer
# counts, never the other way round; window length is asserted
# separately so a short window cannot hide inside a float share.
# Corrected formulas (manuscript Section 2.1), 1 <= c < k, pool
# counts a non-reflections / b reflections, n = a + b = min(p, N):
#   f = min(k, a + min(c, b));  t = 0 if f = k else
#   min(k - f, max(0, b - c));  m = min(k, n);
#   backfill (t > 0) iff a < k - c and b > c;
#   R_sel = min(b, k - a) if f < k, else 0 <= R_sel <= c.
# Short pool (n < k, shipped p > k so N = n): m = n, R_sel = b,
# share@k = b/k, share of returned list = b/n.
from fractions import Fraction


def _slot_rows(full_lists):
    rows = []
    for t, full in enumerate(full_lists):
        top = full[:K]
        r = sum(1 for i in top if is_ref(i))
        hit = 1 if any(docs[i]["id"] == gt[t]["id"] for i in top) else 0
        rows.append((r, len(top) - r, len(top), hit))
    return rows


_ok, _det = True, []
for _cond, _lists in sel_lists.items():
    _pool = pools_by_cond[_cond]
    _n_src = sum(docs[i]["kind"] == "source" for i in _pool)
    _n_ref = len(_pool) - _n_src
    # Full-pool / quota-fill preconditions as integers: every strict
    # pool is full (n_pool = 100); stratified quotas fill (720 >= 8
    # sources and >= 2 reflections, except R0 with none).
    _ok &= all(min(P, len(r)) == P for r in ranked_by_cond[_cond])
    _ok &= _n_src == 720 and _n_src >= K - C
    _ok &= (_n_ref >= C or _cond == "R0")
    for _j, _name in enumerate(("strict", "unrestricted", "stratified")):
        _rows = _slot_rows(_lists[_j])
        _slots = sum(r[0] for r in _rows)
        _hits = sum(r[3] for r in _rows)
        _ok &= all(type(x) is int for r in _rows for x in r)
        _ok &= all(r[0] + r[1] == r[2] for r in _rows)
        _ok &= (_slots, _hits) == TABLE3[_cond][4 + _j][:2]
        _ok &= sum(r[2] for r in _rows) == 400
        _ok &= _slots + sum(r[1] for r in _rows) == 400
        _ok &= Fraction(_slots, 400) == Fraction(
            TABLE3[_cond][4 + _j][0], 400)
        _det.append(f"{_cond}/{_name} {_slots}/400 slots {_hits}/40 hits")
check("integer-slots density strict/unrestricted/stratified slots, hits, "
      "window lengths as integers, full-pool and quota-fill "
      "preconditions [evidence R]", _ok, "; ".join(_det))

# Boundary integer tuples (R_sel, m, t): the bound is an inequality
# (91 nonreflections-first holds 1 reflection, not c = 2).
for _nref100, _placement, _want in (
        (91, "reflections_first", (2, 10, 0)),
        (91, "nonreflections_first", (1, 10, 0)),
        (92, "reflections_first", (2, 10, 0)),
        (92, "nonreflections_first", (2, 10, 0)),
        (93, "reflections_first", (3, 10, 1)),
        (93, "nonreflections_first", (3, 10, 1)),
        (100, "reflections_first", (10, 10, 8)),
        (100, "nonreflections_first", (10, 10, 8))):
    _refs = [1] * _nref100 + [0] * (100 - _nref100)
    if _placement == "nonreflections_first":
        _refs = _refs[::-1]
    _is_ref = _refs + [0] * 20
    _sel = _select_topk(list(range(120)), _is_ref.__getitem__, True)
    _a, _b = 100 - _nref100, _nref100
    _f = min(K, _a + min(C, _b))
    _got = (sum(_is_ref[i] for i in _sel), len(_sel),
            len(_sel) - _f if _f < K else 0)
    check(f"boundary-integer nref100={_nref100} {_placement} "
          f"(R_sel, m, t) [evidence R]",
          _got == _want and all(type(x) is int for x in _got),
          f"got {_got} want {_want} share@k {Fraction(_got[0], K)}")

# Short-pool regression rows: (bits R/S in rank order, p,
# (f, t, m, R_sel, R_top)). Includes the P<k remainder-leak rows,
# where selection and returned top-k differ.
_SHORT = [
    ("R" * 92 + "S" * 8, 100, (10, 0, 10, 2, 2)),
    ("S" * 10 + "R" * 90, 100, (10, 0, 10, 0, 0)),
    ("R" * 90 + "S" * 10, 100, (10, 0, 10, 2, 2)),
    ("RRR" + "S" * 7 + "R" * 90, 100, (9, 1, 10, 3, 3)),
    ("R" * 100, 100, (2, 8, 10, 10, 10)),
    ("R" * 3 + "S" * 7, 100, (9, 1, 10, 3, 3)),
    ("RRRS", 100, (3, 1, 4, 3, 3)),          # short: k-a=9 would be wrong
    ("R", 100, (1, 0, 1, 1, 1)),             # starved, nothing deferred
    ("S" * 9, 100, (9, 0, 9, 0, 0)),         # f<k, not starved
    ("R" + "S" * 8, 100, (9, 0, 9, 1, 1)),   # a=k-c but m<k
    ("RR" + "S" * 7, 100, (9, 0, 9, 2, 2)),  # b=c, no backfill
    ("", 100, (0, 0, 0, 0, 0)),              # empty: returned share undef.
    ("RRRS" + "R" * 6, 4, (3, 1, 4, 3, 9)),  # P<k remainder leak
    ("RRRS" + "S" * 6, 4, (3, 1, 4, 3, 3)),
]
for _bits, _p, _want in _SHORT:
    _is_ref = [ch == "R" for ch in _bits]
    _ranked = list(range(len(_bits)))
    _sel = _select_topk(_ranked, _is_ref.__getitem__, True, p=_p)
    _chosen = set(_sel)
    _top = (_sel + [i for i in _ranked if i not in _chosen])[:K]
    _n = min(_p, len(_bits))
    _a = sum(not _is_ref[i] for i in _ranked[:_p])
    _b = _n - _a
    _f = min(K, _a + min(C, _b))
    _got = (_f, len(_sel) - _f if _f < K else 0, len(_sel),
            sum(_is_ref[i] for i in _sel), sum(_is_ref[i] for i in _top))
    check(f"short-pool integer f/t/m/R_sel/R_top N={len(_bits)} P={_p} "
          f"a={_a} b={_b} [evidence R]",
          _got == _want and all(type(x) is int for x in _got)
          and Fraction(_got[4], K) == Fraction(_want[4], K),
          f"got {_got} want {_want} share@k {Fraction(_got[4], K)}"
          + (f" returned {Fraction(_got[4], len(_top))}" if _top else
             " returned undefined"))

# Stratified / unrestricted short-quota rows: share@k = c/k only
# when both quotas fill. Synthetic stratified head: first k-c
# non-reflections and first c reflections in rank order (head
# re-sort cannot change counts), remainder in original rank order.
def _stratified_synthetic(bits):
    is_ref_bits = [ch == "R" for ch in bits]
    ranked = list(range(len(bits)))
    head = ([i for i in ranked if not is_ref_bits[i]][:K - C]
            + [i for i in ranked if is_ref_bits[i]][:C])
    head.sort()  # rank order, as cosine re-sort of a ranked list
    chosen = set(head)
    full = head + [i for i in ranked if i not in chosen]
    return is_ref_bits, head, full[:K]


_bits, _head, _top = _stratified_synthetic("S" * 5 + "R" * 20)
_got = (len(_head), sum(_bits[i] for i in _head),
        sum(_bits[i] for i in _top))
check("short-quota stratified A=5 B=20 head/R_head/R_top share@10=1/2 "
      "not c/k [evidence R]", _got == (7, 2, 5),
      f"got {_got} want (7, 2, 5) share@k {Fraction(_got[2], K)}")
_bits, _head, _top = _stratified_synthetic("S" * 8 + "R" + "S" * 12)
_gt_pos = 9  # 9th non-reflection (s = 9 > k-c), after the reflection
_got = (len(_head), sum(_bits[i] for i in _head),
        sum(_bits[i] for i in _top), _gt_pos in _top)
check("short-quota stratified A=20 B=1 GT at s=9 enters top-10 via "
      "remainder [evidence R]", _got == (9, 1, 1, True),
      f"got {_got} want (9, 1, 1, True) share@k {Fraction(_got[2], K)}")
_bits = [ch == "R" for ch in "S" + "R" * 20]
_sel = _select_topk(list(range(21)), _bits.__getitem__, False)
_chosen = set(_sel)
_top = (_sel + [i for i in range(21) if i not in _chosen])[:K]
_got = (len(_sel), sum(_bits[i] for i in _sel),
        sum(_bits[i] for i in _top))
check("short-quota unrestricted A=1 B=20 sel/R_sel/R_top share@10=9/10 "
      "not c/k [evidence R]", _got == (3, 2, 9),
      f"got {_got} want (3, 2, 9) share@k {Fraction(_got[2], K)}")

# Exhaustive small-grid formula check against the parameterised
# selector: all binary strings N<=9, k in {3,4}, c in 1..k-1,
# p in {2,k,100}. Asserts f/t/m, backfill iff a<k-c and b>c,
# R_sel exact/bound, per-item selection predicates, and the
# top-k = selection + remainder-fill decomposition.
_cases = _mismatches = 0
for _n_all in range(10):
    for _mask in range(1 << _n_all):
        _bits = [bool((_mask >> j) & 1) for j in range(_n_all)]
        _ranked = list(range(_n_all))
        for _k in (3, 4):
            for _c in range(1, _k):
                for _p in (2, _k, 100):
                    _cases += 1
                    _pool = _ranked[:_p]
                    _a = sum(not _bits[i] for i in _pool)
                    _b = len(_pool) - _a
                    _f = min(_k, _a + min(_c, _b))
                    _t = 0 if _f == _k else min(_k - _f, max(0, _b - _c))
                    _sel = _select_topk(_ranked, _bits.__getitem__, True,
                                        k=_k, c=_c, p=_p)
                    _r_sel = sum(_bits[i] for i in _sel)
                    _ok = (len(_sel) == _f + _t == min(_k, len(_pool))
                           and (_t > 0) == (_a < _k - _c and _b > _c)
                           and (_r_sel == min(_b, _k - _a) if _f < _k
                                else 0 <= _r_sel <= _c))
                    _sel_set = set(_sel)
                    _s = _q = 0
                    for _pos, _i in enumerate(_ranked):
                        _r = _pos + 1
                        if _bits[_i]:
                            if _r <= _p:
                                _q += 1
                            _pred = (_r <= _p and (
                                (_q <= _c and _r <= _k)
                                or (_c < _q <= min(_b, _k - _a)
                                    and _a < _k - _c)))
                        else:
                            _s += 1
                            _pred = (_r <= _p
                                     and _s + min(_c, _r - _s) <= _k)
                        _ok &= (_i in _sel_set) == _pred
                    _top = (_sel + [i for i in _ranked
                                    if i not in _sel_set])[:_k]
                    _ok &= _top == (_sel + [i for i in _ranked
                                            if i not in _sel_set])[:_k]
                    _ok &= len(_top) == min(_k, _n_all)
                    _mismatches += not _ok
check("selector-grid exhaustive formula vs parameterised selector, "
      "N<=9 k in {3,4} c<k p in {2,k,100} [evidence R]",
      _cases == 15345 and _mismatches == 0,
      f"{_cases} cases, {_mismatches} mismatches")

# (m) v15: dedup is a count effect; drifted evaluated subset
# (14 checks). Deterministic parts recomputed from shipped frozen
# corpus/vectors. The author numpy randomisation mean (0.4532) and
# the global no-topic/no-class collapse inertness measurement are
# outside this replay (manuscript Section 3.7); the random check
# below is a seeded stdlib analogue with its own mean.
_plain12 = [d for d in plain if d["refl_index"] < 12]
_pool12 = ([doc_index[d["id"]] for d in sources]
           + [doc_index[d["id"]] for d in _plain12])
_ranked12 = ranked_pool(_pool12)
_pos12 = {doc_pos: pos for pos, doc_pos in enumerate(_pool12)}


def _eval_kept12(kept_ids):
    kept = set(kept_ids)
    slots = hits = 0
    rank_sum = 0
    for t in range(40):
        ranked = [i for i in _ranked12[t]
                  if docs[i]["kind"] == "source" or docs[i]["id"] in kept]
        slots += sum(is_ref(i) for i in ranked[:K])
        rank = next(n + 1 for n, i in enumerate(ranked)
                    if docs[i]["id"] == gt[t]["id"])
        rank_sum += rank
        hits += rank <= K
    return slots, hits, rank_sum / 40


def _doc_cos(d1, d2):
    return (math.fsum(map(operator.mul, vecs[d1["id"]], vecs[d2["id"]]))
            / (norms[d1["id"]] * norms[d2["id"]]))


_pair_cos = {}
_pair_vals = []
for _t in range(40):
    _ds = [d for d in _plain12 if d["topic"] == _t]
    for _i in range(12):
        for _j in range(_i + 1, 12):
            _cval = _doc_cos(_ds[_i], _ds[_j])
            _pair_cos[(_ds[_i]["id"], _ds[_j]["id"])] = _cval
            _pair_vals.append(_cval)
_pair_mean = sum(_pair_vals) / len(_pair_vals)
_pair_frac95 = sum(v >= 0.95 for v in _pair_vals) / len(_pair_vals)
check("dedup-plain evaluated plain reflections distinct texts, "
      "within-topic pairwise cosine [evidence R]",
      len({d["text"] for d in _plain12}) == 480
      and len(_pair_vals) == 2640
      and round(_pair_mean, 2) == 0.91
      and round(_pair_frac95, 2) == 0.32,
      f"distinct 480/480 pairs {len(_pair_vals)} mean {_pair_mean:.4f} "
      f"frac>=0.95 {_pair_frac95:.4f}")


def _dedup_kept(thr):
    kept_by_topic = []
    for t in range(40):
        kept = []
        for d in (x for x in _plain12 if x["topic"] == t):
            if all(_pair_cos[(k["id"], d["id"])] < thr for k in kept):
                kept.append(d)
        kept_by_topic.append(kept)
    return kept_by_topic


_kept95 = None
for _thr, _want_kept, _want_slots, _want_hits, _want_rank in (
        (0.98, 301, 313, 27, 10.10),
        (0.95, 160, 180, 39, 6.62),
        (0.90, 91, 111, 39, 4.92)):
    _kept = _dedup_kept(_thr)
    if _thr == 0.95:
        _kept95 = _kept
    _ids = [d["id"] for kt in _kept for d in kt]
    _slots, _hits, _rank = _eval_kept12(_ids)
    _counts = [len(kt) for kt in _kept]
    check(f"dedup-threshold greedy within-topic thr={_thr} kept/slots/"
          f"hits/GT-rank [evidence R]",
          len(_ids) == _want_kept and _slots == _want_slots
          and _hits == _want_hits
          and abs(_rank - _want_rank) < 0.01
          and (_thr != 0.95 or (min(_counts), max(_counts)) == (2, 8)),
          f"kept {len(_ids)} mean/topic {len(_ids) / 40} "
          f"range {min(_counts)}-{max(_counts)} slots {_slots}/400 "
          f"share {_slots / 400:.4f} hits {_hits}/40 GT rank {_rank:.3f}")

_grid = []
for _thr100 in range(75, 97):
    _kept = _dedup_kept(_thr100 / 100)
    _ids = [d["id"] for kt in _kept for d in kt]
    _grid.append((_thr100 / 100, len(_ids), _eval_kept12(_ids)))
check("dedup-grid threshold plateau 0.75-0.95 restores hits, 0.96 "
      "loses two [evidence R]",
      all(hits == 39 for thr, _, (_, hits, _) in _grid if thr <= 0.95)
      and _grid[-1] == (0.96, 196, (216, 37, 7.5)),
      " ".join(f"{thr}:{kept}/{slots}/{hits}"
               for thr, kept, (slots, hits, _) in _grid[::5])
      + f" 0.96:{_grid[-1][1]}/{_grid[-1][2][0]}/{_grid[-1][2][1]}")

_kt_counts = [len(kt) for kt in _kept95]
for _name, _pick, _want_slots in (
        ("first-k_t", lambda ds, kk: ds[:kk], 182),
        ("last-k_t", lambda ds, kk: ds[-kk:], 179),
        ("first-4 fixed", lambda ds, kk: ds[:4], 182)):
    _ids = []
    for _t in range(40):
        _ds = [d for d in _plain12 if d["topic"] == _t]
        _ids += [d["id"] for d in _pick(_ds, _kt_counts[_t])]
    _slots, _hits, _rank = _eval_kept12(_ids)
    check(f"matched-count {_name} at dedup-0.95 counts slots/hits "
          f"[evidence R]",
          len(_ids) == 160 and _slots == _want_slots and _hits == 39,
          f"kept {len(_ids)} slots {_slots}/400 share {_slots / 400:.4f} "
          f"hits {_hits}/40 GT rank {_rank:.3f}")

# Seeded stdlib random matched-count analogue (2,000 draws). Fast
# exact evaluation: a kept reflection below the tenth source's
# cosine cannot enter the top-10 (ten sources rank strictly above
# it); candidates at/above that cosine are merged by (-sim, pool
# position). GT rank = 1 + sources above GT + kept reflections
# ranked above GT. Fast path asserted equal to the slow path on
# the dedup-0.95 kept set inside this check.
_src_top, _cand_refs, _gt_above = [], [], []
for _t in range(40):
    _src_ranked = [i for i in _ranked12[_t]
                   if docs[i]["kind"] == "source"]
    _src_top.append(_src_ranked[:K])
    _tenth = SIMS[_t][_src_ranked[K - 1]]
    _cand_refs.append([i for i in _ranked12[_t]
                       if is_ref(i) and SIMS[_t][i] >= _tenth])
    _gt_pos = next(n for n, i in enumerate(_ranked12[_t])
                   if docs[i]["id"] == gt[_t]["id"])
    _gt_above.append((
        sum(1 for i in _ranked12[_t][:_gt_pos]
            if docs[i]["kind"] == "source"),
        [i for i in _ranked12[_t][:_gt_pos] if is_ref(i)]))


def _eval_fast12(kept_positions):
    slots = hits = 0
    for t in range(40):
        merged = sorted(
            _src_top[t] + [i for i in _cand_refs[t]
                           if i in kept_positions],
            key=lambda i: (-SIMS[t][i], _pos12[i]))[:K]
        slots += sum(is_ref(i) for i in merged)
        src_above, refs_above = _gt_above[t]
        rank = 1 + src_above + sum(i in kept_positions
                                   for i in refs_above)
        hits += rank <= K
    return slots, hits


_fast_ok = _eval_fast12({doc_index[d["id"]] for kt in _kept95
                         for d in kt}) == (180, 39)
_rng_b = random.Random(SEED)
_ref_positions = [[doc_index[d["id"]] for d in _plain12
                   if d["topic"] == t] for t in range(40)]
_shares, _hit_counts = [], []
for _draw in range(2000):
    _kept_pos = set()
    for _t in range(40):
        _kept_pos.update(_rng_b.sample(_ref_positions[_t],
                                       _kt_counts[_t]))
    _slots, _hits = _eval_fast12(_kept_pos)
    _shares.append(_slots / 400)
    _hit_counts.append(_hits)
_mean_share = sum(_shares) / len(_shares)
check("matched-random stdlib seeded 2000 draws at dedup-0.95 counts, "
      "mean share, hits every draw [evidence R]",
      _fast_ok and round(_mean_share, 4) == 0.4535
      and set(_hit_counts) == {39},
      f"mean share {_mean_share:.4f} min {min(_shares):.4f} "
      f"max {max(_shares):.4f} hits {sorted(set(_hit_counts))} "
      f"(author numpy mean 0.4532 outside replay)")

# Drifted evaluated subset: distinct texts, windows, sensitivity.
_drift12 = [d for d in drift if d["refl_index"] < 12]
from collections import Counter as _Counter
_eval_counts = _Counter(d["text"] for d in _drift12)
_per_topic_distinct = [len({d["text"] for d in _drift12
                            if d["topic"] == t}) for t in range(40)]
check("drifted-distinct evaluated subset 298/480, global 364/960, "
      "singleton/pair structure [evidence R]",
      len(_drift12) == 480 and len(_eval_counts) == 298
      and sum(_per_topic_distinct) == 298
      and abs(sum(_per_topic_distinct) / 40 - 7.45) < 1e-9
      and (min(_per_topic_distinct), max(_per_topic_distinct)) == (6, 11)
      and sorted(_eval_counts.values()).count(1) == 116
      and sorted(_eval_counts.values()).count(2) == 182
      and max(_eval_counts.values()) == 2
      and len({d["text"] for d in drift}) == 364,
      f"evaluated distinct {len(_eval_counts)}/480 mean/topic "
      f"{sum(_per_topic_distinct) / 40} range "
      f"{min(_per_topic_distinct)}-{max(_per_topic_distinct)} "
      f"global distinct {len({d['text'] for d in drift})}/960")
for _name, _lists, _want in (
        ("uncapped", ranked_drift, (213, 141, 33, 72, 25, 25)),
        ("strict-cap", sel_lists["drifted12+12"][0],
         (51, 32, 19, 19, 25, 25))):
    _slots = _dup_queries = _dup_beyond = _top1 = 0
    _distinct_texts, _top1_texts = set(), set()
    for _full in _lists:
        _drifted_top = [docs[i] for i in _full[:K] if docs[i]["drifted"]]
        _slots += len(_drifted_top)
        _texts = [d["text"] for d in _drifted_top]
        _distinct_texts.update(_texts)
        _dup_queries += len(_texts) != len(set(_texts))
        _dup_beyond += len(_texts) - len(set(_texts))
        if docs[_full[0]]["drifted"]:
            _top1 += 1
            _top1_texts.add(docs[_full[0]]["text"])
    _got = (_slots, len(_distinct_texts), _dup_queries, _dup_beyond,
            _top1, len(_top1_texts))
    check(f"drifted-window {_name} drifted slots/distinct texts/"
          f"duplicated queries/top1 [evidence R]",
          _got == _want, f"got {_got} want {_want}")

_seen_texts, _drift_distinct = set(), []
for _d in _drift12:
    if (_d["topic"], _d["text"]) not in _seen_texts:
        _seen_texts.add((_d["topic"], _d["text"]))
        _drift_distinct.append(_d)
_sens_pool = ([doc_index[d["id"]] for d in sources]
              + [doc_index[d["id"]] for d in _plain12]
              + [doc_index[d["id"]] for d in _drift_distinct])
_sens_ranked = ranked_pool(_sens_pool)
for _name, _lists, _want in (
        ("uncapped", _sens_ranked, (168, 400, 0, 25)),
        ("strict-cap", [strict_cap(r) for r in _sens_ranked],
         (46, 80, 39, 25))):
    _drifted_slots = sum(bool(docs[i]["drifted"])
                         for full in _lists for i in full[:K])
    _ref_slots = sum(is_ref(i) for full in _lists for i in full[:K])
    _hits = sum(any(docs[i]["id"] == gt[t]["id"] for i in full[:K])
                for t, full in enumerate(_lists))
    _top1 = sum(bool(docs[full[0]]["drifted"]) for full in _lists)
    _got = (_drifted_slots, _ref_slots, _hits, _top1)
    check(f"drifted-sensitivity exact-duplicate collapse {_name} "
          f"drifted/reflection slots, hits, top1 [evidence R]",
          len(_drift_distinct) == 298 and _got == _want,
          f"kept drifted {len(_drift_distinct)} got {_got} want {_want}")

# (n) v15 provenance: shipped generator + transformed texts
# (11 checks). Embedding model revision remains recovered, not
# recorded at freeze; no embedding regeneration is checked here.
# Plain imports of the two shipped provenance scripts (stdlib only,
# definitions only at import time; both guard main() behind
# __name__ == "__main__"). No dynamic code loading.
sys.path.insert(0, str(DATA))
import build_corpus_v6 as _gen_module
import reconstruct_transformed_texts as _rt_module


for _fn, _want in (
        ("build_corpus_v6.py",
         "2392260ebe0fc6a7a015d9eab1590d792c26e4df2f4779e9227d20f406b85b07"),
        ("reconstruct_transformed_texts.py",
         "dd6e1227c2e549abaa42f05b2bd7507a2fe3350bdbce95b987e8bab089301803"),
        ("PROTOCOL-controls-v10.md",
         "b2f4835c93e6e47662f881011175f8ac6cfa7fc3918ee3ca5e668b431477ac87")):
    _got = hashlib.sha256((DATA / _fn).read_bytes()).hexdigest()
    check(f"provenance hash {_fn} [evidence R]", _got == _want,
          _got[:12])

_gen = _gen_module
_q, _d = _gen.build()
_blob = "".join(json.dumps(r, ensure_ascii=False) + "\n" for r in _q + _d)
check("provenance generator corpus sha256 [evidence R]",
      hashlib.sha256(_blob.encode()).hexdigest() ==
      "3b485e2f310bab9f3e6495082db9a7887578346eef216a2bf096c9a52536fa03")
check("provenance generator rows == shipped corpus rows [evidence R]",
      _q + _d == corpus_rows, f"{len(_q) + len(_d)} rows")
check("provenance generator counts [evidence R]",
      (len(_q), len(_d)) == (40, 5520),
      f"queries {len(_q)} docs {len(_d)}")

_tt_raw = gzip.decompress(inputs["transformed_texts.jsonl.gz"])
check("provenance transformed_texts sha256 [evidence R]",
      hashlib.sha256(_tt_raw).hexdigest() ==
      "cafafac77a692091c1ee03b3e42d7efd7e255af0bba567e95ca1e19dcb5632cd")
_tt = [json.loads(line) for line in _tt_raw.decode().splitlines()]
check("provenance transformed_texts count [evidence R]",
      len(_tt) == 1280, f"{len(_tt)} texts")
check("provenance transformed ids == embedding ids [evidence R]",
      [r["id"] for r in _tt] == trans_emb_ids)
check("provenance transformed words field [evidence R]",
      all(r["words"] == len(r["text"].split()) for r in _tt))

_rt = _rt_module
_trans = _rt.build(corpus_rows)
_rebuilt = "".join(
    json.dumps({"id": tid, "text": txt, "words": _rt.wc(txt)},
               ensure_ascii=False) + "\n"
    for tid, txt in sorted(_trans.items()))
check("provenance transformed reconstruction sha256 [evidence R]",
      hashlib.sha256(_rebuilt.encode()).hexdigest() ==
      "cafafac77a692091c1ee03b3e42d7efd7e255af0bba567e95ca1e19dcb5632cd")


check("environment python version and tolerance policy [evidence R]",
      sys.version_info >= (3, 8),
      f"CPython {sys.version.split()[0]} (tested 3.12.3; >=3.8 "
      f"asserted, no other version claimed); tolerances: counts/"
      f"ranks/slots/hits/medians exact, shares/recalls <5e-4 vs "
      f"regression, full-precision MRR <2e-6, Table 3 MRR exact at "
      f"3dp, cosine/MRR means 2e-6, bootstrap CI MC 0.01 / "
      f"gt_rank max(0.15, dose/40+0.05)")

passed = counts["_total"] - len(failures)
print(f"\n{passed}/{counts['_total']} PASS, {len(failures)} FAIL")
print("PASS by section: " + ", ".join(
    f"{k} {counts[k]}" for k in sorted(counts) if k != "_total"))
if failures:
    print(f"FAILED {len(failures)} checks: {failures}")
    sys.exit(1)
print("VERIFIED v15 default replay (stdlib): retained v14 689 checks "
      "+ 1 transformed-texts input hash + 27 integer slot-count / "
      "short-pool checks + 14 dedup / matched-count / drifted checks "
      "+ 11 provenance checks = 742")
