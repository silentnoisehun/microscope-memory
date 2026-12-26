# certXiv v10 controls — frozen protocol (written BEFORE any control was run)

Written: 2026-12-26T10:29:31+00:00. No control condition below had been run,
and no outcome inspected, when this file was written. Corpus structure
(counts, word lengths, dialogue turn layout) was inspected to design the
conditions; that is design input, not an outcome. No tuning after seeing
results: every condition listed is reported, including adverse ones. Any
deviation must be logged in results.txt as a deviation, not silently absorbed.

## Question (reviewer gap, v9)

v9 states: "Matched-content, matched-length, and matched-growth controls do
not yet exist, so text form, multiplicity, and relevance are not separated."
In the v6 construction the three are perfectly confounded: reflections are
simultaneously (a) paraphrase form — dense, query-shaped, fact-only;
(b) shorter — plain reflections mean 42.1 words vs ground-truth (GT) sources
102.0 words (distractors 92.0, drifted 27.1); (c) multiplied — 12–96 per
topic vs 1 GT; and (d) relevant — they state the queried fact, while 17/18
same-topic sources do not. This protocol separates (a)–(d) as far as the
frozen corpus allows, and states what remains unidentifiable.

## Frozen inputs

- Corpus: `~/workspace/certxiv/v6/work/corpus-v6.jsonl`
  sha256 3b485e2f310bab9f3e6495082db9a7887578346eef216a2bf096c9a52536fa03
  (40 queries; 720 sources = 18/topic, 1 GT + 17 same-person distractors;
  3840 plain reflections = 96/topic, refl_index 0–95; 960 drifted = 24/topic.
  GT dialogue = 5 turns; turn index 2 is the fact-bearing turn, mean 49.9
  words; refl_index 0 mean 41.2 words.)
- Embeddings: `~/workspace/certxiv/v6/work/embeddings-v6.jsonl`
  sha256 7630c0f63c7053beb3253c642db12a4726e9208eddea47e16727baf73c41c93f
  (5560 rows, 384-dim, all-MiniLM-L6-v2 via candle; L2-normalised on load,
  as in bench_v6.py.)
- v9 paper: `~/workspace/certxiv/v9/paper-v9.txt`
  sha256 71a52f385dacc50344fa3c58958e8e9734cfdd095aa43cd3ca91c0aba1c6ecfb

## Common setup (identical to v6/v9 §3.6 unless stated)

- Pool per condition: all 720 sources (global pool, corpus order) followed
  by the condition's added documents (topic order 0–39, then copy/index
  order). 40 queries, pure cosine ranking, stable sort (pool order breaks
  ties — material for identical-copy conditions, see Limitations).
- Primary ranking: uncapped cosine. Secondary: widened cap C=2 (v6
  definition: scan first 100 of cosine ranking, skip reflections beyond 2,
  fill to 10; continue beyond 100 if starved) applied by the condition's
  label, to show where the label itself acts.
- Metrics per query, averaged over 40 topics: added_share@10 (fraction of
  top-10 that are added documents, tracked by origin, not label);
  own_added_share@10 (added docs of the query's own topic);
  other_added_share@10; GT Recall@10; GT MRR over the full ranked list;
  GT rank (median over topics also reported); top1_added (count of 40);
  mean cosine query→own added docs; mean cosine query→GT (constant across
  conditions, reported once). Widened-cap Recall@10 and added_share@10 as
  secondary.
- Inference: topics are the unit (n=40). For each pre-registered contrast,
  per-topic paired differences, mean, median, sign counts (+/0/−), and a
  percentile bootstrap 95% CI over topics (10,000 resamples, seed
  20261226). No p-value fishing across conditions; contrasts are only those
  listed under Hypotheses.

## Embedder validation gate (transformed-text conditions)

Transformed texts need new embeddings. The v6 embedder
(`v6/work/embedder`, candle, sentence-transformers/all-MiniLM-L6-v2, model
in local HF cache) is used offline. BEFORE any transformed condition is
interpreted, re-embed a validation set — all 40 queries, 40 GT sources,
40 refl_index-0 reflections (120 texts) — and compare with the frozen
vectors. Gate: mean cosine ≥ 0.999 AND min cosine ≥ 0.99. If the gate
fails, transformed conditions are dropped and only frozen-embedding
conditions are reported, with the failure stated. (v9 already notes no
embedding-model revision hash was recorded; this gate tests reproducibility
empirically instead of assuming it.)

## Conditions

### Frozen-embedding conditions (exact vectors, no re-embedding)

- F0 sources_only: no added docs. (Replication anchor: v9 Recall@10 0.975.)
- F1 ref_distinct_1: 1 plain reflection/topic (refl_index 0).
- F2 ref_distinct_12: 12 distinct plain reflections/topic (refl_index 0–11).
  (Replication anchor: v9 share 0.995, Recall@10 0.050.)
- F3 ref_identical_12: 12 identical copies/topic of refl_index 0 (same text,
  same vector, distinct ids). Multiplicity with zero paraphrase diversity.
- F4 gt_identical_1_as_reflection: 1 added copy/topic of the GT source
  (exact GT text/vector), labelled reflection. Original GT stays in pool.
- F5 gt_identical_12_as_reflection: 12 identical added copies/topic of the
  GT source, labelled reflection. Multiplicity holding source form, source
  length, and content exactly fixed.
- F6 distractor_identical_12_as_reflection: 12 identical copies/topic of
  the first same-topic distractor (dist{t}_0), labelled reflection.
  Multiplicity + source form/length, relevance removed (same person,
  different activity).
- F7 ref_distinct_12_labelled_source: F2's documents with label "source".
  Label-only control; origin still tracked for added_share.

### Transformed-text conditions (re-embedded, subject to the gate)

All are 12 identical copies/topic unless marked distinct. Word counts are
whitespace-split counts. "Fact turn" = GT dialogue turn index 2 with the
"Name: " speaker prefix stripped, remainder verbatim.

- T1 fact_turn_trunc_12id: fact turn truncated to
  L = min(words(refl0), words(fact turn)) words.
- T2 ref_trunc_matched_12id: refl_index 0 truncated to the same L words.
  T1 vs T2 = exact matched length, matched multiplicity, same fact,
  different form/wording (dialogue statement vs dense paraphrase).
  Truncation is at a word boundary and can cut mid-sentence / drop the
  implication sentence; that is part of the manipulation, stated openly.
- T3 ref_padded_neutral_GTlen_12id: refl_index 0 + neutral filler
  (fixed sentence list below, cycled, final sentence truncated) to exactly
  the GT source's word count for that topic.
- T4 ref_padded_neutral_GTlen_12distinct: refl_index 0–11, each padded the
  same way to GT word count. T4 vs F2 = length effect at distinct-12.
- T5 ref_padded_distractor_GTlen_12id: refl_index 0 + words taken in order
  from that topic's first distractor dialogue, to exactly GT word count.
  Padding-material sensitivity check for T3.
- T6 ref_in_dialogue_12id: the GT dialogue verbatim except turn 2 replaced
  by "Name: " + refl_index 0 text. Reflection content in source wrapper.
- T7 fact_turn_in_reflection_wrapper_12id:
  "Key point — {fact turn} Worth remembering for next time."
  Source content in reflection wrapper.
- T8 ref_trunc20_12distinct: refl_index 0–11 truncated to 20 words each.
  Length dose-response with F2 (~42w) and T4 (~102w); truncation removes
  content, so this is length+content-removal, not pure length.
- T9 filler_only_12id: neutral filler only, exactly words(refl0) words,
  labelled reflection. Form-ish length + multiplicity, no fact, no relevance.
- T10 gt_first42_12id: first 42 words of GT dialogue. Exploratory,
  content-removing (fact turn starts around word 23 and runs to ~73, so
  this keeps part of it); labelled exploratory in reporting.

Neutral filler sentences (fixed, in this order, cycled):
1. "The weather has been changeable lately, with rain one day and sun the next."
2. "There are always errands to run and small jobs waiting around the house."
3. "The bus was late again this morning and the timetable felt like fiction."
4. "A neighbour mentioned the garden fence and the hedge that needs trimming."
5. "The hallway drawer still holds old receipts, batteries, and spare keys."
6. "Shopping took longer than planned because the shop was busy at lunchtime."
7. "The radio played in the background while the kettle boiled for tea."
8. "Someone left a note about the bins and the recycling collection day."

## Hypotheses and pre-registered contrasts

- H1 (multiplicity alone crowds, given relevance): F3 added_share@10 >
  F1 added_share@10, and F3 GT Recall@10 < F1. Also F5 vs F4 same direction
  for source form. Interpretation if true: copying one relevant document
  12× mechanically fills the window; no paraphrase diversity needed.
- H2 (diversity adds beyond multiplicity): F2 added_share@10 ≥ F3 and
  F2 mean own-cosine of the best added doc ≥ F3's (max of 12 draws vs one
  draw). If F2 ≈ F3, diversity contributes ~nothing at 12 and the v6
  density sweep is a multiplicity effect, not a paraphrase-diversity effect.
- H3 (form/density at matched length+multiplicity): T2 mean own-cosine >
  T1, and T2 added_share@10 > T1. If T2 ≈ T1, the reflection advantage is
  not paraphrase form per se once length and count are matched.
- H4 (length): T4 added_share@10 < F2 and T3 < F3 (padding dilutes).
  Decisive comparison: T3/T4 vs F5 (GT copies, same length ~102w, same
  multiplicity): if padded reflections still crowd far more than GT copies,
  length alone does not explain the effect; if T4 ≈ F5, length (density)
  explains most of it and the "form" claim must shrink accordingly.
- H5 (relevance is necessary): F6 and T9 added_share@10 ≈ 0 (pre-registered
  threshold: mean ≤ 0.05) despite multiplicity 12 and matched form/length.
  If either crowds, multiplicity/form act without relevance and the
  mechanism story changes.
- H6 (label): F7 uncapped metrics identical to F2 (analytic under pure
  cosine — verified, not assumed); widened-cap metrics differ (cap acts on
  the label). Any uncapped difference indicates a bug.
- H7 (wrapper): T6 vs F3 (dialogue wrapper around reflection content
  reduces share/cosine) and T7 vs T1/T2 (reflection wrapper around fact
  turn). Directional prediction: wrapper moves cosine toward the wrapped
  form's level but content dominates wrapper.

## What is NOT identifiable here (stated in advance)

- Pure "form" independent of wording: T1 vs T2 still differ in vocabulary,
  density of query terms, and explicit implication sentences. There is no
  manipulation that changes form while holding every word fixed, except the
  wrapper conditions T6/T7, which change only framing. Claims must say
  "dense paraphrase wording", not "form" in the abstract.
- Padding is not neutral in embedding space: filler dilutes and shifts the
  vector; T5 checks sensitivity to padding material, T9 measures filler
  alone, but no padding is provably inert. Truncation removes content.
  Length effects are therefore bounded by two imperfect manipulations
  (pad up, truncate down), not point-identified.
- Identical-copy conditions have exact cosine ties; stable-sort pool order
  (sources before added) decides tie order. For F5 the original GT precedes
  its copies at equal score, so GT rank is flattered relative to a
  random tie-break; added_share is not flattered (copies still fill slots
  after GT). A random-tie-break sensitivity (seed 20261226, 200 shuffles of
  added-doc order within condition) is reported for F3/F5/F6.
- One embedder (all-MiniLM-L6-v2), one synthetic corpus, hand-written
  topics, template-generated reflections. Nothing here generalises beyond
  "in this construction, under this embedder" without further work.
- Growth/feedback (reflections of reflections over rounds) is NOT tested
  by these controls; matched-growth remains open. Drifted reflections are
  out of scope here.
- Relevance is manipulated by substitution (distractor/filler), which also
  changes content; there is no relevance-only knob in text space.

## Outputs

`~/workspace/certxiv/v10/controls/`: PROTOCOL.md (this file), controls.py,
transformed_texts.jsonl, transformed_embeddings.jsonl (if gate passes),
results.json, results.txt, per_topic.csv (one row per condition × topic),
embedder_validation.json. No submission, no repo push, live memory untouched.
