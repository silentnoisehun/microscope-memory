# Historical LongMemEval-S results (v1.4.5–v2.0.0 detail)

Archived verbatim from README.md on 2026-12-25 so the README keeps the
canonical v2.1.0 table and a short honest summary, while nothing
measured is deleted. The protocol and append-only results log remain in
[`PROTOCOL.md`](PROTOCOL.md). Numbers here are historical: the current
canonical table is the v2.1.0 full-set table in the README, and BM25
(64.67) and BM25+FAISS RRF (62.60) still lead Microscope (58.16) on
that set, as the README states plainly.

### Retrieval quality: LongMemEval-S, 60-question pilot

Retrieval only, no LLM, zero cost. 60 questions, seed 42, 10 per type, MiniLM-L6-v2, max_depth=3, read-only mode (`MICROSCOPE_NO_LEARN=1`), v1.4.5. Compared with FAISS IndexFlatIP on the same embeddings. Protocol: [`docs/eval/PROTOCOL.md`](PROTOCOL.md) (written before the fixes).

| Metric (turn level) | Microscope | FAISS |
|---------------------|-----------:|------:|
| NDCG@10 | 58.3 | 58.1 |
| turn recall@3 | 50.6 | 54.7 |
| turn recall@5 | 62.5 | 66.7 |
| turn recall@10 | 79.7 | 77.8 |

| NDCG@10 by type | Microscope | FAISS |
|-----------------|-----------:|------:|
| knowledge-update | 67.4 | 53.7 |
| single-session-assistant | 86.5 | 67.8 |
| single-session-user | 79.1 | 77.8 |
| multi-session | 51.7 | 56.2 |
| temporal-reasoning | 38.9 | 41.9 |
| single-session-preference | 26.4 | 50.9 |

Session level (a looser metric): `recall_any@10` is 98.3 for both; `recall_any@1` is 93.3 for both.

### Honest summary

- In the initial `v1.4.5` 60-question pilot, the two engines were equal at the turn level (NDCG@10 58.3 vs 58.1), ahead on direct-wording categories and behind on indirect preference questions (26.4 vs 50.9).
- The full 500-question confirmation runs (`v1.4.7`–`v1.4.9`) are now complete and logged below and in [`docs/eval/PROTOCOL.md`](PROTOCOL.md).
- **A single 60-question sample is not a claim.** The `v1.4.9` win on the pre-registered unseen `seed=123` sample (`+5.5`) did **not** reproduce on a second pre-registered unseen sample: on `seed=456` the same released binary scores **48.3** vs FAISS **53.1**. The full-set number is the one to judge the engine by.
- **The `seed=456` development sample is hard for every engine version** (48.3 for `v1.4.9`, 48.4 for the first `v2.0.0` candidate, 48.7 for the release candidate), which is why it is used for tuning only and no published number comes from it.
- **The `v2.0.0` release run on the full 500-question set: ALL NDCG@10 53.7 vs FAISS 52.2 (+1.5)**, turn recall@10 **77.1%** vs 72.7% (**+4.4%**) — ahead in four of the six categories (`single-session-user` +7.0, `single-session-assistant` +5.6, `knowledge-update` +3.6), level on `multi-session`, and behind on `temporal-reasoning` (-0.2) and `single-session-preference` (**-10.3**). The preference category is the honest weak spot: the fusion recalibration trades it for the rest of the set, and there is no unseen preference question left to check it on (all 30 were consumed by the earlier development samples). The previous releases on the same set: `v1.4.9` 52.0 (-0.2), `v1.4.8` 53.2 (+1.0).
- **The `v2.0.0` release candidate wins on the fresh pre-registered unseen `seed=789` sample** (50 questions, never used for tuning, SHA-256 `a67138d5…` registered in the protocol before the run): ALL NDCG@10 **63.0** vs FAISS **61.6** (`+1.4`); turn recall@10 **90.3%** vs 86.0% (`+4.3`); ahead in 4 of the 5 measured categories (`multi-session` +3.9, `single-session-user` +2.7, `single-session-assistant` +0.7, `knowledge-update` +0.1) and level on `temporal-reasoning` (-0.1). `single-session-preference` is **not measured**: all 30 preference questions in the dataset were consumed by the earlier development samples, so there is no unseen preference question left to report. The sample file's SHA-256 and all 50 question ids were re-verified against the protocol after the run.
- **The fusion weight was recalibrated and the recalibration is published with its caveats.** The `v1.4.9` shape (`SEM_W = 1.1`) was adopted from a *simulation* that predicted 53.9 ALL NDCG@10 while the real 500-question run of the same change scored 52.0 — the simulation and the measurement disagreed by 1.9 points, and the shape was never re-measured with the corrected lexical weighting. On the **265-question development sample** (every question ever used for tuning; the `seed=789` sample excluded) `SEM_W = 0.8` beats the previous default by **+1.82 NDCG@10** (paired SE 0.65, t = 2.81) and **+1.4 turn recall@10**. On the fresh unseen 50-question sample the same change is **not distinguishable** (−0.49, paired SE 1.47, t = −0.33; 10 questions better, 9 worse, 31 equal) and it still beats the baseline there (+1.0 NDCG@10, +3.7 turn recall@10). The direction is supported by a third, independent measurement: this repository's earlier full 500-question run of the `v1.4.8` shape (`SEM_W = 0.6`) scored **53.2 vs FAISS 52.2**. The decision, the rule that produced it and the contradicting point estimate are all in [`docs/eval/PROTOCOL.md`](PROTOCOL.md).
- **The `v2.0.0` cosine-rerank experiment (H5) did not work and ships switched off.** Seven configurations were measured on the paired 60-question development sample; every one of them was *worse* than the rerank-off control on ALL NDCG@10 (48.2–48.6 vs 48.7), so the pre-registered decision rule rejected all of them. The pure cosine order does win `single-session-user` (70.6 → 76.3) but loses `temporal-reasoning` (29.8 → 23.1) and `knowledge-update` (46.7 → 45.7): the hybrid's spatial and temporal signals carry those categories. The code stays as an environment-overridable, tested knob (`MICROSCOPE_COS_RERANK`, default **off**); the measurement is in [`docs/eval/PROTOCOL.md`](PROTOCOL.md).
- **The per-query hybrid trust (H7) was implemented, measured and rejected.** The engine's candidate set is better than the baseline (the gold turn is inside the top-10 on 410 questions against FAISS's 402) and the whole loss is in the *position* of that gold turn, concentrated in `single-session-preference` (3.27 against 1.86) and `temporal-reasoning` (3.20 against 2.85). The fix — trusting the hybrid channel less when the keyword match does not discriminate — does exactly what it was designed to do on that category (the preference candidate set recovers from 54.5% to 63.6%), but on its own it *loses* 0.32–1.22 points on the 265-question development sample, and on top of the recalibrated fusion its added value (+0.20) is inside the noise. It therefore stays in the library as a tested, environment-overridable knob with its default **off**.
- These are retrieval numbers. They are not answer accuracy and cannot be compared with other systems' accuracy scores.
- Results after the fixes (`v1.4.6`–`v1.4.8`, local LongMemEval-S runs vs FAISS `IndexFlatIP`):
  - `v1.4.6` (`gain=1.5`): ALL NDCG@10 **54.5** vs FAISS **51.4** (`turn recall@10`: 75.8% vs 72.2%; `single-session-preference`: 43.6 vs 69.1).
  - `v1.4.7` (`H1d` canonical-text RRF, full 500-question run): ALL NDCG@10 51.7 vs FAISS **52.2** (`-0.5`); `T_R@10`: **74.8%** vs 72.7%; `S_any@10`: **97.2%** vs **97.2%**.
  - `v1.4.8` (`H1d` + `D3+` leaf priority, 60-question pilot): ALL NDCG@10 **54.8** vs FAISS **51.4** (`+3.4`); `turn recall@1/3/5/10`: **26.9/43.1/59.5/81.2%** vs **22.8/45.1/61.2/72.2%** (`+9.0%` at `@10`); `single-session-assistant`: **83.0** vs 61.7; `knowledge-update`: **62.1** vs 57.8 (`100.0%` recall@10); `single-session-user`: **58.4** vs 51.3; `single-session-preference`: **56.7** (`90.0%` recall@10 vs 80.0%) vs 69.1; `temporal-reasoning`: **47.4** vs 43.9; `multi-session`: 21.4 vs 24.6. Reproducible harness: [`scripts/eval_longmemeval/`](../../scripts/eval_longmemeval/README.md).
  - `v1.4.8` full 500-question run (`470` non-abstention + `30` abstention): ALL NDCG@10 **53.2** vs FAISS **52.2** (`+1.0`); `turn recall@1/3/5/10`: 22.0/**45.9**/**59.2**/**76.4%** vs **23.8**/44.2/57.2/72.7% (`+3.7%` at `@10`); `session recall_any@10`: **97.9%** vs 97.2%; `session recall_all@10`: **84.7%** vs 82.3%. Ahead on `single-session-assistant` (**77.9** vs 71.1), `single-session-user` (**71.1** vs 65.4), `knowledge-update` (**58.6** vs 55.3); ahead on `turn recall@10` in `temporal-reasoning` (**66.2%** vs 59.1%, NDCG@10 42.3 vs 43.0) and `multi-session` (**62.4%** vs 60.8%, NDCG@10 43.1 vs 44.2); behind on `single-session-preference` (43.0 vs **52.7**). Full results and failed/trade-off runs are logged in [`docs/eval/PROTOCOL.md`](PROTOCOL.md).
  - `v1.4.9` (`SEM_W=1.1`) **full 500-question run** (`470` non-abstention + `30` abstention): ALL NDCG@10 52.0 vs FAISS **52.2** (`-0.2`); `T_R@1/3/5/10`: 20.8/43.9/**58.0**/**75.4%** vs **23.8**/**44.2**/57.2/72.7%; `ku`: **57.5** vs 55.3 (`+2.2`); `ms`: 43.5 vs **44.2** (`-0.7`); `asst`: **74.3** vs 71.1 (`+3.2`); `pref`: 45.5 vs **52.7** (`-7.2`); `user`: **67.5** vs 65.4 (`+2.1`); `temp`: 40.7 vs **43.0** (`-2.3`). Full protocol: [`docs/eval/PROTOCOL.md`](PROTOCOL.md).
  - `v1.4.9` (`SEM_W=1.1`, pre-registered unseen `seed=123` pilot sample, `n=10` per category, 60 questions — note: this 6-category lead did not hold on the full 500-question run above): ALL NDCG@10 **62.4** vs FAISS 56.9 (`+5.5`); `knowledge-update`: **66.8** vs 62.0; `multi-session`: **49.2** vs 44.7; `single-session-assistant`: **78.2** vs 75.4; `single-session-preference`: **53.9** vs 51.3; `single-session-user`: **76.0** vs 65.6; `temporal-reasoning`: **50.7** vs 42.4. Zero LLM, same `all-MiniLM-L6-v2` embeddings, pre-registered protocol: [`docs/eval/PROTOCOL.md`](PROTOCOL.md).

