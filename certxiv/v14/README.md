# certXiv v14 work B — default replay, extended

Run from the repository root (the directory containing `verify.py`):

```
python3 verify.py
```

Stdlib only (no numpy, no subprocess, no tempfile, no network).
Root `verify.py` decodes the base64 inputs under
`certxiv/v14/inputs/` in memory (sha256 checked) and reads regression
expectations from `certxiv/v14/expected_v14.json`. Exit non-zero on
any failed check. Nothing is read outside the repository tree.

Python version: tested on CPython 3.12.3; the script prints the
interpreter version at start-up and asserts `>= 3.8` in its
environment check. No other Python version is claimed verified.

Clean-copy run (2026-12-26, Python 3.12.3, copied to a fresh
directory, nothing read outside it): **689/689 PASS, 0 FAIL, ~34 s**.

PASS by section: hash 4, headline 8, density 9, control 18,
contrast 21, drifted 3, boundary92/93 8, decomposition 9, removal 9,
per-topic 19, below-sat 70, below-contrast 462, stratified 9,
abstract 6 — the retained v12 655 checks, in their original order —
then the v14 additions: density-pool 9, density-selectors 9,
density-diffs 9, selection-formula 3, r96-availability 2,
boundary-order 1, environment 1 (34 new; 655 + 34 = 689).

What is new vs the v12 default replay (655 checks, all retained):

- **Same selector everywhere.** One selector core (`_select_topk`)
  backs the benchmark `strict_cap` / `unrestricted_cap`, the
  matched-controls cap, and the 92/93 synthetic boundary, which now
  calls the benchmark functions directly with a synthetic `is_ref`
  predicate instead of re-implementing them. A boundary-order check
  pins deferred reflections appended after first-pass admissions
  (strict order `[0,1,3,4,5,6,7,8,9,2]` on the synthetic starved
  pool; unrestricted `[0,1,3,4,5,6,7,8,9,100]`).
- **Every remaining density-table cell asserted directly**, at every
  density R0, R2, R4, R8, R12, R24, R48, R96 and drifted12+12:
  starved queries; min/median/mean non-reflections in the first 100
  and their total; reflection-count min/median/max in the first 100;
  ground truth in the first 100 (40/40 except R96 34/40);
  strict / unrestricted / stratified reflection slots of 400, GT hits
  of 40, share, Recall@10 and MRR — including intermediate-density
  MRR (R2 0.307, R4 0.290, R8/R12/R24/R48/drifted 0.286, R96 strict
  0.266 vs unrestricted/stratified 0.285, all three selectors);
  top-10 set-difference counts; strict-minus-unrestricted mean
  share/recall/MRR/GT-rank differences; uncapped share/recall.
  Table 3 cells (v13 manuscript rows D1–D8 plus the R0 baseline) are
  hardcoded in `verify.py` (`TABLE3`) and asserted against the
  recomputation; full-precision values are pinned to
  `expected_v14.json`.
- **Selection formula verified against the actual selectors**: GT
  selection condition `r <= P and s + min(c, r-s) <= k` (strict),
  admission condition alone (unrestricted), `s <= k-c` (stratified),
  on all 9 conditions × 40 queries — 360 cases each, 0 mismatches
  (strict + unrestricted = the manuscript's 720 cases).
- **R96 availability decomposition**: 34/40 GT in the first 100 and
  all returned by the strict cap; 5/40 outside the pool but returned
  by unrestricted/stratified (topics 0, 14, 18, 32, 35 with mixed /
  non-reflection ranks asserted); 1/40 returned by no selector
  (topic 9, r=139, s=43); 131 non-reflections in the 40 pools, all
  admitted, 400 − 131 = 269 reflection slots.
- **Metric-level evidence labels** (not row-level): R = recomputed
  from shipped inputs against a hardcoded manuscript/abstract number;
  Rr = recomputed and pinned to a regression expected value in
  `expected_v14.json` (non-independent); A = author measurement
  outside replay; U = undefined / not claimed. New check names carry
  their label; `CLAIM-TO-CHECK.md` and
  `expected_v14.json:density_table_v14_evidence` carry the label for
  every density metric. In particular: slots/hits/rounded MRR,
  starved, min/median non-reflections and GT-in-first-100 are R
  (Table 3) and Rr at full precision; mean counts, reflection-count
  statistics, set differences, mean differences and uncapped
  share/recall are Rr only.

Retained from v12, unchanged: hashes, headline, density
strict-vs-unrestricted, 18 matched controls vs v10 results, 21
contrast CIs, drifted experiment, 92/93 boundary (both placements),
own/foreign decomposition and remove-own counterfactual per density
with per-topic identities, below-saturation aggregates / 462
contrasts / per-topic GT ranks, stratified per density, abstract
bundles.

Honesty notes: expected values for the regression sections are
generated from the v11 work-a outputs (provenance sha256s in
`expected_v14.json`) and, for `density_table_v14`, computed by this
stdlib code from the same frozen inputs and cross-checked against
Table 3 — they are not independent evidence; independent checks are
the hardcoded abstract/headline/Table-3 numbers, the v10 controls
results, the per-topic identities, the selection-formula cases and
the R96 decomposition. Tolerances: counts / ranks / slots / hits /
starved / GT-in-first-100 exact; medians of 40 integer counts exact
(multiples of 0.5); shares/recalls exact as slot/hit counts and
< 5e-4 against regression means; full-precision MRR < 2e-6 against
regression, Table 3 MRR exact after rounding to 3 decimals;
cosine/MRR means 2e-6 (exact-keys 1e-9); bootstrap CIs use stdlib
`random.Random` (seed 20261226, 10,000 resamples) instead of numpy
PCG64, so CI endpoints are checked to Monte-Carlo tolerance 0.01,
gt_rank diffs to max(0.15, dose/40+0.05) ranks (identical-copy rank
diffs are multiples of the dose, so the bootstrap-mean support step
is dose/40). Exact R96 strict share is 0.6725 (269/400).

`CLAIM-TO-CHECK.md` maps every abstract number and every density-table
metric to metric / input / check / tolerance / evidence status,
including the numbers this replay does not check (live, prospective,
LongMemEval: A; traced live survival: U; consciousness: not claimed).
No push, no submission.
