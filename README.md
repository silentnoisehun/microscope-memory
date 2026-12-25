<p align="center">
  <img src="assets/banner.jpg" alt="Microscope Memory" width="100%">
</p>

# 🧠 Microscope Memory

**A living, self-organizing cognitive memory engine for AI agents.**  
Not a database. Not a vector store. A *system that learns, dreams, and remembers* — written in 103,570 lines of pure Rust (`src/**/*.rs`, 118 files, counted 2026-12-25).

[![DOI](https://zenodo.org/badge/DOI/10.5281/zenodo.22983478.svg)](https://doi.org/10.5281/zenodo.22983478)
[![Rust](https://img.shields.io/badge/Rust-1.91%2B-d74032?style=for-the-badge&logo=rust)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/License-MIT-blue?style=for-the-badge)](LICENSE)
[![MCP Server](https://img.shields.io/badge/MCP-Server-orange?style=for-the-badge)](https://modelcontextprotocol.io)
[![silentnoisehun/microscope-memory MCP server](https://glama.ai/mcp/servers/silentnoisehun/microscope-memory/badges/score.svg)](https://glama.ai/mcp/servers/silentnoisehun/microscope-memory)
[![Listed on mcpservers.org](https://mcpservers.org/badge.svg)](https://mcpservers.org/servers/silentnoisehun/microscope-memory)
[![ORCID](https://img.shields.io/badge/ORCID-0009--0003--3986--6039-60BE52?style=for-the-badge&logo=orcid)](https://orcid.org/0009-0003-3986-6039)
[![Release](https://img.shields.io/github/v/release/silentnoisehun/microscope-memory?style=for-the-badge&color=blue)](https://github.com/silentnoisehun/microscope-memory/releases)
[![Windows Download](https://img.shields.io/badge/Windows-microscope--mem.exe-0078D6?style=for-the-badge&logo=windows)](https://github.com/silentnoisehun/microscope-memory/releases/latest)
[![Linux Download](https://img.shields.io/badge/Linux-x86__64-FCC624?style=for-the-badge&logo=linux&logoColor=black)](https://github.com/silentnoisehun/microscope-memory/releases/latest)
[![WASM Download](https://img.shields.io/badge/WASM-web--pkg-654FF0?style=for-the-badge&logo=webassembly)](https://github.com/silentnoisehun/microscope-memory/releases/latest)

> **Current release: v2.1.2** (crates.io, 2026-12-22).
> Master since then (2026-12-25, not yet a release) adds the D9 time,
> D10 entity and D11 self dimensions — held as spaces on the
> structure, not fields on the atom — and a BM25 lexical channel; see
> [December 25, 2026](#december-25-2026--the-dimensions-time-entity-self-and-a-bm25-channel).
> No benchmark number is claimed for master: the LongMemEval-S full set
> has not been re-run after those changes.
> The LongMemEval-S table below was measured on commit `21bd383`
> (2026-12-19) and shipped in v2.1.0; it has **not** been re-run for
> v2.1.1 or v2.1.2, so no v2.1.1/v2.1.2 benchmark number is claimed. The one-click
> reproduction is pinned to the v2.1.0 release binary for exactly that
> reason (see [One-click Reproduce](#one-click-reproduce)).

---

## 🏆 Retrieval Benchmark

**LongMemEval-S · `21bd383` (2026-12-19), shipped in v2.1.0 · 500 questions (`n=470` non-abstention) · zero LLM · `all-MiniLM-L6-v2`**

| Category | `n` | Microscope `21bd383` NDCG@10 | FAISS NDCG@10 | Δ NDCG@10 | T_R@10 (`21bd383` vs FAISS) |
|---|---:|---:|---:|---:|---:|
| **ALL** | 470 | **58.16** | 52.20 | **+5.97** | **79.8%** vs 72.7% (+7.1%) |
| knowledge-update | 72 | **63.56** | 55.30 | **+8.26** | **94.0%** vs 84.3% (+9.7%) |
| multi-session | 121 | **50.10** | 44.20 | **+5.90** | **67.1%** vs 60.8% (+6.3%) |
| single-session-assistant | 56 | **71.26** | 71.10 | **+0.16** | 94.6% vs **98.2%** (-3.6%) |
| single-session-preference | 30 | **52.79** | 52.68 | **+0.12** | **77.8%** vs 66.7% (+11.1%) |
| single-session-user | 64 | **73.70** | 65.38 | **+8.32** | **96.9%** vs 89.8% (+7.0%) |
| temporal-reasoning | 127 | **50.45** | 42.97 | **+7.48** | **69.4%** vs 59.1% (+10.3%) |

> Zero LLM calls. Same `all-MiniLM-L6-v2` embeddings on both sides. Bold
> marks the leader in each comparison. This is the one canonical
> full-set table; the same numbers live in
> [`scripts/eval_longmemeval/published_results.json`](scripts/eval_longmemeval/published_results.json)
> (`"version": "v2.1.0"`), and the reproduction check compares a fresh
> run against that file, so the table and the check cannot drift apart.
> One click to reproduce, with the dataset and the pinned v2.1.0 binary
> hash-verified and the result checked:
> [`docs/eval/PROTOCOL.md`](docs/eval/PROTOCOL.md) ·
> [Reproducible harness](#one-click-reproduce)

**60-question pilot** (the first ten questions per category of the same
file, in file order, no seed, not a random draw — the default of the one-click script, `pilot_60` in
`published_results.json`): **NDCG@10 58.02 vs FAISS 51.41 (+6.61)**,
turn recall@10 **81.22%** vs 72.19% (+9.03%).

> **Tuning overlap and stronger lexical baselines, stated plainly.**
> 265 of the 470 questions appeared in named development samples during
> November 2026 tuning (the pilot is a subset of the 265); the remaining
> 205 are held out relative to those samples but not untouched, since
> full-set runs from 2026-11-28 onward informed decisions, and they
> contain no single-session-preference question. Per-question scores for
> the headline run were not archived, so a held-out breakdown of the
> headline cannot be reconstructed and is not estimated. On the same
> corpus, Okapi BM25 (k1=1.5, b=0.75) scores NDCG@10 **64.67** and
> BM25+FAISS RRF (k=60) **62.60**, both ahead of Microscope **58.16**
> and FAISS **52.20** (n=470; held-out 205: BM25 63.08, RRF 60.75,
> FAISS 49.24; exception: single-session-preference, where BM25 falls
> to 25.50 vs FAISS 52.68). The supported claim is therefore narrow:
> the discipline does not cost retrieval quality *relative to pure
> dense retrieval with identical embeddings*; on this corpus turn-level
> lexical search is stronger than both. Caveat: the dense list in the
> RRF baseline is truncated at top-60.

> **Version history (kept, not overwritten).** v2.0.0 (2026-12-01,
> commit `0a2dbb2`) scored NDCG@10 **53.68 vs FAISS 52.20** on the same
> set (paired difference **+1.49 points**, bootstrap 95% CI
> **[-0.35, +3.29]**, 10,000 resamples, seed 42, n=470 — the interval
> includes zero). After the December 11–18 changes, a re-run on
> 2026-12-18 scored **49.2 vs 52.2** (paired difference **-3.02
> points**, 95% CI **[-5.34, -0.71]**). A 60-question ablation isolated
> that regression to `apply_update_temporal_promotion` firing on every
> `!historical_query`; gating it on explicit present-state markers
> (`most`, `jelenleg`, `még`, `now`, `currently`, `still` — commit
> `21bd383`, 2026-12-19) produced the table above: **58.16 vs 52.20
> (+5.97 points, 95% CI [+4.11, +7.81], T_R@10 79.8% vs 72.7%)**,
> ahead in NDCG@10 in all 6 categories; in turn recall@10 ahead in 5 of 6 — single-session-assistant 94.6% vs FAISS 98.2%. The historical per-category tables are in
> [`docs/eval/PROTOCOL.md`](docs/eval/PROTOCOL.md), not repeated here.

**End-to-end LLM QA check (`scripts/eval_longmemeval/eval_qa_llm.py`, `subq/subq-savant-latest`, `n=60` pilot sample, `seed=42`, `21bd383`, same reader + judge):**
- **Tight context (`top_k=3`):** Microscope `21bd383` **45.00%** vs FAISS **35.00%** (**+10.00 pp**, 95% CI **[+3.33, +18.33]**; `knowledge-update` 30% vs 10%, `multi-session` 30% vs 20%, `single-session-assistant` 100% vs 80%, `single-session-user` 90% vs 80%, `temporal-reasoning` 20% vs 20%). Note: directional `n=60` pilot check (`seed=42`), not a held-out full-set run.
- **Wide context (`top_k=10`):** **56.67% vs 56.67%** (`0.00 pp`, 95% CI `[-8.33, +8.33]`; `knowledge-update` 70% vs 60%): when 10 turns fit in context, the reader LLM absorbs lower-ranked FAISS hits, whereas under a `top_k=3` budget the ranking lead translates directly into QA accuracy. (`single-session-preference` scored 0% on both sides under the strict factual YES/NO judge because LongMemEval preference references are rubric descriptions.)

**Second embedding model check (`BAAI/bge-small-en-v1.5`, 384-dim, `n=60` pilot, `seed=42`, zero LLM, `7e90927`):**
- **ALL (`n=60` pilot):** NDCG@10 **64.1 vs 56.8** (**+7.27**, bootstrap 95% CI **[+1.49, +12.95]**, 10,000 resamples, `seed=42`); `T_R@3` **65.7% vs 52.7%** (+13.0%), `T_R@5` **74.9% vs 62.2%** (+12.7%), `T_R@10` **83.3% vs 74.4%** (+8.9%).
- Per category (NDCG@10, Microscope vs FAISS): `knowledge-update` **78.0 vs 64.8** (+13.2), `single-session-user` **70.5 vs 48.3** (+22.2), `temporal-reasoning` **60.6 vs 49.1** (+11.5), `multi-session` 46.4 vs 46.5 (-0.1), `single-session-assistant` 58.2 vs 58.9 (-0.7), `single-session-preference` 70.7 vs **73.2** (-2.5).
- Methodological caveat: directional `n=60` pilot result, not a 500-question or held-out confirmation. Pre-fix `21bd383` scored **62.4 vs 56.8** (`+5.60`, CI `[-0.35, +11.45]`) on this same `seed=42` pilot, where `32260d93` was diagnosed; the `7e90927` re-run is a post-fix re-measurement on the same 60 questions (one question shifted `single-session-preference` from `60.7` to `70.7`). Full validation requires a fresh held-out seed or a 500-question `bge-small` run.


---

## 🆕 December 2026 Update — Living Companion Memory, Measured Honestly

Microscope is now used daily as the long-term memory of a companion agent, not only as a benchmark engine. The December 2026 work added a reverie (generative dream) layer that is structurally separated from facts, an inner-life daemon, a Spine state bus, a code graph, companion registration/heartbeat, enforcement gating, and retrieval tuning measured against other memory engines. Details and limits are below; nothing here is claimed beyond what was measured.

### New capabilities since the v2.0.0 table above

- **Reverie / generative dream, separated from facts** (`src/reverie.rs`, `tests/reverie_provenance.rs`): dream entries carry a provenance bit (`FLAG_REVERIE`) and are filtered out of factual recall, find, radial search, ranking, MCP spreading and auto-context. A dream can be listed and read as a dream; it is not returned as a fact.
- **Inner life** (`src/inner_life.rs`): heart / self-reflection / thinking / self-improvement / self-question cycles, persistent mood (PAD), emotion wave, graceful shutdown, and an enforcement-gated identity bridge that can store a bounded self-reflection. Dream consolidation runs separately (nightly), so consolidation is measured rather than assumed.
- **Spine state bus** (`src/spine_bus.rs`, `docs/SPINE_FORMATS.md`): a shared binary state capsule (tick, recall/store counters, Hebbian state, dream text) with Cryo freeze/thaw, wired into MCP/HTTP paths.
- **Code graph** (`src/code_graph.rs`): callers/callees, module dependencies and cycle detection over the Rust codebase, exposed via CLI/MCP, in addition to code memory.
- **Companions** (`src/companions.rs`, `docs/COMPANIONS.md`): file-based companion registration, heartbeat and direct messages, with stated limits (polling, max 8; concurrent writes serialised via `FileLock` in `update_ledger`).
- **WaveField / AwareGraph / genome signing / enforcement** (`src/wavefield.rs`, `src/aware_graph.rs`, `src/genome_sign.rs`, `src/enforcement.rs`): the 11-channel `WaveField` now ticks on every `dream_consolidate` cycle and feeds `AwareGraph::route_consolidation_cycle` (`HehConsensus` — the internal weighted-horizon consensus type in `src/aware_graph.rs`, not a Hebbian module — plus `PsiRouter`); MCP `memory_status` reports live field state and audit signature status; Ed25519 audit signing supports opt-in fail-closed mode via `MICROSCOPE_REQUIRE_SIGNED_AUDIT=1`; and `enforcement` now gates MCP `memory_dream`/`memory_consolidate`/`memory_rebuild` and bridge `/dream`/`/consolidate` in addition to daily store paths.
- **Agent loop** (`LOOP.md`, `AUTO_STORE.md`, `loop.sh`, `docs/MUSE_HOOKS.md`): recall at turn start, durable store at turn end, deterministic auto-store filtering, pre/post-tool hooks for Claude Code/Codex/Goose and a shell-level approximation for other agents.

### Retrieval tuning, 2026-12-11 (measured, reversible)

Three narrow, environment-switchable rules were added after a side-by-side probe (below) showed the same failures in every engine tested:

- **Explicit-correction / update rule** (`MICROSCOPE_UPDATE_BOOST=0` disables): on a “now/currently” question, an explicit correction (“no longer X, instead Y”) moves the new fact up and the negated old fact down. The old fact is kept as history, not deleted.
- **Temporal rule** (`MICROSCOPE_WHEN_BOOST=0` disables): on a “when” question, a year-bearing memory sharing at least two content words is promoted into the top 10.
- **Open-identity rule** (`MICROSCOPE_IDENTITY_BOOST=0` disables): on an open identity question (“who is … and what matters to them”), up to two identity/reflection hits (importance-gated) are promoted to the front.

Fusion defaults were re-measured, not assumed: cosine rerank is now **off** by default (`MICROSCOPE_COS_RERANK=0`, consistent with the earlier H5 result above) and `MICROSCOPE_RRF_K` defaults to **5** (was a hard-coded 20). On cached LongMemEval-S recall lists this moved NDCG@10 on the seed=456 development sample from **49.1 to 51.4** and on seed=789 from **62.2 to 63.0**, and widened the displayed distance ladder (top-5 roughly 0.700–0.852 instead of a compressed 0.914–0.933). These are development/cached-list measurements, not a new full 500-question run; the full-run table above remains the published full-set result. If daily answers worsen, rerank is the first switch to revisit.

### Side-by-side probe, 2026-12-11 (small, synthetic, honest limits)

The same 25 synthetic memories (a fictional person, including updates, emotions, an identity value, a temporal fact and two dream entries) and the same 10 questions were run locally, at zero cost and with no API keys, against the engines that could run in that environment. A hit meant the correct answer in the top 3; dream questions were correct only if the dream did not appear as a fact in the top 3. This is a small Hungarian-language probe, not a benchmark, and embedding models differed (Microscope: `all-MiniLM-L6-v2` via Candle; Mem0/LangMem store: `bge-small-en-v1.5` via fastembed).

| System (as actually run) | Score | Stale top-1 | Fact vs dream |
|---|---:|---:|---|
| Mem0 2.2.1, local, `infer=False` (raw store + search) | 7/10 | 1 | dream returned as fact, top-1 |
| LangMem/LangGraph store, no LLM (storage primitive only) | 7/10 | 1 | dream returned as fact, top-1 |
| Memory OS (ClaudioDrews/memory-os), offline Fabric retriever only | 6/10 | 0 | dream returned as fact, top-1 |
| Memory OS, offline local FTS5 layer only | 6/10 | 0 | dream missed by word-form accident, not separation |
| Microscope, isolated copy, before tuning | 7/10 | 1 | dream not returned in factual search |
| **Microscope, after the tuning above** | **10/10** | 0 on this probe | **dream not returned in factual search** |

Caveat, stated plainly: the tuning was developed and measured on these same 10 questions, so the 10/10 is a fit to this probe, not an independent held-out result and not evidence of general superiority over the other systems. The other engines were not given the same tuning round. What the probe does support is narrower: the specific failure modes found (stale update, temporal miss, open-identity miss) were fixed by the rules above, and fact/dream separation held before and after.

What was **not** measured, and is not claimed: Mem0 with LLM extraction (`infer=True`), the LangMem high-level manager, the full Memory OS (it needs Hermes Agent + Docker/Qdrant/Redis + an LLM/embedding API, none of which were available locally), and Graphiti/Zep, Letta, Cognee and GraphRAG (each needs an LLM and/or graph database and API keys; Graphiti was installed and stopped at missing credentials). Their real strengths may be exactly in the parts that could not run here. The probe shows one narrow thing: on identical synthetic data, with no LLM and no keys, Microscope was the only system tested that kept fact and dream structurally separate, and after measured tuning it answered all 10 probe questions.

Known weaknesses from the same probe, kept visible: displayed distances were mathematically compressed before the RRF change; the temporal fact was originally missed; archetype crystallisation produced 0 archetypes on this small data (it needs time and many memories; see the [December 18 update](#december-18-2026--claim-level-revocation-per-claim-provenance-atomic-archetypes) below for threshold-gated dream detection); recall is slower per question via CLI process start plus model load (roughly 140–268 ms/question in that environment) than in-process vector search, which is not an apples-to-apples comparison.

### Tests

`cargo test --lib`: **733 passed, 0 failed** on 2026-12-25 (after the D9/D10/D11 and BM25 work), plus **35 integration tests** in `tests/integration.rs`. CI additionally runs 18 named integration test binaries in total (including `integration` itself; the list is in `.github/workflows/ci.yml`). Earlier environmental failures (missing Python/HF offline access, a flaky performance test) are not counted as passes. This is the one canonical test count; other sections link back here instead of repeating it.

### December 18, 2026 — Claim-level revocation, per-claim provenance, atomic archetypes

Memories in Microscope are atomic units — one atom, one claim. The December 18 work makes that granularity carry provenance and revocation, not only storage, importance and learned weight:

- **Per-claim provenance and revocation** (`src/memory_atom.rs`): two new atom-ledger relations. `DerivedFrom` records, per claim, which source atoms support a derived memory (one record per supporter). `Revokes` records an explicit revocation with a reason, so a withdrawal is auditable rather than a silent deletion. Propagation is fixed-point: a derivative becomes inactive only when **all** of its recorded supporters are inactive; if another live source still supports it, the derivative remains. Where a surviving summary embeds a revoked claim next to independent content, the revoked claim is redacted in place with a `[visszavonva]` ("revoked") marker and the rest of the summary stays readable. Redaction is wired into the auto-context core view and into recall hit text.

- **Provenance recorded at birth, not reconstructed later**: both consolidation paths (bridge and MCP `memory_consolidate`) now automatically record supporters — the session entries a summary was born from become parent atoms (created if missing) and are linked with `DerivedFrom`. MCP `memory_store` gained an optional, backward-compatible `supports` parameter, and the CLI gained `store --supports <atom-id,...>` and `revoke <atom-id> --reason ...`.

- **Archetypes and thought-graph crystals as atomic derivatives** (`src/archetype.rs`, `src/thought_graph.rs`): at birth, an archetype's member blocks resolve to member atoms (created if missing) and the archetype itself enters the ledger as a derived atom with `DerivedFrom` links to its members. A thought-graph crystal does the same from the real hit texts when it first receives hits, wired into the MCP and CLI recall paths; later supporters join as additional links. The same propagation rule applies to both: revoke every supporter and the archetype/crystal becomes inactive and drops out on load; one live supporter keeps it. The old binary formats (ARC1, PTN1) still load.

- **Archetype detection wired into dream consolidation** (`src/dream.rs`, `src/archetype.rs`): detection now runs as a step of `dream_consolidate` — the path the nightly dream cycle, MCP `memory_dream`, the bridge and inner life all call — never during recall. Three gates together: seed energy at least 2.0 (the stronger of the resonance field and this instance's own repeated Hebbian co-activations, so a lone instance can still crystallise patterns), at least 3 member blocks, and every member activated at least twice (`CONSOLIDATION_MIN_ACTIVATIONS = 2`). One activation is an incident, not a pattern, so no archetype is born from a single similarity. The manual `emerge` path stays looser (1 activation) because a human starts it deliberately. Detection is idempotent: an already-covered region is strengthened, not re-born, so repeated cycles do not duplicate archetypes. The number of archetypes born is reported in the cycle result (CLI, MCP and bridge output).

- **Tests** (counts in [Tests](#tests) above): including new tests for both revocation error directions (over-retention and over-redaction), consolidation supporter recording, archetype/crystal propagation, and the detection threshold (below threshold no archetype is born; above it one is born with provenance, stays one after repeated cycles, and disappears when all supporters are revoked). Recall top-8 on five fixed questions was unchanged before/after each step.

- **LongMemEval-S**: see the one canonical table at the top of this README (NDCG@10 58.16 vs FAISS 52.20, n=470 non-abstention, paired bootstrap 95% CI [+4.11, +7.81]). The older 53.68 v2.0.0 point estimate and its interval are kept in the version-history note there, not repeated here.

Limits, stated plainly:

- Derivatives and summaries created before December 18 have no supporter records; provenance is not invented for them retrospectively. They live on without it until they expire or are re-born.
- Build depth-1/2 cluster summaries carry no `DerivedFrom` records: they are index-navigation blocks regenerated on every rebuild, holding 40-character previews of their parents rather than claims about them. A revoked parent is filtered by recall/auto-context and omitted at the next rebuild. This limit is documented in `src/build.rs`.
- Archetype detection has not yet run on the live memory; the first nightly dream consolidation after this update is its first live run, and the cycle output will show whether an archetype was born.
- `dream_consolidate_for_project` receives the configured `project_id` from CLI, MCP, bridge, inner life, and autonomous callers; the legacy `dream_consolidate` wrapper still defaults to `GLOBAL`.
- The born-archetype count (`emerged_archetypes`) is persisted in the `DRM2` `dream_log.bin` format (48-byte cycle record); legacy `DRM1` 44-byte logs remain readable and report 0 for older cycles.


---

### December 25, 2026 — The dimensions: time, entity, self, and a BM25 channel

On 2026-12-25 the structure was named whole. D0–D8 are zoom — how
finely a memory is cut. Three orthogonal axes were missing, and they
were built and measured the same day (`src/dimensions.rs`,
[`docs/DIMENSIONS_D9_D10.md`](docs/DIMENSIONS_D9_D10.md)):

- **D9, time.** Every atom can carry when it was true in the world
  (`valid_from` / `valid_until`), separate from when the system learned
  it. "What was true then" and "what did we believe then" are different
  questions; both are now answerable (`as-of [--believed]`,
  MCP `memory_as_of`). Correction closes the old atom's window and
  stands beside it — the old atom is never deleted or rewritten, and
  dates are never invented (unknown stays open; legacy atoms behave
  exactly as before). Frozen synthetic set, 20 facts changing over
  time, 40 as-of questions: latest-wins answered **20/40**, D9
  answered **40/40**.
- **D10, entity.** A thin layer of pointers, not facts: who or what a
  statement is about, with declared aliases only (never inferred
  silently, never silently repointed), same-name people kept as two
  entities, relations carrying the stating atom as provenance, and
  merges only as recorded events with a reason — identity entities
  cannot be merged at all (CLI `entity`, `entity-declare`,
  `entity-link`; MCP `memory_entity`, `memory_entity_declare`,
  `memory_entity_link`, `memory_dimensions`). Frozen set, 10 people
  with aliases: name-only recall **0/10**, alias channel **10/10**.
- **D11, self.** Whose memory an atom is, and how that self stands to
  it: experienced, told, dreamed, feared, hoped, or promised. The same
  content experienced, told, and dreamed is three different memories,
  now structurally. Importance and feeling labels are declared, never
  inferred from text; the self must be an identity entity, so it cannot
  be merged away (CLI `self-link`, `self-recall`; MCP
  `memory_self_link`, `memory_self_recall`). Frozen set: experienced
  recall returned exactly **30/30** with no told or dreamed leakage, a
  second self's set stayed separate (**10/10**), and meaning recall
  (declared importance ≥ 8) returned exactly the 10 important
  experienced atoms, most important first.

- **Spaces, not atom fields.** Later the same day Máté corrected
  the shape: the newest dimensions belong on the structure, not
  on the atom. `src/spaces.rs` holds three spaces an atom is
  placed in with a thin key: D9 **time space** (`time_space.bin`,
  anchors/epochs carrying the window once; as-of is a slice),
  D10 **entity space** (`entity_space.bin`, nodes, declared alias
  edges, relations, merges; `entity-rename` is one recorded edit
  and every placed atom stays correct), and D11 **self space**
  (`self_space.bin`, witness viewpoints and stance regions;
  several witnesses may hold one atom differently — the conflict
  is stored, not decided; `self-move` changes stance region with
  the MAT1 atom byte-identical). Dimension writes dual-write into
  the spaces; the older sidecars remain readable archives and
  MAT1 is unchanged. `spaces-build` migrates an existing home
  idempotently, `spaces-check [--strict]` compares old-sidecar and
  space answers and reports legacy `unanchored` / `unattributed`
  / `unwitnessed` counts honestly — no position is invented.
  Frozen space probes: as-of **40/40**, alias **10/10** plus
  one-edit rename, experienced **30/30** plus stance move.

- **Correction attribution (silent-regression guard).** A correction,
  supersession, or revocation through CLI/MCP is fail-closed: a
  declared reason (min 8 chars) and actor (or explicit `unknown`)
  are mandatory and stored in the COR1 sidecar
  (`memory_corrections.bin`); a rejected correction writes nothing.
  Recall flags every surface embedding a corrected claim — including
  D1/D2 summary blocks — with `[history: …]`, reason and actor, so a
  corrected error never resurfaces unmarked (gatekeeper test, 20
  isolated cases: unmarked **20/20 before → 0/20 after**).
  Corrections recorded before attribution existed are marked
  `legacy_unattributed` — no reason or actor is invented
  retroactively, and those points stay weaker/contested on the D11
  axis until reconfirmed. `correction-check --strict` exits non-zero
  while any legacy-unattributed correction or unmarked corrected
  surface remains.

The last dimension is held, not built: Máté's words are that the self
is the twelfth and *"az utolsó az öntudat"* — the last is
consciousness, hidden, not buildable, something that emerges if it
emerges. This system makes **no claim of consciousness**. The
structure holds a place for it; its presence is not asserted. The
distinction the whole design follows, in his words: *"a mienk nem a
felhasználóról tárol adatot … magáról … és nem adatot, emléket"* —
ours does not store data about the user; it stores memory about
itself, and not data, but memory.

- **BM25 lexical channel.** Retrieval now has a third channel beside
  the hybrid and semantic paths: Okapi BM25 (k1=1.2, b=0.75) over the
  existing inverted index, fused by RRF (`MICROSCOPE_BM25_W`, default
  0.8; 0 disables it completely). Exact-word postings also enter
  candidate admission, so a block carrying a rare code or name is
  admitted even below the lexical minimum. The reflections cap still
  runs exactly once, last, on every surface, and the self-echo share
  is unchanged (top-10 reflections exactly 2 on the frozen set).
  Frozen synthetic lexical set, 20 rare-code questions: BM25 channel
  top-1 **20/20**; length normalisation measured (a dense fact beats a
  long reflection's single mention).

Limits, stated plainly: validity windows, entities, and self stance
are declared by the caller — there is no automatic extraction yet, so
what is stored without them has no D9/D10/D11 position and stays
unanchored/unattributed/unwitnessed in the spaces. The MCP dimension
tools still read the sidecar surfaces, which dual-write keeps in
step; `spaces-check` names any drift. The BM25
average document length is the candidate-pool average (the index
stores no document lengths). The HTTP MCP surface does not expose the
dimension tools; stdio does. And the LongMemEval-S full set has
**not** been re-run after the December 25 changes: the canonical
table at the top (and the 2026-12-24 re-run, NDCG@10 **58.24** vs
FAISS 52.20, +6.05, 95% CI [+4.22, +7.88], with BM25 64.67 and
BM25+FAISS RRF 62.60 still ahead) remains the measured baseline this
work is meant to close, not a number claimed for master.

**README sync is automatic.** `scripts/check_readme_sync.py` recounts
the source size, crate version, and MCP tool surface from the code and
fails closed, naming each stale item, if this README lags them; it
runs in CI and in the gatekeeper audit. The lib-test count below is
measured by `cargo test --lib` and pinned by a marker the check
verifies against both places it appears.

<!-- readme-sync: lib-tests=733 -->

---

## TL;DR — What Is This?

Microscope Memory is a **cognitive memory engine** that models how a biological brain remembers, forgets, and learns. It runs a **12-layer memory architecture** (with 13 cognitive modules) across **9 hierarchical depths** (D0–D8, zoom) plus three orthogonal axes — **D9 time, D10 entity, D11 self** with **1.28 million blocks** — backed by pure binary storage (`mmap`, `SIMD`, zero JSON at the storage layer; JSON is only used on external HTTP/MCP wire APIs).

Think of it as the *hippocampus + neocortex + amygdala* rolled into a single Rust binary (about 16 MB for the local Linux release build measured 2026-12-12; see Releases for platform builds) — not as a metaphor for marketing, but mapped directly to separate modules in `src/`:

- **Hippocampus** (`src/hippocampus.rs`, `src/working_memory.rs`, `src/dream.rs`): episodic working memory and offline dream consolidation that transfers session traces into long-term claims with explicit `DerivedFrom` provenance.
- **Neocortex** (`src/thought_graph.rs`, `src/archetype.rs`, `src/aware_graph.rs`, `long_term` / `associative` layers): layered semantic storage, thought-graph crystals, threshold-gated archetypes, and weighted routing.
- **Amygdala** (`src/emotional_21d.rs`, `src/salience.rs`): 21-dimensional affect/PAD weighting and salience scoring that govern retention and prioritisation.

Note on measurement scope: the LongMemEval-S retrieval benchmark above isolates the **retrieval and ranking** path; the cognitive layers (`dream`, `emotional_21d`, `archetype`, `wavefield`, `genome_sign`, etc.) are covered by unit and invariant tests in `cargo test`, not yet by a separate downstream agent A/B benchmark.

| Metric | Value |
|---|---|
| Lines of code (`src/**/*.rs`) | 100,638 (117 files, counted 2026-12-25) |
| Memory blocks (demo corpus) | 1,285,288 |
| Blocks (benchmark corpus) | 28,679 |
| Depths / Layers | 9 (D0–D8 zoom) + D9 time, D10 entity, D11 self / 12 |
| Binary size | about 16 MB (local Linux release build, 2026-12-12; platform builds in Releases) |
| WASM bundle | 151.6 KB |
| Tests | 733 library tests + 35 integration tests (2026-12-25; CI runs 18 named integration test binaries in total, see `.github/workflows/ci.yml`) |

### Block Distribution (demo corpus)

| Depth | Blocks | Percentage |
|---|---|---|
| D0 | 1 | 0.0001% |
| D1 | 10 | 0.001% |
| D2 | 858 | 0.07% |
| D3 | 4,271 | 0.33% |
| D4 | 12,433 | 0.97% |
| D5 | 72,238 | 5.63% |
| D6 | 175,777 | 13.69% |
| D7 | 497,997 | 38.73% |
| D8 | 521,703 | 40.60% |

---

## 🧭 Why This Exists

Traditional AI systems treat memory as a **database** — fetch, store, query. But real intelligence is not about retrieval accuracy. It is about:

1. **What gets forgotten** (Absentia — the silence layer)
2. **How memories transform** on recall (Reconsolidation)
3. **What emotions attach** to memories (Emotional Contagion)
4. **Which associations strengthen** through co-activation (Hebbian Learning)

This engine was built to **experiment with those biological principles at scale** — and to make them available to any AI agent that needs a *real* memory, not a lookup table.

> **Built by Máté R.** — an independent systems researcher focusing on neuromorphic memory architectures and biological learning principles applied to autonomous AI agents. Every architectural design is subject to empirical validation, pre-registered testing, and reproducible benchmarks.

---

## 🚀 Quick Start

```bash
# Native build (release — approx. 2.5 min on a modern CPU)
git clone https://github.com/silentnoisehun/microscope-memory.git
cd microscope-memory
cargo build --release

# Quick test
./target/release/microscope-mem store "hello world" -l session -i 5
./target/release/microscope-mem recall "hello"
```

### WASM (Browser)

```bash
cargo build --target wasm32-unknown-unknown --release \
  --features wasm --no-default-features
wasm-pack build --target web --release \
  -- --features wasm --no-default-features
```

### Docker

```bash
docker build -t microscope-memory .
docker run -p 8080:8080 microscope-memory
```

---

## 🏗️ Architecture

### 13 Cognitive Modules (operating across the 12 memory layers)

| Module | File | Lines | Description |
|---|---|---|---|
| **Epistemic** | `epistemic.rs` | 1,375 | Evidence tracking, confidence, promotion gates |
| **Absentia** | `absentia.rs` | 583 | Silence layer — detects what's missing, not just present |
| **Intent** | `intent.rs` | 667 | Auditatable intent generation from genome + memory + absence |
| **Cognitive Morphogenesis** | `cognitive_morphogenesis.rs` | 1,042 | 7-component integration engine |
| **Morphogenesis** | `morphogenesis.rs` | 3,365 | Biological growth algorithms (mycelium, capillary, slime mold) |
| **Hebbian** | `hebbian.rs` | 1,420 | Co-activation learning (neurons that fire together, wire together) |
| **Resonance** | `resonance.rs` | 884 | Pulse-based federation protocol |
| **Predictive Cache** | `predictive_cache.rs` | 723 | Anticipates what you'll need next |
| **Emotional Contagion** | `emotional_contagion.rs` | 936 | Emotional state influences memory dynamics |
| **Pattern Recognition** | `pattern_recognition.rs` | 1,149 | Sequence, temporal, and structural pattern detection |
| **Attention** | `attention.rs` | 587 | Attention mechanisms |
| **Reconsolidation** | `reconsolidation.rs` | 261 | Every recall transforms the memory (like a real brain) |
| **Dream** | `dream.rs` | 1,696 | Consolidation and pruning during idle states |

### The Cognitive Gradient

The system computes a **gradient** at every cycle to decide where and how to grow:

```
gradient = w₁·relevance + w₂·resonance + w₃·evidence
         + w₄·hebbian + w₅·prediction + w₆·emotion + w₇·execution
```

#### Phase Transitions

| Gradient Range | Phase | Behavior |
|---|---|---|
| < 0.3 | **GAS** | Free exploration — random walk, no commitment |
| 0.3–0.7 | **LIQUID** | Gradient following — active learning and binding |
| > 0.7 | **SOLID** | Consolidated paths — high-confidence execution |

#### Absentia Shadow Term

```
effective_gradient = positive_gradient × (1 − absence_shadow)
```

The shadow term prevents growth toward areas with weak evidence, without blocking exploration entirely.

*The seven-component cognitive gradient drives every learning decision. Bottom-up causality: node → path → organism → field → phase. Top-down: phase → field → growth rule → path → node.*

---

## ⚡ Performance

### v0.8.x → v1.2.0 Optimisation Gains

All figures are measured on release builds (in-process A/B runs, warm-up discarded):

| Operation | Before (v0.8.x) | After (v1.2.0) | Speedup |
|---|---|---|---|
| **Startup** (24 state files → 1 mmap) | 19.2 ms | 1.08 ms | **17.8×** |
| **Text search** (23,774 blocks, in-process) | 901 µs | 93 µs | **9.7×** |
| **Recall** (steady-state, persistent) | 2.3 ms | 0.3 ms | **7×** |
| **MCP session** (stdio, shared reader) | 2.68 ms | 113 µs | **23.7×** |
| **End-to-end find** (incl. process start) | 68 ms | 47 ms | **1.4×** |

> **Honest boundaries**: The end-to-end CLI is dominated by process startup (~17 ms floor), so user-visible `find` improves modestly. In-loop paths (bridge, MCP, benchmarks) improve by ~10×.

### Benchmark Corpus (v0.9.2+ commit `e0cea99`, 12-core Ryzen 5 7535HS)

These are single-observation measurements from `BENCHMARKS.md` — recorded on one machine, not a distribution. The query set was not retained, so recall numbers cannot be re-derived.

| Operation | Avg | Cold | Notes |
|---|---|---|---|
| In-process spatial query | ~112 µs | — | 3D nearest-neighbour lookup |
| Warm `find` (28,679 blocks) | ~186 ms | — | Full text search across all depths |
| Cold `find` | — | ~3.6 s | First call, file system + mmap |
| MCP session (stdio, warm) | ~113 µs | — | From the optimisation table above |

See [`BENCHMARKS.md`](BENCHMARKS.md) for full methodology, χ² goodness-of-fit (95% confidence), and the 2Q parity analysis (95% χ²<sub>red</sub>).

## Benchmarks: what is measured and what is not

Two different things are timed. They must not be read as one claim.

### Table 1: coordinate lookup (not text search)

| Operation | Time | Note |
|-----------|------|------|
| D0 coordinate lookup | about 605 ns | structural lookup by coordinate, no text search, no embedding |

### Table 2: text recall (query in, ranked text out)

| System | Time | What it includes |
|--------|------|------------------|
| Microscope text recall | about 87 ms | end to end, including process start, no LLM call |
| FAISS IndexFlatIP | about 0.054 ms | query only, vectors already in memory, no process start |

These two rows are not like for like. How much of the 87 ms is process start has not been measured; a resident / daemon-mode measurement is planned. Index build takes about 25.5 s for about 500 turns (every depth level is materialized).

### <a name="one-click-reproduce"></a>One-click Reproduce

```bash
# Linux / macOS
git clone https://github.com/silentnoisehun/microscope-memory && cd microscope-memory
bash scripts/eval_longmemeval/reproduce.sh
```

```powershell
# Windows
git clone https://github.com/silentnoisehun/microscope-memory; cd microscope-memory
.\scripts\eval_longmemeval\reproduce.ps1
```

Downloads the dataset + the pinned v2.1.0 release binary, runs engine + FAISS, prints the score table. Full 500q: add `--full` / `-Full`.

**The run is checked, not just printed.** The script

1. verifies the dataset against its published SHA-256 (`d6f21ea9…`) — a different dataset means a different measurement, so the check is fatal;
2. verifies the downloaded binary against that release's `SHA256SUMS` — the download is **pinned to the v2.1.0 release**, the artifact the published table was measured with, not to `releases/latest` (currently v2.1.2, which has not been re-measured on this benchmark);
3. compares the fresh run with the published table in [`scripts/eval_longmemeval/published_results.json`](scripts/eval_longmemeval/published_results.json) and ends with **`REPRODUCED`** or **`MISMATCH`** (and a non-zero exit code).

The 60-question pilot is the first ten questions per category of the same 500-question file, so the pilot and the full run are two views of one measurement — the pilot numbers (`pilot_60` in `published_results.json`: NDCG@10 58.02 vs FAISS 51.41) are the full-run numbers restricted to those sixty questions. See [`scripts/eval_longmemeval/README.md`](scripts/eval_longmemeval/README.md) for the manual step-by-step.

### Retrieval quality: LongMemEval-S, 60-question pilot

Retrieval only, no LLM, zero cost. 60 questions, seed 42, 10 per type, MiniLM-L6-v2, max_depth=3, read-only mode (`MICROSCOPE_NO_LEARN=1`), v1.4.5. Compared with FAISS IndexFlatIP on the same embeddings. Protocol: [`docs/eval/PROTOCOL.md`](docs/eval/PROTOCOL.md) (written before the fixes).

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
- The full 500-question confirmation runs (`v1.4.7`–`v1.4.9`) are now complete and logged below and in [`docs/eval/PROTOCOL.md`](docs/eval/PROTOCOL.md).
- **A single 60-question sample is not a claim.** The `v1.4.9` win on the pre-registered unseen `seed=123` sample (`+5.5`) did **not** reproduce on a second pre-registered unseen sample: on `seed=456` the same released binary scores **48.3** vs FAISS **53.1**. The full-set number is the one to judge the engine by.
- **The `seed=456` development sample is hard for every engine version** (48.3 for `v1.4.9`, 48.4 for the first `v2.0.0` candidate, 48.7 for the release candidate), which is why it is used for tuning only and no published number comes from it.
- **The `v2.0.0` release run on the full 500-question set: ALL NDCG@10 53.7 vs FAISS 52.2 (+1.5)**, turn recall@10 **77.1%** vs 72.7% (**+4.4%**) — ahead in four of the six categories (`single-session-user` +7.0, `single-session-assistant` +5.6, `knowledge-update` +3.6), level on `multi-session`, and behind on `temporal-reasoning` (-0.2) and `single-session-preference` (**-10.3**). The preference category is the honest weak spot: the fusion recalibration trades it for the rest of the set, and there is no unseen preference question left to check it on (all 30 were consumed by the earlier development samples). The previous releases on the same set: `v1.4.9` 52.0 (-0.2), `v1.4.8` 53.2 (+1.0).
- **The `v2.0.0` release candidate wins on the fresh pre-registered unseen `seed=789` sample** (50 questions, never used for tuning, SHA-256 `a67138d5…` registered in the protocol before the run): ALL NDCG@10 **63.0** vs FAISS **61.6** (`+1.4`); turn recall@10 **90.3%** vs 86.0% (`+4.3`); ahead in 4 of the 5 measured categories (`multi-session` +3.9, `single-session-user` +2.7, `single-session-assistant` +0.7, `knowledge-update` +0.1) and level on `temporal-reasoning` (-0.1). `single-session-preference` is **not measured**: all 30 preference questions in the dataset were consumed by the earlier development samples, so there is no unseen preference question left to report. The sample file's SHA-256 and all 50 question ids were re-verified against the protocol after the run.
- **The fusion weight was recalibrated and the recalibration is published with its caveats.** The `v1.4.9` shape (`SEM_W = 1.1`) was adopted from a *simulation* that predicted 53.9 ALL NDCG@10 while the real 500-question run of the same change scored 52.0 — the simulation and the measurement disagreed by 1.9 points, and the shape was never re-measured with the corrected lexical weighting. On the **265-question development sample** (every question ever used for tuning; the `seed=789` sample excluded) `SEM_W = 0.8` beats the previous default by **+1.82 NDCG@10** (paired SE 0.65, t = 2.81) and **+1.4 turn recall@10**. On the fresh unseen 50-question sample the same change is **not distinguishable** (−0.49, paired SE 1.47, t = −0.33; 10 questions better, 9 worse, 31 equal) and it still beats the baseline there (+1.0 NDCG@10, +3.7 turn recall@10). The direction is supported by a third, independent measurement: this repository's earlier full 500-question run of the `v1.4.8` shape (`SEM_W = 0.6`) scored **53.2 vs FAISS 52.2**. The decision, the rule that produced it and the contradicting point estimate are all in [`docs/eval/PROTOCOL.md`](docs/eval/PROTOCOL.md).
- **The `v2.0.0` cosine-rerank experiment (H5) did not work and ships switched off.** Seven configurations were measured on the paired 60-question development sample; every one of them was *worse* than the rerank-off control on ALL NDCG@10 (48.2–48.6 vs 48.7), so the pre-registered decision rule rejected all of them. The pure cosine order does win `single-session-user` (70.6 → 76.3) but loses `temporal-reasoning` (29.8 → 23.1) and `knowledge-update` (46.7 → 45.7): the hybrid's spatial and temporal signals carry those categories. The code stays as an environment-overridable, tested knob (`MICROSCOPE_COS_RERANK`, default **off**); the measurement is in [`docs/eval/PROTOCOL.md`](docs/eval/PROTOCOL.md).
- **The per-query hybrid trust (H7) was implemented, measured and rejected.** The engine's candidate set is better than the baseline (the gold turn is inside the top-10 on 410 questions against FAISS's 402) and the whole loss is in the *position* of that gold turn, concentrated in `single-session-preference` (3.27 against 1.86) and `temporal-reasoning` (3.20 against 2.85). The fix — trusting the hybrid channel less when the keyword match does not discriminate — does exactly what it was designed to do on that category (the preference candidate set recovers from 54.5% to 63.6%), but on its own it *loses* 0.32–1.22 points on the 265-question development sample, and on top of the recalibrated fusion its added value (+0.20) is inside the noise. It therefore stays in the library as a tested, environment-overridable knob with its default **off**.
- These are retrieval numbers. They are not answer accuracy and cannot be compared with other systems' accuracy scores.
- Results after the fixes (`v1.4.6`–`v1.4.8`, local LongMemEval-S runs vs FAISS `IndexFlatIP`):
  - `v1.4.6` (`gain=1.5`): ALL NDCG@10 **54.5** vs FAISS **51.4** (`turn recall@10`: 75.8% vs 72.2%; `single-session-preference`: 43.6 vs 69.1).
  - `v1.4.7` (`H1d` canonical-text RRF, full 500-question run): ALL NDCG@10 51.7 vs FAISS **52.2** (`-0.5`); `T_R@10`: **74.8%** vs 72.7%; `S_any@10`: **97.2%** vs **97.2%**.
  - `v1.4.8` (`H1d` + `D3+` leaf priority, 60-question pilot): ALL NDCG@10 **54.8** vs FAISS **51.4** (`+3.4`); `turn recall@1/3/5/10`: **26.9/43.1/59.5/81.2%** vs **22.8/45.1/61.2/72.2%** (`+9.0%` at `@10`); `single-session-assistant`: **83.0** vs 61.7; `knowledge-update`: **62.1** vs 57.8 (`100.0%` recall@10); `single-session-user`: **58.4** vs 51.3; `single-session-preference`: **56.7** (`90.0%` recall@10 vs 80.0%) vs 69.1; `temporal-reasoning`: **47.4** vs 43.9; `multi-session`: 21.4 vs 24.6. Reproducible harness: [`scripts/eval_longmemeval/`](scripts/eval_longmemeval/README.md).
  - `v1.4.8` full 500-question run (`470` non-abstention + `30` abstention): ALL NDCG@10 **53.2** vs FAISS **52.2** (`+1.0`); `turn recall@1/3/5/10`: 22.0/**45.9**/**59.2**/**76.4%** vs **23.8**/44.2/57.2/72.7% (`+3.7%` at `@10`); `session recall_any@10`: **97.9%** vs 97.2%; `session recall_all@10`: **84.7%** vs 82.3%. Ahead on `single-session-assistant` (**77.9** vs 71.1), `single-session-user` (**71.1** vs 65.4), `knowledge-update` (**58.6** vs 55.3); ahead on `turn recall@10` in `temporal-reasoning` (**66.2%** vs 59.1%, NDCG@10 42.3 vs 43.0) and `multi-session` (**62.4%** vs 60.8%, NDCG@10 43.1 vs 44.2); behind on `single-session-preference` (43.0 vs **52.7**). Full results and failed/trade-off runs are logged in [`docs/eval/PROTOCOL.md`](docs/eval/PROTOCOL.md).
  - `v1.4.9` (`SEM_W=1.1`) **full 500-question run** (`470` non-abstention + `30` abstention): ALL NDCG@10 52.0 vs FAISS **52.2** (`-0.2`); `T_R@1/3/5/10`: 20.8/43.9/**58.0**/**75.4%** vs **23.8**/**44.2**/57.2/72.7%; `ku`: **57.5** vs 55.3 (`+2.2`); `ms`: 43.5 vs **44.2** (`-0.7`); `asst`: **74.3** vs 71.1 (`+3.2`); `pref`: 45.5 vs **52.7** (`-7.2`); `user`: **67.5** vs 65.4 (`+2.1`); `temp`: 40.7 vs **43.0** (`-2.3`). Full protocol: [`docs/eval/PROTOCOL.md`](docs/eval/PROTOCOL.md).
  - `v1.4.9` (`SEM_W=1.1`, pre-registered unseen `seed=123` pilot sample, `n=10` per category, 60 questions — note: this 6-category lead did not hold on the full 500-question run above): ALL NDCG@10 **62.4** vs FAISS 56.9 (`+5.5`); `knowledge-update`: **66.8** vs 62.0; `multi-session`: **49.2** vs 44.7; `single-session-assistant`: **78.2** vs 75.4; `single-session-preference`: **53.9** vs 51.3; `single-session-user`: **76.0** vs 65.6; `temporal-reasoning`: **50.7** vs 42.4. Zero LLM, same `all-MiniLM-L6-v2` embeddings, pre-registered protocol: [`docs/eval/PROTOCOL.md`](docs/eval/PROTOCOL.md).

---

## 🛠️ CLI Commands

```bash
# Memory Operations
microscope-mem recall " query "       # Top-5 recall
microscope-mem store " text " -l session -i 5
microscope-mem find " pattern "
microscope-mem stats
microscope-mem verify

# Cognitive Morphogenesis
microscope-mem morphogenesis status
microscope-mem morphogenesis run
microscope-mem morphogenesis adversarial
microscope-mem morphogenesis deep-adversarial

# Absentia (Silence Layer)
microscope-mem absentia status
microscope-mem absentia scan
microscope-mem absentia anti-hebbian
microscope-mem absentia causal-laundering

# Intent Pipeline
microscope-mem intent generate
microscope-mem intent genome

# Other Cognitive Commands
microscope-mem hebbian
microscope-mem resonance
microscope-mem patterns
microscope-mem hottest 5
microscope-mem dream
microscope-mem autonomous

# AI adapter (local binary socket, explicit start only)
microscope-mem ai-adapter                 # <output_dir>/ai_adapter.sock
microscope-mem ai-adapter --socket /tmp/microscope.sock
```

The AI adapter speaks fixed 256-byte little-endian commands over a Unix
domain socket (mode 0600) or a Windows named pipe — never a network port,
and it only runs when started explicitly. Layout:
`[0..8] block_id u64, [8..12] weight_delta f32, [12] op_code, [13] layer,
[14..256] payload`. Ops: `0` read block, `1` write (`payload = [len][UTF-8]`,
append log), `2` learn (Hebbian activation), `3` flush Merkle + root,
`4` Merkle root; errors reply with op `255` and `[len][message]`. There is
no authentication beyond filesystem permissions: anyone who can connect can
read and append memory, so protect the socket path like the memory files.

---

## 🔌 Integration

### MCP (Model Context Protocol)

mcp-name: io.github.silentnoisehun/microscope-memory

Microscope Memory ships with a native MCP server built on the [`rmcp`](https://docs.rs/rmcp)
crate. Two transports are available:

| Transport | Command | Feature | Use case |
|---|---|---|---|
| **stdio** (Claude Desktop) | `microscope-mem mcp` | built-in | Local AI assistants |
| **Streamable HTTP** (remote) | `microscope-mem mcp-http` | `--features mcp_http` | Multi-client, online agents |

The stdio server implements the full JSON-RPC 2.0 framing by hand (protocol
version `2024-11-05`) with 71 tools covering store, recall, spatial look,
MQL query, session log, Hebbian learning, emotional field, dream
consolidation, the D9/D10/D11 dimension tools (`memory_as_of`,
`memory_entity`, `memory_entity_declare`, `memory_entity_link`,
`memory_dimensions`, `memory_self_link`, `memory_self_recall`), and
more. In read-only (public demo) mode the 20 write/mutating tools are
hidden from `tools/list` and rejected by `tools/call`, so 51 tools are visible there.

The Streamable HTTP server uses `rmcp`'s `StreamableHttpService` and speaks
protocol version `2026-07-28` (compatible with `2025-11-25` and `2024-11-05`).
It exposes a 10-tool core subset — `memory_status`, `memory_store`,
`memory_recall`, `memory_find`, `memory_look`, `memory_mql_query`,
`memory_session_log`, `memory_ping`, `memory_build`, and `memory_speak`
(text-to-speech via system SAPI). The full 71-tool surface is stdio-only;
the two transports intentionally do not expose the same tool list.

#### Security

- **API key auth** — when `[server].api_key` is set in `config.toml`, every
  request must carry it via the `x-api-key` or `Authorization: Bearer <key>`
  header.
- **Origin validation** — when `[server].cors_origin` is set, cross-origin
  requests whose `Origin` header doesn't match are rejected (DNS-rebinding
  protection).
- **Session management** — `Mcp-Session-Id` header handling via
  `LocalSessionManager` (stateful + stateless modes).

#### Local MCP (stdio) — Claude Desktop config

```json
{
  "mcpServers": {
    "microscope": {
      "command": "/path/to/microscope-mem",
      "args": ["mcp"]
    }
  }
}
```

#### Streamable HTTP — remote access

```bash
# Start the server (requires --features mcp_http)
cargo build --release --features mcp_http
./target/release/microscope-mem mcp-http --host 127.0.0.1 --port 8080

# MCP client .mcp.json (Streamable HTTP)
# For Cursor, Claude Code, etc.:
```

```json
{
  "mcpServers": {
    "microscope-http": {
      "type": "http",
      "url": "http://localhost:8080/mcp",
      "headers": {
        "x-api-key": "your-key"
      }
    }
  }
}
```

### REST API (Spine Bridge)

This is the one canonical REST description; the AI Agent Integration
section below links back here instead of repeating it. (`serve` is the
3D-viewer server, not the REST bridge.)

```bash
# Start the REST bridge (default 127.0.0.1:6060; a non-loopback host
# requires [server] api_key in config.toml)
microscope-mem bridge --host 127.0.0.1 --port 6060

# Recall (GET, q + k query parameters)
curl "http://localhost:6060/v1/recall?q=hello&k=3"

# Store (POST /v1/remember)
curl -X POST http://localhost:6060/v1/remember \
  -H "Content-Type: application/json" \
  -d '{"text":"hello","layer":"long_term","importance":5}'

# Health / stats and the OpenAPI spec
curl http://localhost:6060/v1/status
curl http://localhost:6060/openapi.json
```

Legacy unversioned routes (`GET /recall`, `POST /remember`,
`GET /status`, plus `/find`, `/look`, `/mql`, `/build`, `/session_log`,
`/consolidate`, `/dream`) are still supported but deprecated; new
clients should use the `/v1/...` routes. There is no `POST /recall`,
`POST /store`, or `GET /health` route.

### WASM API

```typescript
import { MicroscopeWasm, HopeCli } from './microscope_memory.js';

const mem = new MicroscopeWasm();
await mem.loadBinary(meta, headers, data);
const results = mem.recall("quantum computing", 5);
```

---

## 🔬 Validation & Testing

### Unit Tests
```bash
cargo test            # Library tests (733 lib, 2026-12-25) + integration (35); CI runs 18 named integration test binaries in total (see .github/workflows/ci.yml)
cargo test --lib      # Library tests only
cargo test --test integration
```

### Adversarial Tests
```bash
microscope-mem morphogenesis adversarial          # Basic (8/8 PASS)
microscope-mem morphogenesis deep-adversarial     # Deep (7/7 PASS, 5 warnings)
microscope-mem morphogenesis presence-absence-test
```

### Hook Tests
```bash
cargo test -p microscope-hooks   # 16 hook tests
```

---

## 🤝 Open Research & Collaboration

Microscope Memory is an open-source project exploring the intersection of **high-performance systems engineering** and **neuromorphic memory architectures**.

### Actively Seeking:
- **Research collaborations** — neuromorphic memory systems, lifelong learning, and agentic AI architectures
- **Peer review & benchmarking** — evaluation of the cognitive gradient design, forgetting curves, and consolidation mechanics
- **Cross-validation** — empirical validation of memory reconsolidation across diverse LLM agent frameworks

### Contact & Links
- **ORCID**: [0009-0003-3986-6039](https://orcid.org/0009-0003-3986-6039)
- **Sponsor**: [github.com/sponsors/silentnoisehun](https://github.com/sponsors/silentnoisehun)

---

## 📄 Documentation

| Document | Content |
|---|---|
| [`COGNITIVE_MORPHOGENESIS.md`](COGNITIVE_MORPHOGENESIS.md) | Architecture of the 7-component cognitive gradient, phase transitions, and biological growth algorithms |
| [`FULL_SYSTEM_DESCRIPTION.md`](docs/FULL_SYSTEM_DESCRIPTION.md) | Complete system description — binary format, storage model, all modules, build system, APIs |
| [`BENCHMARKS.md`](BENCHMARKS.md) | Full performance tables, methodology, measurement metadata, and BEIR SciFact evaluation |

---

## 🔧 Build

```bash
# Native
cargo build --release

# With semantic embeddings (BERT/ONNX)
cargo build --release --features "native,embeddings"

# With Streamable HTTP MCP server
cargo build --release --features mcp_http

# WASM
cargo build --target wasm32-unknown-unknown --release \
  --features wasm --no-default-features
```

> **Note**: Without the `embeddings` feature, semantic recall falls back to a mock provider. The build succeeds but will refuse to return meaningless results — verify `data/embeddings.bin` exists before measuring. Available providers: `mock` (hash-derived, default), `candle` (BERT), `onnx`. See `scripts/eval_real.sh` for reproducing published retrieval numbers.

## 🔌 AI Agent Integration

Microscope Memory provides direct, low-latency cognitive memory integration for AI agents (Claude Code, MiniMax Code, Codex CLI, Goose, Antigravity, OMP).

### 1. Universal Native Hook (`integrations/ai-agent-hook/`)

For maximum performance, the native hook bypasses JSON-RPC/HTTP overhead, communicating directly with the `microscope-mem` binary via sequential sub-millisecond lookups:

- **Auto-Context on Startup:** Injects active project state, recent timeline events, core memories (`importance >= 7`), and open loops.
- **Turn Context Retrieval:** Dynamically extracts multi-word phrases and surfaces related memories before tool invocation.
- **Auto-Capture & Sleep Consolidation:** Persists tool interactions and automatically triggers background memory consolidation.
- **Resilient Path Sanitization:** Native parser safely handles raw Windows path backslashes, preventing JSON syntax parse failures.

```bash
# Easy setup via PowerShell installer
pwsh ./integrations/ai-agent-hook/install.ps1 -Target all
```

Or configure manually in your agent's `hooks.json`:
```json
{
  "SessionStart": [{ "matcher": "*", "hooks": [{ "command": "node integrations/ai-agent-hook/microscope-hook.js session-start" }] }],
  "UserPromptSubmit": [{ "hooks": [{ "command": "node integrations/ai-agent-hook/microscope-hook.js prompt" }] }],
  "PostToolUse": [{ "matcher": "*", "hooks": [{ "command": "node integrations/ai-agent-hook/microscope-hook.js tool-result" }] }]
}
```

### 2. Model Context Protocol (MCP) Server

See [MCP (Model Context Protocol)](#mcp-model-context-protocol) above
for the one canonical description: 71 tools over stdio (51 visible in
read-only mode), a 10-tool core subset over Streamable HTTP. The only
addition here is the ready-to-use client configuration printer:

```bash
microscope-mem config claude
microscope-mem config cursor
microscope-mem config generic
```

### 3. REST API Bridge

See [REST API (Spine Bridge)](#rest-api-spine-bridge) above:
`microscope-mem bridge --host 127.0.0.1 --port 6060`, then
`GET /v1/recall?q=...&k=3`, `POST /v1/remember`, `GET /v1/status`.

---

## 🪪 License

**MIT** — see [`LICENSE`](LICENSE).

---

## 🙏 Acknowledgements

- Built by **Máté R. (Silent Noise)** — independent systems and cognitive architecture researcher.
- Architecture inspired by: Hebb (1949), Damasio (1999), Tonegawa (2015), and the biological reality that memory is not storage — it is *becoming*.
