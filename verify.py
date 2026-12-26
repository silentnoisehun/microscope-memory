#!/usr/bin/env python3
"""certXiv v11 DEFAULT replay: extended 18-source benchmark checks.

Stdlib only, no network, no subprocess, no temp files, no private data.
Self-contained in this file (same structure as the v10 replay that
certXiv accepted): base64 inputs under certxiv/v11/inputs/ are decoded
in memory and every check runs here.

62 checks: input hashes, Section 3.6 headline (unrestricted vs strict
finite-pool cap), strict-vs-unrestricted per density, all 18 matched
controls vs v10 results, 21 contrast bootstrap CIs, drifted experiment.

One honest difference from certxiv/v11/verify_v11.py (the numpy
reference): bootstrap CIs use the stdlib Mersenne-Twister RNG
(random.Random, same seed 20261226, same 10,000 resamples, same
percentile definition) instead of numpy PCG64, so CI endpoints are
checked to Monte-Carlo tolerance (0.01) rather than 2e-6; mean,
median and sign counts are checked exactly. Every other number is
checked at the reference tolerances.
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
DATA = HERE / "certxiv" / "v11"
K, C, P, SEED = 10, 2, 100, 20261226
HASHES = {
    "corpus-v6.jsonl.gz": "32d9c60ad22bfc6f076db38e713bd26cc2a9f00c0def478678e3d0060f049d29",
    "embeddings-f32.bin.gz": "1dda890eab3e77d383ce3b12ce513493083d2ab84839cf02731c4f9fa18454b2",
    "controls_results_v10.json": "971557400be36ed73af1cf144732e5df7dc7afbbbe564ddb5799dce9f728c200",
    "transformed_embeddings.jsonl.gz": "6e9a52f4180da7a36ad6e8d67fbac3918ebcfc20b38a3c9ba2ee7088cb9277c6",
}
PARTS = {"corpus-v6.jsonl.gz": 1, "controls_results_v10.json": 1,
         "embeddings-f32.bin.gz": 7, "transformed_embeddings.jsonl.gz": 5}

failures = []


def check(name, ok, detail=""):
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


inputs = {}
for fn, want in HASHES.items():
    inputs[fn] = decode(fn)
    got = hashlib.sha256(inputs[fn]).hexdigest()
    check(f"hash {fn}", got == want, got[:12])

docs, queries, order = [], [], []
for line in gzip.decompress(inputs["corpus-v6.jsonl.gz"]).decode().splitlines():
    d = json.loads(line)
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
    vecs[name] = v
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


def strict_cap(ranked):
    sel, deferred, nref = [], [], 0
    for i in ranked[:P]:
        if len(sel) >= K:
            break
        if is_ref(i):
            if nref >= C:
                deferred.append(i)
                continue
            nref += 1
        sel.append(i)
    for i in deferred:
        if len(sel) >= K:
            break
        sel.append(i)
    chosen = set(sel)
    return sel + [i for i in ranked if i not in chosen]


def unrestricted_cap(ranked):
    sel, nref = [], 0
    for i in ranked[:P]:
        if len(sel) >= K:
            break
        if is_ref(i):
            if nref >= C:
                continue
            nref += 1
        sel.append(i)
    if len(sel) < K:
        for i in ranked[P:]:
            if len(sel) >= K:
                break
            if is_ref(i) and nref >= C:
                continue
            if is_ref(i):
                nref += 1
            sel.append(i)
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
]
for name, got, want in headline:
    check(f"headline {name}", got == want, f"got {got} expected {want}")

# (b) strict vs unrestricted per density vs regression expected
expected = json.loads((DATA / "expected_v11.json").read_text())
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
for line in gzip.decompress(inputs["transformed_embeddings.jsonl.gz"]).decode().splitlines():
    r = json.loads(line)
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
    sel, deferred, nref = [], [], 0
    for pos in ranked[:P]:
        if len(sel) >= K:
            break
        if pool_items[pos][0] == "reflection":
            if nref >= C:
                if strict:
                    deferred.append(pos)
                continue
            nref += 1
        sel.append(pos)
    if strict:
        for pos in deferred:
            if len(sel) >= K:
                break
            sel.append(pos)
    elif len(sel) < K:
        for pos in ranked[P:]:
            if len(sel) >= K:
                break
            if pool_items[pos][0] == "reflection" and nref >= C:
                continue
            if pool_items[pos][0] == "reflection":
                nref += 1
            sel.append(pos)
    return sel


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


def boot_ci(rng, vals):
    boots = sorted(sum(rng.choices(vals, k=40)) / 40 for _ in range(10000))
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

if failures:
    print(f"\nFAILED {len(failures)} checks: {failures}")
    sys.exit(1)
print("\nVERIFIED v11 default replay (stdlib): headline + strict/unrestricted "
      "densities + 18 matched controls + 21 contrast CIs + drifted experiment")
