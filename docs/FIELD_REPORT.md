# Microscope Memory Field Report — Reproducible Self-Audit

Benchmarks measure retrieval ranking on synthetic or public QA datasets (`LongMemEval-S`). They do **not** tell you whether a long-running companion memory develops structural blind spots over weeks of daily use: dream-replay inflation, self-referential loops, stopword archetype labels, thin core context, or `[reflections]` echo drowning out episodic facts.

This report defines a **read-safe, reproducible self-audit protocol** (`scripts/self_audit.py`) that anyone can run on a temporary copy of their own live store without altering a single byte of the original memory.

---

## 1. Audit Protocol (Copy -> Probe -> Verify -> Report)

1. **Isolated snapshot:** copy `layers/`, `output/`, and `config.toml` to a temporary directory (`--work-dir` if the index is large). Live files are never written.
2. **Cryptographic & structural integrity:** run `verify` (CRC16 per block) and `verify-merkle` (full Merkle root proof).
3. **Wake-up surface (`auto-context --compact`):** count and inspect core memory entries (`CORE_MEMORIES_TOP_N`, `CORE_MEMORIES_MIN_IMP`), open loops, and timeline items.
4. **Fixed probe set (`recall <query> <k>` with `MICROSCOPE_NO_LEARN=1`):** run standardized identity, factual, temporal, rule, and uncertainty probes and measure layer share (`[identity]`, `[long_term]`, `[session]`, `[code]`, `[reflections]`).
5. **Consolidation & graph hygiene (`hebbian`, `archetypes`, `patterns`, optional `dream` on copy):** inspect co-activation counters, archetype labels, and `A -> B -> A` or `A -> A` cycles.

### Run it yourself

```bash
python scripts/self_audit.py \
  --bin ./target/release/microscope-mem \
  --config ~/.local/share/microscope-memory/config.toml \
  --redact
```

- Add `--work-dir /path/with/free/space` for multi-hundred-MB indices.
- Add `--skip-dream` for fast read-only diagnostics, or omit it to test one `dream` cycle on the temporary copy.
- Use `--redact` when sharing reports publicly so raw memory text is omitted and only structural counts remain.

---

## 2. Live Store Snapshot (2026-12-20, `--redact --skip-dream`)

Executed with `scripts/self_audit.py` on an isolated copy of a live 1.18M-block companion memory store (`config.toml` pointed at the temporary copy):

- **`verify` (CRC16):** `exit=0` — `1,178,471` blocks verified, `15` skipped (no CRC).
- **`verify-merkle`:** `exit=0` — `1,178,486` blocks verified against the Merkle root.
- **`auto-context --compact`:** `exit=0` — `6` core/timeline lines emitted.
- **Fixed probe set (`top-k=8`, 5 probes = 40 hits):**
  - `identity`: `8` hits (`identity: 2, session: 5, code: 1`, `reflections: 0/8`)
  - `factual`: `8` hits (`identity: 2, session: 5, code: 1`, `reflections: 0/8`)
  - `temporal`: `8` hits (`session: 6, code: 2`, `reflections: 0/8`)
  - `rule`: `8` hits (`session: 6, identity: 1, code: 1`, `reflections: 0/8`)
  - `fear_uncertainty`: `8` hits (`code: 4, session: 4`, `reflections: 0/8`)
- **`patterns` self-loops (`A -> B -> A` / `A -> A`):** **`5` detected** (`96a2`, `6686`, `5e17`).

---

## 3. Honest Structural Findings (Known Gaps Identified by Self-Audit)

Running this protocol on live memory surfaced four concrete engineering issues that unit tests alone do not catch:

1. **Dream-replay inflation & thought-graph loops:** offline `dream` consolidation replays recent fingerprints and increments `hebbian` co-activation counts, meaning repeated dream cycles can inflate pair counts independently of real recall usage, while `patterns` recorded `5` direct self-loops. Separating replay energy from organic recall co-activation and filtering `A -> B -> A` cycles in `src/thought_graph.rs` / `src/dream.rs` is required for reliable archetype seed gating.
2. **Stopword-dominated archetype labels:** `generate_label()` in `src/archetype.rs` currently uses raw frequency counts with an English-only stopword list, which causes non-English clusters to receive filler-word labels instead of discriminative topic terms (fixable via corpus-relative log-odds / multilingual stopwords).
3. **Self-echo vs. episodic balance:** when memories and queries share the same language and rich `[reflections]` clusters exist, self-reflections can crowd out episodic/event turns on factual queries unless capped per layer or query type in `src/retrieval.rs`.
4. **Thin core wake-up:** `CORE_MEMORIES_TOP_N = 3` and `CORE_MEMORIES_MIN_IMP = 7` in `src/auto_context.rs` leave the core memory slice vulnerable to being dominated by a few high-importance system notes unless lower-importance `identity` atoms have a bounded fallback slot.

---

> Note: This document is intended as *executable honesty* — verify the store integrity, inspect the layer balance, and surface structural weaknesses directly from a live copy before tuning or publishing claims.
