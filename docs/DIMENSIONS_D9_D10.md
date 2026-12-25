# The eleven dimensions — D9 time, D10 entity

Máté's insight, 2026-12-25: *"11 dimenzió … az a kulcsa"*, *"hiányzik
kettő"* — two dimensions were missing. The two are **time** and
**entity**: *"Pont az a kettő ami hiányzik."*

## D0–D8: zoom

The original nine are decomposition depths — how finely a memory is
cut, from identity (D0) to raw bytes (D8). They answer: *at what
resolution am I looking?*

## D9: time

An orthogonal axis: every atom has a position in time, and there are
two different times.

- `created_ms` — when the system **learned** the statement
  (transaction time). Existed from the start.
- `valid_from_ms` / `valid_until_ms` — when the statement **was true
  in the world** (validity time). Added 2026-12-25.

"Alice lived in Berlin 2023–2025" and "we learned this in June 2026"
are different questions; D9 answers both:

- `atoms_valid_at(t)` — what was **true** then.
- `atoms_believed_at(t)` — what the system **held** then (learned by
  then, not yet superseded/revoked by then).

Rules, in the house discipline:

- **Dates are never invented.** Either bound may be unknown
  (`None`); unknown is open. A legacy atom with no window behaves
  exactly as before D9.
- **Correction beside, window closes.** When a correcting atom with a
  known `valid_from_ms` supersedes/contradicts an earlier atom, the
  earlier atom's window closes at that moment. The old atom is not
  deleted or rewritten; its history stays auditable. Without a known
  start date, no window is closed.
- **An earlier close is never extended retroactively.**
- **Recall:** present recall deprioritises known-expired hits to the
  end of the pool (never silently drops them); only an explicit
  as-of query drops hits whose known window excludes the asked time.
  The reflections cap still runs last on every surface.
- **Storage:** append-only sidecar `memory_atom_validity.bin`
  (`VAL1`) keyed by atom id. The `MAT1` ledger format is unchanged,
  existing homes need no migration, older binaries ignore the
  sidecar.

## D10: entity

The second axis: **who or what** a statement is about, and how those
entities relate. A thin layer (`src/dimensions.rs`), deliberately:

- An entity is a **pointer, not a fact**. It connects atoms about the
  same thing without merging their claims.
- **Aliases are declared**, never inferred silently. An alias that
  already points at a different entity is refused — silently
  repointing a name is how entity-resolution errors compound (the
  Graphiti lesson).
- **Same-name collisions stay separate.** Two "Kiss Anna" entities
  with different disambiguators are two entities; resolving the name
  returns both. The ledger never guesses.
- **Mentions** link atoms to entities with a role and provenance.
- **Relations** between entities require the stating atom as
  provenance — every edge audits back to a claim.
- **Merge is an event, never a rewrite.** The merged-from entity
  stays in the ledger; resolution follows the recorded merge with
  its reason. **Identity entities refuse merges** — who someone is
  does not get folded into someone else by bookkeeping.
- **Recall channel:** naming an entity (name or declared alias)
  yields its atoms as candidates. Candidate generation only — the
  ranker's selection order and the reflections cap still decide what
  is shown. Entity summaries, if ever made, belong in reflections,
  capped, never as fact.
- **Storage:** append-only sidecar `entities.bin` (`ENT1`). Absent
  file = exactly the pre-D10 behaviour.

## Surfaces

- Library: `memory_atom::{record_atom_valid, close_validity,
  AtomLedger::atoms_valid_at, atoms_believed_at, expired_texts}`,
  `dimensions::{declare_entity, add_alias, link_atom, add_relation,
  merge_entities, EntityLedger}`, `retrieval::apply_validity`.
- CLI: `store --valid-from-ms/--valid-until-ms`, `as-of <ms>
  [--believed]`, `entity <name>`, `dimensions`,
  `entity-declare`, `entity-link`.
- MCP (stdio): `memory_as_of` (`at_ms`, `believed`),
  `memory_entity` (`name`), `memory_entity_declare` (`name`,
  `kind`, `disambiguator`, `alias`, `source`),
  `memory_entity_link` (`atom_id`, `entity_name`, `role`,
  `source`), `memory_dimensions`. Declare/link are write tools
  (hidden and rejected in read-only mode); a same-name collision
  is reported ambiguous and linking by it is refused — never
  guessed. There is deliberately no MCP merge tool: identity
  entities refuse merges, and merging stays an explicit recorded
  act. The HTTP MCP surface (`mcp_http.rs`, core tools only) does
  not expose these yet.

## Measured (frozen synthetic sets, 2026-12-25)

- Temporal: 20 facts changing at day 100, 40 as-of questions
  (day 50 and day 150). Legacy latest-wins: **20/40** (only the
  present is answerable). D9: **40/40**.
- Entity: 10 people, declared aliases. Name-only matching:
  **0/10**. Alias channel: **10/10**.
- Self-echo: validity step + cap last keeps reflections at exactly
  **2** in the top-10 on the synthetic pool; expired facts are
  demoted, not dropped, in present recall.

## Honest limits

- Windows and entities are **declared by the caller**. There is no
  extraction: a fact stored without a window has no D9 position, and
  an atom never linked to an entity is invisible to the D10 channel.
  Write-time extraction assist (proposal + approval, commentary
  never as fact) is a separate, later step.
- No LongMemEval rerun for D9/D10: the ranker path for windowless
  corpora is unchanged by construction (unknown = open, expired set
  empty), and the spot-check discipline applies before any number is
  claimed. BM25 remains the separate ranked first step from the
  2026-12-25 systems study and is **not** bundled here.
- `atoms_believed_at` uses relation recording times; it does not
  model confidence or partial belief.
- Merge cannot yet be undone by an event; the event log makes the
  mistake visible, an unmerge event is future work if ever needed.
