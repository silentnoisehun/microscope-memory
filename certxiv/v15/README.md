# certXiv v15 — default replay, extended

Run from the repository root (the directory containing `verify.py`):

```
python3 verify.py
```

Stdlib only (no numpy, no subprocess, no tempfile, no network).
Root `verify.py` decodes the base64 inputs under
`certxiv/v15/inputs/` in memory (sha256 checked) and reads regression
expectations from `certxiv/v15/expected_v15.json`. Exit non-zero on
any failed check. Nothing is read outside the repository tree.

Python version: tested on CPython 3.12.3; the script prints the
interpreter version at start-up and asserts `>= 3.8` in its
environment check. No other Python version is claimed verified.

Clean-copy run (2026-12-26, Python 3.12.3, copied to a fresh
directory, nothing read outside it): **742/742 PASS, 0 FAIL, ~35 s**.

PASS by section: hash 5, headline 8, density 9, control 18,
contrast 21, drifted 3, boundary92/93 8, decomposition 9, removal 9,
per-topic 19, below-sat 70, below-contrast 462, stratified 9,
abstract 6, density-pool 9, density-selectors 9, density-diffs 9,
selection-formula 3, r96-availability 2, boundary-order 1,
environment 1 — the retained v14 689 checks plus one new input
hash (transformed texts) — then the v15 additions: integer-slots 1,
boundary-integer 8, short-pool 14, short-quota 3, selector-grid 1
(27 integer slot-count / short-pool checks); dedup-plain 1,
dedup-threshold 3, dedup-grid 1, matched-count 3, matched-random 1,
drifted-distinct 1, drifted-window 2, drifted-sensitivity 2
(14 dedup / matched-count / drifted checks); provenance 11.
689 + 1 + 27 + 14 + 11 = 742.

What is new vs the v14 default replay (689 checks, all retained):

- **Short-pool selector formulas corrected and checked as integers.**
  Backfill occurs iff `a < k-c` and `b > c` (a = non-reflections,
  b = reflections in the pool); backfilled count
  `t = min(k-f, max(0, b-c))`; selection size `m = min(k, n_pool)`;
  `R_sel = min(b, k-a)` when the whole pool is scanned, otherwise
  `0 <= R_sel <= c`. Short pool: `m = n_pool`, `R_sel = b`,
  share@k `= b/k`, share of the returned list `= b/n_pool`. The
  selector core gains optional `k/c/p` parameters (defaults are the
  shipped K/C/P, benchmark behaviour unchanged) so the short-pool
  rows, the `P<k` remainder leak, stratified/unrestricted
  short-quota rows and an exhaustive small-grid formula check
  (15,345 cases, 0 mismatches) run inside the replay. Density
  slots/hits/window lengths are asserted as integers with the
  full-pool and quota-fill preconditions; stratified share `c/k`
  is mechanical quota-fill invariance, conditional on both quotas
  filling.
- **Dedup narrowed to a count effect.** Greedy within-topic dedup
  at threshold 0.95 keeps mean 4.0/topic (160 total), share 0.450,
  Recall@10 0.975; matched-count controls keeping the same counts
  (first-k_t 0.455, last-k_t 0.4475, first-4 0.455, seeded stdlib
  random 2,000 draws mean share 0.4535 with Recall@10 0.975 in
  every draw) reproduce the restoration, so it is a count-reduction
  effect (effective multiplicity about 4 of a nominal 12), not
  diversity selection and not a repair claim. Thresholds
  0.98/0.95/0.90 and the 0.75–0.96 grid plateau are checked. The
  author numpy randomisation mean (0.4532) and the global
  no-topic/no-class collapse inertness measurement are outside
  this replay and labelled as such in the manuscript.
- **Drifted evaluated subset.** 298 distinct texts of the 480
  evaluated (mean 7.45/topic; 364/960 overall); 213 uncapped
  drifted top-10 slots hold 141 distinct texts, 51 capped slots
  hold 32; exact-duplicate collapse lowers drifted share to
  0.420 uncapped / 0.115 capped with Recall@10 and drifted top-1
  (25/40) unchanged.
- **Generator and transformed texts shipped.** `build_corpus_v6.py`
  (self-contained, stdlib only) regenerates the corpus
  byte-identically (sha256
  `3b485e2f310bab9f3e6495082db9a7887578346eef216a2bf096c9a52536fa03`)
  and row-identically to the shipped corpus input;
  `inputs/transformed_texts.jsonl.gz.b64` holds the 1,280 canonical
  transformed texts (decompressed sha256
  `cafafac77a692091c1ee03b3e42d7efd7e255af0bba567e95ca1e19dcb5632cd`),
  IDs matching the shipped transformed embeddings;
  `reconstruct_transformed_texts.py` rebuilds them exactly from
  the shipped corpus; `PROTOCOL-controls-v10.md` is the frozen
  controls protocol. Reproduction outside the replay:
  `python3 certxiv/v15/build_corpus_v6.py` and
  `python3 certxiv/v15/reconstruct_transformed_texts.py corpus-v6.jsonl`.
  The embedding model revision remains recovered, not recorded at
  freeze; embedding regeneration from text is not checked.

Retained from v14, unchanged in substance: hashes, headline,
density strict-vs-unrestricted, 18 matched controls vs v10 results,
21 contrast CIs, drifted experiment, 92/93 boundary (both
placements), own/foreign decomposition and remove-own
counterfactual per density with per-topic identities,
below-saturation aggregates / 462 contrasts / per-topic GT ranks,
stratified per density, abstract bundles, every density-table cell
asserted directly, selection formula (720 + 360 cases), R96
availability decomposition, deferred-order check, environment check.

Honesty notes: expected values for the regression sections are
generated from earlier work outputs (provenance sha256s in
`expected_v15.json`) and, for `density_table`, computed by this
stdlib code from the same frozen inputs and cross-checked against
Table 3 — they are not independent evidence; independent checks are
the hardcoded abstract/headline/Table-3 numbers, the v10 controls
results, the per-topic identities, the selection-formula and
short-pool cases, the R96 decomposition, the dedup/matched-count/
drifted recomputations and the provenance hashes. Tolerances:
counts / ranks / slots / hits / medians exact; shares/recalls exact
as slot/hit counts and < 5e-4 against regression means;
full-precision MRR < 2e-6 against regression, Table 3 MRR exact
after rounding to 3 decimals; cosine/MRR means 2e-6 (exact-keys
1e-9); bootstrap CIs use stdlib `random.Random` (seed 20261226,
10,000 resamples) instead of numpy PCG64, so CI endpoints are
checked to Monte-Carlo tolerance 0.01, gt_rank diffs to
max(0.15, dose/40+0.05). Exact R96 strict share is 0.6725 (269/400).

`CLAIM-TO-CHECK.md` maps every abstract number and every
density-table metric to metric / input / check / tolerance /
evidence status, including the numbers this replay does not check
(live, prospective, LongMemEval: A; traced live survival: U;
consciousness: not claimed).
