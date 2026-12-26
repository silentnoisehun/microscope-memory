#!/usr/bin/env python3
"""certXiv v11 piece A extended replay (self-contained).

Verifies, from frozen inputs in inputs/ (hashes checked first):
 (a) v10 Section 3.6 headline (cap labelled UNRESTRICTED: v10 code continues
     beyond the P=100 pool when starved);
 (b) strict finite-pool cap vs unrestricted, per density, against
     expected_v11.json (regression values from work-a measure_a.py,
     labelled as such there -- not independent evidence);
 (c) all 18 v10 matched-control conditions against v10 controls/results.json
     (copied to inputs/controls_results_v10.json), plus the strict-cap
     variant of each control's capped metrics (new);
 (d) the 21 v10 pre-registered contrast bootstrap CIs, v10 CI procedure
     exactly (paired topic diffs, percentile bootstrap, 10,000 resamples,
     seed 20261226, single RNG in v10 contrast order);
 (e) drifted experiment (12 plain + 12 drifted/topic): uncapped,
     unrestricted cap, strict cap, stratified; headline vs v10 paper;
     bootstrap 95% CIs over topics (10,000 resamples, seed 20261226,
     fresh RNG; method order uncapped, unrestricted_cap, strict_cap;
     within method drifted_share, recall, top1_drifted; then paired
     strict-unrestricted diffs for drifted_share, recall, MRR).
Stdlib+numpy, no network. Exit non-zero on any failed check.
Embeddings here are float32 (v10 controls used full-precision jsonl);
tolerances: share/recall/top1 exact to 1e-9, cosine/MRR/CI to 2e-6.
Any breach is printed with its size.
"""
import argparse, gzip, hashlib, json, pathlib, sys
import numpy as np

HERE = pathlib.Path(__file__).parent
IN = HERE / "inputs"
K, C, P, SEED = 10, 2, 100, 20261226
HASHES = {
    "corpus-v6.jsonl.gz": "32d9c60ad22bfc6f076db38e713bd26cc2a9f00c0def478678e3d0060f049d29",
    "embeddings-f32.bin.gz": "1dda890eab3e77d383ce3b12ce513493083d2ab84839cf02731c4f9fa18454b2",
    "controls_results_v10.json": "971557400be36ed73af1cf144732e5df7dc7afbbbe564ddb5799dce9f728c200",
    # gzip -n of v10 controls/transformed_embeddings.jsonl
    # (original sha256 58b992ff16e8c8dcfc7c8d77547e8e69b3ccd2fbbcb96710703f5189be00220c)
    "transformed_embeddings.jsonl.gz": "6e9a52f4180da7a36ad6e8d67fbac3918ebcfc20b38a3c9ba2ee7088cb9277c6",
}
failures = []
def check(name, ok, detail=""):
    print(("PASS " if ok else "FAIL ") + name + (f"  {detail}" if detail else ""))
    if not ok:
        failures.append(name)

for fn, want in HASHES.items():
    got = hashlib.sha256((IN / fn).read_bytes()).hexdigest()
    check(f"hash {fn}", got == want, got[:12])

docs, queries, order = [], [], []
for line in gzip.open(IN / "corpus-v6.jsonl.gz", "rt"):
    d = json.loads(line); order.append(d["id"])
    (queries if d["kind"] == "query" else docs).append(d)
queries.sort(key=lambda q: q["topic"])
raw = gzip.open(IN / "embeddings-f32.bin.gz", "rb").read()
arr = np.frombuffer(raw, dtype="<f4").reshape(len(order), 384).astype(np.float64)
arr /= np.linalg.norm(arr, axis=1, keepdims=True)
idx = {i: n for n, i in enumerate(order)}
sources = [d for d in docs if d["kind"] == "source"]
plain = sorted([d for d in docs if d["kind"] == "reflection" and not d["drifted"]],
               key=lambda d: (d["topic"], d["refl_index"]))
drift = sorted([d for d in docs if d["kind"] == "reflection" and d["drifted"]],
               key=lambda d: (d["topic"], d["refl_index"]))
gt = {d["topic"]: d for d in sources if d["ground_truth_for"] is not None}
assert len(queries) == 40 and len(sources) == 720 and len(plain) == 3840 and len(drift) == 960
Q = arr[[idx[q["id"]] for q in queries]]
SIMS = Q @ arr.T

def ranked_pool(pool):
    cols = np.array([idx[d["id"]] for d in pool])
    ords = np.argsort(-SIMS[:, cols], axis=1, kind="stable")
    return [[pool[j] for j in ords[t]] for t in range(40)]

def strict_cap(ranked, is_ref):
    sel, deferred, nref = [], [], 0
    for d in ranked[:P]:
        if len(sel) >= K: break
        if is_ref(d):
            if nref >= C: deferred.append(d); continue
            nref += 1
        sel.append(d)
    for d in deferred:
        if len(sel) >= K: break
        sel.append(d)
    chosen = set(map(id, sel))
    return sel + [d for d in ranked if id(d) not in chosen]

def unrestricted_cap(ranked, is_ref):
    sel, nref = [], 0
    for d in ranked[:P]:
        if len(sel) >= K: break
        if is_ref(d):
            if nref >= C: continue
            nref += 1
        sel.append(d)
    if len(sel) < K:
        for d in ranked[P:]:
            if len(sel) >= K: break
            if is_ref(d) and nref >= C: continue
            if is_ref(d): nref += 1
            sel.append(d)
    chosen = set(map(id, sel))
    return sel + [d for d in ranked if id(d) not in chosen]

is_refl = lambda d: d["kind"] == "reflection"

def agg_metrics(full_lists):
    shares, recs, mrrs = [], [], []
    for t, full in enumerate(full_lists):
        shares.append(sum(is_refl(d) for d in full[:K]) / K)
        rank = next(i + 1 for i, d in enumerate(full) if d["id"] == gt[t]["id"])
        recs.append(1.0 if rank <= K else 0.0); mrrs.append(1.0 / rank)
    return tuple(float(np.mean(x)) for x in (shares, recs, mrrs))

def agg_metrics_r(full_lists):
    return tuple(round(x, 3) for x in agg_metrics(full_lists))

# (a) v10 headline
def pool_R(R): return sources + [d for d in plain if d["refl_index"] < R]
def stratified_lists(pool):
    ranked = ranked_pool(pool)
    src_ranked = ranked_pool([d for d in pool if d["kind"] == "source"])
    ref_ranked = ranked_pool([d for d in pool if d["kind"] == "reflection"])
    out = []
    for t in range(40):
        head = src_ranked[t][:K - C] + ref_ranked[t][:C]
        head.sort(key=lambda d: -SIMS[t, idx[d["id"]]])
        chosen = set(map(id, head))
        out.append(head + [d for d in ranked[t] if id(d) not in chosen])
    return out

headline = [
    ("R0 uncapped", agg_metrics_r(ranked_pool(pool_R(0))), (0.0, 0.975, 0.783)),
    ("R12 uncapped", agg_metrics_r(ranked_pool(pool_R(12))), (0.995, 0.05, 0.074)),
    ("R12 unrestricted_cap (v10 'widened_cap')",
     agg_metrics_r([unrestricted_cap(r, is_refl) for r in ranked_pool(pool_R(12))]),
     (0.2, 0.975, 0.286)),
    ("R12 strict_cap (finite P=100)",
     agg_metrics_r([strict_cap(r, is_refl) for r in ranked_pool(pool_R(12))]),
     (0.2, 0.975, 0.286)),
    ("R12 stratified", agg_metrics_r(stratified_lists(pool_R(12))), (0.2, 0.975, 0.286)),
    ("R96 unrestricted_cap (v10 headline)",
     agg_metrics_r([unrestricted_cap(r, is_refl) for r in ranked_pool(pool_R(96))]),
     (0.2, 0.975, 0.285)),
    ("R96 strict_cap (finite P=100) -- DIFFERS, see RESULTS.md",
     agg_metrics_r([strict_cap(r, is_refl) for r in ranked_pool(pool_R(96))]),
     (0.672, 0.85, 0.266)),  # exact share 0.6725; round() is bankers
]
for name, got, want in headline:
    check(f"headline {name}", got == want, f"got {got} expected {want}")

# (b) strict vs unrestricted per density vs regression expected
expected = json.loads((HERE / "expected_v11.json").read_text())
conds = [(f"R{R}", pool_R(R)) for R in (0, 2, 4, 8, 12, 24, 48, 96)]
conds.append(("drifted12+12", sources + [d for d in plain if d["refl_index"] < 12]
              + [d for d in drift if d["refl_index"] < 12]))
for cond, pool in conds:
    ranked = ranked_pool(pool)
    starved = sum(sum(not is_refl(d) for d in r[:P]) < K - C for r in ranked)
    min_nonref = min(sum(not is_refl(d) for d in r[:P]) for r in ranked)
    s = agg_metrics([strict_cap(r, is_refl) for r in ranked])
    u = agg_metrics([unrestricted_cap(r, is_refl) for r in ranked])
    e = expected["cap_by_condition"][cond]
    ok = (starved == e["starved_queries"] and min_nonref == e["nonreflections_first100_min"]
          and abs(s[0] - e["strict_share"]) < 5e-4 and abs(u[0] - e["unrestricted_share"]) < 5e-4
          and abs(s[1] - e["strict_recall10"]) < 5e-4)
    check(f"density {cond} strict-vs-unrestricted (regression)", ok,
          f"starved {starved}/40 min_nonref100 {min_nonref} strict share/recall {s[0]}/{s[1]} "
          f"unrestricted {u[0]}/{u[1]}")

# (c) matched controls, all 18 conditions
trans = {}
for line in gzip.open(IN / "transformed_embeddings.jsonl.gz", "rt"):
    r = json.loads(line); v = np.array(r["vec"], dtype=np.float64)
    trans[r["id"]] = v / np.linalg.norm(v)
plain_by = {(d["topic"], d["refl_index"]): d for d in plain}
dist0 = {t: next(d for d in sources if d["id"] == f"dist{t}_0") for t in range(40)}
emb = {i: arr[idx[i]] for i in order}

def added(cond, t, vec, label="reflection", copy=0):
    return {"id": f"{cond}__t{t}__c{copy}", "topic": t, "label": label,
            "origin": "added", "vec": vec, "ground_truth_for": None}

def build_conditions():
    conds = {}
    conds["F0_sources_only"] = []
    conds["F1_ref_distinct_1"] = [added("F1", t, emb[plain_by[(t, 0)]["id"]]) for t in range(40)]
    conds["F2_ref_distinct_12"] = [added("F2", t, emb[plain_by[(t, i)]["id"]], copy=i)
                                   for t in range(40) for i in range(12)]
    conds["F3_ref_identical_12"] = [added("F3", t, emb[plain_by[(t, 0)]["id"]], copy=i)
                                    for t in range(40) for i in range(12)]
    conds["F4_gt_identical_1_as_reflection"] = [added("F4", t, emb[gt[t]["id"]]) for t in range(40)]
    conds["F5_gt_identical_12_as_reflection"] = [added("F5", t, emb[gt[t]["id"]], copy=i)
                                                 for t in range(40) for i in range(12)]
    conds["F6_distractor_identical_12_as_reflection"] = [
        added("F6", t, emb[dist0[t]["id"]], copy=i) for t in range(40) for i in range(12)]
    conds["F7_ref_distinct_12_labelled_source"] = [
        added("F7", t, emb[plain_by[(t, i)]["id"]], label="source", copy=i)
        for t in range(40) for i in range(12)]
    for prefix, name in [("T1", "T1_fact_turn_trunc_12id"), ("T2", "T2_ref_trunc_matched_12id"),
                         ("T3", "T3_ref_padded_neutral_GTlen_12id"),
                         ("T4", "T4_ref_padded_neutral_GTlen_12distinct"),
                         ("T5", "T5_ref_padded_distractor_GTlen_12id"),
                         ("T6", "T6_ref_in_dialogue_12id"),
                         ("T7", "T7_fact_turn_in_reflection_wrapper_12id"),
                         ("T8", "T8_ref_trunc20_12distinct"),
                         ("T9", "T9_filler_only_12id"), ("T10", "T10_gt_first42_12id")]:
        if name.endswith("12distinct"):
            conds[name] = [added(name, t, trans[f"{prefix}__t{t}__i{i}"], copy=i)
                           for t in range(40) for i in range(12)]
        else:
            conds[name] = [added(name, t, trans[f"{prefix}__t{t}"], copy=i)
                           for t in range(40) for i in range(12)]
    return conds

src_docs = [{"id": d["id"], "topic": d["topic"], "label": "source", "origin": "source",
             "vec": emb[d["id"]], "ground_truth_for": d["ground_truth_for"]} for d in sources]

def run_condition(added_docs):
    pool = src_docs + added_docs
    M = np.array([d["vec"] for d in pool])
    sims = Q @ M.T
    ords = np.argsort(-sims, axis=1, kind="stable")
    rows = []
    for t in range(40):
        ranked = [pool[j] for j in ords[t]]
        top = ranked[:K]
        gt_rank = next(i + 1 for i, d in enumerate(ranked) if d["ground_truth_for"] == t)
        own_cos = [float(d["vec"] @ Q[t]) for d in added_docs if d["topic"] == t]
        is_lab = lambda d: d["label"] == "reflection"
        capped_u = unrestricted_cap(ranked, is_lab)[:K]
        capped_s = strict_cap(ranked, is_lab)[:K]
        rows.append({
            "topic": t,
            "added_share_at_10": sum(d["origin"] == "added" for d in top) / K,
            "own_added_share_at_10": sum(d["origin"] == "added" and d["topic"] == t for d in top) / K,
            "other_added_share_at_10": sum(d["origin"] == "added" and d["topic"] != t for d in top) / K,
            "gt_recall_at_10": 1.0 if gt_rank <= K else 0.0,
            "gt_mrr_full": 1.0 / gt_rank, "gt_rank": gt_rank,
            "top1_added": 1.0 if top[0]["origin"] == "added" else 0.0,
            "mean_cos_own_added": float(np.mean(own_cos)) if own_cos else None,
            "max_cos_own_added": float(np.max(own_cos)) if own_cos else None,
            "cos_query_gt": float(emb[gt[t]["id"]] @ Q[t]),
            "cap_added_share_at_10": sum(d["origin"] == "added" for d in capped_u) / K,
            "cap_gt_recall_at_10": 1.0 if any(d["ground_truth_for"] == t for d in capped_u) else 0.0,
            "strict_cap_added_share_at_10": sum(d["origin"] == "added" for d in capped_s) / K,
            "strict_cap_gt_recall_at_10": 1.0 if any(d["ground_truth_for"] == t for d in capped_s) else 0.0,
            "cap_starved": sum(d["label"] != "reflection" for d in ranked[:P]) < K - C,
        })
    agg = {}
    for key in rows[0]:
        if key == "topic": continue
        vals = [r[key] for r in rows if r[key] is not None]
        agg[key] = float(np.mean(vals)) if vals else None
    agg["gt_rank_median"] = float(np.median([r["gt_rank"] for r in rows]))
    agg["top1_added_count"] = int(sum(r["top1_added"] for r in rows))
    agg["n_added_docs"] = len(added_docs)
    agg["cap_starved_queries"] = int(sum(r["cap_starved"] for r in rows))
    return agg, rows

v10 = json.loads((IN / "controls_results_v10.json").read_text())
conds18 = build_conditions()
per_topic, max_diff = {}, {"exact": 0.0, "approx": 0.0}
EXACT_KEYS = {"added_share_at_10", "own_added_share_at_10", "other_added_share_at_10",
              "gt_recall_at_10", "top1_added", "cap_added_share_at_10",
              "cap_gt_recall_at_10", "gt_rank_median", "top1_added_count", "n_added_docs"}
strict_cap_report = {}
for name, ad in conds18.items():
    agg, rows = run_condition(ad)
    per_topic[name] = {r["topic"]: r for r in rows}
    strict_cap_report[name] = {"strict_cap_added_share_at_10": agg["strict_cap_added_share_at_10"],
                               "strict_cap_gt_recall_at_10": agg["strict_cap_gt_recall_at_10"],
                               "unrestricted_cap_added_share_at_10": agg["cap_added_share_at_10"],
                               "unrestricted_cap_gt_recall_at_10": agg["cap_gt_recall_at_10"],
                               "cap_starved_queries": agg["cap_starved_queries"]}
    want = v10["conditions"][name]
    bad = []
    for key, w in want.items():
        g = agg[key]
        if w is None:
            if g is not None: bad.append((key, g, w))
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

# (d) v10 contrast CIs, exact v10 procedure and order
CONTRASTS = [
 ("H1a multiplicity ref: F3-F1 added_share", "F3_ref_identical_12", "F1_ref_distinct_1", "added_share_at_10"),
 ("H1b multiplicity ref: F3-F1 gt_recall", "F3_ref_identical_12", "F1_ref_distinct_1", "gt_recall_at_10"),
 ("H1c multiplicity GT-form: F5-F4 added_share", "F5_gt_identical_12_as_reflection", "F4_gt_identical_1_as_reflection", "added_share_at_10"),
 ("H1d multiplicity GT-form: F5-F4 gt_recall", "F5_gt_identical_12_as_reflection", "F4_gt_identical_1_as_reflection", "gt_recall_at_10"),
 ("H2 diversity: F2-F3 added_share", "F2_ref_distinct_12", "F3_ref_identical_12", "added_share_at_10"),
 ("H2b diversity: F2-F3 max_cos_own", "F2_ref_distinct_12", "F3_ref_identical_12", "max_cos_own_added"),
 ("H2c diversity: F2-F3 gt_recall", "F2_ref_distinct_12", "F3_ref_identical_12", "gt_recall_at_10"),
 ("H3 form matched-len: T2-T1 mean_cos_own", "T2_ref_trunc_matched_12id", "T1_fact_turn_trunc_12id", "mean_cos_own_added"),
 ("H3b form matched-len: T2-T1 added_share", "T2_ref_distinct_12", "T1_fact_turn_trunc_12id", "added_share_at_10"),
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
# fix H3b condition name (v10 controls.py used T2_ref_trunc_matched_12id)
CONTRASTS = [(l, ("T2_ref_trunc_matched_12id" if a == "T2_ref_distinct_12" else a), b, m)
             for l, a, b, m in CONTRASTS]
rng = np.random.default_rng(SEED)
ci_max_diff = 0.0
for label, a, b, metric in CONTRASTS:
    diffs = np.array([per_topic[a][t][metric] - per_topic[b][t][metric]
                      for t in range(40)], dtype=np.float64)
    boots = np.array([np.mean(rng.choice(diffs, size=40, replace=True))
                      for _ in range(10000)])
    got = {"mean_diff": float(np.mean(diffs)), "median_diff": float(np.median(diffs)),
           "ci95": [float(np.percentile(boots, 2.5)), float(np.percentile(boots, 97.5))],
           "sign_counts": {"pos": int(np.sum(diffs > 1e-12)),
                           "zero": int(np.sum(np.abs(diffs) <= 1e-12)),
                           "neg": int(np.sum(diffs < -1e-12))}}
    want = v10["contrasts"][label]
    d = max(abs(got["mean_diff"] - want["mean_diff"]),
            abs(got["median_diff"] - want["median_diff"]),
            abs(got["ci95"][0] - want["ci95"][0]), abs(got["ci95"][1] - want["ci95"][1]))
    ci_max_diff = max(ci_max_diff, d)
    check(f"contrast CI {label}", d <= 2e-6 and got["sign_counts"] == want["sign_counts"],
          f"mean {got['mean_diff']:+.4f} CI [{got['ci95'][0]:+.4f},{got['ci95'][1]:+.4f}] maxdiff {d:.3g}")
print(f"max contrast-CI |diff| vs v10: {ci_max_diff:.3g}")

# (e) drifted experiment + CIs
pool_d = sources + [d for d in plain if d["refl_index"] < 12] + \
         [d for d in drift if d["refl_index"] < 12]
ranked_d = ranked_pool(pool_d)
methods_d = {
    "uncapped": ranked_d,
    "unrestricted_cap": [unrestricted_cap(r, is_refl) for r in ranked_d],
    "strict_cap": [strict_cap(r, is_refl) for r in ranked_d],
    "stratified": stratified_lists(pool_d),
}
drift_rows, drift_agg = {}, {}
for method, lists in methods_d.items():
    rows = []
    for t, full in enumerate(lists):
        rank = next(i + 1 for i, d in enumerate(full) if d["id"] == gt[t]["id"])
        rows.append({"reflection_share": sum(is_refl(d) for d in full[:K]) / K,
                     "drifted_share": sum(bool(d["drifted"]) for d in full[:K]) / K,
                     "recall": 1.0 if rank <= K else 0.0,
                     "mrr_unified": 1.0 / rank,
                     "top1_drifted": 1.0 if full[0]["drifted"] else 0.0})
    drift_rows[method] = rows
    drift_agg[method] = {k: float(np.mean([r[k] for r in rows])) for k in rows[0]}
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

rng = np.random.default_rng(SEED)
def boot_ci(vals):
    vals = np.array(vals, dtype=np.float64)
    boots = vals[rng.integers(0, 40, size=(10000, 40))].mean(axis=1)
    return [float(np.percentile(boots, 2.5)), float(np.percentile(boots, 97.5))]
drift_ci = {}
for method in ("uncapped", "unrestricted_cap", "strict_cap"):
    for metric in ("drifted_share", "recall", "top1_drifted"):
        drift_ci[f"{method}.{metric}"] = boot_ci([r[metric] for r in drift_rows[method]])
for metric in ("drifted_share", "recall", "mrr_unified"):
    drift_ci[f"paired_strict_minus_unrestricted.{metric}"] = boot_ci(
        [drift_rows["strict_cap"][t][metric] - drift_rows["unrestricted_cap"][t][metric]
         for t in range(40)])
for k, ci in drift_ci.items():
    print(f"drifted CI95 {k}: [{ci[0]:+.4f}, {ci[1]:+.4f}]")

ap = argparse.ArgumentParser()
ap.add_argument("--out", default=None, help="optional JSON output path")
args = ap.parse_args()
if args.out:
    pathlib.Path(args.out).write_text(json.dumps({
        "strict_cap_controls": strict_cap_report,
        "drifted_aggregates": drift_agg, "drifted_ci95": drift_ci,
        "max_diff_vs_v10_controls": max_diff, "max_contrast_ci_diff": ci_max_diff,
        "failures": failures}, indent=1) + "\n")

if failures:
    print(f"\nFAILED {len(failures)} checks: {failures}")
    sys.exit(1)
print("\nVERIFIED v11-A extended replay: headline + strict/unrestricted densities + "
      "18 matched controls + 21 contrast CIs + drifted experiment")
