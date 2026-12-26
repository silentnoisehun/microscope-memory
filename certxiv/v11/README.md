# v11-A extended replay

Run: `python3 verify_v11.py` (optional `--out replay_output.json`).
Stdlib+numpy, no network, ~9 s, exit non-zero on any failed check.

Self-contained inputs in `inputs/` (sha256 checked by the script):
corpus-v6.jsonl.gz, embeddings-f32.bin.gz (from v10 replay),
transformed_embeddings.jsonl.gz (gzip -n of v10 controls
transformed_embeddings.jsonl), controls_results_v10.json (v10 controls
results.json, the independent expected values for the 18 conditions and
21 contrast CIs).

Checks: v10 headline (cap labelled unrestricted + strict finite-pool
variant), strict-vs-unrestricted per density (regression values in
expected_v11.json, generated from work-a section 1 and labelled
non-independent), all 18 matched controls + strict-cap variant, all 21
v10 contrast bootstrap CIs (exact v10 CI procedure), drifted experiment
(uncapped / unrestricted cap / strict cap / stratified) with topic
bootstrap 95% CIs (10,000 resamples, seed 20261226; method order
uncapped, unrestricted_cap, strict_cap; within method drifted_share,
recall, top1_drifted; then paired strict-unrestricted diffs).

See ../RESULTS.md section 4 for numbers and ../PROTOCOL.md for the frozen
protocol.
