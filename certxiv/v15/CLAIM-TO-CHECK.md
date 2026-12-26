# certXiv v15 claim-to-check table (every abstract number and density-table metric)

Basis: v15 abstract (`abstract-v15.txt`, verbatim in the manuscript)
and Table 3 (rows A1–E4, density rows D1–D8); construction numbers
unchanged, exact 269/400 = 0.6725. The v15 abstract caveat sentence
states effective multiplicity about 4 of a nominal 12 at cosine
threshold 0.95 with the dedup restoration a count effect, and
drifted multiplicity partly exact-duplicate (298 distinct texts of
the 480 evaluated) — rows A25/A28/A29 below. Replay: root
`verify.py` (stdlib only, self-contained:
`certxiv/v15/inputs/*.b64*` decoded in memory, hashes checked;
regression expectations in `certxiv/v15/expected_v15.json`,
provenance hashes inside that file; generator, transformed texts,
reconstruction script and controls protocol shipped under
`certxiv/v15/`). Run `python3 verify.py` from the repository root.
Python: tested CPython 3.12.3, asserted >= 3.8, no other version
claimed verified. Total: 742 checks (retained v14 689 + 1 new
transformed-texts input hash + 27 integer slot-count/short-pool +
14 dedup/matched-count/drifted + 11 provenance).

Evidence labels are metric-level, not row-level: R = shipped code+data
recompute the number against a hardcoded manuscript/abstract value;
Rr = recomputed and pinned to a regression expected value
(non-independent, labelled in expected_v15.json); A = author-run,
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
| A1 | 40 topics, 18 sources/topic, paraphrased reflections, frozen all-MiniLM-L6-v2, pure cosine | corpus counts 40 queries / 720 sources / 3840 plain + 960 drifted reflections; cosine on frozen f32 embeddings | corpus-v6.jsonl.gz + embeddings-f32.bin.gz (sha256 in script) | hash (5, incl. transformed texts) + count asserts + provenance generator counts | exact hash/count | RERUN |
| A2 | 12 reflections/topic occupy 0.995 of top-10 | mean reflection share@10, uncapped R12 | A1 inputs | headline R12 uncapped | rounded 3dp (exact 0.995) | RERUN |
| A3 | Recall@10 0.975 (sources only) → 0.050 (R12) | GT source in top-10, mean over 40 topics, uncapped R0 vs R12 | A1 | headline R0/R12 uncapped | rounded 3dp | RERUN |
| A4 | mean GT displacement 11.80 ranks | mean(final uncapped GT rank − source-only GT rank), R12 | A1 | decomposition R12 + abstract R12 attribution | rounded 2dp (exact 11.800) | RERUN (+regression agg.) |
| A5 | 98.9% own / 1.1% foreign | mean higher-own (11.675) and higher-foreign (0.125) reflections above GT, as % of A4; identity final = source-only + own + foreign per topic | A1 | decomposition R12 (identity 40/40) + abstract bundle; all densities R0–R96+drifted likewise | rounded 1dp % (98.94/1.06); identity exact | RERUN (+regression agg.) |
| A6 | removing only own reflections restores Recall@10 0.975 | remove-own-only counterfactual GT rank (= source-only + higher-foreign, also recomputed by filtering ranked list), Recall@10 R12 | A1 | removal R12 + abstract bundle; all densities likewise | exact 0.975; per-topic ranks exact | RERUN (+regression agg.) |
| A7 | 12 identical copies = 12 distinct paraphrases in composition, not ranking | F3_m12 vs F2_m12: share@10 and Recall@10 equal on 40/40 topics; GT rank differs 7/40, mean ranks 14.15 vs 14.55 | A1 + transformed embeddings | abstract multiplicity + below-sat F2/F3 aggregates + diversity contrasts | exact counts; mean rank 1e-9 | RERUN-regression |
| A8 | one reflection top-1 on 38/40 queries | top1_added count, single-reflection condition (F3_m1; also F1 control) | A1 | abstract one-reflection + control F1 + below-sat F3_m1 | exact 38/40 | RERUN |
| A9 | length padding changes cosine, no separated composition effect | T3−F3 and T4−F2, m=1,4: mean own-cosine diff ≈ −0.0215, CI excludes 0; share@10 diff CI covers 0 (not equivalence) | A1 + transformed | abstract padding + below-contrast padding rows | mean/median/sign exact (2e-6); CI-MC 0.01 | RERUN-regression |
| A10 | below saturation wording separates share and rank at every dose, Recall@10 equal | T2−T1 at m=1,2,3,4: share and GT-rank diff CIs exclude 0, recall diff exactly 0 on 40/40. Scope: m≤4 only — at m≥6 recall diff ≠ 0 (checked in contrasts) | A1 + transformed | abstract wording + below-contrast wording rows (all doses) | exact recall; CI-MC 0.01 share, max(0.15, m/40+0.05) rank | RERUN-regression |
| A11 | cap: pool P=100, k=10, at most 2 reflections, applied once last, correct labels | finite-pool strict cap definition; starved = <8 non-reflections in first 100 (≥93 reflections); backfill iff starved and >2 reflections deferred (full pool here; short-pool formulas §2.1); mislabel control F7 | synthetic ranked lists + A1 + controls | boundary92/93 (91/92/93/100 × 2 placements, same strict_cap/unrestricted_cap as benchmark) + boundary-order + boundary-integer (8) + short-pool (14) + short-quota (3) + selector-grid (15,345 cases) + integer-slots + control F7 | exact shares 0.1/0.2/0.3/1.0; exact integer tuples/order | RERUN |
| A12 | cap at R12: share 0.200, Recall@10 0.975 | strict finite-pool cap share@10 / Recall@10, R12 | A1 | headline R12 strict_cap | rounded 3dp | RERUN |
| A13 | MRR 0.286 (capped) vs 0.783 (sources only) — rank not restored | unified-list GT MRR, strict cap R12 vs uncapped R0 | A1 | headline R12 strict_cap / R0 uncapped | rounded 3dp | RERUN |
| A14 | drifted top-1 unchanged, 25/40 | drifted-reflection top-1 count, uncapped and capped, drifted12+12 | A1 | drifted checks (3) | exact 25/40 both | RERUN |
| A15 | R96: all 40 queries pool-starved, minimum 1 non-reflection in first 100 | starved count and min non-reflections in first 100, R96 | A1 | density R96 | exact 40/40, min 1 | RERUN-regression |
| A16 | R96 finite-pool share 0.6725 (269/400), Recall@10 0.850 | strict cap share@10 / Recall@10, R96; exact share 269/400 (v12 abstract rounded this to 0.673; headline check still pins round()=0.672, abstract bundle and density-selectors pin exact 269 slots / 0.6725) | A1 | headline R96 strict_cap + abstract R96 bundle + density-selectors R96 | exact 269/400; recall exact 34/40 | RERUN |
| A17 | stratified holds 0.200/0.975 at R96 | stratified (8 sources + 2 reflections fetched separately) share@10 / Recall@10, R96; per-query share uniformly 0.200 by mechanical quota-fill invariance conditional on both quotas filling (720 sources, ≥80 reflections at R≥2; short-quota rows checked separately); all densities R0–R96+drifted likewise (R0 share 0) | A1 + synthetic short-quota lists | headline R96 stratified + stratified (9) + abstract R96 bundle + integer-slots quota-fill preconditions + short-quota (3) | exact | RERUN |
| A18 | unrestricted-scan R96 numbers are not finite-pool claims | unrestricted cap R96 (0.200/0.975/0.285) still recomputed, labelled unrestricted, never as finite-pool | A1 | headline R96 unrestricted_cap | rounded 3dp | NOT (withdrawn as stated) |
| A19 | live home: only layer composition and two fact ranks claimed | abstract gives no numeric values beyond "two"; values are author-measured on private snapshot | private live snapshot (not shipped) | none — deliberately not in replay | — | AUTHOR |
| A20 | traced source survival undefined, 0 of 310 reflections linked | census count 0/310; survival 0/0 undefined, not zero | private live census | none | — | AUTHOR / NOT (undefined) |
| A21 | prospective: 120/120 records at 12/topic, survival 20/20, cap a no-op | isolated-audit coverage/survival counts | author isolated audit (v11 work-b) | none | — | AUTHOR |
| A22 | two wiring defects stated | malformed support id silently dropped; unknown id fails after layer write | author isolated audit | none | — | AUTHOR |
| A23 | LongMemEval-S author measurement: n=470, code 79b8a51, 63.25 vs FAISS 52.20, BM25 64.67 ahead, tuning overlap 265/470 | archived scalars only; not verified replay | author archive (not shipped) | none | — | AUTHOR |
| A24 | no claim of consciousness | — | — | none | — | NOT |
| A25 | reflections near-duplicate template variants; matched wording bundles naming/completeness/query vocabulary (§3.7 retention: fact truncated 34/40 vs reflection 5/40, name 0/40 vs 40/40, overlap 0.78 vs 2.77) | plain evaluated distinct 480/480, mean within-topic pairwise cosine 0.91, 32% of pairs ≥0.95; retention asymmetry from transformed texts | shipped corpus/vectors + shipped transformed texts | dedup-plain for distinct/pairwise; retention analysis itself none — outside replay | rounded as stated | pairwise RERUN; retention AUTHOR (frozen-input analysis) |
| A26 | corpus generator and transformed texts shipped; embedding snapshot recovered, not recorded at freeze | generator byte-identical corpus sha256 3b485e2f… and row equality; transformed texts 1,280, sha256 cafafac7…, IDs = embedding IDs, reconstruction from shipped corpus; protocol hash | certxiv/v15/build_corpus_v6.py, reconstruct_transformed_texts.py, PROTOCOL-controls-v10.md, inputs/transformed_texts.jsonl.gz.b64 | hash (transformed texts) + provenance (11) | exact hash/count | RERUN for shipping/reproduction; embedding revision AUTHOR (recovered-not-recorded) |
| A27 | 314 Rust/Python selector fixtures; 720 selection-formula cases (strict+unrestricted) | fixture agreement separate from replay; formula cases inside replay as 3 checks (stratified condition conditional on quota fill, as in this construction) | author fixtures / shipped selectors | selection-formula (3) for the 720; fixtures none | exact | fixtures AUTHOR; formula R |
| A28 | effective multiplicity about 4 of nominal 12 at threshold 0.95; dedup restoration is a count effect, not diversity selection | greedy within-topic dedup kept 160 (mean 4.0/topic, range 2–8), slots 180/400 share 0.450, hits 39/40; thresholds 0.98/0.90 and grid 0.75–0.96; matched-count first-k_t 182/400, last-k_t 179/400, first-4 182/400, all hits 39/40; seeded stdlib random 2,000 draws mean share 0.4535, hits 39/40 every draw | shipped corpus/vectors | dedup-threshold (3) + dedup-grid + matched-count (3) + matched-random | exact counts/slots/hits; random mean rounded 4dp | RERUN; author numpy random mean 0.4532 and global no-label collapse inertness AUTHOR outside replay |
| A29 | drifted multiplicity partly exact-duplicate, 298 distinct of 480 evaluated | evaluated distinct 298/480 mean 7.45/topic range 6–11, 116 singletons + 182 pairs, global 364/960; uncapped 213 drifted slots / 141 distinct texts, capped 51/32, top-1 25/40 distinct 25; exact-collapse sensitivity drifted slots 168 uncapped / 46 capped, hits 0/39, top-1 25 | shipped corpus/vectors | drifted-distinct + drifted-window (2) + drifted-sensitivity (2) | exact counts | RERUN |
| A30 | short-pool selector formulas (§2.1): backfill iff a<k-c and b>c; t=min(k-f,max(0,b-c)); m=min(k,n_pool); R_sel=min(b,k-a) if f<k else ≤c; short pool share@k=b/k, returned b/n_pool | integer tuples (f,t,m,R_sel,R_top) on 14 regression rows incl. empty and P<k remainder leak; boundary integer tuples; stratified/unrestricted short-quota rows; exhaustive grid 15,345 cases | synthetic ranked lists through parameterised selector (defaults = shipped K/C/P) | short-pool (14) + boundary-integer (8) + short-quota (3) + selector-grid + integer-slots | exact integers/Fractions | RERUN |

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
- v14 default replay retained in full (689 checks, original order,
  plus the new transformed-texts input hash): hashes, headline,
  density strict-vs-unrestricted, 18 matched controls vs v10
  results, 21 contrast CIs, drifted experiment, 92/93 boundary,
  decomposition/removal, below-saturation, stratified, abstract
  bundles, density-table cells, selection formula, R96
  availability, boundary order, environment.
- v15 additions: integer-slots (1), boundary-integer (8),
  short-pool (14), short-quota (3), selector-grid (1);
  dedup-plain (1), dedup-threshold (3), dedup-grid (1),
  matched-count (3), matched-random (1), drifted-distinct (1),
  drifted-window (2), drifted-sensitivity (2); provenance (11).

## Density table (Table 3 D1–D8 + R0 baseline) — metric-level evidence

Asserted directly (v14, retained in v15) at every density (R0, R2, R4, R8, R12, R24,
R48, R96, drifted12+12), one check per metric group per density:
`density-pool` (9), `density-selectors` (9), `density-diffs` (9).
Table 3 cells are hardcoded in `verify.py` (`TABLE3`); full-precision
values are pinned in `expected_v15.json` (`cap_by_condition`,
`density_table`, with per-metric labels in
`density_table_evidence`).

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
| integer slots/hits/window lengths, full-pool + quota-fill preconditions | integer-slots | exact integers | R |
| short-pool f/t/m/R_sel/R_top, boundary tuples, short-quota rows, selector grid | short-pool / boundary-integer / short-quota / selector-grid | exact integers; 15,345 grid cases 0 mismatches | R |
| dedup kept/slots/hits at 0.98/0.95/0.90, grid plateau, matched-count controls, stdlib random analogue | dedup-threshold / dedup-grid / matched-count / matched-random | exact counts; random mean 0.4535 rounded 4dp | R (numpy mean + global inertness A) |
| drifted distinct 298/480, window distinct texts, exact-collapse sensitivity | drifted-distinct / drifted-window / drifted-sensitivity | exact counts | R |
| generator/transformed-texts/protocol hashes, corpus reproduction, reconstruction | provenance (11) + hash | exact sha256/counts | R; embedding revision A (recovered-not-recorded) |
| Python version / tolerance policy | environment | CPython >= 3.8 asserted; tested 3.12.3 only | R |
| live composition + two fact ranks; prospective 120/120, 20/20; LongMemEval-S | none — deliberately not in replay | — | A |
| traced live source survival 0/310 linked | none | — | U (undefined, not zero) |

Every Table 3 D-row cell is directly asserted (742 checks total),
at the metric-level evidence labels above; the manuscript states no
not-asserted density cell. Rows E1–E3 remain A/U exactly as labelled;
no status was upgraded. The 314-fixture agreement is separate from
the 742; the 720 selection-formula cases and the 15,345 selector-grid
cases are case counts inside replay checks, not assertion counts.
