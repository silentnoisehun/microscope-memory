# certXiv v12 work B — default replay, extended

Run: `python3 verify_v12.py` from this directory. Stdlib only
(no numpy, no subprocess, no tempfile, no network), self-contained
in the v11-root structure: root `verify_v12.py` decodes base64 inputs
under `certxiv/v12/inputs/` in memory (sha256 checked) and reads
regression expectations from `certxiv/v12/expected_v12.json`.
Exit non-zero on any failed check.

Clean-copy run (2026-12-26, Python 3.12.3, copied to a fresh
directory, nothing read outside it): **655/655 PASS, 0 FAIL, ~33 s**
(`run-clean.log`).

PASS by section: hash 4, headline 8, density 9, control 18,
contrast 21, drifted 3, boundary92/93 8, decomposition 9, removal 9,
per-topic 19, below-sat 70, below-contrast 462, stratified 9,
abstract 6.

What is new vs the v11 root replay (62 checks, all retained, plus
R96 stratified in the headline):

- 92/93 synthetic boundary, both placements (incl. placement-
  sensitive 91 non-reflections-first, share 0.100).
- Own/foreign displacement decomposition and remove-own-only
  counterfactual at every density (R0–R96, drifted12+12), with the
  per-topic identities final = source-only + own + foreign and
  remove-own = source-only + foreign checked on all 40 topics.
- Below saturation in full: 10 conditions × doses m=1,2,3,4,6,8,12
  aggregates, all 462 paired contrasts (mean/median/sign exact,
  bootstrap CI to Monte-Carlo tolerance), per-topic GT ranks.
- Stratified retrieval at every density, incl. R96 0.200/0.975
  against strict finite-pool 0.6725/0.850.
- Per-topic ranks exact: displacement tuples 9×40, below-saturation
  GT ranks 70×40.
- Explicit abstract bundles: R12 attribution (11.80, 98.9%/1.1%,
  remove-own 0.975), multiplicity composition-vs-ranking, one
  reflection top-1 38/40, wording below saturation, padding.

Honesty notes: expected values for the new sections are regression
values generated from the v11 work-a outputs (provenance sha256s in
`expected_v12.json`), not independent evidence; independent checks
are the hardcoded abstract/headline numbers, the v10 controls
results, and the per-topic identities. Bootstrap CIs use stdlib
`random.Random` (seed 20261226, 10,000 resamples) instead of numpy
PCG64: CI endpoints to 0.01 Monte-Carlo tolerance, gt_rank diffs to
max(0.15, dose/40+0.05) ranks (identical-copy rank diffs are
multiples of the dose, so the bootstrap-mean support step is
dose/40; observed max |diff| 0.30 at m=12, 0.00401 for all other
metrics). Abstract R96 share 0.673 is half-up rounding of exact
0.6725 (Python `round()` gives 0.672; both pinned, see
`CLAIM-TO-CHECK.md` A16).

`CLAIM-TO-CHECK.md` maps every abstract number to metric / input /
check / tolerance / status, including the numbers this replay does
not check (live, prospective, LongMemEval: AUTHOR; consciousness:
NOT claimed). No push, no submission.
