//! The eleven dimensions: D0–D8 zoom, D9 time, D10 entity.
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

/// The eleven dimensions, in order.  D0–D8 zoom (decomposition
/// depth); D9 and D10 are the orthogonal axes added 2026-12-25.
pub const DIMENSIONS: [(&str, &str); 11] = [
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
];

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
    )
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
    )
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
    )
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
    Ok(event)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_atom::{record_atom, record_atom_valid, AtomKind, AtomLedger};
    use crate::types::ProjectId;

    const DAY: u64 = 86_400_000;

    #[test]
    fn eleven_dimensions_named() {
        assert_eq!(DIMENSIONS.len(), 11);
        assert_eq!(DIMENSIONS[9].0, "D9");
        assert_eq!(DIMENSIONS[10].0, "D10");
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
}
