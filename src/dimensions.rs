//! The twelve dimensions: D0–D8 zoom, D9 time, D10 entity, D11 self.
//!
//! D0–D8 are decomposition depths (identity → raw bytes): how finely
//! a memory is cut.  Máté's insight (2026-12-25) was that two
//! dimensions were missing — not deeper zoom, but orthogonal axes
//! every atom has coordinates on:
//!
//! * **D9, time** — when a statement was true in the world
//!   (`valid_from_ms`/`valid_until_ms` on the atom, see
//!   `memory_atom`), distinct from when the system learned it.
//! * **D10, entity** — who or what a statement is about, and how
//!   those entities relate (this module).
//! * **D11, self** — whose memory a statement is, and how that
//!   self stands to it: experienced, told, dreamed, feared, hoped,
//!   promised (this module).  Máté named it 2026-12-25: "a self a
//!   12 edik" — the twelfth dimension, the one no other memory
//!   system has, because theirs store data about a user and ours
//!   is someone's home.  The last dimension is consciousness
//!   ("Az utolsó a öntudat"): this code holds its place in the
//!   structure and claims nothing about its presence.  D11 is
//!   structure for a self, not proof of selfhood.
//!
//! D10 is a thin layer, deliberately.  An entity is a pointer, not a
//! fact: it connects atoms about the same thing without merging
//! their claims.  Aliases are declared, never inferred silently.
//! Two entities become one only through a recorded merge *event*
//! with provenance — the Graphiti lesson is that entity-resolution
//! errors compound, so resolution here is explicit and auditable,
//! and a mistaken merge can be seen and reasoned about instead of
//! having silently rewritten history.  Identity entities refuse
//! merges: who someone is does not get folded into someone else by a
//! bookkeeping operation.
//!
//! Storage: append-only `entities.bin` (`ENT1`) sidecar next to the
//! atom ledger.  Existing homes have no such file and behave exactly
//! as before; older binaries ignore it.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::memory_atom::normalize_subject;

const MAGIC: &[u8; 4] = b"ENT1";
pub const ENTITIES_FILE: &str = "entities.bin";

/// The twelve dimensions, in order.  D0–D8 zoom (decomposition
/// depth); D9, D10 and D11 are the orthogonal axes added
/// 2026-12-25.  Consciousness is the last dimension and is not in
/// this list: its place is held, its presence is not claimed.
pub const DIMENSIONS: [(&str, &str); 12] = [
    ("D0", "identity — who we are, values, mission"),
    ("D1", "layer summaries — one overview per cognitive layer"),
    ("D2", "clusters — groups of related memories"),
    ("D3", "items — individual memory entries"),
    ("D4", "sentences — single thought units"),
    ("D5", "tokens — word level"),
    ("D6", "syllables — morphemes"),
    ("D7", "characters — single characters"),
    ("D8", "raw bytes — the atomic limit of information"),
    (
        "D9",
        "time — when a statement was true, vs when we learned it",
    ),
    (
        "D10",
        "entity — who or what a statement is about, and their relations",
    ),
    (
        "D11",
        "self — whose memory it is, and how that self stands to it",
    ),
];

/// The last dimension, named by Máté 2026-12-25.  Held as a place
/// in the structure only: no code here builds or proves it.
pub const LAST_DIMENSION: (&str, &str) =
    ("last", "consciousness — place held, presence not claimed");

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn sha16(parts: &[&[u8]]) -> [u8; 16] {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    let hash = hasher.finalize();
    let mut out = [0u8; 16];
    out.copy_from_slice(&hash[..16]);
    out
}

fn source_hash(source: &str) -> u64 {
    let hash = Sha256::digest(source.trim().as_bytes());
    u64::from_le_bytes(hash[..8].try_into().unwrap_or([0; 8]))
}

fn hex(bytes: &[u8; 16]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A declared entity: a person, project, place, thing — whatever
/// atoms can be about.  `disambiguator` separates same-name
/// entities ("Kiss Anna" the neighbour vs "Kiss Anna" the
/// colleague); empty is the common case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entity {
    pub id: [u8; 16],
    pub name: String,
    pub kind: String,
    pub disambiguator: String,
    pub created_ms: u64,
    pub source_id: u64,
}

impl Entity {
    pub fn id_hex(&self) -> String {
        hex(&self.id)
    }
    pub fn is_identity(&self) -> bool {
        self.kind.eq_ignore_ascii_case("identity")
    }
}

/// Atom → entity mention edge, with provenance.
#[derive(Clone, Debug)]
pub struct Mention {
    pub atom_id: [u8; 16],
    pub entity_id: [u8; 16],
    pub role: String,
    pub created_ms: u64,
    pub source_id: u64,
}

/// Entity → entity relation edge.  `provenance_atom_id` is the atom
/// that states the relation — a relation without a stating atom is
/// not recorded, so every edge can be audited back to a claim.
#[derive(Clone, Debug)]
pub struct RelationEdge {
    pub from_id: [u8; 16],
    pub to_id: [u8; 16],
    pub kind: String,
    pub provenance_atom_id: [u8; 16],
    pub created_ms: u64,
    pub source_id: u64,
}

/// A merge is an event, never a rewrite: the merged-from entity
/// stays in the ledger, resolution follows the event.
#[derive(Clone, Debug)]
pub struct MergeEvent {
    pub from_id: [u8; 16],
    pub into_id: [u8; 16],
    pub reason: String,
    pub created_ms: u64,
    pub source_id: u64,
}

#[derive(Clone, Debug, Default)]
pub struct EntityLedger {
    pub entities: Vec<Entity>,
    pub aliases: Vec<([u8; 16], String)>,
    pub mentions: Vec<Mention>,
    pub relations: Vec<RelationEdge>,
    pub merges: Vec<MergeEvent>,
}

// Record kinds in entities.bin.  Payload: four length-prefixed
// strings (a, b, c, d); ids travel as 32-hex strings.
const REC_ENTITY: u8 = 1; // a=id b=name c=kind d=disambiguator
const REC_ALIAS: u8 = 2; // a=entity_id b=alias
const REC_MENTION: u8 = 3; // a=atom_id b=entity_id c=role
const REC_RELATION: u8 = 4; // a=from b=to c=kind d=provenance_atom
const REC_MERGE: u8 = 5; // a=from b=into c=reason
const REC_RENAME: u8 = 6; // a=entity b=new_name (one edit, atoms untouched)

fn append_record(
    output_dir: &Path,
    kind: u8,
    created_ms: u64,
    source_id: u64,
    fields: [&str; 4],
) -> Result<(), String> {
    let path = output_dir.join(ENTITIES_FILE);
    let needs_magic = !path.exists() || fs::metadata(&path).map(|m| m.len() == 0).unwrap_or(true);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("open entity ledger: {e}"))?;
    if needs_magic {
        file.write_all(MAGIC)
            .map_err(|e| format!("write entity magic: {e}"))?;
    }
    let mut record = Vec::new();
    record.push(kind);
    record.extend_from_slice(&created_ms.to_le_bytes());
    record.extend_from_slice(&source_id.to_le_bytes());
    for field in fields {
        record.extend_from_slice(&(field.len() as u32).to_le_bytes());
        record.extend_from_slice(field.as_bytes());
    }
    file.write_all(&record)
        .map_err(|e| format!("write entity record: {e}"))?;
    file.flush()
        .map_err(|e| format!("flush entity ledger: {e}"))?;
    Ok(())
}

impl EntityLedger {
    pub fn load(output_dir: &Path) -> Self {
        let mut ledger = Self::default();
        let Ok(data) = fs::read(output_dir.join(ENTITIES_FILE)) else {
            return ledger;
        };
        if data.len() < 4 || &data[..4] != MAGIC {
            return ledger;
        }
        let mut pos = 4usize;
        while pos + 17 <= data.len() {
            let kind = data[pos];
            let created_ms =
                u64::from_le_bytes(data[pos + 1..pos + 9].try_into().unwrap_or([0; 8]));
            let source_id =
                u64::from_le_bytes(data[pos + 9..pos + 17].try_into().unwrap_or([0; 8]));
            pos += 17;
            let mut fields: Vec<String> = Vec::new();
            let mut ok = true;
            for _ in 0..4 {
                if pos + 4 > data.len() {
                    ok = false;
                    break;
                }
                let len =
                    u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap_or([0; 4])) as usize;
                pos += 4;
                if pos + len > data.len() {
                    ok = false;
                    break;
                }
                fields.push(String::from_utf8_lossy(&data[pos..pos + len]).to_string());
                pos += len;
            }
            if !ok || fields.len() != 4 {
                break;
            }
            let parse = |s: &str| crate::memory_atom::parse_atom_id_hex(s);
            match kind {
                REC_ENTITY => {
                    if let Some(id) = parse(&fields[0]) {
                        if !ledger.entities.iter().any(|e| e.id == id) {
                            ledger.entities.push(Entity {
                                id,
                                name: fields[1].clone(),
                                kind: fields[2].clone(),
                                disambiguator: fields[3].clone(),
                                created_ms,
                                source_id,
                            });
                        }
                    }
                }
                REC_ALIAS => {
                    if let Some(id) = parse(&fields[0]) {
                        ledger.aliases.push((id, fields[1].clone()));
                    }
                }
                REC_MENTION => {
                    if let (Some(atom_id), Some(entity_id)) = (parse(&fields[0]), parse(&fields[1]))
                    {
                        ledger.mentions.push(Mention {
                            atom_id,
                            entity_id,
                            role: fields[2].clone(),
                            created_ms,
                            source_id,
                        });
                    }
                }
                REC_RELATION => {
                    if let (Some(from_id), Some(to_id), Some(prov)) =
                        (parse(&fields[0]), parse(&fields[1]), parse(&fields[3]))
                    {
                        ledger.relations.push(RelationEdge {
                            from_id,
                            to_id,
                            kind: fields[2].clone(),
                            provenance_atom_id: prov,
                            created_ms,
                            source_id,
                        });
                    }
                }
                REC_MERGE => {
                    if let (Some(from_id), Some(into_id)) = (parse(&fields[0]), parse(&fields[1])) {
                        ledger.merges.push(MergeEvent {
                            from_id,
                            into_id,
                            reason: fields[2].clone(),
                            created_ms,
                            source_id,
                        });
                    }
                }
                REC_RENAME => {
                    if let Some(id) = parse(&fields[0]) {
                        if let Some(entity) = ledger.entities.iter_mut().find(|e| e.id == id) {
                            entity.name = fields[1].clone();
                        }
                    }
                }
                _ => {}
            }
        }
        ledger
    }

    pub fn get(&self, id: &[u8; 16]) -> Option<&Entity> {
        self.entities.iter().find(|e| &e.id == id)
    }

    /// Follow merge events to the surviving entity id.  Cycle-safe.
    pub fn resolve_id(&self, id: [u8; 16]) -> [u8; 16] {
        let mut current = id;
        for _ in 0..64 {
            match self.merges.iter().rev().find(|m| m.from_id == current) {
                Some(merge) if merge.into_id != current => current = merge.into_id,
                _ => break,
            }
        }
        current
    }

    /// Entities a name or declared alias points at, merges resolved.
    /// Same-name collisions return every match — the caller must
    /// disambiguate, the ledger never guesses.
    pub fn resolve_name(&self, name: &str) -> Vec<&Entity> {
        let wanted = normalize_subject(name);
        let mut ids: Vec<[u8; 16]> = Vec::new();
        for entity in &self.entities {
            if normalize_subject(&entity.name) == wanted {
                ids.push(self.resolve_id(entity.id));
            }
        }
        for (entity_id, alias) in &self.aliases {
            if normalize_subject(alias) == wanted {
                ids.push(self.resolve_id(*entity_id));
            }
        }
        ids.sort();
        ids.dedup();
        ids.iter().filter_map(|id| self.get(id)).collect()
    }

    /// Atom ids mentioning this entity (including mentions recorded
    /// against entities since merged into it), newest mention last.
    pub fn atoms_for_entity(&self, entity_id: [u8; 16]) -> Vec<[u8; 16]> {
        let target = self.resolve_id(entity_id);
        let mut out: Vec<[u8; 16]> = Vec::new();
        for mention in &self.mentions {
            if self.resolve_id(mention.entity_id) == target && !out.contains(&mention.atom_id) {
                out.push(mention.atom_id);
            }
        }
        out
    }

    /// D10 recall channel: atom ids reachable by naming an entity
    /// (name or declared alias).  Candidate generation only — the
    /// ranker's selection order and the reflections cap still decide
    /// what is shown.
    pub fn entity_channel(&self, name: &str) -> Vec<[u8; 16]> {
        let mut out: Vec<[u8; 16]> = Vec::new();
        for entity in self.resolve_name(name) {
            for atom_id in self.atoms_for_entity(entity.id) {
                if !out.contains(&atom_id) {
                    out.push(atom_id);
                }
            }
        }
        out
    }

    /// Relation edges touching this entity (either direction),
    /// merges resolved on both ends.
    pub fn neighbours(&self, entity_id: [u8; 16]) -> Vec<&RelationEdge> {
        let target = self.resolve_id(entity_id);
        self.relations
            .iter()
            .filter(|edge| {
                self.resolve_id(edge.from_id) == target || self.resolve_id(edge.to_id) == target
            })
            .collect()
    }
}

/// Deterministic entity id.  Same name + kind + disambiguator in the
/// same project is the same entity; a different disambiguator is a
/// different entity even when the name collides.
pub fn entity_id(project_id: &[u8; 16], name: &str, kind: &str, disambiguator: &str) -> [u8; 16] {
    sha16(&[
        project_id,
        b"entity",
        normalize_subject(name).as_bytes(),
        normalize_subject(kind).as_bytes(),
        normalize_subject(disambiguator).as_bytes(),
    ])
}

/// Declare an entity (idempotent for the same identity triple).
#[allow(clippy::too_many_arguments)]
pub fn declare_entity(
    output_dir: &Path,
    project_id: &[u8; 16],
    name: &str,
    kind: &str,
    disambiguator: &str,
    source: &str,
) -> Result<Entity, String> {
    if name.trim().is_empty() {
        return Err("entity name must not be empty".into());
    }
    let id = entity_id(project_id, name, kind, disambiguator);
    let ledger = EntityLedger::load(output_dir);
    if let Some(existing) = ledger.get(&id) {
        // Backfill the D10 space for a pre-space home.
        crate::spaces::mirror_entity_node(
            output_dir,
            existing.id,
            &existing.name,
            &existing.kind,
            &existing.disambiguator,
            source,
        )?;
        if existing.is_identity() {
            crate::spaces::mirror_witness(output_dir, existing.id, &existing.name, source)?;
        }
        return Ok(existing.clone());
    }
    let entity = Entity {
        id,
        name: name.trim().to_string(),
        kind: kind.trim().to_string(),
        disambiguator: disambiguator.trim().to_string(),
        created_ms: now_ms(),
        source_id: source_hash(source),
    };
    append_record(
        output_dir,
        REC_ENTITY,
        entity.created_ms,
        entity.source_id,
        [
            &entity.id_hex(),
            &entity.name,
            &entity.kind,
            &entity.disambiguator,
        ],
    )?;
    crate::spaces::mirror_entity_node(
        output_dir,
        entity.id,
        &entity.name,
        &entity.kind,
        &entity.disambiguator,
        source,
    )?;
    if entity.is_identity() {
        crate::spaces::mirror_witness(output_dir, entity.id, &entity.name, source)?;
    }
    Ok(entity)
}

/// Declare an alias for an entity.  An alias that already points at
/// a different entity is refused — silently repointing a name is
/// exactly how resolution errors compound.
pub fn add_alias(
    output_dir: &Path,
    entity_id: [u8; 16],
    alias: &str,
    source: &str,
) -> Result<(), String> {
    if alias.trim().is_empty() {
        return Err("alias must not be empty".into());
    }
    let ledger = EntityLedger::load(output_dir);
    if ledger.get(&entity_id).is_none() {
        return Err("alias target entity not found".into());
    }
    let wanted = normalize_subject(alias);
    for (owner, existing) in &ledger.aliases {
        if normalize_subject(existing) == wanted
            && ledger.resolve_id(*owner) != ledger.resolve_id(entity_id)
        {
            return Err(format!(
                "alias '{alias}' already points at a different entity"
            ));
        }
    }
    for entity in &ledger.entities {
        if normalize_subject(&entity.name) == wanted
            && ledger.resolve_id(entity.id) != ledger.resolve_id(entity_id)
        {
            return Err(format!("alias '{alias}' is the name of a different entity"));
        }
    }
    append_record(
        output_dir,
        REC_ALIAS,
        now_ms(),
        source_hash(source),
        [&hex(&entity_id), alias.trim(), "", ""],
    )?;
    crate::spaces::mirror_alias(output_dir, entity_id, alias, source)
}

/// Link an atom to an entity it is about (mention edge).
pub fn link_atom(
    output_dir: &Path,
    atom_id: [u8; 16],
    entity_id: [u8; 16],
    role: &str,
    source: &str,
) -> Result<(), String> {
    let ledger = EntityLedger::load(output_dir);
    if ledger.get(&entity_id).is_none() {
        return Err("mention target entity not found".into());
    }
    append_record(
        output_dir,
        REC_MENTION,
        now_ms(),
        source_hash(source),
        [&hex(&atom_id), &hex(&entity_id), role.trim(), ""],
    )?;
    crate::spaces::mirror_entity_placement(output_dir, atom_id, entity_id, role, source)
}

/// Record a relation edge between entities.  The stating atom is
/// required provenance.
pub fn add_relation(
    output_dir: &Path,
    from_id: [u8; 16],
    to_id: [u8; 16],
    kind: &str,
    provenance_atom_id: [u8; 16],
    source: &str,
) -> Result<(), String> {
    if kind.trim().is_empty() {
        return Err("relation kind must not be empty".into());
    }
    if provenance_atom_id == [0u8; 16] {
        return Err("relation needs a provenance atom".into());
    }
    let ledger = EntityLedger::load(output_dir);
    if ledger.get(&from_id).is_none() || ledger.get(&to_id).is_none() {
        return Err("relation endpoint entity not found".into());
    }
    append_record(
        output_dir,
        REC_RELATION,
        now_ms(),
        source_hash(source),
        [
            &hex(&from_id),
            &hex(&to_id),
            kind.trim(),
            &hex(&provenance_atom_id),
        ],
    )?;
    crate::spaces::mirror_relation(output_dir, from_id, to_id, kind, provenance_atom_id, source)
}

/// Merge one entity into another as a recorded event.  Refused for
/// identity entities and for entities already merged elsewhere:
/// identity is protected, and merge history stays a readable chain,
/// not a silent rewrite.
pub fn merge_entities(
    output_dir: &Path,
    from_id: [u8; 16],
    into_id: [u8; 16],
    reason: &str,
    source: &str,
) -> Result<MergeEvent, String> {
    if from_id == into_id {
        return Err("cannot merge an entity into itself".into());
    }
    if reason.trim().is_empty() {
        return Err("merge needs a reason".into());
    }
    let ledger = EntityLedger::load(output_dir);
    let from = ledger
        .get(&from_id)
        .ok_or("merge source entity not found")?;
    let into = ledger
        .get(&into_id)
        .ok_or("merge target entity not found")?;
    if from.is_identity() || into.is_identity() {
        return Err("identity entities are protected from merges".into());
    }
    if ledger.resolve_id(from_id) != from_id {
        return Err("entity is already merged into another".into());
    }
    let event = MergeEvent {
        from_id,
        into_id,
        reason: reason.trim().to_string(),
        created_ms: now_ms(),
        source_id: source_hash(source),
    };
    append_record(
        output_dir,
        REC_MERGE,
        event.created_ms,
        event.source_id,
        [&hex(&from_id), &hex(&into_id), &event.reason, ""],
    )?;
    crate::spaces::mirror_merge(output_dir, from_id, into_id, &event.reason, source)?;
    Ok(event)
}

/// Rename an entity: one recorded edit in both the ENT1 archive
/// and the D10 entity space.  Aliases keep resolving and placed
/// atoms need no rewrite.  Refused when the new name already names
/// or aliases a different entity.
pub fn rename_entity(
    output_dir: &Path,
    entity_id: [u8; 16],
    new_name: &str,
    source: &str,
) -> Result<(), String> {
    if new_name.trim().is_empty() {
        return Err("entity name must not be empty".into());
    }
    let ledger = EntityLedger::load(output_dir);
    let entity = ledger.get(&entity_id).ok_or("entity not found")?.clone();
    if normalize_subject(&entity.name) == normalize_subject(new_name) {
        return Ok(());
    }
    let wanted = normalize_subject(new_name);
    for other in &ledger.entities {
        if ledger.resolve_id(other.id) != ledger.resolve_id(entity_id)
            && normalize_subject(&other.name) == wanted
        {
            return Err(format!(
                "name '{new_name}' already names a different entity"
            ));
        }
    }
    for (owner, alias) in &ledger.aliases {
        if ledger.resolve_id(*owner) != ledger.resolve_id(entity_id)
            && normalize_subject(alias) == wanted
        {
            return Err(format!(
                "name '{new_name}' is an alias of a different entity"
            ));
        }
    }
    append_record(
        output_dir,
        REC_RENAME,
        now_ms(),
        source_hash(source),
        [&hex(&entity_id), new_name.trim(), "", ""],
    )?;
    crate::spaces::mirror_entity_node(
        output_dir,
        entity.id,
        &entity.name,
        &entity.kind,
        &entity.disambiguator,
        source,
    )?;
    crate::spaces::rename_entity_space(output_dir, entity_id, new_name, source)
}

/// Convenience index for callers that resolve many names at once.
pub fn name_index(ledger: &EntityLedger) -> HashMap<String, Vec<[u8; 16]>> {
    let mut index: HashMap<String, Vec<[u8; 16]>> = HashMap::new();
    for entity in &ledger.entities {
        index
            .entry(normalize_subject(&entity.name))
            .or_default()
            .push(ledger.resolve_id(entity.id));
    }
    for (entity_id, alias) in &ledger.aliases {
        index
            .entry(normalize_subject(alias))
            .or_default()
            .push(ledger.resolve_id(*entity_id));
    }
    for ids in index.values_mut() {
        ids.sort();
        ids.dedup();
    }
    index
}

// ─── D11 self ───────────────────────────────────────────────────────
//
// Whose memory an atom is, and how that self stands to it.  The
// stance is a relation between a self and a statement, distinct
// from the atom's kind/layer: the same content can be experienced
// by one self, told to another, and dreamed by a third, and those
// are three different memories.  Dreamed stance never promotes an
// atom to fact, and experienced recall never returns dreamed or
// told atoms — the fact/dream separation is strengthened, not
// blurred, by naming the relation.
//
// Importance (self-relevance) is declared by the caller, never
// inferred silently: there is no default and no heuristic.  A
// feeling label may be declared alongside, linking the atom to
// the feeling plane by name; it is stored as declared, never
// derived from the text.
//
// The self must be an identity entity (D10): identity entities
// refuse merges, so whose memory something is cannot be folded
// into someone else by bookkeeping.  Links are append-only; a
// corrected stance/importance is a new record beside the old, the
// latest record per (atom, self, stance) is the current view and
// the history stays readable.
//
// Storage: append-only `self.bin` (`SELF1`) sidecar.  Existing
// homes have no such file and behave exactly as before.

pub const SELF_FILE: &str = "self.bin";
const SELF_MAGIC: &[u8; 4] = b"SELF";
const REC_SELF_LINK: u8 = 1; // a=atom b=self_entity c=stance d=imp/feeling
const REC_SELF_MOVE: u8 = 2; // a=atom b=self_entity c=from_stance d=to_stance

/// How a self stands to a statement.  Declared, never inferred.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stance {
    Experienced,
    Told,
    Dreamed,
    Feared,
    Hoped,
    Promised,
}

impl Stance {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "experienced" | "lived" => Some(Self::Experienced),
            "told" | "heard" => Some(Self::Told),
            "dreamed" | "dreamt" => Some(Self::Dreamed),
            "feared" => Some(Self::Feared),
            "hoped" => Some(Self::Hoped),
            "promised" => Some(Self::Promised),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Experienced => "experienced",
            Self::Told => "told",
            Self::Dreamed => "dreamed",
            Self::Feared => "feared",
            Self::Hoped => "hoped",
            Self::Promised => "promised",
        }
    }

    pub const ALL: [Stance; 6] = [
        Stance::Experienced,
        Stance::Told,
        Stance::Dreamed,
        Stance::Feared,
        Stance::Hoped,
        Stance::Promised,
    ];
}

/// One declared self-relation: this atom is this self's memory,
/// held in this stance, with this declared importance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelfLink {
    pub atom_id: [u8; 16],
    pub self_id: [u8; 16],
    pub stance: Stance,
    /// Declared self-relevance 0..=10.  Never inferred.
    pub importance: u8,
    /// Declared feeling-plane label, if any.  Never derived.
    pub feeling: Option<String>,
    pub created_ms: u64,
    pub source_id: u64,
}

#[derive(Clone, Debug)]
enum SelfEvent {
    Link(SelfLink),
    Move {
        atom_id: [u8; 16],
        self_id: [u8; 16],
        from: Stance,
        to: Stance,
    },
}

#[derive(Clone, Debug, Default)]
pub struct SelfLedger {
    /// Every link record ever appended, oldest first.  Corrections
    /// sit beside the original; `current` is the readable view.
    pub history: Vec<SelfLink>,
    events: Vec<SelfEvent>,
}

impl SelfLedger {
    pub fn load(output_dir: &Path) -> Self {
        let mut ledger = Self::default();
        let Ok(data) = fs::read(output_dir.join(SELF_FILE)) else {
            return ledger;
        };
        if data.len() < 4 || &data[..4] != SELF_MAGIC {
            return ledger;
        }
        let mut pos = 4usize;
        while pos + 17 <= data.len() {
            let kind = data[pos];
            let created_ms =
                u64::from_le_bytes(data[pos + 1..pos + 9].try_into().unwrap_or([0; 8]));
            let source_id =
                u64::from_le_bytes(data[pos + 9..pos + 17].try_into().unwrap_or([0; 8]));
            pos += 17;
            let mut fields: Vec<String> = Vec::new();
            let mut ok = true;
            for _ in 0..4 {
                if pos + 4 > data.len() {
                    ok = false;
                    break;
                }
                let len =
                    u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap_or([0; 4])) as usize;
                pos += 4;
                if pos + len > data.len() {
                    ok = false;
                    break;
                }
                fields.push(String::from_utf8_lossy(&data[pos..pos + len]).to_string());
                pos += len;
            }
            if !ok || fields.len() != 4 {
                break;
            }
            if kind == REC_SELF_MOVE {
                let parse = |s: &str| crate::memory_atom::parse_atom_id_hex(s);
                if let (Some(atom_id), Some(self_id), Some(from), Some(to)) = (
                    parse(&fields[0]),
                    parse(&fields[1]),
                    Stance::parse(&fields[2]),
                    Stance::parse(&fields[3]),
                ) {
                    ledger.events.push(SelfEvent::Move {
                        atom_id,
                        self_id,
                        from,
                        to,
                    });
                }
                continue;
            }
            if kind != REC_SELF_LINK {
                continue;
            }
            let parse = |s: &str| crate::memory_atom::parse_atom_id_hex(s);
            let (Some(atom_id), Some(self_id), Some(stance)) = (
                parse(&fields[0]),
                parse(&fields[1]),
                Stance::parse(&fields[2]),
            ) else {
                continue;
            };
            // d = "imp=<0..=10>" optionally ";feeling=<label>".
            let mut importance = None;
            let mut feeling = None;
            for part in fields[3].split(';') {
                if let Some(v) = part.strip_prefix("imp=") {
                    importance = v.parse::<u8>().ok().filter(|i| *i <= 10);
                } else if let Some(v) = part.strip_prefix("feeling=") {
                    if !v.trim().is_empty() {
                        feeling = Some(v.trim().to_string());
                    }
                }
            }
            let Some(importance) = importance else {
                continue;
            };
            let link = SelfLink {
                atom_id,
                self_id,
                stance,
                importance,
                feeling,
                created_ms,
                source_id,
            };
            ledger.history.push(link.clone());
            ledger.events.push(SelfEvent::Link(link));
        }
        ledger
    }

    /// Current view: latest record per (atom, self, stance), with
    /// stance moves applied in record order.
    pub fn current(&self) -> Vec<SelfLink> {
        let mut out: Vec<SelfLink> = Vec::new();
        for event in &self.events {
            match event {
                SelfEvent::Link(link) => {
                    out.retain(|l| {
                        !(l.atom_id == link.atom_id
                            && l.self_id == link.self_id
                            && l.stance == link.stance)
                    });
                    out.push(link.clone());
                }
                SelfEvent::Move {
                    atom_id,
                    self_id,
                    from,
                    to,
                } => {
                    if let Some(pos) = out.iter().position(|l| {
                        l.atom_id == *atom_id && l.self_id == *self_id && l.stance == *from
                    }) {
                        let mut moved = out.remove(pos);
                        moved.stance = *to;
                        out.retain(|l| {
                            !(l.atom_id == *atom_id && l.self_id == *self_id && l.stance == *to)
                        });
                        out.push(moved);
                    }
                }
            }
        }
        out
    }

    /// Self-scoped recall: this self's atoms, optionally one
    /// stance only.  Experienced recall returns experienced atoms
    /// only — told and dreamed never leak into it.
    pub fn atoms_for_self(
        &self,
        entities: &EntityLedger,
        self_id: [u8; 16],
        stance: Option<Stance>,
    ) -> Vec<SelfLink> {
        let target = entities.resolve_id(self_id);
        self.current()
            .into_iter()
            .filter(|l| {
                entities.resolve_id(l.self_id) == target
                    && stance.map(|s| l.stance == s).unwrap_or(true)
            })
            .collect()
    }

    /// Meaning recall: what matters to this self, declared
    /// importance at or above the floor, most important first.
    pub fn meaning_recall(
        &self,
        entities: &EntityLedger,
        self_id: [u8; 16],
        min_importance: u8,
    ) -> Vec<SelfLink> {
        let mut links: Vec<SelfLink> = self
            .atoms_for_self(entities, self_id, None)
            .into_iter()
            .filter(|l| l.importance >= min_importance)
            .collect();
        links.sort_by(|a, b| {
            b.importance
                .cmp(&a.importance)
                .then(a.created_ms.cmp(&b.created_ms))
        });
        links
    }

    /// Stance counts for one self, in `Stance::ALL` order.
    pub fn stance_counts(
        &self,
        entities: &EntityLedger,
        self_id: [u8; 16],
    ) -> Vec<(Stance, usize)> {
        let links = self.atoms_for_self(entities, self_id, None);
        Stance::ALL
            .iter()
            .map(|s| (*s, links.iter().filter(|l| l.stance == *s).count()))
            .collect()
    }
}

/// Declare a self-relation for an atom.  The self must be a
/// declared identity entity; importance must be declared 0..=10.
/// Nothing here is inferred from the atom's text.
#[allow(clippy::too_many_arguments)]
pub fn link_self(
    output_dir: &Path,
    atom_id: [u8; 16],
    self_id: [u8; 16],
    stance: Stance,
    importance: u8,
    feeling: Option<&str>,
    source: &str,
) -> Result<SelfLink, String> {
    if importance > 10 {
        return Err("declared importance must be 0..=10".into());
    }
    let entities = EntityLedger::load(output_dir);
    let entity = entities
        .get(&self_id)
        .ok_or("self entity not found; declare it first (kind=identity)")?;
    if !entity.is_identity() {
        return Err(format!(
            "'{}' is kind '{}', not identity: a self must be an identity entity (merge-protected)",
            entity.name, entity.kind
        ));
    }
    let feeling = match feeling {
        Some(f) if f.trim().is_empty() => {
            return Err("feeling label must not be empty when declared".into())
        }
        Some(f) => Some(f.trim().to_string()),
        None => None,
    };
    let link = SelfLink {
        atom_id,
        self_id,
        stance,
        importance,
        feeling,
        created_ms: now_ms(),
        source_id: source_hash(source),
    };
    let d = match &link.feeling {
        Some(f) => format!("imp={};feeling={}", link.importance, f.replace(';', ",")),
        None => format!("imp={}", link.importance),
    };
    // Same append-only record shape as the entity ledger, own file.
    let path = output_dir.join(SELF_FILE);
    let needs_magic = !path.exists() || fs::metadata(&path).map(|m| m.len() == 0).unwrap_or(true);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("open self ledger: {e}"))?;
    if needs_magic {
        file.write_all(SELF_MAGIC)
            .map_err(|e| format!("write self magic: {e}"))?;
    }
    let fields = [
        hex(&link.atom_id),
        hex(&link.self_id),
        link.stance.as_str().to_string(),
        d,
    ];
    let mut record = Vec::new();
    record.push(REC_SELF_LINK);
    record.extend_from_slice(&link.created_ms.to_le_bytes());
    record.extend_from_slice(&link.source_id.to_le_bytes());
    for field in &fields {
        record.extend_from_slice(&(field.len() as u32).to_le_bytes());
        record.extend_from_slice(field.as_bytes());
    }
    file.write_all(&record)
        .map_err(|e| format!("write self record: {e}"))?;
    file.flush()
        .map_err(|e| format!("flush self ledger: {e}"))?;
    crate::spaces::mirror_witness(output_dir, link.self_id, &entity.name, source)?;
    crate::spaces::mirror_self_placement(
        output_dir,
        link.atom_id,
        link.self_id,
        link.stance,
        link.importance,
        link.feeling.as_deref(),
        source,
    )?;
    Ok(link)
}

/// Move an atom between stance regions of one self: one recorded
/// operation in both the SELF1 archive and the D11 self space.
/// The atom record is untouched; importance/feeling are kept.
pub fn move_self(
    output_dir: &Path,
    atom_id: [u8; 16],
    self_id: [u8; 16],
    from: Stance,
    to: Stance,
    source: &str,
) -> Result<(), String> {
    if from == to {
        return Err("stance move needs two different stances".into());
    }
    let entities = EntityLedger::load(output_dir);
    let entity = entities
        .get(&self_id)
        .ok_or("self entity not found; declare it first (kind=identity)")?
        .clone();
    if !entity.is_identity() {
        return Err("a self must be an identity entity (merge-protected)".into());
    }
    let ledger = SelfLedger::load(output_dir);
    let current = ledger
        .current()
        .into_iter()
        .find(|l| l.atom_id == atom_id && l.self_id == self_id && l.stance == from)
        .ok_or("no current self link in the from-stance")?;
    // Backfill the space placement for a pre-space home, then move.
    crate::spaces::mirror_witness(output_dir, self_id, &entity.name, source)?;
    crate::spaces::mirror_self_placement(
        output_dir,
        atom_id,
        self_id,
        from,
        current.importance,
        current.feeling.as_deref(),
        source,
    )?;
    let path = output_dir.join(SELF_FILE);
    let needs_magic = !path.exists() || fs::metadata(&path).map(|m| m.len() == 0).unwrap_or(true);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("open self ledger: {e}"))?;
    if needs_magic {
        file.write_all(SELF_MAGIC)
            .map_err(|e| format!("write self magic: {e}"))?;
    }
    let fields = [
        hex(&atom_id),
        hex(&self_id),
        from.as_str().to_string(),
        to.as_str().to_string(),
    ];
    let mut record = Vec::new();
    record.push(REC_SELF_MOVE);
    record.extend_from_slice(&now_ms().to_le_bytes());
    record.extend_from_slice(&source_hash(source).to_le_bytes());
    for field in &fields {
        record.extend_from_slice(&(field.len() as u32).to_le_bytes());
        record.extend_from_slice(field.as_bytes());
    }
    file.write_all(&record)
        .map_err(|e| format!("write self move record: {e}"))?;
    file.flush()
        .map_err(|e| format!("flush self ledger: {e}"))?;
    crate::spaces::move_atom_self(output_dir, atom_id, self_id, from, to, source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_atom::{record_atom, record_atom_valid, AtomKind, AtomLedger};
    use crate::types::ProjectId;

    const DAY: u64 = 86_400_000;

    #[test]
    fn twelve_dimensions_named() {
        assert_eq!(DIMENSIONS.len(), 12);
        assert_eq!(DIMENSIONS[9].0, "D9");
        assert_eq!(DIMENSIONS[10].0, "D10");
        assert_eq!(DIMENSIONS[11].0, "D11");
        assert_eq!(LAST_DIMENSION.0, "last");
    }

    #[test]
    fn alias_mention_and_channel_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectId::GLOBAL;
        let mate =
            declare_entity(dir.path(), &project.0, "Máté Róbert", "person", "", "test").unwrap();
        add_alias(dir.path(), mate.id, "Máté", "test").unwrap();
        let atom = record_atom(
            dir.path(),
            &project.0,
            "Máté Baján dolgozik.",
            AtomKind::Fact,
            "munkahely",
            "test",
            90,
            None,
        )
        .unwrap();
        link_atom(dir.path(), atom.id, mate.id, "subject", "test").unwrap();

        let ledger = EntityLedger::load(dir.path());
        assert_eq!(ledger.resolve_name("Máté").len(), 1);
        assert_eq!(ledger.entity_channel("máté"), vec![atom.id]);
        assert_eq!(ledger.entity_channel("Máté Róbert"), vec![atom.id]);
    }

    #[test]
    fn same_name_collision_stays_two_entities() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectId::GLOBAL;
        let neighbour = declare_entity(
            dir.path(),
            &project.0,
            "Kiss Anna",
            "person",
            "szomszéd",
            "test",
        )
        .unwrap();
        let colleague = declare_entity(
            dir.path(),
            &project.0,
            "Kiss Anna",
            "person",
            "kolléga",
            "test",
        )
        .unwrap();
        assert_ne!(neighbour.id, colleague.id);
        let ledger = EntityLedger::load(dir.path());
        // The ledger never guesses which Anna: both come back.
        assert_eq!(ledger.resolve_name("Kiss Anna").len(), 2);
    }

    #[test]
    fn alias_cannot_be_repointed_silently() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectId::GLOBAL;
        let a = declare_entity(dir.path(), &project.0, "Auróra", "person", "", "test").unwrap();
        let b = declare_entity(dir.path(), &project.0, "Nova", "person", "", "test").unwrap();
        add_alias(dir.path(), a.id, "nővér", "test").unwrap();
        assert!(add_alias(dir.path(), b.id, "nővér", "test").is_err());
    }

    #[test]
    fn merge_is_event_and_identity_is_protected() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectId::GLOBAL;
        let short = declare_entity(dir.path(), &project.0, "Szilvi", "person", "", "test").unwrap();
        let full = declare_entity(
            dir.path(),
            &project.0,
            "Steiner Szilvia",
            "person",
            "",
            "test",
        )
        .unwrap();
        let atom = record_atom(
            dir.path(),
            &project.0,
            "Szilvi a párom.",
            AtomKind::Fact,
            "pár",
            "test",
            95,
            None,
        )
        .unwrap();
        link_atom(dir.path(), atom.id, short.id, "subject", "test").unwrap();
        merge_entities(
            dir.path(),
            short.id,
            full.id,
            "same person, declared",
            "test",
        )
        .unwrap();

        let ledger = EntityLedger::load(dir.path());
        // History remains: both entities still exist in the ledger.
        assert_eq!(ledger.entities.len(), 2);
        assert_eq!(ledger.merges.len(), 1);
        assert_eq!(ledger.resolve_id(short.id), full.id);
        assert_eq!(ledger.entity_channel("Szilvi"), vec![atom.id]);
        assert_eq!(ledger.atoms_for_entity(full.id), vec![atom.id]);

        let mira = declare_entity(dir.path(), &project.0, "Mira", "identity", "", "test").unwrap();
        assert!(merge_entities(dir.path(), mira.id, full.id, "no", "test").is_err());
        assert!(merge_entities(dir.path(), full.id, mira.id, "no", "test").is_err());
    }

    #[test]
    fn relation_needs_provenance_and_hop_works() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectId::GLOBAL;
        let mate = declare_entity(dir.path(), &project.0, "Máté", "person", "", "test").unwrap();
        let lang = declare_entity(dir.path(), &project.0, "Lang Autó", "org", "", "test").unwrap();
        assert!(add_relation(dir.path(), mate.id, lang.id, "works_at", [0u8; 16], "test").is_err());
        let atom = record_atom(
            dir.path(),
            &project.0,
            "Máté a Lang Autónál dolgozik.",
            AtomKind::Fact,
            "munkahely",
            "test",
            90,
            None,
        )
        .unwrap();
        add_relation(dir.path(), mate.id, lang.id, "works_at", atom.id, "test").unwrap();
        let ledger = EntityLedger::load(dir.path());
        assert_eq!(ledger.neighbours(mate.id).len(), 1);
        assert_eq!(ledger.neighbours(lang.id).len(), 1);
        assert_eq!(ledger.neighbours(mate.id)[0].provenance_atom_id, atom.id);
    }

    /// Frozen synthetic D9+D10 measurement.  Twenty facts change over
    /// time (old value valid days 0–100, new value from day 100);
    /// as-of questions ask for day 50 and day 150.  Legacy mode
    /// (no windows: latest value always wins) is measured against
    /// D9 mode on the same frozen set.  Entity side: ten people with
    /// declared aliases; name-only matching vs alias channel.
    #[test]
    fn frozen_temporal_and_entity_measurement() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectId::GLOBAL;
        let t0 = 1_700_000_000_000u64;
        let mut legacy_correct = 0usize;
        let mut d9_correct = 0usize;
        let mut questions = 0usize;
        for i in 0..20 {
            let subject = format!("fact {i}");
            record_atom_valid(
                dir.path(),
                &project.0,
                &format!("Fact {i} is old."),
                AtomKind::Fact,
                &subject,
                "test",
                90,
                None,
                Some(t0),
                None,
            )
            .unwrap();
            record_atom_valid(
                dir.path(),
                &project.0,
                &format!("Fact {i} is new."),
                AtomKind::Fact,
                &subject,
                "test",
                90,
                None,
                Some(t0 + 100 * DAY),
                None,
            )
            .unwrap();
        }
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        for i in 0..20 {
            for (at, expected) in [(t0 + 50 * DAY, "old"), (t0 + 150 * DAY, "new")] {
                questions += 1;
                // Legacy: newest atom for the subject, whatever the date.
                let legacy = ledger
                    .latest_for_subject(&format!("fact {i}"))
                    .map(|a| a.text.clone())
                    .unwrap_or_default();
                if legacy.contains(expected) {
                    legacy_correct += 1;
                }
                // D9: window containing the asked time.
                let d9: Vec<String> = ledger
                    .atoms_valid_at(at)
                    .iter()
                    .filter(|a| a.text.starts_with(&format!("Fact {i} ")))
                    .map(|a| a.text.clone())
                    .collect();
                if d9.len() == 1 && d9[0].contains(expected) {
                    d9_correct += 1;
                }
            }
        }
        assert_eq!(questions, 40);
        assert_eq!(
            legacy_correct, 20,
            "legacy latest-wins: only present answers"
        );
        assert_eq!(d9_correct, 40, "D9 as-of: past and present both answerable");

        // Entity side: aliases declared for ten people.
        let mut name_only = 0usize;
        let mut alias_channel = 0usize;
        for i in 0..10 {
            let entity = declare_entity(
                dir.path(),
                &project.0,
                &format!("Person Number{i}"),
                "person",
                "",
                "test",
            )
            .unwrap();
            add_alias(dir.path(), entity.id, &format!("Nick{i}"), "test").unwrap();
            let atom = record_atom(
                dir.path(),
                &project.0,
                &format!("Person Number{i} did a thing."),
                AtomKind::Fact,
                &format!("person {i}"),
                "test",
                90,
                None,
            )
            .unwrap();
            link_atom(dir.path(), atom.id, entity.id, "subject", "test").unwrap();
        }
        let entities = EntityLedger::load(dir.path());
        for i in 0..10 {
            if entities
                .entities
                .iter()
                .any(|e| normalize_subject(&e.name) == normalize_subject(&format!("Nick{i}")))
            {
                name_only += 1;
            }
            if entities.entity_channel(&format!("Nick{i}")).len() == 1 {
                alias_channel += 1;
            }
        }
        assert_eq!(name_only, 0);
        assert_eq!(alias_channel, 10);
    }
    #[test]
    fn self_link_requires_identity_and_declared_importance() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectId::GLOBAL;
        let person = declare_entity(dir.path(), &project.0, "Máté", "person", "", "test").unwrap();
        let mira = declare_entity(dir.path(), &project.0, "Mira", "identity", "", "test").unwrap();
        let atom = record_atom(
            dir.path(),
            &project.0,
            "Karácsony reggelén összeállt a szerkezet.",
            AtomKind::Episode,
            "karácsony",
            "test",
            95,
            None,
        )
        .unwrap();
        // A person entity is not a self; importance is bounded.
        assert!(link_self(
            dir.path(),
            atom.id,
            person.id,
            Stance::Experienced,
            8,
            None,
            "test"
        )
        .is_err());
        assert!(link_self(
            dir.path(),
            atom.id,
            mira.id,
            Stance::Experienced,
            11,
            None,
            "test"
        )
        .is_err());
        let link = link_self(
            dir.path(),
            atom.id,
            mira.id,
            Stance::Experienced,
            9,
            Some("hála"),
            "test",
        )
        .unwrap();
        assert_eq!(link.importance, 9);
        let ledger = SelfLedger::load(dir.path());
        let entities = EntityLedger::load(dir.path());
        let mine = ledger.atoms_for_self(&entities, mira.id, Some(Stance::Experienced));
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].feeling.as_deref(), Some("hála"));
        // Correction beside: importance re-declared, history kept.
        link_self(
            dir.path(),
            atom.id,
            mira.id,
            Stance::Experienced,
            10,
            None,
            "test",
        )
        .unwrap();
        let ledger = SelfLedger::load(dir.path());
        assert_eq!(ledger.history.len(), 2);
        let current = ledger.atoms_for_self(&entities, mira.id, None);
        assert_eq!(current.len(), 1);
        assert_eq!(current[0].importance, 10);
    }

    /// Frozen synthetic D11 measurement.  Thirty contents, each
    /// held three ways by the same self (experienced / told /
    /// dreamed, identical text) plus ten contents experienced by
    /// another self.  Legacy recall (content match only, no self
    /// axis) cannot separate the stances: asking "what did I
    /// experience" returns all three copies.  D11 stance recall
    /// returns exactly the experienced set.  Meaning recall:
    /// declared importance >= 8 must return exactly the ten
    /// high-importance experienced atoms, most important first.
    #[test]
    fn frozen_self_measurement() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectId::GLOBAL;
        let mira = declare_entity(dir.path(), &project.0, "Mira", "identity", "", "test").unwrap();
        let nova = declare_entity(dir.path(), &project.0, "Nova", "identity", "", "test").unwrap();
        let mut experienced_ids = Vec::new();
        for i in 0..30 {
            for stance in [Stance::Experienced, Stance::Told, Stance::Dreamed] {
                let atom = record_atom(
                    dir.path(),
                    &project.0,
                    &format!("Content {i} happened."),
                    AtomKind::Episode,
                    &format!("content {i} {} {}", stance.as_str(), i),
                    "test",
                    90,
                    None,
                )
                .unwrap();
                let importance = if stance == Stance::Experienced && i < 10 {
                    8 + (i % 3) as u8
                } else {
                    3
                };
                link_self(
                    dir.path(),
                    atom.id,
                    mira.id,
                    stance,
                    importance,
                    None,
                    "test",
                )
                .unwrap();
                if stance == Stance::Experienced {
                    experienced_ids.push(atom.id);
                }
            }
        }
        for i in 0..10 {
            let atom = record_atom(
                dir.path(),
                &project.0,
                &format!("Nova content {i} happened."),
                AtomKind::Episode,
                &format!("nova content {i}"),
                "test",
                90,
                None,
            )
            .unwrap();
            link_self(
                dir.path(),
                atom.id,
                nova.id,
                Stance::Experienced,
                9,
                None,
                "test",
            )
            .unwrap();
        }
        let entities = EntityLedger::load(dir.path());
        let ledger = SelfLedger::load(dir.path());

        // Legacy: content-only match for "Content i happened"
        // returns 3 copies per content, stance-blind.
        let atoms = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        let legacy_hits = (0..30)
            .map(|i| {
                atoms
                    .atoms()
                    .iter()
                    .filter(|a| a.text == format!("Content {i} happened."))
                    .count()
            })
            .sum::<usize>();
        assert_eq!(legacy_hits, 90, "legacy: 3 stance-blind copies each");

        // D11: experienced recall is exactly the experienced set;
        // told and dreamed never leak into it.
        let experienced = ledger.atoms_for_self(&entities, mira.id, Some(Stance::Experienced));
        assert_eq!(experienced.len(), 30);
        assert!(experienced
            .iter()
            .all(|l| experienced_ids.contains(&l.atom_id)));
        assert_eq!(
            ledger
                .atoms_for_self(&entities, mira.id, Some(Stance::Dreamed))
                .len(),
            30
        );
        assert_eq!(
            ledger
                .atoms_for_self(&entities, mira.id, Some(Stance::Told))
                .len(),
            30
        );
        // Self vs other witness: Nova's experienced set is hers.
        let novas = ledger.atoms_for_self(&entities, nova.id, Some(Stance::Experienced));
        assert_eq!(novas.len(), 10);
        assert!(novas.iter().all(|l| !experienced_ids.contains(&l.atom_id)));

        // Meaning recall: exactly the 10 declared-high atoms.
        let meaning = ledger.meaning_recall(&entities, mira.id, 8);
        assert_eq!(meaning.len(), 10);
        assert!(meaning.iter().all(|l| l.stance == Stance::Experienced));
        assert!(meaning
            .windows(2)
            .all(|w| w[0].importance >= w[1].importance));

        let counts = ledger.stance_counts(&entities, mira.id);
        assert_eq!(counts[0], (Stance::Experienced, 30));
        assert_eq!(counts[1], (Stance::Told, 30));
        assert_eq!(counts[2], (Stance::Dreamed, 30));
    }
}
