# certXiv v14 work B — claim-to-check table (every abstract number and density-table metric)

Basis: v13 abstract and Table 3 (rows A1–E4, density rows D1–D8);
numbers unchanged from v12 except exact 269/400 = 0.6725 replacing
rounded 0.673. Replay: root `verify.py` (stdlib only, self-contained:
`certxiv/v14/inputs/*.b64*` decoded in memory, hashes checked;
regression expectations in `certxiv/v14/expected_v14.json`,
provenance hashes inside that file). Run `python3 verify.py` from the
repository root. Python: tested CPython 3.12.3, asserted >= 3.8, no
other version claimed verified. Total: 689 checks (retained v12 655
in original order + 34 v14 additions).

Evidence labels are metric-level, not row-level: R = shipped code+data
recompute the number against a hardcoded manuscript/abstract value;
Rr = recomputed and pinned to a regression expected value
(non-independent, labelled in expected_v14.json); A = author-run,
inputs not in this replay; U = undefined / not claimed / withdrawn.
(In the A1–A24 table below, RERUN = R and RERUN-regression = Rr.)
Tolerances: exact = integer/rank/count/slot/hit/median equality;
rounded = manuscript rounding of the exact recomputed value (Table 3
MRR exact at 3dp); full-precision MRR/share/recall vs regression
< 2e-6 / < 5e-4; CI-MC = bootstrap CI endpoint Monte-Carlo tolerance
(stdlib RNG vs work-a numpy PCG64, same seed 20261226, 10,000
resamples; 0.01, gt_rank diffs max(0.15, dose/40+0.05)).

| ID | Abstract number / claim | Metric (definition) | Input | Check in verify.py | Tolerance | Status |
|---|---|---|---|---|---|---|
| A1 | 40 topics, 18 sources/topic, paraphrased reflections, frozen all-MiniLM-L6-v2, pure cosine | corpus counts 40 queries / 720 sources / 3840 plain + 960 drifted reflections; cosine on frozen f32 embeddings | corpus-v6.jsonl.gz + embeddings-f32.bin.gz (sha256 in script) | hash (4) + count asserts | exact hash/count | RERUN |
| A2 | 12 reflections/topic occupy 0.995 of top-10 | mean reflection share@10, uncapped R12 | A1 inputs | headline R12 uncapped | rounded 3dp (exact 0.995) | RERUN |
| A3 | Recall@10 0.975 (sources only) → 0.050 (R12) | GT source in top-10, mean over 40 topics, uncapped R0 vs R12 | A1 | headline R0/R12 uncapped | rounded 3dp | RERUN |
| A4 | mean GT displacement 11.80 ranks | mean(final uncapped GT rank − source-only GT rank), R12 | A1 | decomposition R12 + abstract R12 attribution | rounded 2dp (exact 11.800) | RERUN (+regression agg.) |
| A5 | 98.9% own / 1.1% foreign | mean higher-own (11.675) and higher-foreign (0.125) reflections above GT, as % of A4; identity final = source-only + own + foreign per topic | A1 | decomposition R12 (identity 40/40) + abstract bundle; all densities R0–R96+drifted likewise | rounded 1dp % (98.94/1.06); identity exact | RERUN (+regression agg.) |
| A6 | removing only own reflections restores Recall@10 0.975 | remove-own-only counterfactual GT rank (= source-only + higher-foreign, also recomputed by filtering ranked list), Recall@10 R12 | A1 | removal R12 + abstract bundle; all densities likewise | exact 0.975; per-topic ranks exact | RERUN (+regression agg.) |
| A7 | 12 identical copies = 12 distinct paraphrases in composition, not ranking | F3_m12 vs F2_m12: share@10 and Recall@10 equal on 40/40 topics; GT rank differs 7/40, mean ranks 14.15 vs 14.55 | A1 + transformed embeddings | abstract multiplicity + below-sat F2/F3 aggregates + diversity contrasts | exact counts; mean rank 1e-9 | RERUN-regression |
| A8 | one reflection top-1 on 38/40 queries | top1_added count, single-reflection condition (F3_m1; also F1 control) | A1 | abstract one-reflection + control F1 + below-sat F3_m1 | exact 38/40 | RERUN |
| A9 | length padding changes cosine, no separated composition effect | T3−F3 and T4−F2, m=1,4: mean own-cosine diff ≈ −0.0215, CI excludes 0; share@10 diff CI covers 0 (not equivalence) | A1 + transformed | abstract padding + below-contrast padding rows | mean/median/sign exact (2e-6); CI-MC 0.01 | RERUN-regression |
| A10 | below saturation wording separates share and rank at every dose, Recall@10 equal | T2−T1 at m=1,2,3,4: share and GT-rank diff CIs exclude 0, recall diff exactly 0 on 40/40. Scope: m≤4 only — at m≥6 recall diff ≠ 0 (checked in contrasts) | A1 + transformed | abstract wording + below-contrast wording rows (all doses) | exact recall; CI-MC 0.01 share, max(0.15, m/40+0.05) rank | RERUN-regression |
| A11 | cap: pool P=100, k=10, at most 2 reflections, applied once last, correct labels | finite-pool strict cap definition; starved iff <8 non-reflections in first 100 (≥93 reflections); mislabel control F7 | synthetic ranked lists + A1 + controls | boundary92/93 (91/92/93/100 × 2 placements, calling the same strict_cap/unrestricted_cap as the benchmark) + boundary-order (deferred appended after first-pass admissions) + control F7 | exact shares 0.1/0.2/0.3/1.0; exact selection order | RERUN |
| A12 | cap at R12: share 0.200, Recall@10 0.975 | strict finite-pool cap share@10 / Recall@10, R12 | A1 | headline R12 strict_cap | rounded 3dp | RERUN |
| A13 | MRR 0.286 (capped) vs 0.783 (sources only) — rank not restored | unified-list GT MRR, strict cap R12 vs uncapped R0 | A1 | headline R12 strict_cap / R0 uncapped | rounded 3dp | RERUN |
| A14 | drifted top-1 unchanged, 25/40 | drifted-reflection top-1 count, uncapped and capped, drifted12+12 | A1 | drifted checks (3) | exact 25/40 both | RERUN |
| A15 | R96: all 40 queries pool-starved, minimum 1 non-reflection in first 100 | starved count and min non-reflections in first 100, R96 | A1 | density R96 | exact 40/40, min 1 | RERUN-regression |
| A16 | R96 finite-pool share 0.6725 (269/400), Recall@10 0.850 | strict cap share@10 / Recall@10, R96; exact share 269/400 (v12 abstract rounded this to 0.673; headline check still pins round()=0.672, abstract bundle and density-selectors pin exact 269 slots / 0.6725) | A1 | headline R96 strict_cap + abstract R96 bundle + density-selectors R96 | exact 269/400; recall exact 34/40 | RERUN |
| A17 | stratified holds 0.200/0.975 at R96 | stratified (8 sources + 2 reflections fetched separately) share@10 / Recall@10, R96; per-query share uniformly 0.200; all densities R0–R96+drifted likewise (R0 share 0) | A1 | headline R96 stratified + stratified (9) + abstract R96 bundle | exact | RERUN |
| A18 | earlier unrestricted-scan R96 numbers withdrawn as finite-pool claims | unrestricted cap R96 (0.200/0.975/0.285) still recomputed, labelled unrestricted, never as finite-pool | A1 | headline R96 unrestricted_cap | rounded 3dp | NOT (withdrawn as stated) |
| A19 | live home: only layer composition and two fact ranks claimed | abstract gives no numeric values beyond "two"; values are author-measured on private snapshot | private live snapshot (not shipped) | none — deliberately not in replay | — | AUTHOR |
| A20 | traced source survival undefined, 0 of 310 reflections linked | census count 0/310; survival 0/0 undefined, not zero | private live census | none | — | AUTHOR / NOT (undefined) |
| A21 | prospective: 120/120 records at 12/topic, survival 20/20, cap a no-op | isolated-audit coverage/survival counts | author isolated audit (v11 work-b) | none | — | AUTHOR |
| A22 | two wiring defects stated | malformed support id silently dropped; unknown id fails after layer write | author isolated audit | none | — | AUTHOR |
| A23 | LongMemEval-S author measurement: n=470, code 79b8a51, 63.25 vs FAISS 52.20, BM25 64.67 ahead, tuning overlap 265/470 | archived scalars only; not verified replay | author archive (not shipped) | none | — | AUTHOR |
| A24 | no claim of consciousness | — | — | none | — | NOT |

## Coverage beyond the abstract (regression pinning)

- Below saturation, all of it: 10 conditions (F2,F3,T1–T8 subset as in
  work-a) × doses m=1,2,3,4,6,8,12 aggregates (70 checks), all 462
  paired contrasts (11 contrasts × 7 doses × 6 metrics: mean/median/
  sign exact, CI to CI-MC tolerance; gt_rank CI tolerance
  max(0.15, m/40+0.05) because identical-copy rank diffs are multiples
  of the dose, so the bootstrap-mean support step is m/40), per-topic
  GT ranks 70×40 exact (grouped as 10 checks).
- Own/foreign + removal at every density (R0,2,4,8,12,24,48,96,
  drifted12+12): decomposition aggregates, remove-own aggregates and
  push-out counts, per-topic rank tuples (source/own/foreign/final/
  strict/unrestricted/remove-own) 9×40 exact.
- Stratified at every density; 92/93 boundary both placements
  including the placement-sensitive 91 case.
- v11/v12 default replay retained in full (655 checks, original
  order): hashes, headline, density strict-vs-unrestricted, 18
  matched controls vs v10 results, 21 contrast CIs, drifted
  experiment, 92/93 boundary, decomposition/removal, below-saturation,
  stratified, abstract bundles.

## Density table (Table 3 D1–D8 + R0 baseline) — metric-level evidence

Asserted directly in v14 at every density (R0, R2, R4, R8, R12, R24,
R48, R96, drifted12+12), one check per metric group per density:
`density-pool` (9), `density-selectors` (9), `density-diffs` (9).
Table 3 cells are hardcoded in `verify.py` (`TABLE3`); full-precision
values are pinned in `expected_v14.json` (`cap_by_condition`,
`density_table_v14`, with per-metric labels in
`density_table_v14_evidence`).

| Metric | Check | Tolerance | Evidence |
|---|---|---|---|
| starved queries (0/0/0/0/1/7/40/0 for R2–R96+drifted) | density-pool | exact count | R (Table 3) + Rr |
| non-reflections in first 100: min (65/46/31/18/7/1/1/8) | density-pool | exact | R + Rr |
| non-reflections in first 100: median (92/84/70.5/59.5/35.5/19/4/35) | density-pool | exact (0.5 steps) | R + Rr |
| non-reflections in first 100: mean, total (R96 total 131) | density-pool | mean 1e-9; total exact | Rr; R96 total also R (Table 3 note) |
| reflections in first 100: min/median/max | density-pool | exact | Rr only (not in Table 3) |
| GT in first 100 (40/40 except R96 34/40) | density-pool | exact count | R + Rr |
| strict slots/hits (80/39 … R24 81/39, R48 101/39, R96 269/34) | density-selectors | exact slots/hits | R |
| unrestricted slots/hits (80/39 at every density) | density-selectors | exact | R; at R96 withdrawn as a finite-pool claim (A18) |
| stratified slots/hits (80/39; R0 0/39) | density-selectors | exact | R |
| strict/unrestricted/stratified share and Recall@10 (full precision) | density-selectors | < 5e-4 vs regression; exact as slots/hits | Rr (R as counts) |
| strict MRR (R2 0.307, R4 0.290, R8–R48/drifted 0.286, R96 0.266) | density-selectors | exact at 3dp; full precision < 2e-6 | R (rounded) + Rr (full) |
| unrestricted MRR (same, R96 0.285) | density-selectors | exact at 3dp; full < 2e-6 | R (rounded) + Rr (full); R96 not a finite-pool claim |
| stratified MRR (same values as unrestricted at every density) | density-selectors | exact at 3dp; full < 2e-6 | R (rounded) + Rr (full) |
| top-10 set differs strict vs unrestricted (0…1/7/40 queries) | density-diffs | exact count | Rr only |
| strict-minus-unrestricted mean share/recall/MRR/GT-rank diffs | density-diffs | 1e-9 (MRR 2e-6) | Rr only |
| uncapped share/Recall@10 per density | density-diffs | < 5e-4 | Rr; R0/R12 also R (headline) |
| selection formula strict `r<=P and s+min(c,r-s)<=k`, unrestricted admission alone, stratified `s<=k-c` | selection-formula (360 cases each, 0 mismatches; strict+unrestricted = manuscript 720) | exact per query | R |
| R96 availability 34 in-pool returned / 5 outside-pool only / 1 no selector (topics and r/s asserted) | r96-availability | exact counts/ranks | R |
| R96 arithmetic 131 non-reflections, all admitted, 269 slots | r96-availability | exact | R |
| deferred order (backfill appended, not restored to rank position) | boundary-order, same selector functions | exact order | R |
| Python version / tolerance policy | environment | CPython >= 3.8 asserted; tested 3.12.3 only | R |
| live composition + two fact ranks; prospective 120/120, 20/20; LongMemEval-S | none — deliberately not in replay | — | A |
| traced live source survival 0/310 linked | none | — | U (undefined, not zero) |

With these additions the density claim is no longer "655 assertions
covering the construction numbers, not every table cell": every
Table 3 D-row cell is now directly asserted (689 checks), at the
metric-level evidence labels above. Rows E1–E3 remain A/U exactly as
labelled; no status was upgraded.
