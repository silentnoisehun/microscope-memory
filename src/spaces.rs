//! D9/D10/D11 as spaces, not atom fields.
//!
//! Máté's correction (2026-12-25): the newest dimensions belong on
//! the structure, not on the atom.  An atom is one claim with a
//! stable id; it should not carry a copy of when it was true, who it
//! is about, and whose memory it is on every record.  Those meanings
//! live once, in three spaces the atom is placed in:
//!
//! * **D9 time space** (`time_space.bin`, `TSP1`) — anchors/epochs
//!   with validity windows; an atom holds a thin placement key to
//!   one anchor.  As-of is a slice of the space.  Atoms with no
//!   placement are `unanchored` legacy: unknown time is open, never
//!   an invented date.
//! * **D10 entity space** (`entity_space.bin`, `ESP1`) — entity
//!   nodes, declared alias edges, relation edges with provenance,
//!   merge events, and atom placements.  Renaming a node is one
//!   recorded edit; every placed atom is correct immediately.
//! * **D11 self space** (`self_space.bin`, `SSP1`) — witness
//!   viewpoints and stance regions (experienced / told / dreamed /
//!   feared / hoped / promised).  Importance is the declared
//!   curvature toward the witness.  Several witnesses can hold the
//!   same atom differently; the space stores the conflict, it does
//!   not decide it.  Moving an atom between stance regions is one
//!   space operation; the atom record is untouched.
//!
//! The MAT1 atom ledger is unchanged.  The older sidecars
//! (`memory_atom_validity.bin`, `entities.bin`, `self.bin`) remain
//! readable archives: dimension writes dual-write into the spaces,
//! `build_spaces` migrates an existing home idempotently, and
//! `check_spaces` compares old and new query answers and reports
//! legacy counts honestly instead of inventing positions.
//!
//! The last dimension is still only held: D11 is a viewpoint space,
//! not proof of selfhood, and nothing here claims consciousness.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::dimensions::{EntityLedger, SelfLedger, Stance};
use crate::memory_atom::{normalize_subject, AtomLedger, AtomRelation};

pub const TIME_SPACE_FILE: &str = "time_space.bin";
pub const ENTITY_SPACE_FILE: &str = "entity_space.bin";
pub const SELF_SPACE_FILE: &str = "self_space.bin";

const TIME_MAGIC: &[u8; 4] = b"TSP1";
const ENTITY_MAGIC: &[u8; 4] = b"ESP1";
const SELF_MAGIC: &[u8; 4] = b"SSP1";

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

fn parse_id(s: &str) -> Option<[u8; 16]> {
    crate::memory_atom::parse_atom_id_hex(s)
}

fn opt_ms(value: Option<u64>) -> String {
    value.map(|v| v.to_string()).unwrap_or_default()
}

fn parse_opt_ms(s: &str) -> Option<u64> {
    if s.is_empty() {
        None
    } else {
        s.parse().ok()
    }
}

// Append-only record shared by the three space files: kind, created,
// source, then four length-prefixed string fields.  Ids travel as
// 32-hex strings, exactly like the dimension sidecars they succeed.
fn append_record(
    output_dir: &Path,
    file: &str,
    magic: &[u8; 4],
    kind: u8,
    source: &str,
    fields: [&str; 4],
) -> Result<(), String> {
    fs::create_dir_all(output_dir).map_err(|e| format!("create output dir: {e}"))?;
    let path = output_dir.join(file);
    let needs_magic = !path.exists() || fs::metadata(&path).map(|m| m.len() == 0).unwrap_or(true);
    let mut handle = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("open {file}: {e}"))?;
    if needs_magic {
        handle
            .write_all(magic)
            .map_err(|e| format!("write {file} magic: {e}"))?;
    }
    let mut record = Vec::new();
    record.push(kind);
    record.extend_from_slice(&now_ms().to_le_bytes());
    record.extend_from_slice(&source_hash(source).to_le_bytes());
    for field in fields {
        record.extend_from_slice(&(field.len() as u32).to_le_bytes());
        record.extend_from_slice(field.as_bytes());
    }
    handle
        .write_all(&record)
        .map_err(|e| format!("write {file} record: {e}"))?;
    handle.flush().map_err(|e| format!("flush {file}: {e}"))?;
    Ok(())
}

struct RawRecord {
    kind: u8,
    created_ms: u64,
    source_id: u64,
    fields: [String; 4],
}

fn load_records(output_dir: &Path, file: &str, magic: &[u8; 4]) -> Vec<RawRecord> {
    let Ok(data) = fs::read(output_dir.join(file)) else {
        return Vec::new();
    };
    if data.len() < 4 || &data[..4] != magic {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut pos = 4usize;
    while pos + 17 <= data.len() {
        let kind = data[pos];
        let created_ms = u64::from_le_bytes(data[pos + 1..pos + 9].try_into().unwrap_or([0; 8]));
        let source_id = u64::from_le_bytes(data[pos + 9..pos + 17].try_into().unwrap_or([0; 8]));
        pos += 17;
        let mut fields: Vec<String> = Vec::new();
        let mut ok = true;
        for _ in 0..4 {
            if pos + 4 > data.len() {
                ok = false;
                break;
            }
            let len = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap_or([0; 4])) as usize;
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
        out.push(RawRecord {
            kind,
            created_ms,
            source_id,
            fields: [
                fields[0].clone(),
                fields[1].clone(),
                fields[2].clone(),
                fields[3].clone(),
            ],
        });
    }
    out
}

// ─── D9 time space ──────────────────────────────────────────────────

const T_ANCHOR: u8 = 1; // a=id b=label c=from_ms d=until_ms
const T_PLACEMENT: u8 = 2; // a=atom b=anchor

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeAnchor {
    pub id: [u8; 16],
    pub label: String,
    pub valid_from_ms: Option<u64>,
    pub valid_until_ms: Option<u64>,
    pub created_ms: u64,
    pub source_id: u64,
}

impl TimeAnchor {
    pub fn contains(&self, t_ms: u64) -> bool {
        self.valid_from_ms.map(|from| t_ms >= from).unwrap_or(true)
            && self
                .valid_until_ms
                .map(|until| t_ms < until)
                .unwrap_or(true)
    }
}

#[derive(Clone, Debug, Default)]
pub struct TimeSpace {
    pub anchors: Vec<TimeAnchor>,
    /// Placement history, oldest first.  The current placement of an
    /// atom is its latest record; history stays readable.
    pub placements: Vec<([u8; 16], [u8; 16])>,
}

impl TimeSpace {
    pub fn load(output_dir: &Path) -> Self {
        let mut space = Self::default();
        for rec in load_records(output_dir, TIME_SPACE_FILE, TIME_MAGIC) {
            match rec.kind {
                T_ANCHOR => {
                    if let Some(id) = parse_id(&rec.fields[0]) {
                        if !space.anchors.iter().any(|a| a.id == id) {
                            space.anchors.push(TimeAnchor {
                                id,
                                label: rec.fields[1].clone(),
                                valid_from_ms: parse_opt_ms(&rec.fields[2]),
                                valid_until_ms: parse_opt_ms(&rec.fields[3]),
                                created_ms: rec.created_ms,
                                source_id: rec.source_id,
                            });
                        }
                    }
                }
                T_PLACEMENT => {
                    if let (Some(atom), Some(anchor)) =
                        (parse_id(&rec.fields[0]), parse_id(&rec.fields[1]))
                    {
                        space.placements.push((atom, anchor));
                    }
                }
                _ => {}
            }
        }
        space
    }

    pub fn anchor(&self, id: &[u8; 16]) -> Option<&TimeAnchor> {
        self.anchors.iter().find(|a| &a.id == id)
    }

    /// Current placement per atom (latest record wins).
    pub fn current_placements(&self) -> HashMap<[u8; 16], [u8; 16]> {
        let mut out = HashMap::new();
        for (atom, anchor) in &self.placements {
            out.insert(*atom, *anchor);
        }
        out
    }

    pub fn window_of(&self, atom_id: &[u8; 16]) -> Option<(Option<u64>, Option<u64>)> {
        let current = self.current_placements();
        let anchor = self.anchor(current.get(atom_id)?)?;
        Some((anchor.valid_from_ms, anchor.valid_until_ms))
    }

    /// Anchored atoms whose anchor contains `t_ms`: one slice of
    /// the time space.  Unanchored legacy atoms are not in the
    /// slice; `atoms_valid_at` adds them back as open/unknown.
    pub fn slice(&self, t_ms: u64) -> Vec<[u8; 16]> {
        let mut out: Vec<[u8; 16]> = self
            .current_placements()
            .into_iter()
            .filter(|(_, anchor_id)| {
                self.anchor(anchor_id)
                    .map(|a| a.contains(t_ms))
                    .unwrap_or(false)
            })
            .map(|(atom, _)| atom)
            .collect();
        out.sort();
        out
    }

    /// Old D9 semantics through the space: anchored atoms in the
    /// slice plus unanchored legacy atoms (unknown = open).
    pub fn atoms_valid_at(&self, t_ms: u64, all_atoms: &[[u8; 16]]) -> Vec<[u8; 16]> {
        let current = self.current_placements();
        let mut out: Vec<[u8; 16]> = all_atoms
            .iter()
            .copied()
            .filter(|atom| match current.get(atom) {
                Some(anchor_id) => self
                    .anchor(anchor_id)
                    .map(|a| a.contains(t_ms))
                    .unwrap_or(true),
                None => true,
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

/// Deterministic anchor id for a declared window/epoch.
pub fn time_anchor_id(
    label: &str,
    valid_from_ms: Option<u64>,
    valid_until_ms: Option<u64>,
) -> [u8; 16] {
    sha16(&[
        b"time-anchor",
        normalize_subject(label).as_bytes(),
        opt_ms(valid_from_ms).as_bytes(),
        opt_ms(valid_until_ms).as_bytes(),
    ])
}

pub fn declare_time_anchor(
    output_dir: &Path,
    label: &str,
    valid_from_ms: Option<u64>,
    valid_until_ms: Option<u64>,
    source: &str,
) -> Result<TimeAnchor, String> {
    if label.trim().is_empty() {
        return Err("time anchor label must not be empty".into());
    }
    if let (Some(from), Some(until)) = (valid_from_ms, valid_until_ms) {
        if from >= until {
            return Err("time anchor window must satisfy valid_from < valid_until".into());
        }
    }
    let id = time_anchor_id(label, valid_from_ms, valid_until_ms);
    let space = TimeSpace::load(output_dir);
    if let Some(existing) = space.anchor(&id) {
        return Ok(existing.clone());
    }
    append_record(
        output_dir,
        TIME_SPACE_FILE,
        TIME_MAGIC,
        T_ANCHOR,
        source,
        [
            &hex(&id),
            label.trim(),
            &opt_ms(valid_from_ms),
            &opt_ms(valid_until_ms),
        ],
    )?;
    Ok(TimeAnchor {
        id,
        label: label.trim().to_string(),
        valid_from_ms,
        valid_until_ms,
        created_ms: now_ms(),
        source_id: source_hash(source),
    })
}

pub fn place_atom_time(
    output_dir: &Path,
    atom_id: [u8; 16],
    anchor_id: [u8; 16],
    source: &str,
) -> Result<(), String> {
    let space = TimeSpace::load(output_dir);
    if space.anchor(&anchor_id).is_none() {
        return Err("time anchor not found; declare it first".into());
    }
    if space.current_placements().get(&atom_id) == Some(&anchor_id) {
        return Ok(());
    }
    append_record(
        output_dir,
        TIME_SPACE_FILE,
        TIME_MAGIC,
        T_PLACEMENT,
        source,
        [&hex(&atom_id), &hex(&anchor_id), "", ""],
    )
}

/// Dual-write mirror for the VAL1 sidecar: the declared window
/// becomes one shared anchor, the atom one thin placement.
pub(crate) fn mirror_validity(
    output_dir: &Path,
    atom_id: [u8; 16],
    valid_from_ms: Option<u64>,
    valid_until_ms: Option<u64>,
    source: &str,
) -> Result<(), String> {
    if valid_from_ms.is_none() && valid_until_ms.is_none() {
        return Ok(());
    }
    let label = format!(
        "validity:{}..{}",
        opt_ms(valid_from_ms),
        opt_ms(valid_until_ms)
    );
    let anchor = declare_time_anchor(output_dir, &label, valid_from_ms, valid_until_ms, source)?;
    place_atom_time(output_dir, atom_id, anchor.id, source)
}

// ─── D10 entity space ───────────────────────────────────────────────

const E_NODE: u8 = 1; // a=id b=name c=kind d=disambiguator
const E_ALIAS: u8 = 2; // a=entity b=alias
const E_PLACEMENT: u8 = 3; // a=atom b=entity c=role
const E_RELATION: u8 = 4; // a=from b=to c=kind d=provenance_atom
const E_MERGE: u8 = 5; // a=from b=into c=reason
const E_RENAME: u8 = 6; // a=entity b=new_name

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntityNode {
    pub id: [u8; 16],
    pub name: String,
    pub kind: String,
    pub disambiguator: String,
    pub created_ms: u64,
    pub source_id: u64,
}

impl EntityNode {
    pub fn is_identity(&self) -> bool {
        self.kind.eq_ignore_ascii_case("identity")
    }
}

#[derive(Clone, Debug)]
pub struct EntityPlacement {
    pub atom_id: [u8; 16],
    pub entity_id: [u8; 16],
    pub role: String,
}

#[derive(Clone, Debug)]
pub struct SpaceRelation {
    pub from_id: [u8; 16],
    pub to_id: [u8; 16],
    pub kind: String,
    pub provenance_atom_id: [u8; 16],
}

#[derive(Clone, Debug, Default)]
pub struct EntitySpace {
    pub nodes: Vec<EntityNode>,
    pub aliases: Vec<([u8; 16], String)>,
    pub placements: Vec<EntityPlacement>,
    pub relations: Vec<SpaceRelation>,
    pub merges: Vec<([u8; 16], [u8; 16], String)>,
    pub renames: Vec<([u8; 16], String)>,
}

impl EntitySpace {
    pub fn load(output_dir: &Path) -> Self {
        let mut space = Self::default();
        for rec in load_records(output_dir, ENTITY_SPACE_FILE, ENTITY_MAGIC) {
            match rec.kind {
                E_NODE => {
                    if let Some(id) = parse_id(&rec.fields[0]) {
                        if !space.nodes.iter().any(|n| n.id == id) {
                            space.nodes.push(EntityNode {
                                id,
                                name: rec.fields[1].clone(),
                                kind: rec.fields[2].clone(),
                                disambiguator: rec.fields[3].clone(),
                                created_ms: rec.created_ms,
                                source_id: rec.source_id,
                            });
                        }
                    }
                }
                E_ALIAS => {
                    if let Some(id) = parse_id(&rec.fields[0]) {
                        space.aliases.push((id, rec.fields[1].clone()));
                    }
                }
                E_PLACEMENT => {
                    if let (Some(atom), Some(entity)) =
                        (parse_id(&rec.fields[0]), parse_id(&rec.fields[1]))
                    {
                        space.placements.push(EntityPlacement {
                            atom_id: atom,
                            entity_id: entity,
                            role: rec.fields[2].clone(),
                        });
                    }
                }
                E_RELATION => {
                    if let (Some(from), Some(to), Some(prov)) = (
                        parse_id(&rec.fields[0]),
                        parse_id(&rec.fields[1]),
                        parse_id(&rec.fields[3]),
                    ) {
                        space.relations.push(SpaceRelation {
                            from_id: from,
                            to_id: to,
                            kind: rec.fields[2].clone(),
                            provenance_atom_id: prov,
                        });
                    }
                }
                E_MERGE => {
                    if let (Some(from), Some(into)) =
                        (parse_id(&rec.fields[0]), parse_id(&rec.fields[1]))
                    {
                        space.merges.push((from, into, rec.fields[2].clone()));
                    }
                }
                E_RENAME => {
                    if let Some(id) = parse_id(&rec.fields[0]) {
                        // One edit in the space; every placed atom
                        // resolves under the new name immediately.
                        if let Some(node) = space.nodes.iter_mut().find(|n| n.id == id) {
                            node.name = rec.fields[1].clone();
                        }
                        space.renames.push((id, rec.fields[1].clone()));
                    }
                }
                _ => {}
            }
        }
        space
    }

    pub fn node(&self, id: &[u8; 16]) -> Option<&EntityNode> {
        self.nodes.iter().find(|n| &n.id == id)
    }

    pub fn resolve_id(&self, id: [u8; 16]) -> [u8; 16] {
        let mut current = id;
        for _ in 0..64 {
            match self
                .merges
                .iter()
                .rev()
                .find(|(from, _, _)| *from == current)
            {
                Some((_, into, _)) if *into != current => current = *into,
                _ => break,
            }
        }
        current
    }

    /// Name/alias resolution.  Same-name collisions return every
    /// match; the space never guesses.
    pub fn resolve_name(&self, name: &str) -> Vec<&EntityNode> {
        let wanted = normalize_subject(name);
        let mut ids: Vec<[u8; 16]> = Vec::new();
        for node in &self.nodes {
            if normalize_subject(&node.name) == wanted {
                ids.push(self.resolve_id(node.id));
            }
        }
        for (entity_id, alias) in &self.aliases {
            if normalize_subject(alias) == wanted {
                ids.push(self.resolve_id(*entity_id));
            }
        }
        ids.sort();
        ids.dedup();
        ids.iter().filter_map(|id| self.node(id)).collect()
    }

    pub fn atoms_for_entity(&self, entity_id: [u8; 16]) -> Vec<[u8; 16]> {
        let target = self.resolve_id(entity_id);
        let mut out: Vec<[u8; 16]> = Vec::new();
        for placement in &self.placements {
            if self.resolve_id(placement.entity_id) == target && !out.contains(&placement.atom_id) {
                out.push(placement.atom_id);
            }
        }
        out
    }

    pub fn entity_channel(&self, name: &str) -> Vec<[u8; 16]> {
        let mut out: Vec<[u8; 16]> = Vec::new();
        for node in self.resolve_name(name) {
            for atom in self.atoms_for_entity(node.id) {
                if !out.contains(&atom) {
                    out.push(atom);
                }
            }
        }
        out
    }

    pub fn neighbours(&self, entity_id: [u8; 16]) -> Vec<&SpaceRelation> {
        let target = self.resolve_id(entity_id);
        self.relations
            .iter()
            .filter(|edge| {
                self.resolve_id(edge.from_id) == target || self.resolve_id(edge.to_id) == target
            })
            .collect()
    }
}

pub(crate) fn mirror_entity_node(
    output_dir: &Path,
    id: [u8; 16],
    name: &str,
    kind: &str,
    disambiguator: &str,
    source: &str,
) -> Result<(), String> {
    let space = EntitySpace::load(output_dir);
    if space.node(&id).is_some() {
        return Ok(());
    }
    append_record(
        output_dir,
        ENTITY_SPACE_FILE,
        ENTITY_MAGIC,
        E_NODE,
        source,
        [&hex(&id), name.trim(), kind.trim(), disambiguator.trim()],
    )
}

pub(crate) fn mirror_alias(
    output_dir: &Path,
    entity_id: [u8; 16],
    alias: &str,
    source: &str,
) -> Result<(), String> {
    let space = EntitySpace::load(output_dir);
    let wanted = normalize_subject(alias);
    if space
        .aliases
        .iter()
        .any(|(owner, existing)| *owner == entity_id && normalize_subject(existing) == wanted)
    {
        return Ok(());
    }
    append_record(
        output_dir,
        ENTITY_SPACE_FILE,
        ENTITY_MAGIC,
        E_ALIAS,
        source,
        [&hex(&entity_id), alias.trim(), "", ""],
    )
}

pub(crate) fn mirror_entity_placement(
    output_dir: &Path,
    atom_id: [u8; 16],
    entity_id: [u8; 16],
    role: &str,
    source: &str,
) -> Result<(), String> {
    let space = EntitySpace::load(output_dir);
    if space
        .placements
        .iter()
        .any(|p| p.atom_id == atom_id && p.entity_id == entity_id && p.role == role.trim())
    {
        return Ok(());
    }
    append_record(
        output_dir,
        ENTITY_SPACE_FILE,
        ENTITY_MAGIC,
        E_PLACEMENT,
        source,
        [&hex(&atom_id), &hex(&entity_id), role.trim(), ""],
    )
}

pub(crate) fn mirror_relation(
    output_dir: &Path,
    from_id: [u8; 16],
    to_id: [u8; 16],
    kind: &str,
    provenance_atom_id: [u8; 16],
    source: &str,
) -> Result<(), String> {
    let space = EntitySpace::load(output_dir);
    if space.relations.iter().any(|r| {
        r.from_id == from_id
            && r.to_id == to_id
            && r.kind == kind.trim()
            && r.provenance_atom_id == provenance_atom_id
    }) {
        return Ok(());
    }
    append_record(
        output_dir,
        ENTITY_SPACE_FILE,
        ENTITY_MAGIC,
        E_RELATION,
        source,
        [
            &hex(&from_id),
            &hex(&to_id),
            kind.trim(),
            &hex(&provenance_atom_id),
        ],
    )
}

pub(crate) fn mirror_merge(
    output_dir: &Path,
    from_id: [u8; 16],
    into_id: [u8; 16],
    reason: &str,
    source: &str,
) -> Result<(), String> {
    let space = EntitySpace::load(output_dir);
    if space
        .merges
        .iter()
        .any(|(from, into, _)| *from == from_id && *into == into_id)
    {
        return Ok(());
    }
    append_record(
        output_dir,
        ENTITY_SPACE_FILE,
        ENTITY_MAGIC,
        E_MERGE,
        source,
        [&hex(&from_id), &hex(&into_id), reason.trim(), ""],
    )
}

/// Rename a node in the space: one recorded edit, aliases keep
/// resolving, placed atoms need no rewrite.  Refused when the new
/// name already names or aliases a different entity.
pub fn rename_entity_space(
    output_dir: &Path,
    entity_id: [u8; 16],
    new_name: &str,
    source: &str,
) -> Result<(), String> {
    if new_name.trim().is_empty() {
        return Err("entity name must not be empty".into());
    }
    let space = EntitySpace::load(output_dir);
    let node = space
        .node(&entity_id)
        .ok_or("entity node not found in space")?;
    if normalize_subject(&node.name) == normalize_subject(new_name) {
        return Ok(());
    }
    let wanted = normalize_subject(new_name);
    for other in &space.nodes {
        if space.resolve_id(other.id) != space.resolve_id(entity_id)
            && normalize_subject(&other.name) == wanted
        {
            return Err(format!(
                "name '{new_name}' already names a different entity"
            ));
        }
    }
    for (owner, alias) in &space.aliases {
        if space.resolve_id(*owner) != space.resolve_id(entity_id)
            && normalize_subject(alias) == wanted
        {
            return Err(format!(
                "name '{new_name}' is an alias of a different entity"
            ));
        }
    }
    append_record(
        output_dir,
        ENTITY_SPACE_FILE,
        ENTITY_MAGIC,
        E_RENAME,
        source,
        [&hex(&entity_id), new_name.trim(), "", ""],
    )
}

// ─── D11 self space ─────────────────────────────────────────────────

const S_WITNESS: u8 = 1; // a=witness b=name
const S_PLACEMENT: u8 = 2; // a=atom b=witness c=stance d=imp/feeling
const S_MOVE: u8 = 3; // a=atom b=witness c=from_stance d=to_stance

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Witness {
    pub id: [u8; 16],
    pub name: String,
    pub created_ms: u64,
    pub source_id: u64,
}

/// One atom placed in one witness viewpoint, in one stance region.
/// Importance is declared curvature toward the witness, never
/// inferred; feeling is a declared label, never derived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelfPlacement {
    pub atom_id: [u8; 16],
    pub witness_id: [u8; 16],
    pub stance: Stance,
    pub importance: u8,
    pub feeling: Option<String>,
    pub created_ms: u64,
    pub source_id: u64,
}

#[derive(Clone, Debug)]
enum SelfEvent {
    Place(SelfPlacement),
    Move {
        atom_id: [u8; 16],
        witness_id: [u8; 16],
        from: Stance,
        to: Stance,
    },
}

#[derive(Clone, Debug, Default)]
pub struct SelfSpace {
    pub witnesses: Vec<Witness>,
    events: Vec<SelfEvent>,
}

fn parse_imp_feeling(field: &str) -> Option<(u8, Option<String>)> {
    let mut importance = None;
    let mut feeling = None;
    for part in field.split(';') {
        if let Some(v) = part.strip_prefix("imp=") {
            importance = v.parse::<u8>().ok().filter(|i| *i <= 10);
        } else if let Some(v) = part.strip_prefix("feeling=") {
            if !v.trim().is_empty() {
                feeling = Some(v.trim().to_string());
            }
        }
    }
    importance.map(|imp| (imp, feeling))
}

fn imp_feeling(importance: u8, feeling: Option<&str>) -> String {
    match feeling {
        Some(f) => format!("imp={};feeling={}", importance, f.replace(';', ",")),
        None => format!("imp={importance}"),
    }
}

impl SelfSpace {
    pub fn load(output_dir: &Path) -> Self {
        let mut space = Self::default();
        for rec in load_records(output_dir, SELF_SPACE_FILE, SELF_MAGIC) {
            match rec.kind {
                S_WITNESS => {
                    if let Some(id) = parse_id(&rec.fields[0]) {
                        if !space.witnesses.iter().any(|w| w.id == id) {
                            space.witnesses.push(Witness {
                                id,
                                name: rec.fields[1].clone(),
                                created_ms: rec.created_ms,
                                source_id: rec.source_id,
                            });
                        }
                    }
                }
                S_PLACEMENT => {
                    let parsed = (
                        parse_id(&rec.fields[0]),
                        parse_id(&rec.fields[1]),
                        Stance::parse(&rec.fields[2]),
                        parse_imp_feeling(&rec.fields[3]),
                    );
                    if let (Some(atom), Some(witness), Some(stance), Some((imp, feeling))) = parsed
                    {
                        space.events.push(SelfEvent::Place(SelfPlacement {
                            atom_id: atom,
                            witness_id: witness,
                            stance,
                            importance: imp,
                            feeling,
                            created_ms: rec.created_ms,
                            source_id: rec.source_id,
                        }));
                    }
                }
                S_MOVE => {
                    let parsed = (
                        parse_id(&rec.fields[0]),
                        parse_id(&rec.fields[1]),
                        Stance::parse(&rec.fields[2]),
                        Stance::parse(&rec.fields[3]),
                    );
                    if let (Some(atom), Some(witness), Some(from), Some(to)) = parsed {
                        space.events.push(SelfEvent::Move {
                            atom_id: atom,
                            witness_id: witness,
                            from,
                            to,
                        });
                    }
                }
                _ => {}
            }
        }
        space
    }

    pub fn witness(&self, id: &[u8; 16]) -> Option<&Witness> {
        self.witnesses.iter().find(|w| &w.id == id)
    }

    /// Current view: latest placement per (atom, witness, stance),
    /// with stance moves applied in record order.  One atom may sit
    /// in several regions of one witness, and differently in
    /// several witnesses — conflict is stored, not decided.
    pub fn current(&self) -> Vec<SelfPlacement> {
        let mut out: Vec<SelfPlacement> = Vec::new();
        for event in &self.events {
            match event {
                SelfEvent::Place(placement) => {
                    out.retain(|p| {
                        !(p.atom_id == placement.atom_id
                            && p.witness_id == placement.witness_id
                            && p.stance == placement.stance)
                    });
                    out.push(placement.clone());
                }
                SelfEvent::Move {
                    atom_id,
                    witness_id,
                    from,
                    to,
                } => {
                    if let Some(pos) = out.iter().position(|p| {
                        p.atom_id == *atom_id && p.witness_id == *witness_id && p.stance == *from
                    }) {
                        let mut moved = out.remove(pos);
                        moved.stance = *to;
                        out.retain(|p| {
                            !(p.atom_id == *atom_id
                                && p.witness_id == *witness_id
                                && p.stance == *to)
                        });
                        out.push(moved);
                    }
                }
            }
        }
        out
    }

    pub fn atoms_for_witness(
        &self,
        witness_id: [u8; 16],
        stance: Option<Stance>,
    ) -> Vec<SelfPlacement> {
        self.current()
            .into_iter()
            .filter(|p| p.witness_id == witness_id && stance.map(|s| p.stance == s).unwrap_or(true))
            .collect()
    }

    /// Meaning recall: declared importance at or above the floor,
    /// closest to the witness first.
    pub fn meaning_recall(&self, witness_id: [u8; 16], min_importance: u8) -> Vec<SelfPlacement> {
        let mut out: Vec<SelfPlacement> = self
            .atoms_for_witness(witness_id, None)
            .into_iter()
            .filter(|p| p.importance >= min_importance)
            .collect();
        out.sort_by(|a, b| {
            b.importance
                .cmp(&a.importance)
                .then(a.created_ms.cmp(&b.created_ms))
        });
        out
    }
}

pub(crate) fn mirror_witness(
    output_dir: &Path,
    witness_id: [u8; 16],
    name: &str,
    source: &str,
) -> Result<(), String> {
    let space = SelfSpace::load(output_dir);
    if space.witness(&witness_id).is_some() {
        return Ok(());
    }
    append_record(
        output_dir,
        SELF_SPACE_FILE,
        SELF_MAGIC,
        S_WITNESS,
        source,
        [&hex(&witness_id), name.trim(), "", ""],
    )
}

/// Declare a witness viewpoint.  The witness must be an identity
/// node in the entity space: merge-protected, so whose memory
/// something is cannot be folded away by bookkeeping.
pub fn declare_witness(
    output_dir: &Path,
    witness_id: [u8; 16],
    source: &str,
) -> Result<Witness, String> {
    let entities = EntitySpace::load(output_dir);
    let node = entities
        .node(&witness_id)
        .ok_or("witness entity node not found; declare the identity entity first")?;
    if !node.is_identity() {
        return Err(format!(
            "'{}' is kind '{}', not identity: a witness must be an identity entity",
            node.name, node.kind
        ));
    }
    mirror_witness(output_dir, witness_id, &node.name, source)?;
    Ok(Witness {
        id: witness_id,
        name: node.name.clone(),
        created_ms: now_ms(),
        source_id: source_hash(source),
    })
}

pub(crate) fn mirror_self_placement(
    output_dir: &Path,
    atom_id: [u8; 16],
    witness_id: [u8; 16],
    stance: Stance,
    importance: u8,
    feeling: Option<&str>,
    source: &str,
) -> Result<(), String> {
    let space = SelfSpace::load(output_dir);
    if space.current().iter().any(|p| {
        p.atom_id == atom_id
            && p.witness_id == witness_id
            && p.stance == stance
            && p.importance == importance
            && p.feeling.as_deref() == feeling
    }) {
        return Ok(());
    }
    append_record(
        output_dir,
        SELF_SPACE_FILE,
        SELF_MAGIC,
        S_PLACEMENT,
        source,
        [
            &hex(&atom_id),
            &hex(&witness_id),
            stance.as_str(),
            &imp_feeling(importance, feeling),
        ],
    )
}

pub fn place_atom_self(
    output_dir: &Path,
    atom_id: [u8; 16],
    witness_id: [u8; 16],
    stance: Stance,
    importance: u8,
    feeling: Option<&str>,
    source: &str,
) -> Result<(), String> {
    if importance > 10 {
        return Err("declared importance must be 0..=10".into());
    }
    let space = SelfSpace::load(output_dir);
    if space.witness(&witness_id).is_none() {
        return Err("witness not declared in self space".into());
    }
    mirror_self_placement(
        output_dir, atom_id, witness_id, stance, importance, feeling, source,
    )
}

/// Move an atom between stance regions of one witness: one space
/// operation, the atom record untouched, importance/feeling kept.
pub fn move_atom_self(
    output_dir: &Path,
    atom_id: [u8; 16],
    witness_id: [u8; 16],
    from: Stance,
    to: Stance,
    source: &str,
) -> Result<(), String> {
    if from == to {
        return Err("stance move needs two different stances".into());
    }
    let space = SelfSpace::load(output_dir);
    if !space
        .current()
        .iter()
        .any(|p| p.atom_id == atom_id && p.witness_id == witness_id && p.stance == from)
    {
        return Err("no current self placement in the from-stance".into());
    }
    append_record(
        output_dir,
        SELF_SPACE_FILE,
        SELF_MAGIC,
        S_MOVE,
        source,
        [
            &hex(&atom_id),
            &hex(&witness_id),
            from.as_str(),
            to.as_str(),
        ],
    )
}

// ─── Migration + comparison ─────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct SpaceReport {
    pub atoms: usize,
    pub anchors: usize,
    pub time_placements: usize,
    pub entity_nodes: usize,
    pub entity_placements: usize,
    pub witnesses: usize,
    pub self_placements: usize,
    /// Atoms with no D9 placement.  Honest legacy, never invented.
    pub unanchored: usize,
    /// Atoms with no D10 placement.
    pub unattributed: usize,
    /// Atoms with no D11 placement in any witness.
    pub unwitnessed: usize,
    pub legacy_unattributed_corrections: usize,
    pub unmarked_corrected_surfaces: usize,
    /// Old-sidecar vs space query disagreements, named.
    pub discrepancies: Vec<String>,
}

impl SpaceReport {
    /// Strict is red while legacy positions are missing or any
    /// discrepancy/unmarked surface remains — honest red, like
    /// `correction-check --strict`.
    pub fn strict_ok(&self) -> bool {
        self.discrepancies.is_empty()
            && self.unanchored == 0
            && self.unattributed == 0
            && self.unwitnessed == 0
            && self.legacy_unattributed_corrections == 0
            && self.unmarked_corrected_surfaces == 0
    }
}

/// Migrate an existing home into the spaces from the older
/// sidecars.  Idempotent: a second build writes nothing.  MAT1 and
/// the sidecars are not modified; legacy atoms without declared
/// positions stay unanchored/unattributed/unwitnessed.
pub fn build_spaces(output_dir: &Path) -> Result<SpaceReport, String> {
    let atoms = AtomLedger::load(&output_dir.join("memory_atoms.bin"));
    let entities = EntityLedger::load(output_dir);
    let self_ledger = SelfLedger::load(output_dir);

    for atom in atoms.atoms() {
        if atom.validity_known() {
            mirror_validity(
                output_dir,
                atom.id,
                atom.valid_from_ms,
                atom.valid_until_ms,
                "spaces-build",
            )?;
        }
    }
    for entity in &entities.entities {
        mirror_entity_node(
            output_dir,
            entity.id,
            &entity.name,
            &entity.kind,
            &entity.disambiguator,
            "spaces-build",
        )?;
        if entity.is_identity() {
            mirror_witness(output_dir, entity.id, &entity.name, "spaces-build")?;
        }
    }
    for (entity_id, alias) in &entities.aliases {
        mirror_alias(output_dir, *entity_id, alias, "spaces-build")?;
    }
    for mention in &entities.mentions {
        mirror_entity_placement(
            output_dir,
            mention.atom_id,
            mention.entity_id,
            &mention.role,
            "spaces-build",
        )?;
    }
    for relation in &entities.relations {
        mirror_relation(
            output_dir,
            relation.from_id,
            relation.to_id,
            &relation.kind,
            relation.provenance_atom_id,
            "spaces-build",
        )?;
    }
    for merge in &entities.merges {
        mirror_merge(
            output_dir,
            merge.from_id,
            merge.into_id,
            &merge.reason,
            "spaces-build",
        )?;
    }
    // Current self view only: correction history stays readable in
    // the SELF1 archive; replaying it here would revert placements.
    for link in self_ledger.current() {
        if let Some(entity) = entities.get(&link.self_id) {
            mirror_witness(output_dir, link.self_id, &entity.name, "spaces-build")?;
        }
        mirror_self_placement(
            output_dir,
            link.atom_id,
            link.self_id,
            link.stance,
            link.importance,
            link.feeling.as_deref(),
            "spaces-build",
        )?;
    }
    Ok(check_spaces(output_dir))
}

/// Compare old sidecar answers with space answers and count legacy
/// positions.  Read-only.
pub fn check_spaces(output_dir: &Path) -> SpaceReport {
    let atoms = AtomLedger::load(&output_dir.join("memory_atoms.bin"));
    let entities = EntityLedger::load(output_dir);
    let self_ledger = SelfLedger::load(output_dir);
    let time = TimeSpace::load(output_dir);
    let entity_space = EntitySpace::load(output_dir);
    let self_space = SelfSpace::load(output_dir);

    let atom_ids: Vec<[u8; 16]> = atoms.atoms().iter().map(|a| a.id).collect();
    let time_current = time.current_placements();
    let entity_placed: HashSet<[u8; 16]> =
        entity_space.placements.iter().map(|p| p.atom_id).collect();
    let self_current = self_space.current();
    let self_placed: HashSet<[u8; 16]> = self_current.iter().map(|p| p.atom_id).collect();

    let mut discrepancies: Vec<String> = Vec::new();

    // D9: every declared window must be the atom's anchor window,
    // and as-of slices must agree at each window boundary.
    for atom in atoms.atoms() {
        if atom.validity_known() {
            match time.window_of(&atom.id) {
                Some(window) if window == (atom.valid_from_ms, atom.valid_until_ms) => {}
                other => discrepancies.push(format!(
                    "D9 atom {} window old={:?}..{:?} space={other:?}",
                    atom.id_hex(),
                    atom.valid_from_ms,
                    atom.valid_until_ms
                )),
            }
        }
    }
    let mut probe_times: Vec<u64> = Vec::new();
    for atom in atoms.atoms() {
        if let Some(from) = atom.valid_from_ms {
            probe_times.push(from.saturating_sub(1));
            probe_times.push(from);
        }
        if let Some(until) = atom.valid_until_ms {
            probe_times.push(until.saturating_sub(1));
            probe_times.push(until);
        }
    }
    probe_times.sort();
    probe_times.dedup();
    for t in probe_times {
        let mut old: Vec<[u8; 16]> = atoms.atoms_valid_at(t).iter().map(|a| a.id).collect();
        old.sort();
        old.dedup();
        let new = time.atoms_valid_at(t, &atom_ids);
        // atoms_valid_at excludes DerivedFrom; the space slice is
        // placement-only, so compare on the same atom subset.
        let derived: HashSet<[u8; 16]> = atoms
            .atoms()
            .iter()
            .filter(|a| a.relation == AtomRelation::DerivedFrom)
            .map(|a| a.id)
            .collect();
        let new: Vec<[u8; 16]> = new.into_iter().filter(|id| !derived.contains(id)).collect();
        if old != new {
            discrepancies.push(format!(
                "D9 as-of {t}: old {} atoms, space {} atoms",
                old.len(),
                new.len()
            ));
        }
    }

    // D10: every entity name/alias channel must agree.
    let mut names: Vec<String> = entities.entities.iter().map(|e| e.name.clone()).collect();
    names.extend(entities.aliases.iter().map(|(_, alias)| alias.clone()));
    names.sort();
    names.dedup();
    for name in names {
        let mut old = entities.entity_channel(&name);
        old.sort();
        let mut new = entity_space.entity_channel(&name);
        new.sort();
        if old != new {
            discrepancies.push(format!(
                "D10 channel '{name}': old {} atoms, space {} atoms",
                old.len(),
                new.len()
            ));
        }
    }

    // D11: current self placements must agree per witness/stance.
    let old_current = self_ledger.current();
    let mut old_set: Vec<String> = old_current
        .iter()
        .map(|l| {
            format!(
                "{}:{}:{}:{}:{:?}",
                hex(&l.atom_id),
                hex(&l.self_id),
                l.stance.as_str(),
                l.importance,
                l.feeling
            )
        })
        .collect();
    let mut new_set: Vec<String> = self_current
        .iter()
        .map(|p| {
            format!(
                "{}:{}:{}:{}:{:?}",
                hex(&p.atom_id),
                hex(&p.witness_id),
                p.stance.as_str(),
                p.importance,
                p.feeling
            )
        })
        .collect();
    old_set.sort();
    new_set.sort();
    if old_set != new_set {
        discrepancies.push(format!(
            "D11 current placements: old {} links, space {} placements",
            old_set.len(),
            new_set.len()
        ));
    }

    // Silent regression surface, same filter as correction-check:
    // derived summaries embedding a corrected claim unmarked.
    let inactive = atoms.inactive_texts();
    let texts: Vec<&str> = atoms
        .atoms()
        .iter()
        .filter(|a| a.relation == AtomRelation::DerivedFrom)
        .map(|a| a.text.as_str())
        .filter(|t| {
            let canonical = crate::memory_atom::canonical_memory_text(t);
            !inactive.contains(&canonical)
                && !atoms.atoms().iter().any(|a| {
                    a.is_correction_like()
                        && crate::memory_atom::canonical_memory_text(&a.text) == canonical
                })
        })
        .collect();
    let unmarked = atoms.silent_regression_violations(&texts).len();

    SpaceReport {
        atoms: atoms.atoms().len(),
        anchors: time.anchors.len(),
        time_placements: time_current.len(),
        entity_nodes: entity_space.nodes.len(),
        entity_placements: entity_space.placements.len(),
        witnesses: self_space.witnesses.len(),
        self_placements: self_current.len(),
        unanchored: atom_ids
            .iter()
            .filter(|id| !time_current.contains_key(*id))
            .count(),
        unattributed: atom_ids
            .iter()
            .filter(|id| !entity_placed.contains(*id))
            .count(),
        unwitnessed: atom_ids
            .iter()
            .filter(|id| !self_placed.contains(*id))
            .count(),
        legacy_unattributed_corrections: atoms.legacy_unattributed_count(),
        unmarked_corrected_surfaces: unmarked,
        discrepancies,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dimensions::{add_alias, declare_entity, link_atom, link_self};
    use crate::memory_atom::{record_atom, record_atom_valid, AtomKind};
    use crate::types::ProjectId;

    const DAY: u64 = 86_400_000;

    /// Frozen space measurement, same shapes as the sidecar probes:
    /// as-of 40/40 through anchor slices, alias 10/10 with a
    /// one-edit rename, experienced 30/30 with a stance move that
    /// leaves the atom untouched, and two witnesses holding one
    /// atom differently.
    #[test]
    fn frozen_space_measurement() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectId::GLOBAL;
        let t0 = 1_700_000_000_000u64;

        // D9: 20 facts change at day 100, 40 as-of questions.
        let mut all_ids = Vec::new();
        for i in 0..20 {
            let old = record_atom_valid(
                dir.path(),
                &project.0,
                &format!("Fact {i} is old."),
                AtomKind::Fact,
                &format!("fact {i}"),
                "test",
                90,
                None,
                Some(t0),
                Some(t0 + 100 * DAY),
            )
            .unwrap();
            let new = record_atom_valid(
                dir.path(),
                &project.0,
                &format!("Fact {i} is new."),
                AtomKind::Fact,
                &format!("fact {i}"),
                "test",
                90,
                None,
                Some(t0 + 100 * DAY),
                None,
            )
            .unwrap();
            all_ids.push(old.id);
            all_ids.push(new.id);
        }
        let time = TimeSpace::load(dir.path());
        let mut correct = 0usize;
        for i in 0..20 {
            for (at, expected) in [(t0 + 50 * DAY, "old"), (t0 + 150 * DAY, "new")] {
                let slice = time.slice(at);
                let hits: Vec<_> = slice
                    .iter()
                    .filter(|id| {
                        let pos = all_ids.iter().position(|a| a == *id).unwrap();
                        pos / 2 == i
                    })
                    .collect();
                let want = if expected == "old" {
                    all_ids[i * 2]
                } else {
                    all_ids[i * 2 + 1]
                };
                if hits.len() == 1 && *hits[0] == want {
                    correct += 1;
                }
            }
        }
        assert_eq!(correct, 40, "D9 space slice as-of");

        // D10: 10 people, aliases, then one rename edit.
        let mut first_entity = None;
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
            if i == 0 {
                first_entity = Some((entity.id, atom.id));
            }
        }
        let space = EntitySpace::load(dir.path());
        let alias_ok = (0..10)
            .filter(|i| space.entity_channel(&format!("Nick{i}")).len() == 1)
            .count();
        assert_eq!(alias_ok, 10, "D10 space alias channel");
        let (entity0, atom0) = first_entity.unwrap();
        crate::dimensions::rename_entity(dir.path(), entity0, "Renamed Zero", "test").unwrap();
        let space = EntitySpace::load(dir.path());
        assert_eq!(space.entity_channel("Nick0"), vec![atom0]);
        assert_eq!(space.entity_channel("Renamed Zero"), vec![atom0]);
        assert!(space.entity_channel("Person Number0").is_empty());

        // D11: 30 experienced, told/dreamed beside, stance move,
        // second witness holding one atom differently.
        let mira = declare_entity(dir.path(), &project.0, "Mira", "identity", "", "test").unwrap();
        let aurora =
            declare_entity(dir.path(), &project.0, "Auróra", "identity", "", "test").unwrap();
        let mut experienced = Vec::new();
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
                link_self(dir.path(), atom.id, mira.id, stance, 5, None, "test").unwrap();
                if stance == Stance::Experienced {
                    experienced.push(atom.id);
                }
            }
        }
        let self_space = SelfSpace::load(dir.path());
        let mine = self_space.atoms_for_witness(mira.id, Some(Stance::Experienced));
        assert_eq!(mine.len(), 30);
        assert!(mine.iter().all(|p| experienced.contains(&p.atom_id)));

        // Move one told atom to experienced in both ledgers; the
        // MAT1 record is byte-identical before and after.
        let told_atom = self_space.atoms_for_witness(mira.id, Some(Stance::Told))[0].atom_id;
        let mat1_before = fs::read(dir.path().join("memory_atoms.bin")).unwrap();
        crate::dimensions::move_self(
            dir.path(),
            told_atom,
            mira.id,
            Stance::Told,
            Stance::Experienced,
            "test",
        )
        .unwrap();
        let mat1_after = fs::read(dir.path().join("memory_atoms.bin")).unwrap();
        assert_eq!(
            mat1_before, mat1_after,
            "stance move leaves the atom untouched"
        );
        let self_space = SelfSpace::load(dir.path());
        assert_eq!(
            self_space
                .atoms_for_witness(mira.id, Some(Stance::Experienced))
                .len(),
            31
        );
        assert_eq!(
            self_space
                .atoms_for_witness(mira.id, Some(Stance::Told))
                .len(),
            29
        );

        // Same atom, second witness, different stance: stored
        // conflict, not decided.
        link_self(
            dir.path(),
            experienced[0],
            aurora.id,
            Stance::Dreamed,
            9,
            None,
            "test",
        )
        .unwrap();
        let self_space = SelfSpace::load(dir.path());
        assert_eq!(
            self_space
                .atoms_for_witness(aurora.id, Some(Stance::Dreamed))
                .len(),
            1
        );
        assert!(self_space
            .atoms_for_witness(mira.id, Some(Stance::Experienced))
            .iter()
            .any(|p| p.atom_id == experienced[0]));
    }

    /// Migration from a pre-space home: sidecars written by the old
    /// paths, space files deleted, then build + check + idempotent
    /// rebuild.  Legacy atoms stay honestly unplaced.
    #[test]
    fn migration_build_check_idempotent_and_legacy_honest() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectId::GLOBAL;
        let mira = declare_entity(dir.path(), &project.0, "Mira", "identity", "", "test").unwrap();
        let placed = record_atom_valid(
            dir.path(),
            &project.0,
            "Placed fact.",
            AtomKind::Fact,
            "placed",
            "test",
            90,
            None,
            Some(1_700_000_000_000),
            None,
        )
        .unwrap();
        link_atom(dir.path(), placed.id, mira.id, "subject", "test").unwrap();
        link_self(
            dir.path(),
            placed.id,
            mira.id,
            Stance::Experienced,
            8,
            Some("hála"),
            "test",
        )
        .unwrap();
        // One legacy atom with no declared position anywhere.
        record_atom(
            dir.path(),
            &project.0,
            "Legacy fact with no position.",
            AtomKind::Fact,
            "legacy",
            "test",
            90,
            None,
        )
        .unwrap();

        // Simulate the pre-space home.
        for file in [TIME_SPACE_FILE, ENTITY_SPACE_FILE, SELF_SPACE_FILE] {
            let _ = fs::remove_file(dir.path().join(file));
        }
        let report = build_spaces(dir.path()).unwrap();
        assert!(
            report.discrepancies.is_empty(),
            "{:?}",
            report.discrepancies
        );
        assert_eq!(report.atoms, 2);
        assert_eq!(report.unanchored, 1);
        assert_eq!(report.unattributed, 1);
        assert_eq!(report.unwitnessed, 1);
        assert!(!report.strict_ok(), "legacy keeps strict honestly red");

        let bytes: Vec<Vec<u8>> = [TIME_SPACE_FILE, ENTITY_SPACE_FILE, SELF_SPACE_FILE]
            .iter()
            .map(|f| fs::read(dir.path().join(f)).unwrap())
            .collect();
        let again = build_spaces(dir.path()).unwrap();
        assert!(again.discrepancies.is_empty(), "{:?}", again.discrepancies);
        for (file, before) in [TIME_SPACE_FILE, ENTITY_SPACE_FILE, SELF_SPACE_FILE]
            .iter()
            .zip(bytes.iter())
        {
            assert_eq!(
                &fs::read(dir.path().join(file)).unwrap(),
                before,
                "second build writes nothing ({file})"
            );
        }
    }

    #[test]
    fn space_validation_is_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let project = ProjectId::GLOBAL;
        assert!(declare_time_anchor(dir.path(), "bad", Some(10), Some(10), "test").is_err());
        assert!(place_atom_time(dir.path(), [1u8; 16], [2u8; 16], "test").is_err());
        let person = declare_entity(dir.path(), &project.0, "Máté", "person", "", "test").unwrap();
        assert!(declare_witness(dir.path(), person.id, "test").is_err());
        let mira = declare_entity(dir.path(), &project.0, "Mira", "identity", "", "test").unwrap();
        declare_witness(dir.path(), mira.id, "test").unwrap();
        assert!(place_atom_self(
            dir.path(),
            [3u8; 16],
            mira.id,
            Stance::Experienced,
            11,
            None,
            "test"
        )
        .is_err());
        assert!(move_atom_self(
            dir.path(),
            [3u8; 16],
            mira.id,
            Stance::Told,
            Stance::Experienced,
            "test"
        )
        .is_err());
        // Rename collision refused.
        let other = declare_entity(dir.path(), &project.0, "Nova", "person", "", "test").unwrap();
        assert!(rename_entity_space(dir.path(), other.id, "Mira", "test").is_err());
    }

    #[test]
    fn absent_space_files_are_legacy_not_error() {
        let dir = tempfile::tempdir().unwrap();
        let report = check_spaces(dir.path());
        assert_eq!(report.atoms, 0);
        assert!(report.discrepancies.is_empty());
        assert_eq!(TimeSpace::load(dir.path()).anchors.len(), 0);
        assert_eq!(EntitySpace::load(dir.path()).nodes.len(), 0);
        assert_eq!(SelfSpace::load(dir.path()).witnesses.len(), 0);
    }
}
