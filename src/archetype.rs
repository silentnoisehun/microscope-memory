//! Archetype emergence layer for Microscope Memory.
//!
//! Archetypes are recurring activation patterns that crystallize from
//! repeated Hebbian/mirror/resonance activity. When the same spatial
//! regions fire together often enough, an archetype "emerges" —
//! a stable attractor in the memory landscape.
//!
//! Archetypes are visible at depth 0 (D0) — the highest zoom level —
//! as named clusters that represent concepts the system has learned.
//!
//! Binary format: archetypes.bin (ARC1)

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::hebbian;
use crate::resonance::ResonanceState;

// ─── Constants ──────────────────────────────────────

/// Minimum seed energy to seed an archetype. The seed comes from
/// whichever evidence is stronger in a cell: the resonance field
/// (pulses received from other instances) or this instance's own
/// repeated Hebbian co-activations (see `hebbian_seed_cells`).
const SEED_THRESHOLD: f32 = 2.0;
/// Minimum number of member blocks for a valid archetype.
const MIN_MEMBERS: usize = 3;
/// Maximum number of archetypes.
const MAX_ARCHETYPES: usize = 100;
/// Spatial radius for clustering blocks into an archetype.
const CLUSTER_RADIUS: f32 = 0.15;
/// Archetype strength decay per cycle.
const ARCHETYPE_DECAY: f32 = 0.98;
/// Soft upper bound on archetype strength so repeated reinforcement
/// cannot grow without bound and drown newer regions.
const MAX_ARCHETYPE_STRENGTH: f32 = 100.0;
/// Consolidation gate (2026-12-18): a member block must have been
/// activated at least this many times before it may seed an archetype
/// during consolidation. One activation is an incident, not a pattern;
/// the manual `emerge` path keeps the looser gate of 1.
pub const CONSOLIDATION_MIN_ACTIVATIONS: u32 = 2;

// ─── Types ──────────────────────────────────────────

/// An archetype — an emergent concept crystallized from activation patterns.
#[derive(Clone, Debug)]
pub struct Archetype {
    /// Unique archetype ID.
    pub id: u32,
    /// Centroid in 3D space (average of member block coordinates).
    pub centroid: (f32, f32, f32),
    /// Member block indices (index positions, reassigned on rebuild;
    /// kept for spatial matching only).
    pub members: Vec<u32>,
    /// Member atoms recorded at emergence (2026-12-18): the statements
    /// behind the member blocks, resolved or created at birth, never
    /// guessed later from positions.  Empty for archetypes that
    /// emerged before this field existed; no provenance is invented
    /// for those retroactively.
    pub member_atoms: Vec<[u8; 16]>,
    /// The derived atom representing this archetype in the ledger,
    /// supported by `member_atoms` via `DerivedFrom`.  When every
    /// support is revoked the archetype becomes inactive and is
    /// pruned at load; one live support keeps it.  `None` for legacy
    /// archetypes without recorded provenance.
    pub derived_atom: Option<[u8; 16]>,
    /// Archetype strength (accumulated from resonance + Hebbian energy).
    pub strength: f32,
    /// Number of times this archetype has been reinforced.
    pub reinforcement_count: u32,
    /// Timestamp of first emergence.
    pub emerged_ms: u64,
    /// Timestamp of last reinforcement.
    pub last_reinforced_ms: u64,
    /// Auto-generated label (derived from member block content).
    pub label: String,
}

/// Archetype system state.
#[derive(Clone)]
pub struct ArchetypeState {
    pub archetypes: Vec<Archetype>,
    next_id: u32,
}

impl ArchetypeState {
    /// Load or initialize archetype state.
    pub fn load_or_init(output_dir: &Path) -> Self {
        let mut state = load_archetypes(output_dir).unwrap_or_else(|| Self {
            archetypes: Vec::new(),
            next_id: 1,
        });
        state.prune_inactive(output_dir);
        state
    }

    /// Drop archetypes whose derived atom became inactive through
    /// revocation propagation (every recorded support revoked).
    /// Legacy archetypes without a derived atom are kept: their
    /// provenance was never recorded and is not invented now.
    pub fn prune_inactive(&mut self, output_dir: &Path) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.archetypes.iter().all(|a| a.derived_atom.is_none()) {
                return;
            }
            let ledger = crate::memory_atom::AtomLedger::load(&output_dir.join("memory_atoms.bin"));
            let inactive = ledger.inactive_ids();
            self.archetypes.retain(|a| match a.derived_atom {
                Some(id) => !inactive.contains(&id),
                None => true,
            });
        }
        #[cfg(target_arch = "wasm32")]
        let _ = output_dir;
    }

    /// `detect` plus birth-time atom provenance: every newly emerged
    /// archetype records the statements behind its member blocks as
    /// supporting atoms (created when missing) and itself as a
    /// derived atom, so revocation propagates to it.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn detect_with_provenance(
        &mut self,
        output_dir: &Path,
        project_id: &[u8; 16],
        resonance: &ResonanceState,
        hebb: &hebbian::HebbianState,
        headers: &[(f32, f32, f32)],
        block_texts: &[&str],
    ) -> usize {
        self.detect_with_provenance_gated(
            output_dir,
            project_id,
            resonance,
            hebb,
            headers,
            block_texts,
            1,
        )
    }

    /// Consolidation entry point (2026-12-18): detection runs as part
    /// of dream consolidation, never during recall, and only on
    /// repeated patterns — every member block must clear
    /// `CONSOLIDATION_MIN_ACTIVATIONS`, on top of the detector's own
    /// seed-energy (`SEED_THRESHOLD`) and member-count (`MIN_MEMBERS`)
    /// gates. The seed energy is the stronger of the resonance field
    /// and this instance's own repeated co-activations, so a lone
    /// instance (whose field stays empty: only received pulses fill
    /// it) can still crystallise its own patterns. Idempotent: a
    /// region already covered by an archetype is reinforced, not
    /// reborn, so repeated cycles do not duplicate.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn detect_in_consolidation(
        &mut self,
        output_dir: &Path,
        project_id: &[u8; 16],
        resonance: &ResonanceState,
        hebb: &hebbian::HebbianState,
        headers: &[(f32, f32, f32)],
        block_texts: &[&str],
    ) -> usize {
        self.detect_with_provenance_gated(
            output_dir,
            project_id,
            resonance,
            hebb,
            headers,
            block_texts,
            CONSOLIDATION_MIN_ACTIVATIONS,
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    fn detect_with_provenance_gated(
        &mut self,
        output_dir: &Path,
        project_id: &[u8; 16],
        resonance: &ResonanceState,
        hebb: &hebbian::HebbianState,
        headers: &[(f32, f32, f32)],
        block_texts: &[&str],
        min_activations: u32,
    ) -> usize {
        let known: std::collections::HashSet<u32> = self.archetypes.iter().map(|a| a.id).collect();
        let emerged = self.detect_gated(resonance, hebb, headers, block_texts, min_activations);
        for archetype in self
            .archetypes
            .iter_mut()
            .filter(|a| !known.contains(&a.id))
        {
            let mut supports: Vec<[u8; 16]> = Vec::new();
            for &member in &archetype.members {
                let Some(text) = block_texts.get(member as usize) else {
                    continue;
                };
                if text.trim().is_empty() {
                    continue;
                }
                if let Ok(id) = crate::memory_atom::ensure_atom_for_text(
                    output_dir,
                    project_id,
                    text,
                    crate::memory_atom::AtomKind::Episode,
                    "archetype",
                ) {
                    if !supports.contains(&id) {
                        supports.push(id);
                    }
                }
            }
            if supports.is_empty() {
                continue;
            }
            let statement = format!(
                "Archetype {} '{}' emerged from {} member memories.",
                archetype.id,
                archetype.label,
                supports.len()
            );
            if let Ok(derived) = crate::memory_atom::record_derived(
                output_dir,
                project_id,
                &statement,
                crate::memory_atom::AtomKind::Observation,
                "",
                "archetype",
                50,
                &supports,
            ) {
                archetype.member_atoms = supports;
                archetype.derived_atom = Some(derived.id);
            }
        }
        emerged
    }

    /// Remap member block indices after a rebuild changed the block layout.
    /// `old_to_new[old_idx] = new_idx`; members that no longer exist are
    /// dropped, and archetypes left without members are removed.
    pub fn remap_indexes(&mut self, old_to_new: &[u32]) {
        for a in &mut self.archetypes {
            let mut new_members = Vec::with_capacity(a.members.len());
            for &m in &a.members {
                if (m as usize) < old_to_new.len() {
                    let new_idx = old_to_new[m as usize];
                    if new_idx != u32::MAX {
                        new_members.push(new_idx);
                    }
                }
            }
            a.members = new_members;
        }
        self.archetypes.retain(|a| !a.members.is_empty());
    }

    /// Detect new archetypes from the resonance field and Hebbian state.
    /// Returns the number of new archetypes emerged.
    pub fn detect(
        &mut self,
        resonance: &ResonanceState,
        hebb: &hebbian::HebbianState,
        headers: &[(f32, f32, f32)],
        block_texts: &[&str],
    ) -> usize {
        self.detect_gated(resonance, hebb, headers, block_texts, 1)
    }

    fn detect_gated(
        &mut self,
        resonance: &ResonanceState,
        hebb: &hebbian::HebbianState,
        headers: &[(f32, f32, f32)],
        block_texts: &[&str],
        min_activations: u32,
    ) -> usize {
        let now_ms = hebbian::now_epoch_ms_pub();
        let mut new_count = 0;

        // Seed cells: hot spots from either evidence source. The
        // resonance field only accumulates pulses *received* from
        // other instances, so on a lone instance it stays empty
        // forever and detection could never fire (found live
        // 2026-12-19: field 0 cells, 0 archetypes, despite thousands
        // of own activations). Own repeated co-activations are the
        // local evidence for the same claim — "these blocks keep
        // firing together here" — so they seed cells too. Per cell
        // the stronger source wins rather than summing: the two
        // sources witness the same pattern and must not double-count
        // it past the threshold.
        let mut seed_cells: HashMap<(i16, i16, i16), f32> =
            resonance.field.iter().map(|(&k, &v)| (k, v)).collect();
        for (cell, energy) in hebbian_seed_cells(hebb, headers, min_activations) {
            let entry = seed_cells.entry(cell).or_insert(0.0);
            if energy > *entry {
                *entry = energy;
            }
        }
        let mut hot_cells: Vec<((i16, i16, i16), f32)> = seed_cells
            .into_iter()
            .filter(|(_, v)| *v >= SEED_THRESHOLD)
            .collect();
        // Strongest seed first, deterministically: a weak neighbour
        // cell must not birth an archetype that then merely
        // "covers" the real hot spot next to it.
        hot_cells.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        for ((qx, qy, qz), seed_energy) in hot_cells {
            // Convert quantized coords back to float
            let cx = qx as f32 / 20.0;
            let cy = qy as f32 / 20.0;
            let cz = qz as f32 / 20.0;

            // Check if an existing archetype already covers this region
            if self
                .archetypes
                .iter()
                .any(|a| spatial_dist(a.centroid, (cx, cy, cz)) < CLUSTER_RADIUS)
            {
                // Reinforce existing archetype instead
                if let Some(a) = self.archetypes.iter_mut().min_by(|a, b| {
                    spatial_dist(a.centroid, (cx, cy, cz))
                        .total_cmp(&spatial_dist(b.centroid, (cx, cy, cz)))
                }) {
                    a.strength = (a.strength + seed_energy * 0.1).min(MAX_ARCHETYPE_STRENGTH);
                    a.reinforcement_count += 1;
                    a.last_reinforced_ms = now_ms;
                }
                continue;
            }

            // Find nearby blocks to form the archetype
            let mut members = Vec::new();
            for (idx, (bx, by, bz)) in headers.iter().enumerate() {
                let dx = cx - bx;
                let dy = cy - by;
                let dz = cz - bz;
                let dist = (dx * dx + dy * dy + dz * dz).sqrt();

                if dist < CLUSTER_RADIUS {
                    // Extra requirement: block must have some Hebbian activity
                    if idx < hebb.activations.len()
                        && hebb.activations[idx].activation_count >= min_activations
                    {
                        members.push(idx as u32);
                    }
                }
            }

            if members.len() < MIN_MEMBERS {
                continue;
            }

            // Compute centroid from actual member positions
            let (sum_x, sum_y, sum_z) = members.iter().fold((0.0f32, 0.0f32, 0.0f32), |acc, &m| {
                let (x, y, z) = headers[m as usize];
                (acc.0 + x, acc.1 + y, acc.2 + z)
            });
            let n = members.len() as f32;
            let centroid = (sum_x / n, sum_y / n, sum_z / n);

            // Generate label from most common words in member blocks
            let label = generate_label(&members, block_texts);

            let archetype = Archetype {
                id: self.next_id,
                centroid,
                members,
                member_atoms: Vec::new(),
                derived_atom: None,
                strength: seed_energy,
                reinforcement_count: 1,
                emerged_ms: now_ms,
                last_reinforced_ms: now_ms,
                label,
            };

            self.archetypes.push(archetype);
            self.next_id += 1;
            new_count += 1;

            if self.archetypes.len() >= MAX_ARCHETYPES {
                break;
            }
        }

        new_count
    }

    /// Reinforce archetypes based on a new activation pattern.
    /// If activated blocks overlap with an archetype's members, strengthen it.
    pub fn reinforce(&mut self, activated_blocks: &[(u32, f32)]) {
        let now_ms = hebbian::now_epoch_ms_pub();
        let activated_set: HashMap<u32, f32> = activated_blocks.iter().copied().collect();

        for archetype in &mut self.archetypes {
            let overlap: f32 = archetype
                .members
                .iter()
                .filter_map(|m| activated_set.get(m))
                .sum();

            if overlap > 0.0 {
                archetype.strength += overlap * 0.05;
                archetype.reinforcement_count += 1;
                archetype.last_reinforced_ms = now_ms;
            }
        }
    }

    /// Decay archetype strengths. Remove dead archetypes.
    pub fn decay(&mut self) {
        for a in &mut self.archetypes {
            a.strength *= ARCHETYPE_DECAY;
        }
        // Remove archetypes that have decayed below threshold and have few reinforcements
        self.archetypes
            .retain(|a| a.strength > 0.1 || a.reinforcement_count > 5);
    }

    /// Match a query point against archetype centroids, before ranking.
    ///
    /// `match_archetype` needs the activated (already ranked) blocks, so it
    /// can only run after a recall — too late to feed the attention signal
    /// for that recall. This is the pre-ranking proxy: the nearest
    /// archetype centroid to the query coordinates, scored by spatial
    /// proximity (1.0 at the centroid, 0.0 at `CLUSTER_RADIUS`) times the
    /// archetype strength, clamped to [0, 2] (the range `compute_attention`
    /// accepts for this signal). No archetype in range scores 0.0.
    pub fn match_query(&self, qx: f32, qy: f32, qz: f32) -> f32 {
        let mut best = 0.0f32;
        for archetype in &self.archetypes {
            let (cx, cy, cz) = archetype.centroid;
            let dist = ((qx - cx).powi(2) + (qy - cy).powi(2) + (qz - cz).powi(2)).sqrt();
            if dist >= CLUSTER_RADIUS {
                continue;
            }
            let proximity = 1.0 - dist / CLUSTER_RADIUS;
            let score = archetype.strength * proximity;
            if score > best {
                best = score;
            }
        }
        best.clamp(0.0, 2.0)
    }

    /// Find which archetype (if any) a query activation best matches.
    pub fn match_archetype(&self, activated_blocks: &[(u32, f32)]) -> Option<(usize, f32)> {
        let activated_set: HashMap<u32, f32> = activated_blocks.iter().copied().collect();

        let mut best: Option<(usize, f32)> = None;
        for (i, archetype) in self.archetypes.iter().enumerate() {
            let overlap: f32 = archetype
                .members
                .iter()
                .filter_map(|m| activated_set.get(m))
                .sum();

            let coverage = if archetype.members.is_empty() {
                0.0
            } else {
                let matching = archetype
                    .members
                    .iter()
                    .filter(|m| activated_set.contains_key(m))
                    .count();
                matching as f32 / archetype.members.len() as f32
            };

            let score = overlap * coverage * archetype.strength;
            if score > 0.0 && best.is_none_or(|(_, best_score)| score > best_score) {
                best = Some((i, score));
            }
        }
        best
    }

    /// Get statistics.
    pub fn stats(&self) -> ArchetypeStats {
        let total_members: usize = self.archetypes.iter().map(|a| a.members.len()).sum();
        let strongest = self
            .archetypes
            .iter()
            .max_by(|a, b| a.strength.total_cmp(&b.strength));

        ArchetypeStats {
            archetype_count: self.archetypes.len(),
            total_members,
            strongest_label: strongest.map(|a| a.label.clone()),
            strongest_strength: strongest.map(|a| a.strength),
        }
    }

    /// Save to disk.
    pub fn save(&self, output_dir: &Path) -> Result<(), String> {
        save_archetypes(output_dir, self)
    }
}

pub struct ArchetypeStats {
    pub archetype_count: usize,
    pub total_members: usize,
    pub strongest_label: Option<String>,
    pub strongest_strength: Option<f32>,
}

// ─── Helpers ────────────────────────────────────────

/// Seed energy per spatial cell from this instance's own repeated
/// Hebbian co-activations — the local counterpart of the resonance
/// field, which only received (federated) pulses fill.
///
/// A pair contributes only when it is a repeated pattern by the
/// caller's own gate: both blocks activated at least
/// `min_activations` times, the pair itself co-activated at least
/// `min_activations` times, and the two blocks lie within
/// `CLUSTER_RADIUS` of each other (a pair that fires together from
/// opposite ends of the space is a link, not a region). The
/// contribution lands in the pair midpoint's cell, on the same
/// 0.05 grid as the resonance field, and grows as `ln(1 + count)`:
/// repetition matters, but a runaway count (inner-life loops can
/// co-activate a pair six figures of times) must not drown every
/// other pattern or inflate archetype strength without bound.
/// Three blocks pairwise co-activated twice seed `3·ln 3 ≈ 3.30`,
/// above `SEED_THRESHOLD`; a single pair co-activated twice seeds
/// `ln 3 ≈ 1.10`, below it — one repeated pair is not yet a region.
fn hebbian_seed_cells(
    hebb: &hebbian::HebbianState,
    headers: &[(f32, f32, f32)],
    min_activations: u32,
) -> HashMap<(i16, i16, i16), f32> {
    let mut cells: HashMap<(i16, i16, i16), f32> = HashMap::new();
    for pair in hebb.coactivations.values() {
        if pair.block_a == pair.block_b || pair.count < min_activations {
            continue;
        }
        let (a, b) = (pair.block_a as usize, pair.block_b as usize);
        let (Some(&(ax, ay, az)), Some(&(bx, by, bz))) = (headers.get(a), headers.get(b)) else {
            continue;
        };
        if !(ax.is_finite()
            && ay.is_finite()
            && az.is_finite()
            && bx.is_finite()
            && by.is_finite()
            && bz.is_finite())
        {
            continue;
        }
        let activated_enough = |idx: usize| {
            hebb.activations
                .get(idx)
                .is_some_and(|rec| rec.activation_count >= min_activations)
        };
        if !activated_enough(a) || !activated_enough(b) {
            continue;
        }
        if spatial_dist((ax, ay, az), (bx, by, bz)) >= CLUSTER_RADIUS {
            continue;
        }
        let cell = (
            crate::resonance::quantize((ax + bx) / 2.0),
            crate::resonance::quantize((ay + by) / 2.0),
            crate::resonance::quantize((az + bz) / 2.0),
        );
        *cells.entry(cell).or_insert(0.0) += (1.0 + pair.count as f32).ln();
    }
    cells
}

fn spatial_dist(a: (f32, f32, f32), b: (f32, f32, f32)) -> f32 {
    let dx = a.0 - b.0;
    let dy = a.1 - b.1;
    let dz = a.2 - b.2;
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Generate a label from the most discriminative meaningful words in member
/// blocks (corpus-relative smoothed log-odds with multilingual stopword filtering).
fn generate_label(members: &[u32], block_texts: &[&str]) -> String {
    const STOPWORDS: &[&str] = &[
        // English
        "a", "the", "is", "of", "and", "to", "in", "it", "on", "for", "that", "this", "with", "was",
        "are", "be", "has", "had", "not", "but", "from", "or", "an", "at", "by", "as", "we", "you",
        "they", "have", "can", "will", "about", "what", "when", "which", // Hungarian
        "nem", "és", "hogy", "egy", "van", "volt", "lesz", "már", "még", "csak", "vagy", "mint",
        "ezt", "azt", "ami", "aki", "igen", "kell", "lehet", "szóval", "akkor", "mert", "hanem",
        "pedig", "viszont", "azért", "ezért", "nagyon", "mindig", "soha", "meg", "fel", "be", "ki",
        "el", "rá", "át", "ide", "oda", "itt", "ott", "majd", "igen", "nincs", "sem", "se", "ha",
        "de", "is", "az", "ez", "a",
    ];

    let mut cluster_counts: HashMap<String, usize> = HashMap::new();
    let mut display_forms: HashMap<String, String> = HashMap::new();
    let mut cluster_total = 0usize;
    let mut corpus_counts: HashMap<String, usize> = HashMap::new();
    let mut corpus_total = 0usize;

    let mut member_set = vec![false; block_texts.len()];
    for &idx in members {
        let i = idx as usize;
        if i < member_set.len() {
            member_set[i] = true;
        }
    }

    for (i, text) in block_texts.iter().enumerate() {
        let is_member = member_set[i];
        for raw in text.split_whitespace() {
            let trimmed = raw.trim_matches(|c: char| !c.is_alphanumeric());
            let w = trimmed.to_lowercase();
            if w.chars().count() <= 2 || STOPWORDS.contains(&w.as_str()) {
                continue;
            }
            *corpus_counts.entry(w.clone()).or_insert(0) += 1;
            corpus_total += 1;
            if is_member {
                display_forms
                    .entry(w.clone())
                    .or_insert_with(|| trimmed.to_string());
                *cluster_counts.entry(w).or_insert(0) += 1;
                cluster_total += 1;
            }
        }
    }

    if cluster_counts.is_empty() {
        return String::new();
    }

    let c_in_tot = (cluster_total as f64) + 1.0;
    let c_all_tot = (corpus_total as f64) + 1.0;
    let mut scored: Vec<(f64, usize, String)> = cluster_counts
        .into_iter()
        .map(|(w, c_in)| {
            let c_all = *corpus_counts.get(&w).unwrap_or(&c_in) as f64;
            let p_in = (c_in as f64 + 0.5) / c_in_tot;
            let p_all = (c_all + 0.5) / c_all_tot;
            let log_odds = (p_in / p_all).ln();
            let disp = display_forms.remove(&w).unwrap_or(w);
            (log_odds, c_in, disp)
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    scored
        .into_iter()
        .take(3)
        .map(|(_, _, w)| w)
        .collect::<Vec<String>>()
        .join("-")
}

// ─── Binary I/O ─────────────────────────────────────
//
// archetypes.bin format (ARC2; ARC1 files still load, with empty
// member_atoms and no derived_atom — legacy, no provenance invented):
//   magic: b"ARC2" (4 bytes)
//   next_id: u32 (4 bytes)
//   count: u32 (4 bytes)
//   per archetype:
//     id: u32, cx/cy/cz: f32×3, strength: f32
//     reinforcement_count: u32, emerged_ms: u64, last_reinforced_ms: u64
//     member_count: u16, members: [member_count × u32]
//     label_len: u16, label_bytes: [label_len]
//     ARC2 only: member_atom_count: u16, member_atoms: [count × 16 bytes]
//                derived_flag: u8, derived_atom: [16 bytes if flag=1]

fn load_archetypes(output_dir: &Path) -> Option<ArchetypeState> {
    let path = output_dir.join("archetypes.bin");
    let data = fs::read(&path).ok()?;
    if data.len() < 12 || (&data[0..4] != b"ARC1" && &data[0..4] != b"ARC2") {
        return None;
    }
    let v2 = &data[0..4] == b"ARC2";

    let next_id = u32::from_le_bytes(data[4..8].try_into().unwrap());
    let count = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;

    let mut pos = 12;
    let mut archetypes = Vec::with_capacity(count);

    for _ in 0..count {
        if pos + 40 > data.len() {
            break;
        }

        let id = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap());
        let cx = f32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap());
        let cy = f32::from_le_bytes(data[pos + 8..pos + 12].try_into().unwrap());
        let cz = f32::from_le_bytes(data[pos + 12..pos + 16].try_into().unwrap());
        let strength = f32::from_le_bytes(data[pos + 16..pos + 20].try_into().unwrap());
        let reinforcement_count = u32::from_le_bytes(data[pos + 20..pos + 24].try_into().unwrap());
        let emerged_ms = u64::from_le_bytes(data[pos + 24..pos + 32].try_into().unwrap());
        let last_reinforced_ms = u64::from_le_bytes(data[pos + 32..pos + 40].try_into().unwrap());
        pos += 40;

        if pos + 2 > data.len() {
            break;
        }
        let member_count = u16::from_le_bytes(data[pos..pos + 2].try_into().unwrap()) as usize;
        pos += 2;

        let mut members = Vec::with_capacity(member_count);
        for _ in 0..member_count {
            if pos + 4 > data.len() {
                break;
            }
            members.push(u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()));
            pos += 4;
        }

        if pos + 2 > data.len() {
            break;
        }
        let label_len = u16::from_le_bytes(data[pos..pos + 2].try_into().unwrap()) as usize;
        pos += 2;

        let label = if pos + label_len <= data.len() {
            let s = String::from_utf8_lossy(&data[pos..pos + label_len]).to_string();
            pos += label_len;
            s
        } else {
            String::new()
        };

        let mut member_atoms: Vec<[u8; 16]> = Vec::new();
        let mut derived_atom: Option<[u8; 16]> = None;
        if v2 {
            if pos + 2 > data.len() {
                break;
            }
            let atom_count = u16::from_le_bytes(data[pos..pos + 2].try_into().unwrap()) as usize;
            pos += 2;
            for _ in 0..atom_count {
                if pos + 16 > data.len() {
                    break;
                }
                member_atoms.push(data[pos..pos + 16].try_into().unwrap());
                pos += 16;
            }
            if pos + 1 > data.len() {
                break;
            }
            let flag = data[pos];
            pos += 1;
            if flag == 1 {
                if pos + 16 > data.len() {
                    break;
                }
                derived_atom = Some(data[pos..pos + 16].try_into().unwrap());
                pos += 16;
            }
        }

        archetypes.push(Archetype {
            id,
            centroid: (cx, cy, cz),
            members,
            member_atoms,
            derived_atom,
            strength,
            reinforcement_count,
            emerged_ms,
            last_reinforced_ms,
            label,
        });
    }

    Some(ArchetypeState {
        archetypes,
        next_id,
    })
}

fn save_archetypes(output_dir: &Path, state: &ArchetypeState) -> Result<(), String> {
    let path = output_dir.join("archetypes.bin");
    let mut buf = Vec::new();

    buf.extend_from_slice(b"ARC2");
    buf.extend_from_slice(&state.next_id.to_le_bytes());
    buf.extend_from_slice(&(state.archetypes.len() as u32).to_le_bytes());

    for a in &state.archetypes {
        buf.extend_from_slice(&a.id.to_le_bytes());
        buf.extend_from_slice(&a.centroid.0.to_le_bytes());
        buf.extend_from_slice(&a.centroid.1.to_le_bytes());
        buf.extend_from_slice(&a.centroid.2.to_le_bytes());
        buf.extend_from_slice(&a.strength.to_le_bytes());
        buf.extend_from_slice(&a.reinforcement_count.to_le_bytes());
        buf.extend_from_slice(&a.emerged_ms.to_le_bytes());
        buf.extend_from_slice(&a.last_reinforced_ms.to_le_bytes());

        buf.extend_from_slice(&(a.members.len() as u16).to_le_bytes());
        for &m in &a.members {
            buf.extend_from_slice(&m.to_le_bytes());
        }

        let label_bytes = a.label.as_bytes();
        buf.extend_from_slice(&(label_bytes.len() as u16).to_le_bytes());
        buf.extend_from_slice(label_bytes);

        buf.extend_from_slice(&(a.member_atoms.len() as u16).to_le_bytes());
        for atom in &a.member_atoms {
            buf.extend_from_slice(atom);
        }
        match a.derived_atom {
            Some(id) => {
                buf.push(1);
                buf.extend_from_slice(&id);
            }
            None => buf.push(0),
        }
    }

    crate::atomic_write::write_atomic(&path, &buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_spatial_dist() {
        assert!((spatial_dist((0.0, 0.0, 0.0), (1.0, 0.0, 0.0)) - 1.0).abs() < 0.001);
        assert!(spatial_dist((0.1, 0.2, 0.3), (0.1, 0.2, 0.3)) < 0.001);
    }

    #[test]
    fn test_generate_label() {
        let texts = [
            "hello world Rust",
            "Rust memory system",
            "Rust binary format",
        ];
        let members = vec![0, 1, 2];
        let label = generate_label(&members, &texts);
        assert!(label.contains("Rust"));
    }

    #[test]
    fn test_reinforce() {
        let mut state = ArchetypeState {
            archetypes: vec![Archetype {
                id: 1,
                centroid: (0.1, 0.2, 0.3),
                members: vec![0, 1, 2],
                member_atoms: Vec::new(),
                derived_atom: None,
                strength: 1.0,
                reinforcement_count: 1,
                emerged_ms: 1000,
                last_reinforced_ms: 1000,
                label: "test".to_string(),
            }],
            next_id: 2,
        };

        state.reinforce(&[(0, 0.9), (1, 0.5), (5, 0.3)]);

        assert!(state.archetypes[0].strength > 1.0); // reinforced
        assert_eq!(state.archetypes[0].reinforcement_count, 2);
    }

    #[test]
    fn test_match_archetype() {
        let state = ArchetypeState {
            archetypes: vec![
                Archetype {
                    id: 1,
                    centroid: (0.1, 0.2, 0.3),
                    members: vec![0, 1, 2],
                    member_atoms: Vec::new(),
                    derived_atom: None,
                    strength: 2.0,
                    reinforcement_count: 5,
                    emerged_ms: 1000,
                    last_reinforced_ms: 2000,
                    label: "alpha".to_string(),
                },
                Archetype {
                    id: 2,
                    centroid: (0.5, 0.5, 0.5),
                    members: vec![10, 11, 12],
                    member_atoms: Vec::new(),
                    derived_atom: None,
                    strength: 1.0,
                    reinforcement_count: 2,
                    emerged_ms: 1500,
                    last_reinforced_ms: 1800,
                    label: "beta".to_string(),
                },
            ],
            next_id: 3,
        };

        // Activate blocks that overlap with archetype "alpha"
        let result = state.match_archetype(&[(0, 0.9), (1, 0.7), (2, 0.5)]);
        assert!(result.is_some());
        assert_eq!(result.unwrap().0, 0); // matched "alpha"

        // No overlap
        let result2 = state.match_archetype(&[(99, 0.9)]);
        assert!(result2.is_none());
    }

    #[test]
    fn test_decay() {
        let mut state = ArchetypeState {
            archetypes: vec![
                Archetype {
                    id: 1,
                    centroid: (0.0, 0.0, 0.0),
                    members: vec![0, 1, 2],
                    member_atoms: Vec::new(),
                    derived_atom: None,
                    strength: 5.0,
                    reinforcement_count: 10,
                    emerged_ms: 1000,
                    last_reinforced_ms: 2000,
                    label: "strong".to_string(),
                },
                Archetype {
                    id: 2,
                    centroid: (0.5, 0.5, 0.5),
                    members: vec![3, 4, 5],
                    member_atoms: Vec::new(),
                    derived_atom: None,
                    strength: 0.05, // weak, few reinforcements
                    reinforcement_count: 1,
                    emerged_ms: 1000,
                    last_reinforced_ms: 1000,
                    label: "weak".to_string(),
                },
            ],
            next_id: 3,
        };

        state.decay();

        // Strong archetype survives
        assert_eq!(state.archetypes.len(), 1);
        assert_eq!(state.archetypes[0].id, 1);
    }

    #[test]
    fn test_save_load_roundtrip() {
        let tmp = tempfile::tempdir().expect("create temp dir");
        let dir = tmp.path();

        let mut state = ArchetypeState {
            archetypes: Vec::new(),
            next_id: 1,
        };

        state.archetypes.push(Archetype {
            id: 1,
            centroid: (0.1, 0.2, 0.3),
            members: vec![0, 5, 10],
            member_atoms: Vec::new(),
            derived_atom: None,
            strength: 2.5,
            reinforcement_count: 7,
            emerged_ms: 12345,
            last_reinforced_ms: 67890,
            label: "test-archetype".to_string(),
        });
        state.next_id = 2;

        state.save(dir).expect("save");

        let loaded = ArchetypeState::load_or_init(dir);
        assert_eq!(loaded.archetypes.len(), 1);
        assert_eq!(loaded.archetypes[0].id, 1);
        assert!((loaded.archetypes[0].centroid.0 - 0.1).abs() < 0.001);
        assert_eq!(loaded.archetypes[0].members, vec![0, 5, 10]);
        assert_eq!(loaded.archetypes[0].label, "test-archetype");
        assert_eq!(loaded.next_id, 2);
    }

    #[test]
    fn test_detect_no_field() {
        let resonance = ResonanceState {
            instance_id: 42,
            outgoing: Vec::new(),
            incoming: Vec::new(),
            field: HashMap::new(), // empty field
        };

        let hebb = hebbian::HebbianState {
            activations: vec![hebbian::ActivationRecord::default(); 5],
            coactivations: HashMap::new(),
            fingerprints: Vec::new(),
        };

        let headers = vec![(0.1, 0.2, 0.3); 5];
        let texts: Vec<&str> = vec!["a"; 5];

        let mut state = ArchetypeState {
            archetypes: Vec::new(),
            next_id: 1,
        };

        let emerged = state.detect(&resonance, &hebb, &headers, &texts);
        assert_eq!(emerged, 0);
    }

    #[test]
    fn test_stats() {
        let state = ArchetypeState {
            archetypes: vec![
                Archetype {
                    id: 1,
                    centroid: (0.0, 0.0, 0.0),
                    members: vec![0, 1, 2],
                    member_atoms: Vec::new(),
                    derived_atom: None,
                    strength: 3.0,
                    reinforcement_count: 5,
                    emerged_ms: 1000,
                    last_reinforced_ms: 2000,
                    label: "alpha".to_string(),
                },
                Archetype {
                    id: 2,
                    centroid: (0.5, 0.5, 0.5),
                    members: vec![3, 4],
                    member_atoms: Vec::new(),
                    derived_atom: None,
                    strength: 1.0,
                    reinforcement_count: 2,
                    emerged_ms: 1500,
                    last_reinforced_ms: 1800,
                    label: "beta".to_string(),
                },
            ],
            next_id: 3,
        };

        let stats = state.stats();
        assert_eq!(stats.archetype_count, 2);
        assert_eq!(stats.total_members, 5);
        assert_eq!(stats.strongest_label.unwrap(), "alpha");
    }

    #[test]
    fn archetype_provenance_revocation_propagates() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let project = crate::types::ProjectId::GLOBAL;
        // Hot cell at origin, three member blocks nearby with activity.
        let mut field = HashMap::new();
        field.insert((0i16, 0i16, 0i16), 3.0f32);
        let resonance = ResonanceState {
            instance_id: 1,
            outgoing: Vec::new(),
            incoming: Vec::new(),
            field,
        };
        let mut hebb = hebbian::HebbianState {
            activations: vec![hebbian::ActivationRecord::default(); 3],
            coactivations: HashMap::new(),
            fingerprints: Vec::new(),
        };
        for a in &mut hebb.activations {
            a.activation_count = 1;
        }
        let headers = vec![(0.01, 0.0, 0.0), (0.02, 0.0, 0.0), (0.03, 0.0, 0.0)];
        let texts: Vec<&str> = vec![
            "Rust memory atom one.",
            "Rust memory atom two.",
            "Rust memory atom three.",
        ];
        let mut state = ArchetypeState {
            archetypes: Vec::new(),
            next_id: 1,
        };
        let emerged =
            state.detect_with_provenance(dir, &project.0, &resonance, &hebb, &headers, &texts);
        assert_eq!(emerged, 1);
        assert_eq!(state.archetypes[0].member_atoms.len(), 3);
        assert!(state.archetypes[0].derived_atom.is_some());
        state.save(dir).unwrap();

        // Revoke one support: archetype survives (over-redaction guard).
        let supports = state.archetypes[0].member_atoms.clone();
        crate::memory_atom::record_revocation(dir, &project.0, supports[0], "test", "wrong")
            .unwrap();
        assert_eq!(ArchetypeState::load_or_init(dir).archetypes.len(), 1);

        // Revoke every support: archetype pruned at load.
        for id in &supports[1..] {
            crate::memory_atom::record_revocation(dir, &project.0, *id, "test", "wrong").unwrap();
        }
        assert_eq!(ArchetypeState::load_or_init(dir).archetypes.len(), 0);
    }

    type ConsolidationFixture = (
        ResonanceState,
        hebbian::HebbianState,
        Vec<(f32, f32, f32)>,
        Vec<&'static str>,
    );

    fn consolidation_fixture(activation_count: u32) -> ConsolidationFixture {
        let mut field = HashMap::new();
        field.insert((0i16, 0i16, 0i16), 3.0f32);
        let resonance = ResonanceState {
            instance_id: 1,
            outgoing: Vec::new(),
            incoming: Vec::new(),
            field,
        };
        let mut hebb = hebbian::HebbianState {
            activations: vec![hebbian::ActivationRecord::default(); 3],
            coactivations: HashMap::new(),
            fingerprints: Vec::new(),
        };
        for a in &mut hebb.activations {
            a.activation_count = activation_count;
        }
        let headers = vec![(0.01, 0.0, 0.0), (0.02, 0.0, 0.0), (0.03, 0.0, 0.0)];
        let texts: Vec<&str> = vec![
            "Consolidation atom one.",
            "Consolidation atom two.",
            "Consolidation atom three.",
        ];
        (resonance, hebb, headers, texts)
    }

    #[test]
    fn consolidation_gate_blocks_one_off_pattern() {
        // Every member activated once: an incident, not a pattern.
        // The loose manual gate would birth an archetype here; the
        // consolidation gate must not.
        let tmp = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let (resonance, hebb, headers, texts) = consolidation_fixture(1);
        let mut state = ArchetypeState {
            archetypes: Vec::new(),
            next_id: 1,
        };
        let emerged = state.detect_in_consolidation(
            tmp.path(),
            &project.0,
            &resonance,
            &hebb,
            &headers,
            &texts,
        );
        assert_eq!(emerged, 0);
        assert!(state.archetypes.is_empty());
    }

    #[test]
    fn consolidation_gate_births_repeated_pattern_idempotently() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let project = crate::types::ProjectId::GLOBAL;
        let (resonance, hebb, headers, texts) =
            consolidation_fixture(CONSOLIDATION_MIN_ACTIVATIONS);
        let mut state = ArchetypeState {
            archetypes: Vec::new(),
            next_id: 1,
        };

        let emerged =
            state.detect_in_consolidation(dir, &project.0, &resonance, &hebb, &headers, &texts);
        assert_eq!(emerged, 1);
        assert_eq!(state.archetypes[0].member_atoms.len(), 3);
        assert!(state.archetypes[0].derived_atom.is_some());

        // Repeated consolidation cycles reinforce, never duplicate.
        for _ in 0..3 {
            let again =
                state.detect_in_consolidation(dir, &project.0, &resonance, &hebb, &headers, &texts);
            assert_eq!(again, 0);
            assert_eq!(state.archetypes.len(), 1);
        }
        state.save(dir).unwrap();

        // Revocation still propagates to the consolidation-born archetype.
        let supports = state.archetypes[0].member_atoms.clone();
        for id in &supports {
            crate::memory_atom::record_revocation(dir, &project.0, *id, "test", "wrong").unwrap();
        }
        assert_eq!(ArchetypeState::load_or_init(dir).archetypes.len(), 0);
    }

    /// Empty resonance field (a lone instance: no federated pulses
    /// ever received), three nearby blocks, pairwise co-activations.
    fn own_coactivation_fixture(activation_count: u32, pair_count: u32) -> ConsolidationFixture {
        let resonance = ResonanceState {
            instance_id: 1,
            outgoing: Vec::new(),
            incoming: Vec::new(),
            field: HashMap::new(),
        };
        let mut hebb = hebbian::HebbianState {
            activations: vec![hebbian::ActivationRecord::default(); 3],
            coactivations: HashMap::new(),
            fingerprints: Vec::new(),
        };
        for a in &mut hebb.activations {
            a.activation_count = activation_count;
        }
        for (a, b) in [(0u32, 1u32), (0, 2), (1, 2)] {
            hebb.coactivations.insert(
                (a, b),
                hebbian::CoactivationPair {
                    block_a: a,
                    block_b: b,
                    count: pair_count,
                    last_ts_ms: 0,
                },
            );
        }
        let headers = vec![(0.01, 0.0, 0.0), (0.02, 0.0, 0.0), (0.03, 0.0, 0.0)];
        let texts: Vec<&str> = vec![
            "Own coactivation atom one.",
            "Own coactivation atom two.",
            "Own coactivation atom three.",
        ];
        (resonance, hebb, headers, texts)
    }

    #[test]
    fn consolidation_births_from_own_coactivations_without_field() {
        // Regression for the live 2026-12-19 finding: the resonance
        // field was empty (only received pulses fill it), so no
        // archetype could ever be born on a lone instance, however
        // often its own blocks fired together.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let project = crate::types::ProjectId::GLOBAL;
        let (resonance, hebb, headers, texts) =
            own_coactivation_fixture(CONSOLIDATION_MIN_ACTIVATIONS, CONSOLIDATION_MIN_ACTIVATIONS);
        assert!(resonance.field.is_empty());
        let mut state = ArchetypeState {
            archetypes: Vec::new(),
            next_id: 1,
        };

        let emerged =
            state.detect_in_consolidation(dir, &project.0, &resonance, &hebb, &headers, &texts);
        assert_eq!(emerged, 1);
        assert_eq!(state.archetypes[0].member_atoms.len(), 3);
        assert!(state.archetypes[0].derived_atom.is_some());

        // Repeated consolidation cycles reinforce, never duplicate.
        for _ in 0..3 {
            let again =
                state.detect_in_consolidation(dir, &project.0, &resonance, &hebb, &headers, &texts);
            assert_eq!(again, 0);
            assert_eq!(state.archetypes.len(), 1);
        }
        state.save(dir).unwrap();

        // Revoking every supporter still prunes it at load.
        let supports = state.archetypes[0].member_atoms.clone();
        for id in &supports {
            crate::memory_atom::record_revocation(dir, &project.0, *id, "test", "wrong").unwrap();
        }
        assert_eq!(ArchetypeState::load_or_init(dir).archetypes.len(), 0);
    }

    #[test]
    fn consolidation_seed_below_threshold_does_not_birth() {
        let tmp = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;

        // Pairs co-activated only once: not a repeated pattern under
        // the consolidation gate, however often each block fired alone.
        let (resonance, hebb, headers, texts) =
            own_coactivation_fixture(CONSOLIDATION_MIN_ACTIVATIONS, 1);
        let mut state = ArchetypeState {
            archetypes: Vec::new(),
            next_id: 1,
        };
        let emerged = state.detect_in_consolidation(
            tmp.path(),
            &project.0,
            &resonance,
            &hebb,
            &headers,
            &texts,
        );
        assert_eq!(emerged, 0);
        assert!(state.archetypes.is_empty());

        // One repeated pair (seed ln 3 ≈ 1.10 < SEED_THRESHOLD) with a
        // third qualifying block nearby: members suffice, seed does not.
        let (resonance, mut hebb, headers, texts) =
            own_coactivation_fixture(CONSOLIDATION_MIN_ACTIVATIONS, CONSOLIDATION_MIN_ACTIVATIONS);
        hebb.coactivations.retain(|&pair, _| pair == (0, 1));
        let mut state = ArchetypeState {
            archetypes: Vec::new(),
            next_id: 1,
        };
        let emerged = state.detect_in_consolidation(
            tmp.path(),
            &project.0,
            &resonance,
            &hebb,
            &headers,
            &texts,
        );
        assert_eq!(emerged, 0);
        assert!(state.archetypes.is_empty());

        // Blocks activated only once each: the member gate still
        // blocks consolidation birth even with repeated pairs.
        let (resonance, hebb, headers, texts) =
            own_coactivation_fixture(1, CONSOLIDATION_MIN_ACTIVATIONS);
        let mut state = ArchetypeState {
            archetypes: Vec::new(),
            next_id: 1,
        };
        let emerged = state.detect_in_consolidation(
            tmp.path(),
            &project.0,
            &resonance,
            &hebb,
            &headers,
            &texts,
        );
        assert_eq!(emerged, 0);
        assert!(state.archetypes.is_empty());
    }

    #[test]
    fn label_prefers_discriminative_terms_over_hungarian_stopwords() {
        let texts = vec![
            "nem és hogy a merkle bizonyíték ellenőrzése fut",
            "nem és hogy merkle gyökér ellenőrzés rendben",
            "nem és hogy merkle fa integritás",
            "nem és hogy valami egészen más kávézó téma",
            "nem és hogy másik általános beszélgetés",
        ];
        let label = generate_label(&[0, 1, 2], &texts);
        assert!(!label.contains("nem"), "got stopword in label: {label}");
        assert!(!label.contains("hogy"), "got stopword in label: {label}");
        assert!(
            label.contains("merkle"),
            "expected discriminative term 'merkle', got: {label}"
        );
    }
}
