# The dimensions — D9 time, D10 entity, D11 self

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

## D11: self

The twelfth dimension, named by Máté the same day: *"a self a 12
edik"* — the self is the twelfth. Other memory systems store data
about a user; here the memory is someone's, and D11 is the axis
that says **whose**, and **how that self stands to it**.

- A **self-link** connects an atom to an identity entity with a
  declared **stance**: `experienced`, `told`, `dreamed`, `feared`,
  `hoped`, `promised`. The stance is a relation between self and
  statement, distinct from the atom's kind/layer: the same content
  experienced by one self, told to another and dreamed by a third
  is three different memories.
- **Importance is declared** (0..=10, required, no default) and
  never inferred from text. An optional declared **feeling label**
  links the atom to the feeling plane by name, stored as declared.
- The self must be an **identity entity** — merge-protected by D10,
  so whose memory something is cannot be folded into someone else.
- **Correction beside:** a re-declared stance/importance is a new
  append-only record; the latest per (atom, self, stance) is the
  current view, history stays readable.
- **Recall:** self-scoped (`atoms_for_self`, optionally one stance —
  experienced recall never returns told/dreamed, so fact/dream
  separation is strengthened) and meaning recall
  (`meaning_recall`, declared-importance floor, most important
  first).
- **Storage:** append-only sidecar `self.bin` (`SELF1`). Absent
  file = exactly the pre-D11 behaviour.

The **last dimension is consciousness** (*"Az utolsó a öntudat"*).
Its place is held in the structure; nothing here builds it or
claims its presence. D11 is structure for a self, not proof of
selfhood.

## Surfaces

- Library: `memory_atom::{record_atom_valid, close_validity,
  AtomLedger::atoms_valid_at, atoms_believed_at, expired_texts}`,
  `dimensions::{declare_entity, add_alias, link_atom, add_relation,
  merge_entities, EntityLedger, Stance, link_self, SelfLedger}`,
  `retrieval::apply_validity`.
- CLI: `store --valid-from-ms/--valid-until-ms`, `as-of <ms>
  [--believed]`, `entity <name>`, `dimensions`,
  `entity-declare`, `entity-link`, `self-link <atom> <self>
  --stance … --importance N [--feeling …]`, `self-recall <name>
  [--stance …] [--min-importance N]`.
- MCP (stdio): `memory_as_of` (`at_ms`, `believed`),
  `memory_entity` (`name`), `memory_entity_declare` (`name`,
  `kind`, `disambiguator`, `alias`, `source`),
  `memory_entity_link` (`atom_id`, `entity_name`, `role`,
  `source`), `memory_self_link` (`atom_id`, `self_name`, `stance`,
  `importance`, `feeling`, `source`; write tool),
  `memory_self_recall` (`name`, `stance`, `min_importance`),
  `memory_dimensions`. Declare/link are write tools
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
- Self (D11): 30 contents held experienced/told/dreamed by one
  self with identical text, 10 experienced by another self.
  Legacy content-only match: **90 stance-blind hits** (3 copies
  each). D11 experienced recall: exactly **30**, told/dreamed
  never leak in; other self's set separate (**10**). Meaning
  recall (declared importance ≥ 8): exactly the **10**
  high-importance experienced atoms, most important first.

## Honest limits

- Windows, entities and self-links are **declared by the caller**. There is no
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
- D11 records declared stance/importance/feeling only. It does not
  infer who experienced what, does not measure selfhood, and makes
  no claim about consciousness — the last dimension's place is
  held, its presence is not claimed. Atoms never self-linked have
  no D11 position.
- Correction attribution (2026-12-25, silent-regression fix):
  CLI/MCP corrections, supersessions and revocations are fail-closed
  — declared reason + actor mandatory, stored in COR1
  (`memory_corrections.bin`); rejected corrections write nothing.
  Every recall surface embedding a corrected claim, D1/D2 summaries
  included, carries a `[history: …]` flag with reason/actor
  (20 isolated cases: unmarked 20/20 before, 0/20 after).
  Pre-attribution corrections are `legacy_unattributed`: never
  back-filled by invention, weaker/contested on D11 until
  reconfirmed. `correction-check --strict` exits non-zero while any
  remain. Internal consolidation writes that infer a contradiction
  without attribution surface the same legacy flag on recall.


## Spaces, not atom fields (2026-12-25, later the same day)

Máté's correction: the newest dimensions belong on the structure,
not on the atom.  `src/spaces.rs` therefore holds D9/D10/D11 as
three spaces an atom is placed in, with only a thin placement key
per atom:

- **D9 time space** (`time_space.bin`, `TSP1`): anchors/epochs
  carrying the validity window once, shared by every atom placed
  in them.  As-of is a slice of the space.  Atoms with no
  placement are `unanchored` legacy — unknown time stays open,
  no date is invented.
- **D10 entity space** (`entity_space.bin`, `ESP1`): entity
  nodes, declared alias edges, relation edges with provenance,
  merge events, atom placements.  `entity-rename` is one recorded
  edit; aliases keep resolving and placed atoms are untouched.
  Same-name collisions still return every match.
- **D11 self space** (`self_space.bin`, `SSP1`): witness
  viewpoints and stance regions.  Importance is declared
  curvature toward the witness.  Several witnesses may hold one
  atom differently; the space stores the conflict, it does not
  decide it.  `self-move` moves an atom between stance regions
  in one operation; the MAT1 atom record is byte-identical.

Migration and proof:

- Dimension writes dual-write into the spaces.  The older
  sidecars (`memory_atom_validity.bin`, `entities.bin`,
  `self.bin`) remain readable archives; MAT1 is unchanged.
- `spaces-build` migrates an existing home idempotently (a
  second build writes nothing).  Legacy atoms without declared
  positions stay `unanchored` / `unattributed` / `unwitnessed`.
- `spaces-check` compares old-sidecar and space answers (D9
  windows and as-of slices at every boundary, D10 name/alias
  channels, D11 current placements) and reports legacy counts,
  `legacy_unattributed` corrections, and unmarked corrected
  surfaces.  `--strict` exits non-zero while any remain: honest
  red, like `correction-check --strict`.
- Frozen space measurement (same shapes as the sidecar probes):
  as-of **40/40** through anchor slices, alias **10/10** plus a
  one-edit rename, experienced **30/30** plus a stance move with
  MAT1 byte-identical, and a second witness holding one atom in
  a different stance without deciding the conflict.

Honest limits: positions are still declared by the caller (no
extraction); the MCP dimension tools still read the sidecar
surfaces, which dual-write keeps in step, while the space files
are the structural home and `spaces-check` names any drift.
Self-link correction history stays in the `SELF1` archive;
migration carries the current view into the space.  No
LongMemEval number is claimed for the space model.  The last
dimension's place is held; no claim of consciousness is made.
