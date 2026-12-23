# Public neural-embedding self-echo benchmark (certXiv v3, B)

Genuine semantic-embedding version of the v2 Section 3.6 synthetic check:
real `sentence-transformers/all-MiniLM-L6-v2` embeddings (384-dim,
Apache-2.0), frozen into the repository, replayed with the Python
standard library only — no network, no private data.

## Files
- `corpus.jsonl` — every query/source/reflection text (inspectable).
  40 fictional topics; per topic 1 ground-truth source dialogue
  (messy multi-turn, fact stated once), 2 distractor source dialogues
  about the same person, up to 96 reflection paraphrases (dense
  third-person rephrasings from two hand-written cores per topic,
  deterministic opener/implication/closer combinations, seeded order,
  nested subsets). Reflections do not repeat the query wording.
- `embeddings.json` — int8-quantized MiniLM vectors (base64) +
  metadata (model snapshot, seed, corpus SHA-256, quantization error:
  mean cosine error 0.0004, max 0.0025). Cosine is scale-invariant, so
  replay computes cosine directly from the int8 codes.
- `../verify.py` (repository root) — stdlib-only replay (~8 s): pure-cosine ranking
  (no layer/access/recency boosts), conditions sources-only /
  mixed cap=0 / mixed cap=2 widened pool P=100 / in-window cap=2 /
  stratified per-layer cap=2, headline at 12 reflections/topic plus a
  pool-starvation stress sweep R ∈ {0,2,4,8,12,24,48,96}.
  Metrics vs the single ground-truth source: Recall@10, MRR, NDCG@10,
  reflection share, pool reflection share, median ground-truth rank.
- `build_corpus.py` — one-time build (needs sentence-transformers and
  the cached model, runs offline; ~5 min CPU). Regenerates corpus +
  frozen embeddings deterministically (seed 42).

## Run
```
python3 verify.py     # from repository root, stdlib only, no network
```

## Honest scope
Mechanism demonstration with effect size set by construction (dense
paraphrase reflections vs messy dialogue sources, near-duplicate
reflection variants, 40 English topics, one embedding model, single
ground-truth relevance = source recovery, not answer accuracy).
It shows semantic-embedding dominance and pool starvation can occur
and that stratified per-layer retrieval bounds the share by
construction; it does not estimate live effect size.
