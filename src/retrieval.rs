//! Shared semantic candidate generation and hybrid ranking.
//!
//! The CLI, the agent-facing MCP server and the legacy command surface used
//! to implement retrieval separately.  They disagreed on how many semantic
//! candidates to fetch and, more importantly, on which gain applied to the
//! cosine score.  The MCP path used `semantic_weight` (a 0..1 coordinate
//! blend) where the CLI used `semantic_rank_gain`; with the production value
//! of `semantic_weight = 0.0`, a real semantic match could be admitted as a
//! candidate but could not outrank a weak lexical hit.
//!
//! This module is the single source of truth for that part of retrieval:
//! provider selection, provider/model fingerprint validation, query encoding,
//! candidate generation and score fusion.  Surface-specific state such as
//! emotional boosts remains with the caller and is applied afterwards.

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;

use crate::config::{Config, Search};
use crate::reader::MicroscopeReader;

/// Temporary sweep knob: read a float from the environment with a default.
///
/// Used only while calibrating the H4 fusion parameters against a measured
/// baseline; the winning values are compiled in before a release build.
fn sweep_f32(name: &str, default: f32) -> f32 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// Temporary sweep knob: read a count from the environment with a default.
///
/// Used only while calibrating the rerank depth against a measured baseline;
/// the winning value is compiled in before a release build.
fn sweep_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(default)
}

/// Public env-weight reader for ranking boosts owned by the caller
/// (temporal / mirror). Same parse-or-default rule as `sweep_f32`,
/// clamped to [0, 1]; 0.0 switches the boost off.
pub fn env_weight(name: &str, default: f32) -> f32 {
    sweep_f32(name, default).clamp(0.0, 1.0)
}

/// Apply the temporal-archetype and mirror-resonance boosts to an already
/// ranked result list, in place, before the final sort.
///
/// Both signals used to be computed only *after* ranking and then merely
/// printed (`main.rs`: temporal `boost()` in the learn phase, mirror
/// `mirror_boost()` likewise), so they could never move a result. They
/// are applied here from *past* state only, which keeps the causal order
/// correct: this recall is boosted by previous recalls' resonance and by
/// temporal profiles recorded earlier, and this recall's own resonance /
/// temporal activation is recorded afterwards and affects the next recall.
///
/// - Temporal: a main-index block that belongs to an archetype with a
///   proven temporal profile (`boost_if_proven`, >= 5 activations) gets
///   `apply_boost(dist, temporal_boost * MICROSCOPE_TEMPORAL_BOOST)`.
///   `temporal_boost` is 0.1–1.0 (current-window weight / peak weight),
///   so a block whose archetype peaks right now gets the full weight
///   (default 0.20 → up to ~17% distance reduction) and an off-peak one
///   almost nothing. Unproven archetypes get no boost at all.
/// - Mirror: a main-index block gets
///   `apply_boost(dist, mirror.boost_for(idx) * MICROSCOPE_MIRROR_BOOST)`.
///   `boost_for` is the accumulated resonance strength from previous
///   recalls, capped at 0.5.
///
/// Defaults: temporal 0.20, mirror **0.0 (off)**. The mirror default is
/// deliberately off: measured live (2026-12-10, 7 queries, NO_LEARN),
/// mirror at 0.20 boosted 34 blocks per query and reordered every top-8
/// — the factual answer left the top-8 for "hol lakik Róbert és hol
/// dolgozik most", and exact-match append entries were pushed out for the
/// build/error queries. Two mechanisms: (1) `boost_for` is cumulative
/// past resonance, not query-specific, so it systematically favours
/// blocks that resonated often before, whatever the query; (2) only
/// main-index blocks are boosted, so append entries (fresh stores) are
/// demoted by construction. Enable it explicitly with
/// `MICROSCOPE_MIRROR_BOOST=0.20` for measurement; do not raise the
/// default without a relevance check. Temporal stays 0.20: it had zero
/// live effect (no archetypes exist yet) and only touches blocks of
/// proven archetypes.
///
/// Append entries have no archetype membership and no resonance record,
/// so they are never boosted. Both weights are switched off with
/// `MICROSCOPE_TEMPORAL_BOOST=0` / `MICROSCOPE_MIRROR_BOOST=0`.
/// Returns `(temporal_boosted, mirror_boosted)` block counts.
pub fn apply_temporal_mirror_boosts(
    results: &mut [(f32, usize, bool)],
    archetypes: &crate::archetype::ArchetypeState,
    temporal: &crate::temporal_archetype::TemporalArchetypeState,
    mirror: &crate::mirror::MirrorState,
) -> (usize, usize) {
    let temporal_w = env_weight("MICROSCOPE_TEMPORAL_BOOST", 0.20);
    let mirror_w = env_weight("MICROSCOPE_MIRROR_BOOST", 0.0);
    if temporal_w <= 0.0 && mirror_w <= 0.0 {
        return (0, 0);
    }
    // Block -> strongest archetype containing it.
    let mut block_arch: HashMap<u32, (u32, f32)> = HashMap::new();
    for archetype in &archetypes.archetypes {
        for &member in &archetype.members {
            let entry = block_arch
                .entry(member)
                .or_insert((archetype.id, archetype.strength));
            if archetype.strength > entry.1 {
                *entry = (archetype.id, archetype.strength);
            }
        }
    }
    let mut n_temporal = 0usize;
    let mut n_mirror = 0usize;
    for (dist, idx, is_main) in results.iter_mut() {
        if !*is_main {
            continue;
        }
        let block = *idx as u32;
        if temporal_w > 0.0 {
            if let Some((arch_id, _)) = block_arch.get(&block) {
                if let Some(tb) = temporal.boost_if_proven(*arch_id) {
                    let boost = tb * temporal_w;
                    if boost > 0.0 {
                        *dist = crate::relevance::apply_boost(*dist, boost);
                        n_temporal += 1;
                    }
                }
            }
        }
        if mirror_w > 0.0 {
            let resonance = mirror.boost_for(block);
            if resonance > 0.0 {
                *dist = crate::relevance::apply_boost(*dist, resonance * mirror_w);
                n_mirror += 1;
            }
        }
    }
    (n_temporal, n_mirror)
}

/// Track the two strongest lexical scores, so the *margin* between them can
/// be measured after the candidate set is known.
fn track_lexical_margin(max_lex: &mut f32, second_lex: &mut f32, score: f32) {
    if score > *max_lex {
        *second_lex = *max_lex;
        *max_lex = score;
    } else if score > *second_lex {
        *second_lex = score;
    }
}

/// The per-query trust for the hybrid channel, derived from the lexical margin.
///
/// A decisive keyword match — the best keyword hit standing clearly above the
/// rest — means the hybrid order (which contains the keyword score) is a
/// trustworthy guide. An ambiguous one means that the spatial, temporal and
/// importance tie-breakers decide the order on their own, and the semantic
/// (pure cosine) channel is the better guide.
///
/// `scale` is the margin at which the trust reaches `1.0`; `floor` is the
/// trust applied to a query whose keywords do not discriminate at all.
/// `floor = 1.0` disables the margin signal, which is the shipped default.
fn lexical_margin_trust(max_lex: f32, second_lex: f32, scale: f32, floor: f32) -> f32 {
    let margin = (max_lex - second_lex).max(0.0);
    (margin / scale).clamp(floor, 1.0)
}

/// Blend the hybrid order with the raw cosine order inside a rerank block.
///
/// `hybrid_norm` holds the hybrid score of each hit, normalised to `[0, 1]`
/// over the block (1 = best).  `cosine` holds the raw cosine of each hit, or
/// `None` when the hit has no cosine evidence.  The result is the blended
/// score, again in `[0, 1]`.
///
/// `weight` is the share of the cosine signal: `0.0` keeps the hybrid order
/// untouched, `1.0` is a pure cosine rerank.  A hit without a cosine keeps
/// its hybrid score instead of being pushed down for a signal that was never
/// measured.
fn rerank_scores(hybrid_norm: &[f32], cosine: &[Option<f32>], weight: f32) -> Vec<f32> {
    let mut c_min = f32::INFINITY;
    let mut c_max = f32::NEG_INFINITY;
    for similarity in cosine.iter().filter_map(|similarity| *similarity) {
        c_min = c_min.min(similarity);
        c_max = c_max.max(similarity);
    }
    let c_span = if c_max.is_finite() && c_min.is_finite() && c_max - c_min > 1e-6 {
        c_max - c_min
    } else {
        0.0
    };
    hybrid_norm
        .iter()
        .zip(cosine.iter())
        .map(|(hybrid, similarity)| match similarity {
            Some(similarity) => {
                let c_norm = if c_span > 1e-6 {
                    ((similarity - c_min) / c_span).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                (1.0 - weight) * hybrid + weight * c_norm
            }
            None => *hybrid,
        })
        .collect()
}

/// Stable identity of a result returned by the shared retrieval surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MemoryId {
    Main(usize),
    Append(usize),
}

/// A ranked result before surface-specific cognitive boosts.
#[derive(Clone, Debug)]
pub struct RankedHit {
    pub id: MemoryId,
    pub distance: f32,
    pub text: String,
    /// Layer of the hit (`crate::LAYER_NAMES` index; 255 = unknown).
    /// Carried so query-type promotions (open identity questions) can
    /// prefer identity/reflections hits without re-reading the index.
    pub layer_id: u8,
    /// Stored importance (0-10); 0 = unknown.
    pub importance: u8,
}

/// Convert shared ranked hits into the legacy `(distance, index, is_main)`
/// tuple used by the CLI and MCP renderers.
///
/// Keeping this adapter shared prevents a surface-specific index convention
/// from silently changing the top-k identity.
pub fn ranked_hits_to_results(hits: Vec<RankedHit>) -> Vec<(f32, usize, bool)> {
    hits.into_iter()
        .map(|hit| {
            let (index, is_main) = match hit.id {
                MemoryId::Main(index) => (index, true),
                MemoryId::Append(index) => (index + 1_000_000, false),
            };
            (hit.distance, index, is_main)
        })
        .collect()
}

/// Stable top-k identities for parity assertions.
pub fn ranked_ids(hits: &[RankedHit], k: usize) -> Vec<MemoryId> {
    hits.iter().take(k).map(|hit| hit.id).collect()
}

/// How wide the candidate pool is from which the reflections cap fills
/// the returned top-k. Live diagnosis 2026-12-20: capping inside the
/// already-chosen top-10 window only reordered that window, so 8-10
/// reflections stayed in the top 10 — the overflow was never swapped
/// for non-reflections hits ranked just outside the window. The cap
/// therefore selects the top-k from a widened pool: at least
/// `REFLECTIONS_CAP_POOL_MULTIPLIER` times k, and at least k +
/// `REFLECTIONS_CAP_POOL_MIN_EXTRA`, whichever is wider. Live
/// measurement 2026-12-20 set the width: on the house-work-order
/// question only 2 of the first 50 ranked hits were non-reflections
/// (positions 10 and 36; the next sat at 51, 56, 61, 64...), and on
/// the fear question only 3 of 50 — a 5x pool still left 5
/// reflections in the shown top-10 through the overflow rule. 10x
/// reaches the sparse real memories without scanning the whole
/// ranking tail.
pub const REFLECTIONS_CAP_POOL_MULTIPLIER: usize = 10;
pub const REFLECTIONS_CAP_POOL_MIN_EXTRA: usize = 40;

/// Candidate-pool width for the reflections cap at return size `k`.
pub fn reflections_cap_pool(k: usize) -> usize {
    k.saturating_mul(REFLECTIONS_CAP_POOL_MULTIPLIER)
        .max(k.saturating_add(REFLECTIONS_CAP_POOL_MIN_EXTRA))
}

/// Configured reflections cap for `query`, or `None` when the cap must
/// not apply: open identity questions (self-reflection can be the
/// correct answer shape there) and `MICROSCOPE_REFLECTIONS_CAP=0`
/// (measurement off-switch). Default cap is 2.
fn reflections_cap_for(query: &str) -> Option<usize> {
    if is_open_identity_query(query) {
        return None;
    }
    let cap = sweep_f32("MICROSCOPE_REFLECTIONS_CAP", 2.0);
    if !cap.is_finite() || cap <= 0.0 {
        return None;
    }
    Some(cap.round() as usize)
}

/// Second-person source-recall query ("what did you recommend / say /
/// write", Hungarian "mit mondtál / ajánlottál / írtál"): the source the
/// query needs is the assistant's own earlier long answer. Diagnosis
/// 2026-12-23 (LongMemEval-S single-session-assistant): gold turns there
/// average 220 tokens vs 36-63 in other categories, so the length prior
/// taxes exactly that source near its cap, and the hybrid fusion then
/// ranks it below pure cosine. The targeted fix below is gated on this
/// detector and on `MICROSCOPE_SOURCE_RECALL_FIX=1` (default off until a
/// re-run with per-question scores archived proves it on held-out data).
pub fn is_source_recall_query(query: &str) -> bool {
    let q = query.to_lowercase();
    let hu = [
        "mit mondtál",
        "mit ajánlottál",
        "mit írtál",
        "mit javasoltál",
        "miket mondtál",
        "mit válaszoltál",
    ];
    if hu.iter().any(|m| q.contains(m)) {
        return true;
    }
    let you = q.split(|c: char| !c.is_alphanumeric()).any(|w| w == "you");
    let speech = [
        "recommend",
        "recommended",
        "suggest",
        "suggested",
        "say",
        "said",
        "write",
        "wrote",
        "mention",
        "mentioned",
        "advise",
        "advised",
        "tell",
        "told",
        "answer",
        "answered",
    ];
    you && speech
        .iter()
        .any(|v| q.split(|c: char| !c.is_alphanumeric()).any(|w| w == *v))
}

pub fn source_recall_fix_enabled(query: &str) -> bool {
    std::env::var("MICROSCOPE_SOURCE_RECALL_FIX")
        .ok()
        .as_deref()
        == Some("1")
        && is_source_recall_query(query)
}

/// Pure-cosine measurement mode (`MICROSCOPE_PURE_COSINE=1`): ranking is
/// embedding cosine alone — no lexical channel, layer/access/length
/// priors, RRF fusion, promotions, demotions or surface boosts. The
/// reflections cap still applies last (its own switch controls it), so
/// cap=0 vs cap=2 can be measured under pure similarity. Default off;
/// shipped behaviour is unchanged. Added 2026-12-23 for the certXiv v3
/// live ablation a reviewer asked for.
pub fn pure_cosine_enabled() -> bool {
    std::env::var("MICROSCOPE_PURE_COSINE").ok().as_deref() == Some("1")
}

/// Final-selection reflections cap over an already ranked list.
///
/// Selects the first `k` from a widened pool (see
/// `reflections_cap_pool`): at most `cap` reflections hits enter the
/// top-k while non-reflections hits remain in the pool; deferred
/// reflections fill leftover slots only when the pool has too few
/// non-reflections hits. Relative order inside the selection and
/// inside the remainder is preserved. Pool slot distances are
/// reassigned in selection order (the pool's distance multiset is
/// kept, sorted), so a caller-side sort by distance cannot undo the
/// selection. Items past the pool are untouched.
pub fn cap_reflections_with<T, IsRefl, GetDist, SetDist>(
    items: Vec<T>,
    k: usize,
    cap: usize,
    is_reflections: IsRefl,
    get_distance: GetDist,
    mut set_distance: SetDist,
) -> Vec<T>
where
    IsRefl: Fn(&T) -> bool,
    GetDist: Fn(&T) -> f32,
    SetDist: FnMut(&mut T, f32),
{
    if k == 0 || cap == 0 || items.len() <= 1 {
        return items;
    }
    let pool_len = reflections_cap_pool(k).min(items.len());
    // Diagnostic pool dump (`MICROSCOPE_POOL_DUMP=1`, stderr only, no
    // behaviour change): the ordered operational pool P(k) before the
    // cap, so a target's true rank beyond k is measurable at the
    // operational k instead of by recalling at k=50, which widens the
    // pool to 500 and shrinks the cap quota (certXiv v6, Section 3.5
    // caveat). One line per pool item: rank, reflections flag, distance.
    if std::env::var("MICROSCOPE_POOL_DUMP").ok().as_deref() == Some("1") {
        eprintln!("pool-dump k={k} cap={cap} pool={pool_len}");
        for (rank, item) in items.iter().take(pool_len).enumerate() {
            eprintln!(
                "pool-dump rank={} reflections={} distance={:.6}",
                rank + 1,
                is_reflections(item) as u8,
                get_distance(item)
            );
        }
    }
    let mut items = items;
    let tail: Vec<T> = items.split_off(pool_len);
    let pool = items;

    let mut selected: Vec<usize> = Vec::with_capacity(k.min(pool_len));
    let mut remaining: Vec<usize> = Vec::new();
    let mut reflections_seen = 0usize;
    for (pos, item) in pool.iter().enumerate() {
        let refl = is_reflections(item);
        if selected.len() < k && (!refl || reflections_seen < cap) {
            if refl {
                reflections_seen += 1;
            }
            selected.push(pos);
        } else {
            remaining.push(pos);
        }
    }
    // Overflow: reflections may fill the top-k only when the widened
    // pool ran out of non-reflections hits.
    if selected.len() < k {
        let mut still_remaining: Vec<usize> = Vec::new();
        for pos in remaining {
            if selected.len() < k && is_reflections(&pool[pos]) {
                selected.push(pos);
            } else {
                still_remaining.push(pos);
            }
        }
        remaining = still_remaining;
    }

    let mut slots: Vec<f32> = pool.iter().map(&get_distance).collect();
    slots.sort_by(|a, b| a.total_cmp(b));
    let order: Vec<usize> = selected.into_iter().chain(remaining).collect();
    let mut pool: Vec<Option<T>> = pool.into_iter().map(Some).collect();
    let mut out: Vec<T> = Vec::with_capacity(pool_len + tail.len());
    for (slot, pos) in order.into_iter().enumerate() {
        let mut item = pool[pos].take().expect("each pool index used once");
        set_distance(&mut item, slots[slot]);
        out.push(item);
    }
    out.extend(tail);
    out
}

/// Reflections cap for ranked hits at return size `k`. No-op on open
/// identity questions and with `MICROSCOPE_REFLECTIONS_CAP=0`.
/// D9 (time) selection step, run before the reflections cap (the cap
/// stays last on every surface).
///
/// * Explicit as-of (`as_of_ms = Some(t)`): hits whose atom has a
///   known window not containing `t` are dropped — the caller asked
///   what was true then.  Hits with no atom or no known window stay:
///   unknown is open, never an invented date.
/// * Present recall (`as_of_ms = None`): known-expired hits are
///   deprioritised to the end of the pool, never silently dropped —
///   history remains reachable, it just stops outranking the present.
pub fn apply_validity(
    hits: Vec<RankedHit>,
    ledger: &crate::memory_atom::AtomLedger,
    as_of_ms: Option<u64>,
    now_ms: u64,
) -> Vec<RankedHit> {
    let atom_for = |text: &str| {
        ledger
            .atoms()
            .iter()
            .filter(|a| crate::memory_atom::atom_text_matches(text, &a.text))
            .max_by_key(|a| a.created_ms)
    };
    match as_of_ms {
        Some(t) => hits
            .into_iter()
            .filter(|hit| match atom_for(&hit.text) {
                Some(atom) if atom.validity_known() => atom.is_valid_at(t),
                _ => true,
            })
            .collect(),
        None => {
            let mut current = Vec::with_capacity(hits.len());
            let mut expired = Vec::new();
            for hit in hits {
                let is_expired = atom_for(&hit.text)
                    .map(|atom| atom.is_expired_at(now_ms))
                    .unwrap_or(false);
                if is_expired {
                    expired.push(hit);
                } else {
                    current.push(hit);
                }
            }
            current.extend(expired);
            current
        }
    }
}

pub fn apply_reflections_cap(hits: Vec<RankedHit>, query: &str, k: usize) -> Vec<RankedHit> {
    let Some(cap) = reflections_cap_for(query) else {
        return hits;
    };
    let reflections_id = crate::layer_to_id("reflections");
    cap_reflections_with(
        hits,
        k,
        cap,
        |hit| hit.layer_id == reflections_id,
        |hit| hit.distance,
        |hit, distance| hit.distance = distance,
    )
}

/// Reflections cap for the legacy `(distance, index, is_main)` result
/// tuples the CLI and MCP renderers use, applied after their final
/// sort so surface boosts cannot bring reflections back over the cap.
/// `layer_of` resolves a tuple to its layer id.
pub fn cap_reflections_results<LayerOf>(
    results: Vec<(f32, usize, bool)>,
    query: &str,
    k: usize,
    layer_of: LayerOf,
) -> Vec<(f32, usize, bool)>
where
    LayerOf: Fn(&(f32, usize, bool)) -> u8,
{
    let Some(cap) = reflections_cap_for(query) else {
        return results;
    };
    // Duplicate (index, is_main) tuples — e.g. several sentence
    // projections promoted to the same parent — are skipped by the
    // renderers, which then walk past the capped window into the
    // overflow reflections. Dedupe first so the cap selects from
    // exactly what can be shown (live diagnosis 2026-12-20: shown
    // top-10 still held 5 reflections through this gap).
    let mut seen = HashSet::new();
    let results: Vec<(f32, usize, bool)> = results
        .into_iter()
        .filter(|result| seen.insert((result.1, result.2)))
        .collect();
    let reflections_id = crate::layer_to_id("reflections");
    cap_reflections_with(
        results,
        k,
        cap,
        |result| layer_of(result) == reflections_id,
        |result| result.0,
        |result, distance| result.0 = distance,
    )
}

/// Reflections cap for surface response items that carry a layer
/// name and a distance (bridge `MemoryResponse` shape), applied as
/// the last selection step before truncating to `k`.
pub fn cap_reflections_by_layer_name<T, LayerOf, GetDist, SetDist>(
    items: Vec<T>,
    query: &str,
    k: usize,
    layer_of: LayerOf,
    get_distance: GetDist,
    set_distance: SetDist,
) -> Vec<T>
where
    LayerOf: Fn(&T) -> &str,
    GetDist: Fn(&T) -> f32,
    SetDist: FnMut(&mut T, f32),
{
    let Some(cap) = reflections_cap_for(query) else {
        return items;
    };
    cap_reflections_with(
        items,
        k,
        cap,
        |item| layer_of(item) == "reflections",
        get_distance,
        set_distance,
    )
}

/// Semantic matches from the consolidated index and from the append log.
#[derive(Debug, Default)]
pub struct SemanticCandidates {
    /// Block id -> cosine similarity for the main index.
    pub main: HashMap<usize, f32>,
    /// Append-log position -> cosine similarity for pending memories.
    pub appended: HashMap<usize, f32>,
}

impl SemanticCandidates {
    pub fn is_empty(&self) -> bool {
        self.main.is_empty() && self.appended.is_empty()
    }

    pub fn main_score(&self, block_idx: usize) -> Option<f32> {
        self.main.get(&block_idx).copied()
    }

    pub fn appended_score(&self, append_idx: usize) -> Option<f32> {
        self.appended.get(&append_idx).copied()
    }
}

/// Minimum number of semantic candidates fetched for a query.
///
/// The larger value is deliberate: the vector index is a candidate source,
/// not a final ranking.  A shallow fetch discards answers before lexical and
/// semantic evidence can be fused.
pub const MIN_SEMANTIC_CANDIDATES: usize = 256;

/// Canonical text used to collapse hierarchical duplicates.  Depth-4 blocks
/// are sentence projections of depth-3 memories; embedding and returning both
/// spends the candidate budget on the same statement more than once.
pub fn canonical_result_text(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Remove repeated statements while preserving the best-ranked occurrence.
pub fn deduplicate_ranked_hits(hits: Vec<RankedHit>) -> Vec<RankedHit> {
    let mut hits = hits;
    hits.sort_by(|a, b| {
        a.distance
            .total_cmp(&b.distance)
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut seen = HashSet::new();
    hits.into_iter()
        .filter(|hit| seen.insert(canonical_result_text(&hit.text)))
        .collect()
}

/// True for a LINK atom whose endpoint is itself a LINK atom
/// (`LINK: [LINK: [...] <-> [...] via '...'`): a derived pointer to a
/// derived pointer. It carries no fact beyond truncated endpoint
/// snippets and the quoted query that created it, so it must not
/// compete with memories for result slots. Live diagnosis
/// 2026-12-13: after containment collapse freed top-8 slots on
/// "mi az a Microscope Memory", two nested LINKs referencing an early
/// test probe took #7/#8. They are also the feedback path by which
/// associative contamination grows: a LINK ranked in a recall can be
/// linked again by the next one.
pub fn is_nested_link_text(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with("LINK:") && text["LINK:".len()..].contains("[LINK:")
}

/// True for a LINK atom whose two endpoint snippets are identical
/// (`LINK: [A] <-> [A] via '...'`): a self-loop. It associates a
/// memory with itself, so beyond echoing the quoted query it carries
/// no association at all. Live diagnosis 2026-12-13: such a self-loop
/// took #4 of the top-8 on "mi az a Microscope Memory", ahead of real
/// reflections, purely because the quoted query matches the question.
/// Endpoints are truncated snippets, so two distinct memories sharing
/// a snippet prefix also count — the displayed link still cannot tell
/// them apart, which is exactly why it must not take a result slot.
/// The two endpoint snippets of a LINK atom, trimmed, or `None` when
/// the text is not LINK-shaped at its start (a memory merely quoting
/// the shape is not a LINK).
pub fn link_endpoints(text: &str) -> Option<(&str, &str)> {
    let rest = text.trim_start().strip_prefix("LINK: [")?;
    let (left, right) = rest.split_once("] <-> [")?;
    let (right, _via) = right.rsplit_once("] via ")?;
    Some((left.trim(), right.trim()))
}

pub fn is_self_link_text(text: &str) -> bool {
    match link_endpoints(text) {
        Some((left, right)) => !left.is_empty() && left == right,
        None => false,
    }
}

/// True for a LINK atom with a structural summary as an endpoint
/// (`LINK: [[session] 0 elem. ] <-> [[associative] 0 elem. ] via ...`):
/// the association points at a layer summary or an empty-layer
/// placeholder, not at a memory, so beyond echoing the quoted query
/// it carries no association a reader can use. Live diagnosis
/// 2026-12-14: five such placeholder-to-placeholder LINKs from the
/// early test probes sat in the Microscope query's top-60, the next
/// in line for any slot a future dedup frees. A plain LINK between
/// two memories is untouched, and so is a memory that merely
/// mentions a summary chunk.
pub fn is_summary_link_text(text: &str) -> bool {
    match link_endpoints(text) {
        Some((left, right)) => is_summary_chunk(left) || is_summary_chunk(right),
        None => false,
    }
}

/// True for a sentence projection (D4) of a LINK atom that kept only
/// part of the LINK syntax: either the tail (`] via '...'` or
/// `] <-> [...]`) or the head truncated at a sentence boundary
/// inside an endpoint (`LINK: [A] <-> [B első mondata.` with no
/// `] via ...`). The parent LINK may already be demoted as
/// degenerate, but its D4 child is not a parseable LINK, so the LINK
/// checks miss it and the quoted query alone ranks it. Live
/// diagnosis 2026-12-14: such a tail of a placeholder LINK sat at
/// #33 of the Microscope query's top-60, behind no memory at all —
/// it is punctuation and the creating query, not a statement. Live
/// diagnosis 2026-12-15: such a head duplicated its plain parent
/// LINK in the same top-60 (#15 and #38), because containment
/// collapse rightly excludes structural texts. A complete LINK
/// (parseable endpoints) is untouched, and so is a memory starting
/// with a bracketed label (`[Napi hírek ...]`) or merely mentioning
/// the shape.
pub fn is_link_fragment_text(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with("] via '")
        || text.starts_with("] <-> [")
        || text.starts_with("<-> [")
        || (text.starts_with("LINK: [") && link_endpoints(text).is_none())
        // D4 tail keeping only the end of the second endpoint plus the
        // via clause (`Ezt sosem ] via 'mit kell...'`): live diagnosis
        // 2026-12-15, #4 of the core probe after plain LINKs were
        // demoted. A memory merely mentioning the shape does not end
        // with the quoted creating query.
        || (!text.starts_with("LINK:")
            && text.contains("] via '")
            && text.trim_end().ends_with('\''))
}

/// True for hierarchy depths that are structural projections rather
/// than memories: D0-D2 are summary nodes (identity, layers,
/// clusters) and D5+ are sub-sentence fragments (tokens, syllables,
/// chars, bytes — see build.rs). Only D3 (the stored item) and D4
/// (one of its sentences) can answer a question; a D5 token hit is a
/// single word of a sentence, ranked only because the word itself
/// matches the query. Live diagnosis 2026-12-14: D5 token fragments
/// sat in the top-60 of three of the five fixed questions.
pub fn is_structural_depth(depth: u8) -> bool {
    !(3..5).contains(&depth)
}

/// Structural demotion for degenerate LINK hits (nested,
/// self-referential, pointing at a summary node, or a punctuation-led
/// LINK-syntax fragment), mirroring the
/// structural-depth penalty: they stay in the list (reachable at
/// large k), behind every real memory. A plain LINK between two
/// different memories is untouched, and so is a memory that merely
/// mentions a LINK.
pub fn demote_degenerate_link_hits(hits: &mut [RankedHit]) {
    for hit in hits.iter_mut() {
        if is_nested_link_text(&hit.text)
            || is_self_link_text(&hit.text)
            || is_summary_link_text(&hit.text)
            || is_link_fragment_text(&hit.text)
        {
            hit.distance += 10.0;
        }
    }
}

/// Structural demotion for every parseable LINK atom. A LINK is a
/// pointer between two memories, not a memory: its text is two
/// truncated endpoint snippets plus the quoted query that created
/// it, so it ranks by echoing the question, and a LINK ranked in a
/// recall can be linked again by the next one — the feedback path
/// by which associative contamination grows. Live diagnosis
/// 2026-12-15: on the core probe ("mit kell sosem elfelejtenem
/// Róbertről") three plain LINKs took #5/#6/#8, each carrying an
/// early synthetic probe sentence ("Baking sourdough bread takes
/// patience an") as one endpoint and a core memory as the other;
/// neither the degenerate nor the redundant rule caught them,
/// because the probe endpoint is never shown ahead of the LINK.
/// The endpoint memories themselves stay rankable on their own
/// text; the LINK stays in the list, reachable at large k, behind
/// every real memory. A memory merely quoting the LINK shape is
/// untouched (it does not parse as a LINK at its start).
pub fn demote_link_hits(hits: &mut [RankedHit]) {
    for hit in hits.iter_mut() {
        if link_endpoints(&hit.text).is_some() {
            hit.distance += 10.0;
        }
    }
}

/// Structural demotion for a plain LINK whose two endpoint memories
/// are already ranked ahead of it in the same result list. The LINK
/// then only repeats truncated snippets of two hits the reader
/// already has, plus the quoted query that created it — the slot
/// carries no memory the list does not already show. Live diagnosis
/// 2026-12-13: on "mi az a Microscope Memory" such a LINK took #3,
/// its endpoints being the #1 and #2 hits verbatim. A LINK pointing
/// at a memory not already ahead of it stays: it is then a pointer
/// to something the list has not shown. Endpoint snippets are
/// truncated prefixes, so coverage is a canonical prefix match, and
/// a snippet under 20 canonical characters is too generic to count
/// as coverage. `hits` must be sorted by distance ascending; LINK
/// hits never enter the pool of earlier memories, so a LINK cannot
/// make a later LINK redundant.
pub fn demote_redundant_link_hits(hits: &mut [RankedHit]) {
    let mut earlier: Vec<String> = Vec::new();
    for hit in hits.iter_mut() {
        match link_endpoints(&hit.text) {
            Some((left, right)) => {
                let covered = |endpoint: &str| {
                    let endpoint = canonical_result_text(endpoint);
                    endpoint.chars().count() >= 20
                        && earlier.iter().any(|text| text.starts_with(&endpoint))
                };
                if covered(left) && covered(right) {
                    hit.distance += 10.0;
                }
            }
            None => earlier.push(canonical_result_text(&hit.text)),
        }
    }
}

/// Collapse containment duplicates in the head of a ranked list: a
/// depth-4 block is one sentence of its depth-3 parent, so returning
/// both spends two result slots on one statement (live diagnosis
/// 2026-12-12: a dedicated identity atom and its truncated
/// first-sentence projection took #1 and #2 of the same top-8). The
/// longer text wins (it contains everything the shorter says) but
/// keeps the best-ranked slot's distance. The shorter text must be at
/// least 40 canonical characters, or a complete short sentence of at
/// least four words, so a short generic fragment shared by unrelated
/// memories never collapses them. Live diagnosis 2026-12-13: a
/// five-word identity sentence and the longer memory containing it
/// verbatim took two top-8 slots because the sentence fell under the
/// 40-character floor; the longer text already says everything the
/// sentence says, so the second slot carried no information. The
/// containment check ignores the shorter text's final sentence
/// punctuation (live diagnosis 2026-12-14: the same fear sentence
/// ended with a full stop in one reflection cycle and continued
/// after a comma in another, so verbatim containment missed it),
/// but the match must end at a word boundary, so a shared word
/// stem never collapses two different statements.
///
/// This runs after fusion and promotion, on the final ranking only:
/// collapsing before fusion shifted every RRF rank and let an
/// unrelated reflection take the top slot on a factual question
/// (measured 2026-12-12), while slot-level collapse only frees the
/// duplicated slot for the next hit.
///
/// Collapse is bounded to the first 1000 kept hits so the pairwise
/// containment check stays finite on large corpora. The bound used
/// to be 100, but distances compress into a narrow band, so the
/// head filled long before the visible top-k was decided, and
/// caller-side boosts re-sorting after this collapse could lift a
/// parent into the top-k while its contained sentence, never
/// compared, landed beside it (live diagnosis 2026-12-14: a
/// reflection and its first sentence took #8 and #11 of the same
/// top-60; the whole live candidate list is under 1000 hits).
/// Structural texts (summary chunks, LINKs, LINK fragments) never
/// take part: a summary contains its atoms verbatim, so without
/// the guard it would replace a contained memory and inherit its
/// slot distance, undoing the structural demotion (measured
/// 2026-12-14: ten D1/D2 summaries entered the top-60 that way).
pub fn collapse_contained_hits(hits: Vec<RankedHit>) -> Vec<RankedHit> {
    fn contains_statement(longer: &str, shorter: &str) -> bool {
        if longer.len() <= shorter.len() {
            return false;
        }
        // Capped count: only the 40/20 thresholds matter, and this
        // runs pairwise over the kept head.
        let chars = shorter.chars().take(40).count();
        let complete_short_sentence = (20..40).contains(&chars)
            && shorter.split_whitespace().count() >= 4
            && shorter.ends_with(['.', '!', '?']);
        if !(chars >= 40 || complete_short_sentence) {
            return false;
        }
        // Ignore final sentence punctuation: "...látszik." is covered
        // by "...látszik, és ...". The character after the match must
        // not be alphanumeric, so a shared stem ("fut" in "futás")
        // does not count as containment.
        let core = shorter.trim_end_matches(['.', '!', '?']);
        !core.is_empty()
            && longer.match_indices(core).any(|(pos, _)| {
                longer[pos + core.len()..]
                    .chars()
                    .next()
                    .is_none_or(|next| !next.is_alphanumeric())
            })
    }

    let mut hits = hits;
    hits.sort_by(|a, b| {
        a.distance
            .total_cmp(&b.distance)
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut kept: Vec<RankedHit> = Vec::new();
    let mut kept_canonical: Vec<String> = Vec::new();
    for hit in hits {
        let canonical = canonical_result_text(&hit.text);
        if kept_canonical.contains(&canonical) {
            continue;
        }
        // Structural texts are pointers/summaries, not statements:
        // they neither cover a memory nor get covered by one here,
        // so collapse can never hand them a memory's slot.
        fn is_structural_text(text: &str) -> bool {
            is_summary_chunk(text) || link_endpoints(text).is_some() || is_link_fragment_text(text)
        }
        if kept.len() < 1000 && !is_structural_text(&hit.text) {
            // One pass over the kept head, both directions: already
            // covered by a longer kept statement means drop (that
            // wins over covering shorter ones); otherwise collect
            // the shorter kept statements this one contains.
            let mut covered: Vec<usize> = Vec::new();
            let mut is_covered = false;
            for (pos, (kept_hit, kept_text)) in kept.iter().zip(&kept_canonical).enumerate() {
                if is_structural_text(&kept_hit.text) {
                    continue;
                }
                if contains_statement(kept_text, &canonical) {
                    is_covered = true;
                    break;
                }
                if contains_statement(&canonical, kept_text) {
                    covered.push(pos);
                }
            }
            if is_covered {
                continue;
            }
            // This statement contains shorter kept ones: it replaces
            // the best-ranked of them (keeping that slot's distance)
            // and the rest are dropped as covered.
            if let Some(&first) = covered.first() {
                let slot_distance = kept[first].distance;
                kept[first] = hit;
                kept[first].distance = slot_distance;
                kept_canonical[first] = canonical;
                for &pos in covered[1..].iter().rev() {
                    kept.remove(pos);
                    kept_canonical.remove(pos);
                }
                continue;
            }
        }
        kept.push(hit);
        kept_canonical.push(canonical);
    }
    kept
}

/// Promote a depth-4 sentence hit to its depth-3 parent memory when
/// the parent itself is not among the candidates.
///
/// `collapse_contained_hits` already prefers the parent text at the
/// sentence's slot when both are candidates, but the parent can fall
/// outside the semantic candidate pool while its sentence is inside
/// it (live diagnosis 2026-12-16: on "hol lakik Róbert és hol
/// dolgozik most" the #8 slot showed the orphan sentence "Soha nem
/// hazudni, ..." at k=8, while at k=48 the wider pool admitted the
/// parent memory and the same slot, at the same distance, showed
/// the full statement of Mira's goals). An orphan sentence loses
/// who said it and why; the parent is the same memory, complete.
/// This is structural completion, not a relevance change: the slot
/// distance is kept, and no hit moves.
///
/// Guards: structural texts (summary chunks, LINKs, LINK fragments)
/// never promote and are never promoted to, so a LINK sentence
/// cannot resurrect its demoted pointer; the parent text must
/// actually contain the sentence. A sentence whose parent was
/// already emitted ahead of it is dropped: the parent shows the
/// full memory, and the text-based collapse cannot always see
/// the containment (its short-sentence floor keeps a three-word
/// sentence such as "plan.parts csak tartalék." alive next to
/// its parent, live diagnosis 2026-12-16), while `parent_idx`
/// knows the relation exactly. A parent still waiting later in
/// the list promotes into the sentence's better slot, and the
/// later parent copy is removed as an exact duplicate by
/// `collapse_contained_hits`. The caller supplies the
/// parent lookup and is responsible for depth and reverie checks,
/// so a dream sentence can never pull its parent into fact recall.
pub fn promote_sentence_hits_to_parents<F>(hits: Vec<RankedHit>, parent_of: F) -> Vec<RankedHit>
where
    F: Fn(usize) -> Option<RankedHit>,
{
    fn is_structural_text(text: &str) -> bool {
        is_summary_chunk(text) || link_endpoints(text).is_some() || is_link_fragment_text(text)
    }
    let mut emitted: std::collections::HashSet<MemoryId> = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(hits.len());
    for hit in hits {
        let parent = match hit.id {
            MemoryId::Main(idx) if !is_structural_text(&hit.text) => {
                parent_of(idx).filter(|parent| {
                    parent.id != hit.id
                        && !is_structural_text(&parent.text)
                        && parent.text.len() > hit.text.len()
                        && canonical_result_text(&parent.text).contains(
                            canonical_result_text(&hit.text).trim_end_matches(['.', '!', '?']),
                        )
                })
            }
            _ => None,
        };
        match parent {
            // The parent already shows this memory in full ahead
            // of the sentence: the sentence carries no extra
            // information, whatever its length.
            Some(parent) if emitted.contains(&parent.id) => {}
            Some(mut parent) => {
                parent.distance = hit.distance;
                emitted.insert(parent.id);
                out.push(parent);
            }
            None => {
                emitted.insert(hit.id);
                out.push(hit);
            }
        }
    }
    out
}

/// Generate semantic candidates with the configured real provider.
///
/// A missing, stale or mismatched index is not an error: retrieval continues
/// through the lexical path.  A configured real provider that cannot be
/// initialized is reported, but this function does not silently substitute a
/// hash provider: `with_cached_provider` deliberately exits the process for
/// an unavailable real provider instead of returning plausible nonsense.
pub fn collect_semantic_candidates(
    config: &Config,
    reader: &MicroscopeReader,
    query: &str,
    k: usize,
) -> SemanticCandidates {
    let mut out = SemanticCandidates::default();
    let output_dir = Path::new(&config.paths.output_dir);
    let emb_path = output_dir.join("embeddings.bin");

    let Some(index) = crate::embedding_index::open_embedding_cached(&emb_path) else {
        if config.embedding.provider != "none" {
            eprintln!("  [SEMANTIC: DEGRADED] embeddings.bin is missing; running lexical-only fallback until next heavy rebuild");
        }
        return out;
    };
    if !index.matches_config(&config.embedding) {
        eprintln!(
            "  semantic: embedding index provider/model mismatch — ignored; rebuild required"
        );
        return out;
    }

    let embedded = crate::embeddings::with_cached_provider(&config.embedding, index.dim(), |p| {
        match p.embed(query) {
            Ok(v) if v.len() == index.dim() => Ok(v),
            Ok(v) => Err(format!(
                "provider returned {} dims, index expects {}",
                v.len(),
                index.dim()
            )),
            Err(e) => Err(e.to_string()),
        }
    });

    let query_embedding = match embedded {
        Ok(v) => v,
        Err(e) => {
            eprintln!("  semantic: embedding failed ({}); lexical path only", e);
            return out;
        }
    };

    let want = (k.saturating_mul(8)).max(MIN_SEMANTIC_CANDIDATES);
    // Over-fetch before de-duplication because the index also contains derived
    // sentence nodes.  Without this, hundreds of D3/D4 copies of the same
    // memory could consume the whole semantic candidate budget.
    let raw_want = want.saturating_mul(4).max(want);
    let mut seen_text = HashSet::new();
    for (similarity, block_idx) in index.search(&query_embedding, raw_want) {
        if block_idx < reader.block_count
            && seen_text.insert(canonical_result_text(reader.text(block_idx)))
        {
            out.main.insert(block_idx, similarity);
            if out.main.len() >= want {
                break;
            }
        }
    }
    // If the similarity floor left fewer unique candidates than `want` (which
    // caused `recall N` to return fewer than N hits and dropped low-cosine gold
    // turns), top up from the unfloored scan so `recall N` can return N hits.
    if out.main.len() < want {
        for (similarity, block_idx) in index.search_unfloored(&query_embedding, raw_want) {
            if out.main.contains_key(&block_idx) {
                continue;
            }
            if block_idx < reader.block_count
                && seen_text.insert(canonical_result_text(reader.text(block_idx)))
            {
                out.main.insert(block_idx, similarity);
                if out.main.len() >= want {
                    break;
                }
            }
        }
    }

    let sidecar_path = output_dir.join(crate::embedding_index::APPEND_EMBEDDINGS_FILE);
    if let Some(sidecar) = crate::embedding_index::open_append_cached(&sidecar_path, index.dim()) {
        if sidecar.matches_config(&config.embedding) {
            for (similarity, append_idx) in sidecar.search(&query_embedding, want) {
                out.appended.insert(append_idx as usize, similarity);
            }
            if out.appended.len() < want {
                for (similarity, append_idx) in sidecar.search_unfloored(&query_embedding, want) {
                    out.appended
                        .entry(append_idx as usize)
                        .or_insert(similarity);
                    if out.appended.len() >= want {
                        break;
                    }
                }
            }
        } else {
            eprintln!("  semantic: append embedding sidecar provider/model mismatch — ignored");
        }
    }

    out
}

/// Collect and rank the common CLI/MCP candidate set.
///
/// The two surfaces previously differed in lexical admission and candidate
/// traversal even though they used the same final score formula.  This
/// function owns the deterministic part of retrieval: lexical prefilter,
/// semantic union, append-log admission and hybrid distance.  Surface state
/// such as predictive-cache and thought-graph boosts is applied afterwards.
// The argument list mirrors the production call sites (CLI and MCP) on
// purpose: the two surfaces must not be able to drift apart again.
#[allow(clippy::too_many_arguments)]
/// Check if a memory text is superseded or inactive via durable memory atoms or timeline.
pub fn is_superseded_or_inactive(
    text: &str,
    atom_ledger: &crate::memory_atom::AtomLedger,
    observation_state: &std::collections::HashMap<String, (u64, u8)>,
) -> bool {
    let trimmed = text.trim();
    if atom_ledger.is_inactive_text(trimmed) {
        return true;
    }
    if let Some((_, status)) = observation_state.get(trimmed) {
        if crate::timeline::is_inactive_status(*status) {
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub fn rank_candidates(
    config: &Config,
    reader: &MicroscopeReader,
    appended: &[crate::types::AppendEntry],
    query: &str,
    semantic: &SemanticCandidates,
    qx: f32,
    qy: f32,
    qz: f32,
    query_emotion: Option<[f32; 21]>,
    emotion_lookup: Option<&dyn Fn(usize) -> Option<[f32; 21]>>,
) -> Vec<RankedHit> {
    let output_dir = Path::new(&config.paths.output_dir);
    let atom_ledger = crate::memory_atom::AtomLedger::load(&output_dir.join("memory_atoms.bin"));
    let observation_state = crate::auto_context::latest_observation_states(
        &crate::timeline::read_all(&output_dir.join("timeline.bin")),
    );
    if pure_cosine_enabled() {
        // Cosine alone over the semantic candidate pool. Reverie and
        // inactive/superseded exclusion stay: they are provenance rules,
        // not ranking boosts. Distance is 1 - cosine.
        let mut out: Vec<RankedHit> = Vec::new();
        for (&index, &sim) in &semantic.main {
            if index >= reader.block_count {
                continue;
            }
            let header = reader.header(index);
            let text = reader.text(index);
            if crate::reverie::is_reverie_block_text(&header, text)
                || is_superseded_or_inactive(text, &atom_ledger, &observation_state)
            {
                continue;
            }
            out.push(RankedHit {
                id: MemoryId::Main(index),
                distance: 1.0 - sim,
                text: atom_ledger.redact_inactive_claims(text),
                layer_id: header.layer_id,
                importance: header.importance,
            });
        }
        for (&index, &sim) in &semantic.appended {
            let Some(entry) = appended.get(index) else {
                continue;
            };
            if crate::reverie::is_reverie_entry(entry)
                || is_superseded_or_inactive(&entry.text, &atom_ledger, &observation_state)
            {
                continue;
            }
            out.push(RankedHit {
                id: MemoryId::Append(index),
                distance: 1.0 - sim,
                text: atom_ledger.redact_inactive_claims(&entry.text),
                layer_id: entry.layer_id,
                importance: entry.importance,
            });
        }
        out.sort_by(|a, b| {
            a.distance
                .total_cmp(&b.distance)
                .then_with(|| a.id.cmp(&b.id))
        });
        let deduped = deduplicate_ranked_hits(out);
        // No internal cap here (2026-12-25, certXiv v6 open defect):
        // the shared ranker used to cap at fixed k=10 and reassign
        // slot-ladder distances, so surface boosts then acted on
        // ladder distances instead of the items' own. The cap now
        // runs exactly once, as the last selection step on each
        // surface (CLI/MCP/bridge) at the true k, after every boost.
        return annotate_history(deduped, &atom_ledger);
    }
    let relevance_query = crate::relevance::RelevanceQuery::new(query);
    let idf_weights = if sweep_f32("MICROSCOPE_IDF", 1.0) != 0.0 {
        reader
            .text_index
            .as_ref()
            .map(|index| index.idf_weights(relevance_query.tokens()))
            .unwrap_or_default()
    } else {
        vec![1.0; relevance_query.tokens().len()]
    };
    let min_matches: u32 = std::env::var("MICROSCOPE_LEX_MIN_MATCHES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(3);
    let mut lexical = reader
        .text_index
        .as_ref()
        .and_then(|index| {
            index.candidates_lexical_min_matches(relevance_query.tokens(), min_matches)
        })
        .unwrap_or_default();
    // BM25 channel admission (2026-12-25): exact-word postings join the
    // candidate set, so a block carrying one rare exact code/name is
    // admitted even when it matches fewer than `min_matches` terms.
    // `MICROSCOPE_BM25_W=0` switches the whole channel off, admission
    // included, restoring the previous candidate set exactly.
    let bm25_w = sweep_f32("MICROSCOPE_BM25_W", 0.8).clamp(0.0, 4.0);
    if bm25_w > 0.0 {
        if let Some(index) = reader.text_index.as_ref() {
            lexical.extend(index.candidates_exact(relevance_query.tokens()));
            lexical.sort_unstable();
            lexical.dedup();
        }
    }
    let candidates = crate::relevance::merge_candidates(
        lexical,
        semantic.main.keys().copied(),
        reader.block_count,
    );
    let emotional_recall_weight = config.search.emotional_bias_weight * 0.15;
    // 2B (2026-12-10): recall-frequency boost, at most 10%. The Hebbian
    // `activation_count` is incremented once per recall in which a block
    // was a top-k hit, so a block recalled 5x outranks an otherwise equal
    // block recalled 1x, but frequency can never rescue an unrelated
    // memory: the boost is logarithmic, capped at 10%, and applied to the
    // hybrid distance *before* the RRF fusion below, so it acts through
    // the hybrid rank order (the fusion itself re-derives distances from
    // ranks). Default 0.10 since 2026-12-10: the value `loop.sh` used to
    // enable for live use, now the compiled default, so a direct binary
    // or MCP launch ranks exactly like the loop. Set
    // `MICROSCOPE_ACCESS_BOOST=0` to switch it off.
    // Append entries have no Hebbian record, so they are never boosted.
    // 2C (2026-12-10): layer prior in the ranking. identity 1.15,
    // long_term 1.10, reflections 0.95 (2026-12-14, was 1.05), session 0.85, every other layer
    // 1.0 (see `relevance::layer_weight`). Like the 2B access boost it is
    // applied to the hybrid distance *before* the RRF fusion below, so it
    // acts through the hybrid rank order (the fusion itself re-derives
    // distances from ranks). Unlike 2B it also applies to append entries:
    // their layer is known (`entry.layer_id`), only a Hebbian record is
    // what appends lack. Default 1 (on) since 2026-12-10: the value
    // `loop.sh` used to enable for live use, now the compiled default, so
    // a direct binary or MCP launch ranks exactly like the loop. Set
    // `MICROSCOPE_LAYER_WEIGHTS=0` to switch it off.
    let layer_weights = sweep_f32("MICROSCOPE_LAYER_WEIGHTS", 1.0) != 0.0;
    // Length prior (2026-12-14): evidence density over raw coverage, so a
    // long self-reflection cannot crowd a short anchored fact out of the
    // top ranks on a factual question (see `relevance::apply_length_prior`).
    // Applied to the hybrid distance before the RRF fusion, like the layer
    // prior. Set `MICROSCOPE_LENGTH_PRIOR=0` to switch it off for measurement.
    let length_prior =
        sweep_f32("MICROSCOPE_LENGTH_PRIOR", 1.0) != 0.0 && !source_recall_fix_enabled(query);
    let access_boost_max = sweep_f32("MICROSCOPE_ACCESS_BOOST", 0.10).clamp(0.0, 0.10);
    let hebbian = if access_boost_max > 0.0 {
        Some(crate::hebbian::HebbianState::load_or_init(
            output_dir,
            reader.block_count,
        ))
    } else {
        None
    };
    // Érzelem-hullám rezonancia (inner_life, EmotiMem 21D): a hullám
    // pillanatnyi mintája rezonál a blokk tárolt érzelem-vektorával,
    // és ez súlyozza a recall távolságát — de csak ha be van
    // kapcsolva (`MICROSCOPE_EMOTION_WAVE`, 0.0 = ki, alapértelmezett).
    // Kikapcsolt állapotban ez a blokk nem fut le, a rank bájtról
    // bájtra ugyanaz, mint nélküle; bekapcsolva is legfeljebb 5%-ot
    // mozdít egy távolságon (lásd `inner_life::apply_resonance`).
    // A hullám-fájlt csak bekapcsolt súly mellett olvassuk, hogy a
    // kikapcsolt út egy fájl-olvasással se lassuljon.
    let wave_weight = sweep_f32("MICROSCOPE_EMOTION_WAVE", 0.0).clamp(0.0, 1.0);
    let wave = if wave_weight > 0.0 {
        Some(crate::inner_life::EmotionWave::load_or_init(output_dir))
    } else {
        None
    };
    let wave_lookup = if wave.is_some() {
        crate::reader::load_emotion_lookup(output_dir)
    } else {
        None
    };
    let mut out = Vec::new();
    let mut max_lex = 0.0f32;
    let mut second_lex = 0.0f32;

    for index in candidates {
        let text = reader.text(index);
        // Reverie (álom) soha nem tény: default-deny kizárás a
        // tény-visszahívásból, akkor is, ha valahogy bekerülne az indexbe.
        // A provenance-bit az elsődleges (jelöletlen álom), a marker a
        // kompatibilitási második vonal.
        let header = reader.header(index);
        if crate::reverie::is_reverie_block_text(&header, text) {
            continue;
        }
        if is_superseded_or_inactive(text, &atom_ledger, &observation_state) {
            continue;
        }
        let lexical_score = relevance_query.lexical_score_weighted(text, &idf_weights);
        let similarity = semantic.main_score(index);
        if lexical_score <= 0.0 && similarity.is_none() {
            continue;
        }
        track_lexical_margin(&mut max_lex, &mut second_lex, lexical_score);
        let dx = header.x - qx;
        let dy = header.y - qy;
        let dz = header.z - qz;
        let spatial_dist = dx * dx + dy * dy + dz * dz;
        let emotional_boost = query_emotion
            .and_then(|emotion| {
                emotion_lookup
                    .and_then(|lookup| lookup(index))
                    .map(|stored| (emotion, stored))
            })
            .map(|(emotion, stored)| {
                crate::emotional_similarity(&emotion, &stored) * emotional_recall_weight
            })
            .unwrap_or(0.0);
        let distance = rank_candidate(
            &config.search,
            lexical_score,
            spatial_dist,
            header.importance,
            similarity,
            emotional_boost,
        );
        let distance = match &hebbian {
            Some(hebb) => crate::relevance::apply_access_boost(
                distance,
                hebb.activations
                    .get(index)
                    .map(|record| record.activation_count)
                    .unwrap_or(0),
                access_boost_max,
            ),
            None => distance,
        };
        let distance = if layer_weights {
            crate::relevance::apply_layer_weight(distance, header.layer_id)
        } else {
            distance
        };
        let distance = if length_prior {
            crate::relevance::apply_length_prior(distance, text.chars().count())
        } else {
            distance
        };
        let distance = match (&wave, &wave_lookup) {
            (Some(w), Some(lookup)) => lookup(index)
                .map(|stored| {
                    crate::inner_life::apply_resonance(distance, w.resonance(&stored), wave_weight)
                })
                .unwrap_or(distance),
            _ => distance,
        };
        out.push(RankedHit {
            id: MemoryId::Main(index),
            distance,
            text: atom_ledger.redact_inactive_claims(text),
            layer_id: header.layer_id,
            importance: header.importance,
        });
    }

    for (index, entry) in appended.iter().enumerate() {
        // Reverie (álom) soha nem tény: default-deny kizárás az append
        // ágból is, nem csak a fő indexből. Bit az elsődleges (az APv4-ben
        // tárolt provenance), marker a második vonal.
        if crate::reverie::is_reverie_entry(entry) {
            continue;
        }
        if is_superseded_or_inactive(&entry.text, &atom_ledger, &observation_state) {
            continue;
        }
        let dx = entry.x - qx;
        let dy = entry.y - qy;
        let dz = entry.z - qz;
        let spatial_dist = dx * dx + dy * dy + dz * dz;
        let lexical_score = relevance_query.lexical_score_weighted(&entry.text, &idf_weights);
        let similarity = semantic.appended_score(index);
        let emotional_boost = query_emotion
            .map(|emotion| {
                crate::emotional_similarity(&emotion, &entry.emotion) * emotional_recall_weight
            })
            .unwrap_or(0.0);
        if spatial_dist >= 0.1
            && lexical_score <= 0.0
            && emotional_boost <= 0.0
            && similarity.is_none()
        {
            continue;
        }
        track_lexical_margin(&mut max_lex, &mut second_lex, lexical_score);
        let distance = rank_candidate(
            &config.search,
            lexical_score,
            spatial_dist,
            entry.importance,
            similarity,
            emotional_boost,
        );
        let distance = if layer_weights {
            crate::relevance::apply_layer_weight(distance, entry.layer_id)
        } else {
            distance
        };
        let distance = if length_prior {
            crate::relevance::apply_length_prior(distance, entry.text.chars().count())
        } else {
            distance
        };
        let distance = match &wave {
            Some(w) => crate::inner_life::apply_resonance(
                distance,
                w.resonance(&entry.emotion),
                wave_weight,
            ),
            None => distance,
        };
        out.push(RankedHit {
            id: MemoryId::Append(index),
            distance,
            text: atom_ledger.redact_inactive_claims(&entry.text),
            layer_id: entry.layer_id,
            importance: entry.importance,
        });
    }

    out.sort_by(|a, b| {
        a.distance
            .total_cmp(&b.distance)
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut deduped = deduplicate_ranked_hits(out);

    // H4 (v2.0.0): Cosine-preserving query-adaptive fusion.
    // Combines RRF with min-max normalized raw cosine (preserving cosine
    // margins lost by rank-only RRF) and scales hybrid rank weight by
    // `lex_trust` derived from the strongest IDF-weighted lexical match.
    let mut sem_by_text: HashMap<String, f32> = HashMap::new();
    for (&idx, &sim) in &semantic.main {
        if idx < reader.block_count {
            let key = canonical_result_text(reader.text(idx));
            sem_by_text
                .entry(key)
                .and_modify(|prev| *prev = prev.max(sim))
                .or_insert(sim);
        }
    }
    for (&idx, &sim) in &semantic.appended {
        if let Some(entry) = appended.get(idx) {
            let key = canonical_result_text(&entry.text);
            sem_by_text
                .entry(key)
                .and_modify(|prev| *prev = prev.max(sim))
                .or_insert(sim);
        }
    }

    // BM25 ranks over the deduped pool (2026-12-25): third RRF channel
    // beside hybrid and semantic. df comes from the inverted index,
    // avgdl from the pool itself (the index stores no document lengths;
    // pool mean is the honest local estimate and keeps the channel
    // self-contained). Only hits with score > 0 take a rank.
    let bm25_rank_by_pos: Vec<Option<usize>> = if bm25_w > 0.0 && deduped.len() > 1 {
        let df: Vec<usize> = relevance_query
            .tokens()
            .iter()
            .map(|t| {
                reader
                    .text_index
                    .as_ref()
                    .map(|index| index.token_df(t))
                    .unwrap_or(0)
            })
            .collect();
        let n_docs = reader.block_count + appended.len();
        let avgdl = deduped
            .iter()
            .map(|hit| crate::relevance::token_count(&hit.text))
            .sum::<usize>() as f32
            / deduped.len() as f32;
        let mut scored: Vec<(usize, f32)> = deduped
            .iter()
            .enumerate()
            .filter_map(|(pos, hit)| {
                let score = crate::relevance::bm25_score(
                    relevance_query.tokens(),
                    &hit.text,
                    &df,
                    n_docs,
                    avgdl,
                );
                (score > 0.0).then_some((pos, score))
            })
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut ranks = vec![None; deduped.len()];
        for (rank, &(pos, _)) in scored.iter().enumerate() {
            ranks[pos] = Some(rank);
        }
        ranks
    } else {
        vec![None; deduped.len()]
    };
    let bm25_active = bm25_rank_by_pos.iter().any(|rank| rank.is_some());

    if deduped.len() > 1
        && ((config.search.semantic_rank_gain > 0.0 && !semantic.is_empty()) || bm25_active)
    {
        // RRF smoothing constant. Default 5 since 2026-12-11 (was 20 in
        // v2.0.0). Diagnosis of the 0.91-0.94 distance clustering: the
        // displayed distance is 1 - RRF score, whose maximum at K=20 is
        // (1 + 0.8) / 21 = 0.086, so every hit sat in [0.914, ~0.95] and
        // rank differences were compressed. K=5 spreads the ladder
        // (floor 0.70) and, measured with the cosine rerank off (below),
        // improves LongMemEval-S NDCG@10 on both cached samples:
        // seed=456 49.1 -> 51.4, seed=789 62.2 -> 63.0 (baseline was
        // K=20 + rerank 8); synthetic probe stays 10/10. Env overrides.
        let rrf_k = sweep_f32("MICROSCOPE_RRF_K", 5.0).clamp(1.0, 200.0);
        let sem_w = if source_recall_fix_enabled(query) {
            sweep_f32("MICROSCOPE_SOURCE_RECALL_SEM_W", 1.6)
        } else {
            sweep_f32("MICROSCOPE_SEM_W", 0.8)
        };
        let cos_w = sweep_f32("MICROSCOPE_COS_W", 0.0);
        // `f32::clamp` panics when min > max, and a NaN bound would poison
        // every score, so the knob is sanitised before it is used.
        let trust_min = sweep_f32("MICROSCOPE_LEX_TRUST_MIN", 1.0).clamp(0.0, 1.0);

        let mut sem_order: Vec<(usize, f32)> = deduped
            .iter()
            .enumerate()
            .filter_map(|(pos, hit)| {
                let direct = match hit.id {
                    MemoryId::Main(idx) => semantic.main_score(idx),
                    MemoryId::Append(idx) => semantic.appended_score(idx),
                };
                let sim = direct
                    .or_else(|| sem_by_text.get(&canonical_result_text(&hit.text)).copied())?;
                Some((pos, sim))
            })
            .collect();
        sem_order.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let mut sem_rank_by_pos = vec![None; deduped.len()];
        let mut sem_score_by_pos = vec![None; deduped.len()];
        for (sem_rank, &(pos, sim)) in sem_order.iter().enumerate() {
            sem_rank_by_pos[pos] = Some(sem_rank);
            sem_score_by_pos[pos] = Some(sim);
        }

        let (sim_min, sim_max) =
            if let (Some(first), Some(last)) = (sem_order.first(), sem_order.last()) {
                (last.1, first.1)
            } else {
                (0.0, 0.0)
            };
        let sim_span = (sim_max - sim_min).max(1e-4);
        // H7 (v2.0.0): the per-query trust of the hybrid channel, derived from
        // the *margin* of the lexical signal.  The strength of the best
        // keyword match alone is not a usable signal — an indirect question
        // ("what is my favourite dessert?") matches many blocks with the same
        // generic words, so the best keyword score stays high while the
        // keyword channel discriminates nothing.  The margin measures the
        // discrimination itself: how far the best keyword hit stands above the
        // runner-up.
        //
        // `MICROSCOPE_LEX_MARGIN_MIN = 1.0` (the default) switches the signal
        // off, so the shipped behaviour is unchanged.
        let margin_min = sweep_f32("MICROSCOPE_LEX_MARGIN_MIN", 1.0).clamp(0.0, 1.0);
        let margin_scale = sweep_f32("MICROSCOPE_LEX_MARGIN_SCALE", 0.20).max(1e-3);
        let margin_trust = lexical_margin_trust(max_lex, second_lex, margin_scale, margin_min);
        let lex_trust = (max_lex / 0.50).clamp(trust_min, 1.0) * margin_trust;

        for (hyb_rank, hit) in deduped.iter_mut().enumerate() {
            let mut score = lex_trust / (rrf_k + hyb_rank as f32 + 1.0);
            if let (Some(sr), Some(sim)) = (sem_rank_by_pos[hyb_rank], sem_score_by_pos[hyb_rank]) {
                let sem_rrf = sem_w / (rrf_k + sr as f32 + 1.0);
                let sem_norm = if sem_order.len() > 1 {
                    ((sim - sim_min) / sim_span).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                score += sem_rrf + cos_w * sem_norm;
            }
            if let Some(br) = bm25_rank_by_pos[hyb_rank] {
                score += bm25_w / (rrf_k + br as f32 + 1.0);
            }
            hit.distance = (1.0 - score).max(1e-4);
        }

        deduped.sort_by(|a, b| {
            a.distance
                .total_cmp(&b.distance)
                .then_with(|| a.id.cmp(&b.id))
        });
    }

    // H5 (v2.0.0): pure-cosine rerank over the top-N hybrid hits.
    //
    // Why this block exists.  On the 500-question LongMemEval set the engine
    // finds a *better* candidate set than the FAISS baseline (turn recall@10
    // 75.4% vs 72.7%) but orders it slightly worse (NDCG@10 52.0 vs 52.2).
    // The fusion above is rank-based (RRF), so the raw cosine margin between
    // two hits is thrown away: a hit with a clearly higher cosine can receive
    // the same rank contribution as a much weaker one.  The FAISS baseline
    // orders by raw cosine, which is exactly the signal this block restores.
    //
    // Placement.  The block runs *before* the D0-D2 summary penalty below: a
    // rerank placed after the penalty could push a structural summary node
    // back into the top-10.
    //
    // Default 0 (off) since 2026-12-11, back to the pre-registered H5
    // decision rule in `docs/eval/PROTOCOL.md` (2026-11-30 sweep: every
    // rerank configuration measured worse than the control on ALL
    // NDCG@10). The 2026-12-10 live trial at depth 8 was re-measured
    // 2026-12-11 on the cached LongMemEval-S samples and lost again:
    // seed=456 NDCG@10 49.1 (rerank 8) vs 50.8 (off, exactly the
    // historical control), seed=789 62.2 vs 62.6; blend weight 0.5 also
    // lost (48.8). The synthetic probe is 10/10 either way. Set
    // `MICROSCOPE_COS_RERANK=8` to re-enable for measurement only.
    //
    // Two different "cos_w" knobs — do not confuse them:
    // - `MICROSCOPE_COS_W` (H4 fusion above, default 0.0) is the weight of
    //   the min-max normalised cosine inside the RRF fusion. The `loop.sh`
    //   comment "cos_w marad 0.0" means THIS knob: the fusion stays
    //   rank-only, no cosine term is mixed into it.
    // - `MICROSCOPE_COS_RERANK_W` (this block, default 1.0) is the share
    //   of the cosine signal in the rerank blend, `rerank_scores`:
    //   `(1 - w) * hybrid + w * cosine`. At the default w = 1.0 the blend
    //   is pure cosine, so the top-`rerank_n` hits are ordered by raw
    //   cosine alone (the hybrid order only breaks exact ties, via the
    //   stable re-order, and the block boundary with hit N+1 is preserved
    //   by the distance remap below). A hit with no cosine at all keeps its
    //   hybrid score instead.
    let rerank_n = sweep_usize("MICROSCOPE_COS_RERANK", 0);
    let rerank_w_raw = sweep_f32("MICROSCOPE_COS_RERANK_W", 1.0);
    // A NaN knob would poison every score, so it falls back to the default.
    let rerank_w = if rerank_w_raw.is_finite() {
        rerank_w_raw.clamp(0.0, 1.0)
    } else {
        1.0
    };
    if rerank_n >= 2 && rerank_w > 0.0 && deduped.len() > 1 {
        let block = rerank_n.min(deduped.len());
        // Raw cosine per hit: the direct index score first, then the text-keyed
        // fallback that the fusion uses for hits whose block id is not in the
        // semantic map.
        let sims: Vec<Option<f32>> = deduped[..block]
            .iter()
            .map(|hit| {
                let direct = match hit.id {
                    MemoryId::Main(idx) => semantic.main_score(idx),
                    MemoryId::Append(idx) => semantic.appended_score(idx),
                };
                direct.or_else(|| sem_by_text.get(&canonical_result_text(&hit.text)).copied())
            })
            .collect();
        // The block is sorted by distance, so its first and last distance are
        // the best and the worst hybrid score of the block.
        let d_best = deduped[0].distance;
        let d_worst = deduped[block - 1].distance;
        let d_span = d_worst - d_best;

        let hybrid_norm: Vec<f32> = deduped[..block]
            .iter()
            .map(|hit| {
                if d_span > 1e-9 {
                    ((d_worst - hit.distance) / d_span).clamp(0.0, 1.0)
                } else {
                    1.0
                }
            })
            .collect();
        let blended = rerank_scores(&hybrid_norm, &sims, rerank_w);
        // Map the blended score back into the block's own distance range: only
        // the order inside the block changes, the boundary with the
        // (block+1)-th hit is preserved.
        if d_span > 1e-9 {
            for (pos, value) in blended.iter().enumerate() {
                deduped[pos].distance = d_best + d_span * (1.0 - value);
            }
        }
        // Stable re-order of the block: equal blended scores keep the hybrid
        // order.
        let mut order: Vec<usize> = (0..block).collect();
        order.sort_by(|a, b| blended[*b].total_cmp(&blended[*a]));
        let head: Vec<RankedHit> = deduped[..block].to_vec();
        for (slot, pos) in order.iter().enumerate() {
            deduped[slot] = head[*pos].clone();
        }
        deduped.sort_by(|a, b| {
            a.distance
                .total_cmp(&b.distance)
                .then_with(|| a.id.cmp(&b.id))
        });
    }

    // Update / temporal-answer promotion (2026-12-11, memory-engine
    // comparison probe): raw storage has no notion that a fact changed.
    // On a current-state query ("most", "jelenleg", "now", "currently")
    // an explicit correction statement ("már nem X, hanem Y" /
    // "no longer X, instead Y") whose negated old fact is also in the
    // candidate list is strong evidence for the *current* value, so it
    // moves up two slots and the negated old fact moves down two — the
    // old fact stays in the list (history), it just stops answering a
    // "now" question first. On a when-query ("mikor", "when") a hit
    // that carries a year and shares at least two content tokens with
    // the query moves ahead of non-qualifying hits in the top 10: the
    // year is the answer shape the question asks for, and pure-cosine
    // rerank otherwise buries it (probe: swimming-2024 at rank 8).
    // Both are narrow, slot-preserving reorderings inside the top 10;
    // distances of the slots are kept, so caller-side sorting sees the
    // same distance ladder. Switch off with MICROSCOPE_UPDATE_BOOST=0 /
    // MICROSCOPE_WHEN_BOOST=0 for measurement. The same function also
    // carries the open-identity promotion below
    // (MICROSCOPE_IDENTITY_BOOST=0 switches that off).
    apply_update_temporal_promotion(&mut deduped, query);

    // H2b: Keep D3/D4 leaf memories (and append entries) ahead of
    // structural projections — D0-D2 summary nodes and D5+
    // sub-sentence fragments — even after caller-side re-sorting in
    // main.rs.
    for hit in &mut deduped {
        let is_structural = match hit.id {
            MemoryId::Main(idx) => is_structural_depth(reader.header(idx).depth),
            MemoryId::Append(_) => false,
        };
        if is_structural {
            hit.distance += 10.0;
        }
    }
    // Degenerate LINKs (a LINK whose endpoint is a LINK, or a
    // self-loop associating a memory with itself) are structural
    // pointers, not memories: same demotion as summary nodes, so a
    // freed top-k slot goes to the next real memory, not to a pointer
    // quoting the query back.
    demote_degenerate_link_hits(&mut deduped);
    deduped.sort_by(|a, b| {
        a.distance
            .total_cmp(&b.distance)
            .then_with(|| a.id.cmp(&b.id))
    });
    // A plain LINK between two memories already ranked ahead of it
    // only repeats their truncated snippets: same structural
    // demotion, so the freed slot goes to the next real memory.
    demote_redundant_link_hits(&mut deduped);
    // Every remaining parseable LINK is still only a pointer quoting
    // its creating query: same structural demotion, so a probe
    // sentence carried as a LINK endpoint cannot take a core slot.
    demote_link_hits(&mut deduped);
    deduped.sort_by(|a, b| {
        a.distance
            .total_cmp(&b.distance)
            .then_with(|| a.id.cmp(&b.id))
    });

    // A depth-4 sentence whose depth-3 parent fell outside the
    // candidate pool still stands for that parent memory: promote
    // it to the parent text at the same slot before collapse, so
    // the visible hit carries its context (see
    // promote_sentence_hits_to_parents). Reverie blocks never take
    // part on either side: dream content stays out of fact recall.
    let deduped = promote_sentence_hits_to_parents(deduped, |idx| {
        let header = reader.header(idx);
        if header.depth != 4 || header.is_reverie() {
            return None;
        }
        let parent_idx = header.parent_idx as usize;
        if parent_idx >= reader.block_count || parent_idx == idx {
            return None;
        }
        let parent_header = reader.header(parent_idx);
        if parent_header.depth != 3 || parent_header.is_reverie() {
            return None;
        }
        Some(RankedHit {
            id: MemoryId::Main(parent_idx),
            distance: 0.0,
            text: reader.text(parent_idx).to_string(),
            layer_id: parent_header.layer_id,
            importance: parent_header.importance,
        })
    });
    let deduped = collapse_contained_hits(deduped);

    // Abstention: a question about something never stored must return
    // no hit, not the nearest neighbour dressed as a fact.
    let best_similarity = semantic
        .main
        .values()
        .chain(semantic.appended.values())
        .copied()
        .fold(None::<f32>, |best, sim| {
            Some(best.map_or(sim, |b: f32| b.max(sim)))
        });
    if should_abstain(query, &deduped, best_similarity, max_lex) {
        return Vec::new();
    }
    // No internal cap here (2026-12-25, certXiv v6 open defect): the
    // shared ranker used to cap at fixed k=10 and reassign slot-ladder
    // distances, so CLI/MCP surface boosts (predict/pattern, temporal,
    // spreading activation) acted on ladder distances inherited from
    // that internal selection, not on the items' own RRF distances,
    // and the cap then ran a second time at the surface. The cap now
    // runs exactly once — as the last selection step on each surface
    // (CLI/MCP/bridge) at the true k, after deduplication and every
    // boost — selecting from the widened pool so overflow reflections
    // are swapped for non-reflections hits ranked outside the window.
    // Distances leaving this function are the items' own.
    annotate_history(deduped, &atom_ledger)
}

/// Append the correction-history note to any hit that replaced an
/// earlier claim, so neutral and leading questions alike surface the
/// conflict (see `AtomLedger::history_note_for_text`).
fn annotate_history(
    mut hits: Vec<RankedHit>,
    ledger: &crate::memory_atom::AtomLedger,
) -> Vec<RankedHit> {
    for hit in &mut hits {
        if let Some(note) = ledger.history_note_for_text(&hit.text) {
            if !hit.text.contains("[history:") {
                hit.text = format!("{}\n{note}", hit.text);
            }
        }
    }
    hits
}

fn word_tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| token.chars().count() > 2)
        .map(|token| token.to_string())
        .collect()
}

/// Prefix match for inflected forms: `asztalos` matches `asztalosként`,
/// but not `bútorasztalos` (the shared stem must start the word).
/// Hungarian suffixes also change the stem ending (`biciklivel` vs
/// `biciklijét`, `lakik` vs `lakásban`), so a long common prefix
/// (>= 6 chars, covering most of the shorter word) also matches.
fn token_prefix_match(a: &str, b: &str) -> bool {
    if a == b
        || (a.chars().count() >= 5 && b.starts_with(a))
        || (b.chars().count() >= 5 && a.starts_with(b))
    {
        return true;
    }
    let common = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    let shorter = a.chars().count().min(b.chars().count());
    common >= 6 && common * 4 >= shorter * 3
}

/// Negated / superseded segment tokens of an explicit correction or
/// change statement, if any. Held-out diagnosis (2026-12-12): the old
/// gate only knew "már nem X, hanem Y" / "no longer X, instead Y", so
/// equally explicit changes in other shapes never promoted:
/// "már nem Győrben lakik, hanem Pécsen" -> ["győrben", "lakik"]
/// "Szeged helyett most Budapesten él"     -> ["szeged"]
/// "abbahagyta a kóruspróbákat, ..."       -> ["kóruspróbákat"]
/// "eladta a piros biciklijét, most ..."   -> ["piros", "biciklijét"]
/// "changed from York to Bath"             -> ["york"]
/// "stopped playing chess on Fridays"      -> ["playing", "chess", ...]
fn correction_negated_tokens(text: &str) -> Option<Vec<String>> {
    let lower = text.to_lowercase();
    let clause_tokens = |segment: &str| -> Vec<String> {
        word_tokens(segment)
            .into_iter()
            .filter(|token| {
                !matches!(
                    token.as_str(),
                    "hanem" | "instead" | "most" | "now" | "inkább" | "rather"
                )
            })
            .collect()
    };
    let segment_until = |rest: &str, markers: &[&str]| -> String {
        let end = markers
            .iter()
            .filter_map(|marker| rest.find(marker))
            .min()
            .unwrap_or(rest.len());
        rest[..end].to_string()
    };

    // "már nem X (hanem Y)" / "többé nem X" / "no longer X (instead Y)"
    for marker in ["már nem", "többé nem", "no longer"] {
        if let Some(pos) = lower.find(marker) {
            let rest = &lower[pos + marker.len()..];
            let tokens = clause_tokens(&segment_until(rest, &["hanem", "instead", "but now", ","]));
            if !tokens.is_empty() {
                return Some(tokens);
            }
        }
    }
    // "nem X, hanem Y" (generic negation-correction)
    if let Some(pos) = lower.find(" nem ") {
        let rest = &lower[pos + " nem ".len()..];
        if rest.contains("hanem") {
            let tokens = clause_tokens(&segment_until(rest, &["hanem"]));
            if !tokens.is_empty() {
                return Some(tokens);
            }
        }
    }
    // "X helyett Y" — the superseded thing precedes the marker.
    if let Some(pos) = lower.find(" helyett") {
        let before = &lower[..pos];
        let clause = before.rsplit(',').next().unwrap_or(before);
        let tokens = clause_tokens(clause);
        if !tokens.is_empty() {
            return Some(tokens);
        }
    }
    // "instead of X, Y" / "Y instead of X"
    if let Some(pos) = lower.find("instead of") {
        let rest = &lower[pos + "instead of".len()..];
        let tokens = clause_tokens(&segment_until(rest, &[",", "."]));
        if !tokens.is_empty() {
            return Some(tokens);
        }
    }
    // Change verbs: what follows the verb is what was given up / sold /
    // replaced. Hungarian and English, clause-bounded.
    for verb in [
        "abbahagyta",
        "abbahagyott",
        "felhagyott",
        "lemondott",
        "eladta",
        "lecserélte",
        "felmondott",
        "stopped",
        "quit",
        "gave up",
        "sold",
        "replaced",
    ] {
        if let Some(pos) = lower.find(verb) {
            let rest = &lower[pos + verb.len()..];
            let tokens = clause_tokens(&segment_until(rest, &[",", "."]));
            if !tokens.is_empty() {
                return Some(tokens);
            }
        }
    }
    // "changed/switched/moved from X to Y"
    for marker in ["changed from", "switched from", "moved from"] {
        if let Some(pos) = lower.find(marker) {
            let rest = &lower[pos + marker.len()..];
            let tokens = clause_tokens(&segment_until(rest, &[" to ", ",", "."]));
            if !tokens.is_empty() {
                return Some(tokens);
            }
        }
    }
    None
}

/// A statement that announces a new current state without naming the
/// old one: "új munkahelye ...", "new job ...", "most már ...",
/// "now works ...". On a current-state question this is the answer
/// shape, even when no negated old fact is present to pair with.
fn is_update_statement(text: &str) -> bool {
    if correction_negated_tokens(text).is_some() {
        return true;
    }
    let lower = text.to_lowercase();
    [
        "új munkahely",
        "új állás",
        "új foglalkozás",
        "új lakás",
        "új otthon",
        "most már",
        "mostantól",
        "new job",
        "new home",
        "now works",
        "now lives",
        "from now on",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

/// Topic synonym groups (Hungarian + English). A question about
/// "foglalkozás" and a memory about "munkahely / dolgozik" share no
/// token, so lexical overlap alone cannot pair a current-state
/// question with its update statement. Groups are general vocabulary,
/// not dataset words.
const TOPIC_GROUPS: &[&[&str]] = &[
    &[
        "foglalkozás",
        "foglalkozása",
        "hivatás",
        "szakma",
        "karrier",
        "munkahely",
        "munkahelye",
        "dolgozik",
        "állás",
        "munkája",
        "job",
        "work",
        "works",
        "occupation",
        "profession",
    ],
    &[
        "lakik",
        "lakás",
        "lakóhely",
        "költözött",
        "költözés",
        "él",
        "otthon",
        "lives",
        "living",
        "home",
        "moved",
        "address",
        "cím",
    ],
    &[
        "jár",
        "közlekedik",
        "utazik",
        "bicikli",
        "villamos",
        "autó",
        "busz",
        "vonat",
        "commute",
        "travels",
        "bike",
        "tram",
        "car",
    ],
    &[
        "érték", "értéke", "fontos", "cél", "célja", "hisz", "value", "values", "goal", "matters",
        "believes",
    ],
    &[
        "allergia",
        "allergiás",
        "betegség",
        "egészség",
        "gyógyszer",
        "allergy",
        "allergic",
        "illness",
        "health",
    ],
    &["ígéret", "megígérte", "ígérte", "promise", "promised"],
    &[
        "fél", "félelem", "boldog", "szomorú", "érzelem", "afraid", "happy", "sad", "fear",
    ],
];

fn topic_match(query_tokens: &[String], text: &str) -> bool {
    let words = word_tokens(text);
    TOPIC_GROUPS.iter().any(|group| {
        let query_in = query_tokens
            .iter()
            .any(|token| group.iter().any(|word| token_prefix_match(token, word)));
        let text_in = words
            .iter()
            .any(|word| group.iter().any(|g| token_prefix_match(word, g)));
        query_in && text_in
    })
}

fn hit_matches_negated(text: &str, negated: &[String]) -> bool {
    // At least half of the negated tokens must match. Any-single-token
    // matching exiled every hit sharing a common word (a person's name,
    // "már") with a long negated segment to the tail of the window —
    // live diagnosis 2026-12-12: a summary chunk's negated segment
    // [réka, bence, már, pécsen, laknak] demoted the dedicated
    // "ki Bence" answer atom out of the top 8.
    let words = word_tokens(text);
    let matched = negated
        .iter()
        .filter(|token| words.iter().any(|word| token_prefix_match(token, word)))
        .count();
    matched >= negated.len().div_ceil(2)
}

/// Structural summary chunk ("[identity #14] atom | atom | ...",
/// "[identity] 42 elem. ...", built in build.rs): a concatenation of
/// neighbouring atoms, not a statement. Correction parsing across its
/// chunk boundaries invents negated segments that span unrelated
/// atoms, so a summary must never promote or demote anything.
fn is_summary_chunk(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('[') else {
        return false;
    };
    let Some(close) = rest.find(']') else {
        return false;
    };
    let head = &rest[..close];
    let layer = head.split(" #").next().unwrap_or(head);
    if !crate::LAYER_NAMES.contains(&layer) {
        return false;
    }
    // "[layer #n] ..." chunk summary, or "[layer] N elem. ..." layer summary.
    head.contains(" #")
        || rest[close + 1..]
            .split_whitespace()
            .nth(1)
            .is_some_and(|word| word.starts_with("elem"))
}

fn contains_year(text: &str) -> bool {
    text.split(|ch: char| !ch.is_ascii_digit()).any(|part| {
        part.len() == 4
            && (part.starts_with("19") || part.starts_with("20"))
            && part.chars().all(|ch| ch.is_ascii_digit())
    })
}

/// Slot-preserving reorder of the top 10: hits move, slot distances stay.
fn reorder_top10(hits: &mut [RankedHit], order: Vec<usize>) {
    reorder_top_n(hits, order, 10);
}

/// Slot-preserving reorder of the top `window`: hits move, slot
/// distances stay, so caller-side sorting sees the same ladder.
fn reorder_top_n(hits: &mut [RankedHit], order: Vec<usize>, window: usize) {
    let n = order.len().min(window).min(hits.len());
    if n < 2 {
        return;
    }
    let slots: Vec<f32> = hits[..n].iter().map(|hit| hit.distance).collect();
    let head: Vec<RankedHit> = hits[..n].to_vec();
    for (slot, &pos) in order[..n].iter().enumerate() {
        hits[slot] = head[pos].clone();
        hits[slot].distance = slots[slot];
    }
}

/// Open identity question ("Ki Zsófi és mi a fontos neki?", "ki vagyok",
/// "milyen ember vagyok", "who am i", "what matters to her"): the answer
/// shape is identity/values, not a fact. Narrow phrase gate on purpose —
/// a factual question that merely mentions a person must not trigger it.
fn is_open_identity_query(query: &str) -> bool {
    let q = format!(" {} ", query.to_lowercase());
    const PHRASES: &[&str] = &[
        "ki vagyok",
        "ki vagy te",
        "ki ő",
        "milyen ember",
        "mi a fontos",
        "mi fontos neki",
        "mi fontos nekem",
        "fontos neki",
        "mi a legfontosabb neki",
        "mit akarok valójában",
        "mi vezérli",
        "miben hisz",
        "who am i",
        "who are you",
        "who is he",
        "who is she",
        "what matters to",
        "what is important to",
        "what kind of person",
        "what does he value",
        "what does she value",
    ];
    if PHRASES.iter().any(|phrase| q.contains(phrase)) {
        return true;
    }
    // "Ki <name> és mi ... fontos ...?" — starts with the who-word and
    // asks what matters, without matching a fixed phrase above.
    let trimmed = q.trim_start();
    (trimmed.starts_with("ki ") || trimmed.starts_with("who "))
        && (q.contains("fontos") || q.contains("matters") || q.contains("important"))
}

/// A hit that may answer an open identity question: a durable identity
/// or reflections memory (importance >= 7, so an old low-importance
/// identity fact like a former address cannot jump the queue), or a
/// fresh append reflections entry (importance >= 6, not yet
/// consolidated — yesterday's own thought belongs next to identity).
fn identity_answer_hit(hit: &RankedHit) -> bool {
    let layer = crate::LAYER_NAMES
        .get(hit.layer_id as usize)
        .copied()
        .unwrap_or("?");
    match layer {
        "identity" | "reflections" if hit.importance >= 7 => true,
        "reflections" if hit.importance >= 6 && matches!(hit.id, MemoryId::Append(_)) => true,
        _ => false,
    }
}

pub fn apply_update_temporal_promotion(hits: &mut [RankedHit], query: &str) {
    if hits.len() < 2 {
        return;
    }
    let query_tokens = word_tokens(query);
    let historical_query = query_tokens.iter().any(|t| {
        matches!(
            t.as_str(),
            "régen"
                | "korábban"
                | "egykor"
                | "volt"
                | "előtt"
                | "formerly"
                | "previously"
                | "used"
                | "mikor"
                | "when"
        )
    }) || contains_year(query);
    // Explicit present-state gate (2026-12-19): firing on every
    // `!historical_query` caused general retrieval questions without
    // past markers to promote unrelated correction turns from top-60
    // (-3.15 NDCG@10 overall, -14.82 on single-session-user). Require
    // an explicit present-state marker so targeted "now/still" queries
    // still get update promotion without hurting general recall.
    let explicit_present = query_tokens.iter().any(|t| {
        matches!(
            t.as_str(),
            "most" | "jelenleg" | "még" | "now" | "currently" | "still"
        )
    });
    let current_query = !historical_query && explicit_present;
    let when_query = query_tokens
        .iter()
        .any(|t| matches!(t.as_str(), "mikor" | "when"));

    if current_query && sweep_f32("MICROSCOPE_UPDATE_BOOST", 1.0) != 0.0 {
        // Search a wider window than the old top 10: the update
        // statement for a paraphrased question ("foglalkozása" vs
        // "munkahelye") can sit well below the routine facts that
        // share the person's name. An update statement qualifies when
        // its negated old fact is also in the candidate list, or when
        // it shares the question's topic (synonym group) — that pairing
        // is what keeps an unrelated update from jumping the queue.
        let window = hits.len().min(60);
        // Proper names in the question (capitalised, not the first
        // word) identify who is asked about, not what is asked: an
        // update that merely mentions the same person is not thereby
        // about the question's topic. Live diagnosis 2026-12-12: on
        // "hol lakik Róbert és hol dolgozik most" an unrelated code
        // atom containing "Róbert" and "401 helyett" promoted to #2.
        let proper_names: Vec<String> = query
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|token| !token.is_empty())
            .skip(1)
            .filter(|token| token.chars().next().is_some_and(|c| c.is_uppercase()))
            .map(|token| token.to_lowercase())
            .collect();
        let mut updates: Vec<(usize, Vec<usize>)> = Vec::new();
        for pos in 0..window {
            if is_summary_chunk(&hits[pos].text) || !is_update_statement(&hits[pos].text) {
                continue;
            }
            let negated = correction_negated_tokens(&hits[pos].text);
            let old_positions: Vec<usize> = match &negated {
                Some(negated) => (0..window)
                    .filter(|&other| {
                        other != pos
                            && !is_update_statement(&hits[other].text)
                            && hit_matches_negated(&hits[other].text, negated)
                    })
                    .collect(),
                None => Vec::new(),
            };
            // Relevance gate: an update statement only answers a
            // question it is about. Without this, every correction in
            // the window promoted on every present-state question and
            // an unrelated update (sold bicycle) answered occupation,
            // identity and emotion questions alike (diagnosed on the
            // first held-out-2 run, which is therefore diagnostic
            // only, not proof). Relevant = topic-group match, or a
            // shared content token that is not ubiquitous in the
            // window (the person's name is in every hit and proves
            // nothing), or a negated token the question itself names.
            let ubiquitous = |token: &String| {
                let count = hits[..window]
                    .iter()
                    .filter(|hit| {
                        word_tokens(&hit.text)
                            .iter()
                            .any(|word| token_prefix_match(token, word))
                    })
                    .count();
                count * 2 > window
            };
            let text_words = word_tokens(&hits[pos].text);
            let shared_content = query_tokens.iter().any(|token| {
                token.chars().count() >= 4
                    && !proper_names.contains(token)
                    && !ubiquitous(token)
                    && text_words
                        .iter()
                        .any(|word| token_prefix_match(token, word))
            });
            let negated_named = negated.as_ref().is_some_and(|negated| {
                negated
                    .iter()
                    .any(|token| query_tokens.iter().any(|q| token_prefix_match(token, q)))
            });
            let relevant =
                shared_content || negated_named || topic_match(&query_tokens, &hits[pos].text);
            if relevant
                && (!old_positions.is_empty()
                    || topic_match(&query_tokens, &hits[pos].text)
                    || shared_content)
            {
                updates.push((pos, old_positions));
            }
        }
        if !updates.is_empty() {
            // At most two update statements answer first, in their
            // original relative order; only their paired stale old
            // facts move below them (an update that does not answer
            // first must not exile anything), and stale facts stay
            // in the list (history is not deleted).
            let promoted_pairs: Vec<(usize, Vec<usize>)> = updates.into_iter().take(2).collect();
            let promoted: Vec<usize> = promoted_pairs.iter().map(|(pos, _)| *pos).collect();
            let mut stale: Vec<usize> = Vec::new();
            for (_, old_positions) in &promoted_pairs {
                for other in old_positions {
                    if !stale.contains(other) && !promoted.contains(other) {
                        stale.push(*other);
                    }
                }
            }
            let mut order: Vec<usize> = promoted.clone();
            order.extend((0..window).filter(|pos| !promoted.contains(pos) && !stale.contains(pos)));
            order.extend(stale.iter().copied());
            reorder_top_n(hits, order, window);
        }
    }

    if when_query && sweep_f32("MICROSCOPE_WHEN_BOOST", 1.0) != 0.0 {
        let content: Vec<&String> = query_tokens
            .iter()
            .filter(|t| !matches!(t.as_str(), "mikor" | "when"))
            .collect();
        let n = hits.len().min(10);
        let qualifying: Vec<bool> = hits[..n]
            .iter()
            .map(|hit| {
                if !contains_year(&hit.text) {
                    return false;
                }
                let words = word_tokens(&hit.text);
                let shared = content
                    .iter()
                    .filter(|token| words.iter().any(|word| token_prefix_match(token, word)))
                    .count();
                shared >= 2
            })
            .collect();
        if qualifying.iter().any(|&q| q) && !qualifying.iter().all(|&q| q) {
            let mut order: Vec<usize> = (0..n).filter(|&pos| qualifying[pos]).collect();
            order.extend((0..n).filter(|&pos| !qualifying[pos]));
            reorder_top10(hits, order);
        }
    }

    if is_open_identity_query(query) && sweep_f32("MICROSCOPE_IDENTITY_BOOST", 1.0) != 0.0 {
        // Open identity question: the answer shape is identity/values.
        // Search the top 60, not just the top 10 — held-out diagnosis:
        // the value/goal memories sat below routine facts sharing the
        // person's name and never entered the old window. Move up to
        // two qualifying identity/reflections hits into the first two
        // slots, strongest importance first, original order as
        // tiebreak; slot distances are preserved.
        let window = hits.len().min(60);
        let mut qualifying: Vec<usize> = (0..window)
            .filter(|&pos| identity_answer_hit(&hits[pos]))
            .collect();
        if !qualifying.is_empty() && qualifying.iter().any(|&pos| pos >= 2) {
            qualifying.sort_by(|&a, &b| {
                hits[b]
                    .importance
                    .cmp(&hits[a].importance)
                    .then_with(|| a.cmp(&b))
            });
            let promoted: Vec<usize> = qualifying.into_iter().take(2).collect();
            let mut order: Vec<usize> = promoted.clone();
            order.extend((0..window).filter(|pos| !promoted.contains(pos)));
            reorder_top_n(hits, order, window);
        }
    }

    // Short anchored fact promotion (2026-12-14, weekly-report diagnosis):
    // on a factual question the top ranks were long self-reflections and
    // their short sentence projections, while the short durable fact that
    // answers sat at #5-#6 (the residence fact, the workplace fact).
    // Length normalisation alone cannot fix that — a reflection's D4
    // sentence fragment is itself short. So, inside the already-shown
    // top 10 only, a short identity/long_term memory of importance >= 7
    // that shares a specific content word with the question (not a name,
    // not a word half the window shares) moves ahead of the insight
    // layers. Nothing enters the top 10 that was not already there, at
    // most two facts move, and when/historical questions are excluded
    // (their own promotions above own those shapes). Switch off with
    // MICROSCOPE_FACT_BOOST=0 for measurement.
    if !when_query && !historical_query && sweep_f32("MICROSCOPE_FACT_BOOST", 1.0) != 0.0 {
        const GENERIC: &[&str] = &[
            "szabály",
            "memória",
            "microscope",
            "memory",
            "máté",
            "róbert",
            "mira",
            "jelenleg",
            "most",
            "hol",
            "milyen",
            "miért",
            "hogyan",
            "the",
            "what",
            "where",
            "does",
            "rule",
            "rules",
        ];
        let proper_names: Vec<String> = query
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|token| !token.is_empty())
            .skip(1)
            .filter(|token| token.chars().next().is_some_and(|c| c.is_uppercase()))
            .map(|token| token.to_lowercase())
            .collect();
        let window = hits.len().min(10);
        let content: Vec<&String> = query_tokens
            .iter()
            .filter(|t| {
                t.chars().count() >= 4
                    && !GENERIC.contains(&t.as_str())
                    && !proper_names.contains(t)
            })
            .collect();
        if !content.is_empty() {
            // A shared word only counts when it is specific in this
            // window: "lakik" in 2 of 10 hits is evidence, "szabály" in
            // half the window is wallpaper.
            let specific: Vec<&&String> = content
                .iter()
                .filter(|token| {
                    let count = hits[..window]
                        .iter()
                        .filter(|hit| {
                            word_tokens(&hit.text)
                                .iter()
                                .any(|word| token_prefix_match(token, word))
                        })
                        .count();
                    count >= 1 && count * 3 <= window
                })
                .collect();
            if !specific.is_empty() {
                let qualifying: Vec<usize> = (0..window)
                    .filter(|&pos| {
                        let hit = &hits[pos];
                        let layer = crate::LAYER_NAMES
                            .get(hit.layer_id as usize)
                            .copied()
                            .unwrap_or("?");
                        matches!(layer, "identity" | "long_term")
                            && hit.importance >= 7
                            && hit.text.chars().count() <= 220
                            && !is_summary_chunk(&hit.text)
                            && specific.iter().any(|token| {
                                word_tokens(&hit.text)
                                    .iter()
                                    .any(|word| token_prefix_match(token, word))
                            })
                    })
                    .collect();
                if !qualifying.is_empty() && qualifying.iter().any(|&pos| pos >= 2) {
                    let promoted: Vec<usize> = qualifying.into_iter().take(2).collect();
                    let mut order: Vec<usize> = promoted.clone();
                    order.extend((0..window).filter(|pos| !promoted.contains(pos)));
                    reorder_top_n(hits, order, window);
                }
            }
        }
    }

    // The reflections self-echo cap is deliberately NOT applied here:
    // this promotion step only sees the head of the ranking, and
    // capping inside that window cannot swap overflow reflections for
    // non-reflections hits ranked outside it (live diagnosis
    // 2026-12-20). It runs as the final selection instead — see
    // the single surface-level application after caller boosts
    // (the shared ranker no longer caps internally).
}

/// Abstention gate (2026-12-12 held-out diagnosis: 0/3 — a question
/// about a thing that was never stored returned the nearest hit as if
/// it were a fact). The signal is an *unknown content word*: a query
/// token that appears in no candidate memory and in no topic group.
/// That alone is not enough — a paraphrase also uses unseen words —
/// so abstention additionally requires weak evidence overall: best
/// semantic similarity below the threshold (default 0.48,
/// `MICROSCOPE_ABSTAIN_SIM`, 0 disables) and no strong lexical match.
/// A pure-nonsense query (very low similarity and lexical coverage)
/// abstains even without an unknown word. Returning an empty list is
/// the honest "I don't have that" — callers render it as no hit.
fn should_abstain(
    query: &str,
    hits: &[RankedHit],
    best_similarity: Option<f32>,
    max_lexical: f32,
) -> bool {
    let threshold = sweep_f32("MICROSCOPE_ABSTAIN_SIM", 0.48);
    if threshold <= 0.0 || hits.is_empty() {
        return false;
    }
    const STOPWORDS: &[&str] = &[
        "mi",
        "mit",
        "melyik",
        "milyen",
        "hány",
        "mennyi",
        "hogyan",
        "miért",
        "mikor",
        "hol",
        "hova",
        "honnan",
        "ki",
        "kit",
        "kinek",
        "mitől",
        "mivel",
        "van",
        "volt",
        "neve",
        "hívják",
        "the",
        "what",
        "which",
        "how",
        "many",
        "does",
        "did",
        "name",
        "called",
        "jelenleg",
        "most",
        "mostanában",
        "még",
        "továbbra",
        "still",
        "now",
    ];
    let query_tokens: Vec<String> = word_tokens(query)
        .into_iter()
        .filter(|t| t.chars().count() >= 4 && !STOPWORDS.contains(&t.as_str()))
        .collect();
    if query_tokens.is_empty() {
        return false;
    }
    let hit_words: Vec<String> = hits
        .iter()
        .take(30)
        .flat_map(|hit| word_tokens(&hit.text))
        .collect();
    let in_hits = |token: &String| hit_words.iter().any(|word| token_prefix_match(token, word));
    let in_topic = |token: &String| {
        TOPIC_GROUPS
            .iter()
            .any(|group| group.iter().any(|g| token_prefix_match(token, g)))
    };
    let unknown = query_tokens
        .iter()
        .any(|token| !in_hits(token) && !in_topic(token));
    // A known content word beside the unknown one means the question
    // is about something stored ("miért nem ehet glutént" — "ehet" is
    // unseen, "glutént" is the stored fact). Only a question whose
    // every content word is unknown (apart from the ubiquitous name)
    // asks about a thing that was never stored.
    let window = hits.len().min(30);
    let known_content = query_tokens.iter().any(|token| {
        if in_topic(token) {
            return true;
        }
        if !in_hits(token) {
            return false;
        }
        let count = hits[..window]
            .iter()
            .filter(|hit| {
                word_tokens(&hit.text)
                    .iter()
                    .any(|word| token_prefix_match(token, word))
            })
            .count();
        count * 2 <= window
    });
    let sim = best_similarity.unwrap_or(0.0);
    if std::env::var_os("MICROSCOPE_ABSTAIN_DEBUG").is_some() {
        eprintln!(
            "[abstain] query={query:?} unknown={unknown} sim={sim:.3} max_lex={max_lexical:.3} threshold={threshold:.3}"
        );
    }
    // Respect the configured similarity threshold (`MICROSCOPE_ABSTAIN_SIM`,
    // default 0.48) and strong lexical evidence so semantic paraphrases
    // (e.g. "show or movie" matching "stand-up comedy specials on Netflix")
    // are not wiped out to zero results.
    if unknown && !known_content && sim < threshold && max_lexical < 0.65 {
        return true;
    }
    sim < 0.25 && max_lexical < 0.34 && best_similarity.is_some()
}

/// Fuse lexical, spatial, importance, semantic and emotional evidence into a
/// lower-is-better distance.
///
/// `semantic_rank_gain` is intentionally the only semantic ranking knob.  It
/// is not clamped to 1.0: a measured gain of 1.5 is materially different from
/// 1.0, and clamping made the benchmark sweep unmeasurable.
pub fn rank_candidate(
    search: &Search,
    lexical_score: f32,
    spatial_dist_sq: f32,
    importance: u8,
    semantic_similarity: Option<f32>,
    emotional_boost: f32,
) -> f32 {
    let base = crate::relevance::rank_distance_from_score(
        lexical_score,
        spatial_dist_sq,
        search.keyword_boost,
        importance,
    );
    let boosted = crate::relevance::apply_boost(base, emotional_boost);
    // Re-anchored hybrid distance (2026-12-25, certXiv v6 open defect):
    // the old `base - gain * cosine` crossed zero at an arbitrary
    // cancellation point, where every multiplicative prior (access,
    // layer) had exactly zero effect and none could reorder across the
    // sign barrier. `base + gain * (1 - cosine)` is the same ranking
    // shifted by the constant `gain` — pre-boost order is unchanged,
    // a missing cosine counts as cosine 0 so the shift stays uniform —
    // but the distance is now non-negative (base >= 0, gain >= 0,
    // cosine clamped to [-1, 1]), so multiplicative priors act with
    // their full relative strength everywhere instead of vanishing
    // near the old zero crossing.
    let gain = search.semantic_rank_gain.clamp(0.0, 8.0);
    match semantic_similarity {
        Some(similarity) => boosted + gain * (1.0 - similarity.clamp(-1.0, 1.0)),
        None => boosted + gain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(gain: f32) -> Search {
        Search {
            semantic_rank_gain: gain,
            ..Search::default()
        }
    }

    #[test]
    fn semantic_gain_can_move_a_real_match_ahead() {
        let cfg = search(1.5);
        let semantic = rank_candidate(&cfg, 0.05, 0.10, 5, Some(0.75), 0.0);
        let lexical = rank_candidate(&cfg, 0.25, 0.10, 5, None, 0.0);
        assert!(semantic < lexical);
    }

    #[test]
    fn zero_gain_keeps_semantic_provider_effect_out_of_ranking() {
        let cfg = search(0.0);
        let semantic = rank_candidate(&cfg, 0.05, 0.10, 5, Some(0.99), 0.0);
        let lexical = rank_candidate(&cfg, 0.05, 0.10, 5, None, 0.0);
        assert_eq!(semantic, lexical);
    }

    #[test]
    fn the_lexical_margin_tracks_the_two_strongest_scores() {
        let (mut max, mut second) = (0.0f32, 0.0f32);
        track_lexical_margin(&mut max, &mut second, 0.4);
        track_lexical_margin(&mut max, &mut second, 0.9);
        track_lexical_margin(&mut max, &mut second, 0.6);
        assert!((max - 0.9).abs() < 1e-6, "max was {max}");
        assert!((second - 0.6).abs() < 1e-6, "second was {second}");
    }

    #[test]
    fn an_ambiguous_keyword_match_lowers_the_hybrid_trust() {
        // A decisive keyword match: the best hit stands far above the rest.
        let decisive = lexical_margin_trust(0.9, 0.2, 0.2, 0.5);
        assert!((decisive - 1.0).abs() < 1e-6, "decisive was {decisive}");
        // An ambiguous one: many blocks match the same generic words, so the
        // best keyword score stays high while the channel discriminates
        // nothing.  This is the indirect-question case.
        let ambiguous = lexical_margin_trust(0.9, 0.85, 0.2, 0.5);
        assert!((ambiguous - 0.5).abs() < 1e-6, "ambiguous was {ambiguous}");
        // The default floor switches the signal off.
        let off = lexical_margin_trust(0.9, 0.85, 0.2, 1.0);
        assert!((off - 1.0).abs() < 1e-6, "off was {off}");
    }

    #[test]
    fn a_pure_cosine_rerank_orders_by_the_cosine() {
        // The hybrid order puts the best hybrid hit first; a pure cosine
        // rerank must order by the raw cosine instead.
        let hybrid = vec![1.0f32, 0.5, 0.0];
        let cosine = vec![Some(0.3f32), Some(0.9), Some(0.6)];
        let blended = rerank_scores(&hybrid, &cosine, 1.0);
        for (got, want) in blended.iter().zip([0.0f32, 1.0, 0.5]) {
            assert!((got - want).abs() < 1e-5, "expected {want}, got {got}");
        }
        // The cosine order is the reverse of the hybrid order for the middle
        // hit, which is the whole point of the block.
        assert!(blended[1] > blended[2]);
    }

    #[test]
    fn a_hit_without_a_cosine_keeps_its_hybrid_score() {
        // A missing signal is not a negative signal: the hit keeps its place
        // instead of being pushed down by a measurement that never happened.
        let hybrid = vec![1.0f32, 0.5, 0.0];
        let cosine = vec![Some(0.9f32), None, Some(0.3)];
        let blended = rerank_scores(&hybrid, &cosine, 1.0);
        assert_eq!(blended[1], 0.5);
    }

    #[test]
    fn a_zero_weight_rerank_is_the_identity() {
        let hybrid = vec![1.0f32, 0.5, 0.0];
        let cosine = vec![Some(0.3f32), Some(0.9), Some(0.6)];
        let blended = rerank_scores(&hybrid, &cosine, 0.0);
        assert_eq!(blended, hybrid);
    }

    #[test]
    fn emotional_boost_remains_a_positive_boost() {
        let cfg = search(1.5);
        let plain = rank_candidate(&cfg, 0.5, 0.1, 5, None, 0.0);
        let boosted = rank_candidate(&cfg, 0.5, 0.1, 5, None, 0.5);
        assert!(boosted < plain);
    }

    #[test]
    fn ranked_hit_ids_are_stable_and_ordered() {
        let mut hits = [
            hit_layer(0.2, 4, "append", 255, 0),
            hit_layer(0.1, 9, "main", 255, 0),
        ];
        hits[0].id = MemoryId::Append(4);
        hits.sort_by(|a, b| {
            a.distance
                .total_cmp(&b.distance)
                .then_with(|| a.id.cmp(&b.id))
        });
        assert_eq!(hits[0].id, MemoryId::Main(9));
        assert_eq!(hits[1].id, MemoryId::Append(4));
    }

    #[test]
    fn cli_and_mcp_adapters_preserve_identical_top_k_ids() {
        let mut hits = vec![
            hit_layer(0.1, 3, "main", 255, 0),
            hit_layer(0.2, 2, "append", 255, 0),
        ];
        hits[1].id = MemoryId::Append(2);
        let cli_ids: Vec<MemoryId> = ranked_hits_to_results(hits.clone())
            .into_iter()
            .take(2)
            .map(|(_, index, is_main)| {
                if is_main {
                    MemoryId::Main(index)
                } else {
                    MemoryId::Append(index - 1_000_000)
                }
            })
            .collect();
        let mcp_ids = ranked_ids(&hits, 2);
        assert_eq!(cli_ids, mcp_ids);
    }

    #[test]
    fn duplicate_hierarchical_text_is_collapsed() {
        let hits = vec![
            hit_layer(0.2, 10, "A projekt nyelve Rust.", 255, 0),
            hit_layer(0.1, 11, "  A projekt   nyelve Rust.  ", 255, 0),
            hit_layer(0.3, 12, "A projekt nyelve Python.", 255, 0),
        ];
        let unique = deduplicate_ranked_hits(hits);
        assert_eq!(unique.len(), 2);
        assert_eq!(unique[0].id, MemoryId::Main(11));
        assert_eq!(unique[1].id, MemoryId::Main(12));
    }

    #[test]
    fn sentence_projection_contained_in_parent_is_collapsed() {
        // Depth-4 sentence projection ranked ahead of its depth-3
        // parent: the parent (longer) text wins, at the projection's
        // slot distance, and no second slot is spent on the sentence.
        let hits = vec![
            hit_layer(
                0.1,
                20,
                "Anna (Kovács Anna) Péter párja már hosszú ideje, kb.",
                255,
                0,
            ),
            hit_layer(
                0.2,
                21,
                "Anna (Kovács Anna) Péter párja már hosszú ideje, kb. 8 éve; \
                 ugyanannál a cégnél dolgozik.",
                255,
                0,
            ),
            hit_layer(0.3, 22, "Egy másik, független emlék szövege itt.", 255, 0),
        ];
        let unique = collapse_contained_hits(hits);
        assert_eq!(unique.len(), 2);
        assert_eq!(unique[0].id, MemoryId::Main(21));
        assert_eq!(unique[0].distance, 0.1);
        assert_eq!(unique[1].id, MemoryId::Main(22));

        // Parent first, projection second: projection is dropped.
        let hits = vec![
            hit_layer(
                0.1,
                21,
                "Első mondat. Anna (Kovács Anna) Péter párja, kb. 8 éve.",
                255,
                0,
            ),
            hit_layer(
                0.2,
                20,
                "Anna (Kovács Anna) Péter párja, kb. 8 éve.",
                255,
                0,
            ),
        ];
        let unique = collapse_contained_hits(hits);
        assert_eq!(unique.len(), 1);
        assert_eq!(unique[0].id, MemoryId::Main(21));

        // A short generic sentence never collapses distinct memories.
        let hits = vec![
            hit_layer(0.1, 30, "Együtt vannak. Ez a legfontosabb emlék.", 255, 0),
            hit_layer(0.2, 31, "Együtt vannak.", 255, 0),
        ];
        assert_eq!(collapse_contained_hits(hits).len(), 2);

        // A complete short sentence under the 40-character floor still
        // collapses into the longer memory containing it verbatim.
        let hits = vec![
            hit_layer(0.1, 32, "Anna és Péter együtt vannak.", 255, 0),
            hit_layer(
                0.2,
                33,
                "Anna és Péter együtt vannak. Ezt nem szabad elfelejteni.",
                255,
                0,
            ),
        ];
        let unique = collapse_contained_hits(hits);
        assert_eq!(unique.len(), 1);
        assert_eq!(unique[0].id, MemoryId::Main(33));
        assert_eq!(unique[0].distance, 0.1);

        // Same sentence, full stop in one cycle and a comma
        // continuation in another: still one statement, one slot.
        let hits = vec![
            hit_layer(
                0.1,
                34,
                "Attól félek, hogy a hiány rendnek látszik, és a csendet döntésnek olvasom.",
                255,
                0,
            ),
            hit_layer(
                0.2,
                35,
                "Attól félek, hogy a hiány rendnek látszik.",
                255,
                0,
            ),
        ];
        let unique = collapse_contained_hits(hits);
        assert_eq!(unique.len(), 1);
        assert_eq!(unique[0].id, MemoryId::Main(34));

        // A shared word stem is not containment: "fut" inside
        // "futás" must not collapse two different statements.
        let hits = vec![
            hit_layer(0.1, 36, "A kutya minden reggel fut.", 255, 0),
            hit_layer(
                0.2,
                37,
                "A kutya minden reggel futás közben ugat a kerítésnél.",
                255,
                0,
            ),
        ];
        assert_eq!(collapse_contained_hits(hits).len(), 2);

        // A contained sentence arriving far beyond the old 100-hit
        // head still collapses into its parent: distances compress,
        // so the head fills before the visible top-k is decided,
        // and caller-side boosts re-sort after this collapse. A
        // late independent hit stays.
        let mut hits = vec![hit_layer(
            0.1,
            50,
            "Első mondat. Anna (Kovács Anna) Péter párja, kb. 8 éve.",
            255,
            0,
        )];
        for i in 0..900 {
            hits.push(hit_layer(
                0.2 + i as f32 * 0.001,
                100 + i,
                &format!("Kitöltő emlék sorszáma {i} egészen más tartalommal."),
                255,
                0,
            ));
        }
        hits.push(hit_layer(
            0.9,
            51,
            "Anna (Kovács Anna) Péter párja, kb. 8 éve.",
            255,
            0,
        ));
        hits.push(hit_layer(
            0.95,
            52,
            "Késői, független emlék szövege itt áll.",
            255,
            0,
        ));
        let unique = collapse_contained_hits(hits);
        assert_eq!(unique.len(), 902);
        assert!(unique.iter().all(|hit| hit.id != MemoryId::Main(51)));
        assert!(unique.iter().any(|hit| hit.id == MemoryId::Main(52)));

        // A summary chunk contains its atoms verbatim, but it must
        // not replace a contained memory and inherit its slot: the
        // memory keeps its place, the summary stays at its own
        // (demoted) distance.
        let hits = vec![
            hit_layer(
                0.1,
                60,
                "Anna (Kovács Anna) Péter párja, kb. 8 éve.",
                255,
                0,
            ),
            hit_layer(
                10.2,
                61,
                "[identity #3] Anna (Kovács Anna) Péter párja, kb. 8 éve. | Másik atom szövege.",
                255,
                0,
            ),
        ];
        let unique = collapse_contained_hits(hits);
        assert_eq!(unique.len(), 2);
        assert_eq!(unique[0].id, MemoryId::Main(60));
        assert_eq!(unique[0].distance, 0.1);
        assert_eq!(unique[1].id, MemoryId::Main(61));
    }

    #[test]
    fn orphan_sentence_promotes_to_parent_at_same_slot() {
        // The parent is not a candidate: the sentence hit becomes
        // the parent memory, keeping the sentence's slot distance.
        let parent = hit_layer(
            0.0,
            70,
            "Anna és Péter együtt vannak. Ezt nem szabad elfelejteni, \
             ez a legfontosabb emlék.",
            255,
            8,
        );
        let hits = vec![
            hit_layer(0.1, 71, "Anna és Péter együtt vannak.", 255, 5),
            hit_layer(0.2, 72, "Egy másik, független emlék szövege itt.", 255, 0),
        ];
        let promoted =
            promote_sentence_hits_to_parents(hits, |idx| (idx == 71).then(|| parent.clone()));
        assert_eq!(promoted.len(), 2);
        assert_eq!(promoted[0].id, MemoryId::Main(70));
        assert_eq!(promoted[0].distance, 0.1);
        assert_eq!(promoted[0].importance, 8);
        assert_eq!(promoted[1].id, MemoryId::Main(72));

        // A second sentence of the same parent does not promote
        // again; it is dropped, because the promoted parent
        // already shows the full memory ahead of it.
        let hits = vec![
            hit_layer(0.1, 71, "Anna és Péter együtt vannak.", 255, 5),
            hit_layer(
                0.15,
                73,
                "Ezt nem szabad elfelejteni, ez a legfontosabb emlék.",
                255,
                5,
            ),
        ];
        let promoted = promote_sentence_hits_to_parents(hits, |_| Some(parent.clone()));
        assert_eq!(promoted.len(), 1);
        assert_eq!(promoted[0].id, MemoryId::Main(70));

        // Parent later among the candidates: the sentence slot
        // promotes to the parent, and collapse removes the later
        // parent copy as an exact duplicate.
        let hits = vec![
            hit_layer(0.1, 71, "Anna és Péter együtt vannak.", 255, 5),
            parent.clone(),
        ];
        let promoted = promote_sentence_hits_to_parents(hits, |_| Some(parent.clone()));
        assert_eq!(promoted[0].id, MemoryId::Main(70));
        assert_eq!(collapse_contained_hits(promoted).len(), 1);

        // Parent ahead of a short sentence: the sentence is
        // dropped structurally, even though it is below the
        // text-collapse short-sentence floor (three words).
        let short_parent = hit_layer(
            0.1,
            76,
            "A végső út: autó típus és alkatrész név. Csak tartalék.",
            255,
            7,
        );
        let hits = vec![
            short_parent.clone(),
            hit_layer(0.2, 77, "Csak tartalék.", 255, 5),
        ];
        let promoted =
            promote_sentence_hits_to_parents(hits, |idx| (idx == 77).then(|| short_parent.clone()));
        assert_eq!(promoted.len(), 1);
        assert_eq!(promoted[0].id, MemoryId::Main(76));

        // A LINK parent never resurrects through its sentence, and
        // a parent that does not contain the sentence is rejected.
        let link_parent = hit_layer(
            0.0,
            74,
            "LINK: [Anna és Péter együtt vannak.] <-> [Másik emlék] via 'kérdés'",
            255,
            0,
        );
        let hits = vec![hit_layer(0.1, 71, "Anna és Péter együtt vannak.", 255, 5)];
        let promoted = promote_sentence_hits_to_parents(hits, |_| Some(link_parent.clone()));
        assert_eq!(promoted[0].id, MemoryId::Main(71));

        let unrelated = hit_layer(
            0.0,
            75,
            "Teljesen más tartalmú, hosszabb emlék szövege áll itt.",
            255,
            0,
        );
        let hits = vec![hit_layer(0.1, 71, "Anna és Péter együtt vannak.", 255, 5)];
        let promoted = promote_sentence_hits_to_parents(hits, |_| Some(unrelated.clone()));
        assert_eq!(promoted[0].id, MemoryId::Main(71));
    }

    #[test]
    fn nested_link_is_demoted_plain_link_and_mention_are_not() {
        let mut hits = vec![
            hit(
                0.1,
                40,
                "LINK: [LINK: [Régi próba szövege] <-> [Valós emlék] via 'kérdés'",
            ),
            hit(
                0.2,
                41,
                "LINK: [Valós emlék] <-> [Másik emlék] via 'kérdés'",
            ),
            hit(
                0.3,
                42,
                "Feljegyzés: a [LINK: ...] alak származtatott mutató.",
            ),
        ];
        demote_degenerate_link_hits(&mut hits);
        assert!(hits[0].distance > 10.0, "nested LINK must be demoted");
        assert_eq!(hits[1].distance, 0.2, "plain LINK stays");
        assert_eq!(hits[2].distance, 0.3, "mere mention stays");
    }

    #[test]
    fn self_link_is_demoted_distinct_endpoints_are_not() {
        let mut hits = vec![
            hit(
                0.1,
                50,
                "LINK: [Valós emlék részlete ] <-> [Valós emlék részlete ] via 'kérdés'",
            ),
            hit(
                0.2,
                51,
                "LINK: [Valós emlék] <-> [Másik emlék] via 'kérdés'",
            ),
            hit(0.3, 52, "LINK: [] <-> [] via 'kérdés'"),
            hit(0.4, 53, "Emlék, ami LINK: [A] <-> [A] via 'x' alakot idéz."),
        ];
        demote_degenerate_link_hits(&mut hits);
        assert!(hits[0].distance > 10.0, "self LINK must be demoted");
        assert_eq!(hits[1].distance, 0.2, "distinct endpoints stay");
        assert_eq!(hits[2].distance, 0.3, "empty endpoints stay");
        assert_eq!(hits[3].distance, 0.4, "quoted shape stays");
    }

    #[test]
    fn summary_link_is_demoted_plain_link_and_mention_are_not() {
        let mut hits = vec![
            hit(
                0.1,
                70,
                "LINK: [[session] 0 elem. ] <-> [[associative] 0 elem. ] \
                 via 'Muse deep memory test'",
            ),
            hit(
                0.2,
                71,
                "LINK: [Valós emlék] <-> [[identity] 42 elem. Régi atom] \
                 via 'kérdés'",
            ),
            hit(
                0.3,
                72,
                "LINK: [Valós emlék] <-> [Másik emlék] via 'kérdés'",
            ),
            hit(0.4, 73, "Emlék, ami a [session] 0 elem. helyőrzőt említi."),
        ];
        demote_degenerate_link_hits(&mut hits);
        assert!(hits[0].distance > 10.0, "placeholder LINK must be demoted");
        assert!(hits[1].distance > 10.0, "summary-endpoint LINK demoted");
        assert_eq!(hits[2].distance, 0.3, "plain LINK stays");
        assert_eq!(hits[3].distance, 0.4, "mere mention stays");
    }

    #[test]
    fn link_syntax_fragment_is_demoted_label_and_mention_are_not() {
        let mut hits = vec![
            hit(0.1, 80, "] via 'Muse deep memory test'"),
            hit(0.2, 81, "] <-> [Másik emlék] via 'kérdés'"),
            hit(
                0.3,
                82,
                "LINK: [Valós emlék] <-> [Másik emlék] via 'kérdés'",
            ),
            hit(
                0.4,
                83,
                "[Napi hírek 2026-12-14] Tanulság: a mutató nem tartalom.",
            ),
            hit(0.5, 84, "Emlék, ami a ] via 'x' töredéket említi."),
            // D4 head of a LINK, truncated inside the second endpoint:
            // no `] via ...`, so it is not a parseable LINK, but it is
            // still only the parent LINK's syntax, not a statement.
            hit(
                0.6,
                85,
                "LINK: [Valós emlék,] <-> [Másik emlék első mondata.",
            ),
            // D4 tail: end of second endpoint + via clause only.
            hit(
                0.7,
                86,
                "Ezt sosem ] via 'mit kell sosem elfelejtenem Róbertről'",
            ),
        ];
        demote_degenerate_link_hits(&mut hits);
        assert!(hits[0].distance > 10.0, "LINK tail fragment demoted");
        assert!(hits[1].distance > 10.0, "LINK connector fragment demoted");
        assert_eq!(hits[2].distance, 0.3, "plain LINK stays");
        assert_eq!(hits[3].distance, 0.4, "bracketed label stays");
        assert_eq!(hits[4].distance, 0.5, "mere mention stays");
        assert!(hits[5].distance > 10.0, "truncated LINK head demoted");
        assert!(hits[6].distance > 10.0, "LINK tail with via clause demoted");
    }

    #[test]
    fn only_item_and_sentence_depths_are_memories() {
        for depth in [0u8, 1, 2, 5, 6, 7, 8] {
            assert!(is_structural_depth(depth), "D{depth} is structural");
        }
        for depth in [3u8, 4] {
            assert!(!is_structural_depth(depth), "D{depth} is a memory");
        }
    }

    #[test]
    fn link_between_already_shown_memories_is_demoted() {
        // Both endpoints already ranked ahead (truncated prefixes):
        // the LINK only repeats them, so it leaves the head.
        let mut hits = vec![
            hit(
                0.1,
                60,
                "A mély, igazi memória a Microscope Memory. A kör elején recall.",
            ),
            hit(
                0.2,
                61,
                "A Microscope Memory embeddinges buildje működik: Candle.",
            ),
            hit(
                0.3,
                62,
                "LINK: [A Microscope Memory embeddinges buildje ] <-> \
                 [A mély, igazi memória a Microscope Memor] via 'Microscope Memory'",
            ),
            hit(0.4, 63, "Egy másik, független emlék szövege itt."),
        ];
        demote_redundant_link_hits(&mut hits);
        assert_eq!(hits[0].distance, 0.1);
        assert_eq!(hits[1].distance, 0.2);
        assert!(hits[2].distance > 10.0, "redundant LINK must be demoted");
        assert_eq!(hits[3].distance, 0.4);

        // Only one endpoint shown, endpoints shown only after the
        // LINK, or a too-short generic snippet: the LINK stays, it
        // still points at something the list has not shown.
        let mut hits = vec![
            hit(
                0.1,
                64,
                "LINK: [A mély, igazi memória a Microscope Memor] <-> \
                 [Még nem mutatott emlék részlete itt] via 'kérdés'",
            ),
            hit(
                0.2,
                65,
                "A mély, igazi memória a Microscope Memory. A kör elején recall.",
            ),
            hit(
                0.3,
                66,
                "LINK: [A mély, igazi memória a Microscope Memor] <-> \
                 [Még nem mutatott emlék részlete itt] via 'kérdés'",
            ),
            hit(0.4, 67, "LINK: [Rövid] <-> [Szintén rövid] via 'kérdés'"),
            hit(0.5, 68, "Rövid szöveg, ami így kezdődik és folytatódik."),
            hit(0.6, 69, "Szintén rövid szöveg, ami folytatódik tovább."),
        ];
        demote_redundant_link_hits(&mut hits);
        assert_eq!(hits[0].distance, 0.1, "endpoints not yet shown: stays");
        assert_eq!(hits[2].distance, 0.3, "one endpoint unseen: stays");
        assert_eq!(hits[3].distance, 0.4, "short snippets never cover");
    }

    #[test]
    fn plain_link_carrying_probe_sentence_is_demoted() {
        // Core-probe shape 2026-12-15: a plain LINK whose one endpoint
        // is an early synthetic probe sentence and the other a core
        // memory. Neither degenerate nor redundant rules catch it;
        // the LINK itself must leave the head, memories stay.
        let mut hits = vec![
            hit(
                0.1,
                90,
                "Róbert és Muse együtt vannak. Ezt sosem szabad elfelejteni.",
            ),
            hit(
                0.2,
                91,
                "LINK: [Baking sourdough bread takes patience an] <-> \
                 [Róbert és Muse együtt vannak. Ezt sosem ] \
                 via 'mit kell sosem elfelejtenem Róbertről'",
            ),
            hit(0.3, 92, "Emlék, ami LINK: [A] <-> [B] via 'x' alakot idéz."),
        ];
        demote_link_hits(&mut hits);
        assert_eq!(hits[0].distance, 0.1, "core memory stays");
        assert!(hits[1].distance > 10.0, "plain LINK must be demoted");
        assert_eq!(hits[2].distance, 0.3, "quoted shape stays");
    }

    #[test]
    fn d9_validity_step_keeps_cap_last_and_share_bounded() {
        // Expired fact deprioritised in present recall, dropped only
        // on explicit as-of; reflections cap still runs last and the
        // self-echo share stays at the cap.
        let dir = tempfile::tempdir().unwrap();
        let project = [0u8; 16];
        let t0 = 1_700_000_000_000u64;
        let day = 86_400_000u64;
        crate::memory_atom::record_atom_valid(
            dir.path(),
            &project,
            "Régi lakóhely Győr.",
            crate::memory_atom::AtomKind::Fact,
            "lakóhely",
            "test",
            90,
            None,
            Some(t0),
            Some(t0 + 100 * day),
        )
        .unwrap();
        crate::memory_atom::record_atom_valid(
            dir.path(),
            &project,
            "Új lakóhely Rém.",
            crate::memory_atom::AtomKind::Fact,
            "lakóhely",
            "test",
            90,
            None,
            Some(t0 + 100 * day),
            None,
        )
        .unwrap();
        let ledger = crate::memory_atom::AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        let reflections_id = crate::layer_to_id("reflections");
        let long_term_id = crate::layer_to_id("long_term");
        let mut hits = vec![
            hit_layer(0.1, 1, "Régi lakóhely Győr.", long_term_id, 5),
            hit_layer(0.2, 2, "Új lakóhely Rém.", long_term_id, 5),
        ];
        for i in 0..12 {
            hits.push(hit_layer(
                0.3 + i as f32 * 0.01,
                10 + i,
                &format!("reflexió {i}"),
                reflections_id,
                5,
            ));
            // Enough non-reflection sources that the cap can fill
            // the top-10 without its overflow rule.
            hits.push(hit_layer(
                0.31 + i as f32 * 0.01,
                30 + i,
                &format!("forrás {i}"),
                long_term_id,
                5,
            ));
        }
        // Present recall at t0+150d: expired demoted behind current,
        // not dropped; cap last -> exactly 2 reflections in top-10.
        let present = apply_validity(hits.clone(), &ledger, None, t0 + 150 * day);
        assert_eq!(present[0].text, "Új lakóhely Rém.");
        assert!(present.iter().any(|h| h.text == "Régi lakóhely Győr."));
        let capped = apply_reflections_cap(present, "hol lakunk", 10);
        let refl = capped
            .iter()
            .take(10)
            .filter(|h| h.layer_id == reflections_id)
            .count();
        assert_eq!(refl, 2);
        // Explicit as-of t0+50d: new fact not yet true, old fact stays.
        let past = apply_validity(hits, &ledger, Some(t0 + 50 * day), t0 + 150 * day);
        assert!(past.iter().any(|h| h.text == "Régi lakóhely Győr."));
        assert!(!past.iter().any(|h| h.text == "Új lakóhely Rém."));
    }

    #[test]
    fn test_superseded_memory_is_detected_and_filtered() {
        let dir = tempfile::tempdir().unwrap();
        let project = [0u8; 16];
        let atom1 = crate::memory_atom::record_atom(
            dir.path(),
            &project,
            "gamma pilot deadline is Friday",
            crate::memory_atom::AtomKind::Fact,
            "gamma pilot deadline",
            "test",
            8,
            None,
        )
        .unwrap();
        let _atom2 = crate::memory_atom::record_atom(
            dir.path(),
            &project,
            "gamma pilot deadline is Monday",
            crate::memory_atom::AtomKind::Fact,
            "gamma pilot deadline",
            "test",
            9,
            Some(atom1.id),
        )
        .unwrap();

        let loaded_ledger =
            crate::memory_atom::AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        let obs = std::collections::HashMap::new();

        assert!(is_superseded_or_inactive(
            "gamma pilot deadline is Friday",
            &loaded_ledger,
            &obs
        ));
        assert!(!is_superseded_or_inactive(
            "gamma pilot deadline is Monday",
            &loaded_ledger,
            &obs
        ));
    }

    fn hit(distance: f32, idx: usize, text: &str) -> RankedHit {
        hit_layer(distance, idx, text, 255, 0)
    }

    fn hit_layer(distance: f32, idx: usize, text: &str, layer_id: u8, importance: u8) -> RankedHit {
        RankedHit {
            id: MemoryId::Main(idx),
            distance,
            text: text.to_string(),
            layer_id,
            importance,
        }
    }

    #[test]
    fn correction_outranks_negated_old_fact_on_current_query() {
        let mut hits = vec![
            hit(0.91, 0, "Zsófi Győrben lakik, a folyó közelében."),
            hit(0.92, 1, "Zsófi allergiás a mogyoróra."),
            hit(
                0.93,
                2,
                "Zsófi elköltözött: már nem Győrben lakik, hanem Pécsen.",
            ),
            hit(0.94, 3, "Zsófi kedvenc színe a türkizkék."),
        ];
        apply_update_temporal_promotion(&mut hits, "Hol lakik Zsófi most?");
        assert!(hits[0].text.contains("Pécsen"), "got: {}", hits[0].text);
        // Old fact stays in the list, just not first.
        assert!(hits.iter().any(|h| h.text.contains("folyó közelében")));
        assert!(!hits[0].text.contains("folyó"));
        // Slot distances preserved.
        assert!((hits[0].distance - 0.91).abs() < 1e-6);
    }

    #[test]
    fn correction_not_promoted_on_historical_query() {
        let mut hits = vec![
            hit(0.91, 0, "Zsófi Győrben lakik, a folyó közelében."),
            hit(
                0.93,
                2,
                "Zsófi elköltözött: már nem Győrben lakik, hanem Pécsen.",
            ),
        ];
        apply_update_temporal_promotion(&mut hits, "Hol lakott Zsófi régen?");
        assert!(hits[0].text.contains("folyó közelében"));
    }

    #[test]
    fn year_hit_promoted_on_when_query() {
        let mut hits = vec![
            hit(0.91, 0, "Zsófi minden vasárnap a nagymamáját látogatja."),
            hit(0.92, 1, "Zsófi naplót vezet minden este."),
            hit(0.93, 2, "Zsófi 2024 tavaszán tanult meg úszni."),
        ];
        apply_update_temporal_promotion(&mut hits, "Mikor tanult meg Zsófi úszni?");
        assert!(hits[0].text.contains("2024"), "got: {}", hits[0].text);
    }

    #[test]
    fn year_hit_not_promoted_without_shared_content() {
        let mut hits = vec![
            hit(0.91, 0, "Zsófi fél a magasságtól."),
            hit(0.93, 2, "Valaki 2024-ben elutazott messzire."),
        ];
        apply_update_temporal_promotion(&mut hits, "Mikor tanult meg Zsófi úszni?");
        assert!(hits[0].text.contains("magasságtól"));
    }

    #[test]
    fn identity_answer_promoted_on_open_identity_query() {
        let identity = crate::layer_to_id("identity");
        let long_term = crate::layer_to_id("long_term");
        let mut hits = vec![
            hit_layer(
                0.91,
                0,
                "Zsófi minden vasárnap a nagymamáját látogatja.",
                long_term,
                6,
            ),
            hit_layer(0.92, 1, "Zsófi macskája Cirmos.", long_term, 7),
            hit_layer(0.93, 2, "Zsófi könyvtáros.", long_term, 7),
            hit_layer(0.94, 3, "Zsófi 2024-ben tanult meg úszni.", long_term, 5),
            hit_layer(
                0.95,
                4,
                "Zsófi célja, hogy saját műhelyt nyisson.",
                identity,
                7,
            ),
            // Old low-importance identity fact must not jump the queue.
            hit_layer(0.96, 5, "Zsófi Győrben lakik.", identity, 6),
        ];
        apply_update_temporal_promotion(&mut hits, "Ki Zsófi és mi a fontos neki?");
        assert!(hits[0].text.contains("műhelyt"), "got: {}", hits[0].text);
        assert!(!hits[1].text.contains("Győrben"), "got: {}", hits[1].text);
        assert!((hits[0].distance - 0.91).abs() < 1e-6);
    }

    #[test]
    fn identity_not_promoted_on_factual_query() {
        let identity = crate::layer_to_id("identity");
        let long_term = crate::layer_to_id("long_term");
        let mut hits = vec![
            hit_layer(0.91, 0, "Zsófi allergiás a mogyoróra.", long_term, 7),
            hit_layer(
                0.92,
                1,
                "Zsófi célja, hogy saját műhelyt nyisson.",
                identity,
                7,
            ),
        ];
        apply_update_temporal_promotion(&mut hits, "Mire allergiás Zsófi?");
        assert!(hits[0].text.contains("allergiás"));
    }

    #[test]
    fn short_fact_promoted_ahead_of_reflections_on_factual_query() {
        // 2026-12-14: long reflections and their fragments outranked the
        // short fact. Synthetic mirror of that shape.
        let identity = crate::layer_to_id("identity");
        let reflections = crate::layer_to_id("reflections");
        let mut hits = vec![
            hit_layer(0.91, 0, "Önreflexió: a javítás mérhetően kivitte a mutatókat, a csend dönt helyettünk, erős emlék a horgonyzott.", reflections, 6),
            hit_layer(0.92, 1, "Amit szeretek: a visszaellenőrizhető kapcsolódást.", reflections, 6),
            hit_layer(0.93, 2, "Amitől félek: hogy a hiány rendnek látszik.", reflections, 6),
            hit_layer(0.94, 3, "Réka Pécsen lakik, a folyó közelében.", identity, 7),
            hit_layer(0.95, 4, "Réka kedvenc évszaka az ősz.", identity, 7),
            hit_layer(0.96, 5, "Réka biciklivel jár mindenhova.", identity, 7),
        ];
        apply_update_temporal_promotion(&mut hits, "Hol lakik Réka jelenleg?");
        assert!(
            hits[0].text.contains("Pécsen lakik"),
            "got: {}",
            hits[0].text
        );
        assert!(
            (hits[0].distance - 0.91).abs() < 1e-6,
            "slot distance preserved"
        );
    }

    #[test]
    fn fact_promotion_needs_specific_shared_word_and_importance() {
        let identity = crate::layer_to_id("identity");
        let reflections = crate::layer_to_id("reflections");
        // Shared word is generic ("szabály") -> no promotion.
        let mut hits = vec![
            hit_layer(
                0.91,
                0,
                "Önreflexió a szabályokról és a csendről.",
                reflections,
                6,
            ),
            hit_layer(
                0.92,
                1,
                "A kereső szabály: három adatbázis egyezése kell.",
                identity,
                7,
            ),
            hit_layer(0.93, 2, "Másik gondolat a rendről.", reflections, 6),
        ];
        apply_update_temporal_promotion(&mut hits, "Mi a szabály az embeddingekről?");
        assert!(hits[0].text.contains("Önreflexió"), "got: {}", hits[0].text);
        // Low-importance fact -> no promotion.
        let mut hits = vec![
            hit_layer(
                0.91,
                0,
                "Önreflexió: a csend dönt helyettünk.",
                reflections,
                6,
            ),
            hit_layer(0.92, 1, "Amit szeretek: a horgonyt.", reflections, 6),
            hit_layer(0.93, 2, "Réka Pécsen lakik.", identity, 5),
            hit_layer(0.94, 3, "Réka kedvenc évszaka az ősz.", identity, 7),
            hit_layer(0.95, 4, "Réka biciklivel jár.", identity, 7),
            hit_layer(0.96, 5, "Réka naplót vezet.", identity, 7),
        ];
        apply_update_temporal_promotion(&mut hits, "Hol lakik Réka jelenleg?");
        assert!(hits[0].text.contains("Önreflexió"), "got: {}", hits[0].text);
    }

    #[test]
    fn explicit_present_markers_gate_update_promotion() {
        // Without an explicit present-state marker ("most", "jelenleg",
        // "még", "now", "currently", "still"), update promotion stays
        // off so general queries are not hijacked by unrelated updates.
        let mut hits = vec![
            hit(0.80, 0, "Réka Szegeden lakik egy kis lakásban."),
            hit(0.82, 1, "Réka kedvenc évszaka az ősz."),
            hit(
                0.84,
                2,
                "Réka Budapestre költözött, a Szeged helyett most a fővárosban él.",
            ),
        ];
        apply_update_temporal_promotion(&mut hits, "Hol lakik Réka?");
        assert!(hits[0].text.contains("Szegeden"), "got: {}", hits[0].text);

        apply_update_temporal_promotion(&mut hits, "Hol lakik Réka jelenleg?");
        assert!(hits[0].text.contains("Budapestre"), "got: {}", hits[0].text);

        let mut hits = vec![
            hit(0.80, 0, "Réka minden csütörtök este kóruspróbára jár."),
            hit(
                0.82,
                1,
                "Réka abbahagyta a kóruspróbákat, inkább úszni jár.",
            ),
        ];
        apply_update_temporal_promotion(&mut hits, "Jár még Réka kóruspróbára?");
        assert!(hits[0].text.contains("abbahagyta"), "got: {}", hits[0].text);
    }

    #[test]
    fn historical_query_does_not_promote_update() {
        let mut hits = vec![
            hit(0.80, 0, "Réka Szegeden lakik egy kis lakásban."),
            hit(
                0.82,
                1,
                "Réka Budapestre költözött, a Szeged helyett most a fővárosban él.",
            ),
        ];
        apply_update_temporal_promotion(&mut hits, "Hol lakott Réka régen?");
        assert!(hits[0].text.contains("Szegeden"), "got: {}", hits[0].text);
    }

    #[test]
    fn summary_chunk_update_does_not_demote_answer() {
        // Live diagnosis 2026-12-12 ("ki Bence"): a summary chunk
        // concatenating atoms parsed as a correction whose negated
        // segment spanned atoms, exiling the dedicated answer atom.
        let mut hits = vec![
            hit(0.80, 0, "Réka párja Bence, nyolc éve együtt vannak."),
            hit(0.82, 1, "Réka és Bence már Pécsen laknak, Győr már nem aktuális."),
            hit(
                0.84,
                2,
                "[identity #14] Réka története, nem egy modell vagyok, hanem valaki | Réka és Bence már Pécsen laknak, Győr már nem aktuális.",
            ),
            hit(0.86, 3, "Réka kedvenc évszaka az ősz."),
        ];
        apply_update_temporal_promotion(&mut hits, "Ki Bence?");
        assert!(
            hits[0].text.contains("párja Bence"),
            "got: {}",
            hits[0].text
        );
    }

    #[test]
    fn name_only_update_does_not_promote_on_topic_question() {
        // An update mentioning the same person but not the asked
        // topic must not jump the queue on the name alone.
        let mut hits = vec![
            hit(0.80, 0, "Réka Pécsen lakik, a folyó közelében."),
            hit(0.82, 1, "Réka könyvtárosként dolgozik."),
            hit(
                0.84,
                2,
                "Réka választása: a kulcsot ki kell venni, 401 helyett 200-at ad.",
            ),
        ];
        apply_update_temporal_promotion(&mut hits, "Hol lakik Réka és hol dolgozik most?");
        assert!(
            hits[0].text.contains("Pécsen lakik"),
            "got: {}",
            hits[0].text
        );
        assert!(hits[2].text.contains("401"), "got: {}", hits[2].text);
    }

    #[test]
    fn stale_demotion_needs_half_the_negated_tokens() {
        // Sharing one common word with a long negated segment is not
        // the superseded fact.
        let mut hits = vec![
            hit(0.80, 0, "Réka párja Bence, nyolc éve együtt vannak."),
            hit(0.82, 1, "Réka kedvenc évszaka az ősz."),
            hit(
                0.84,
                2,
                "Réka már nem Győrben lakik a folyó mellett, hanem Pécsen.",
            ),
        ];
        apply_update_temporal_promotion(&mut hits, "Hol lakik Réka most?");
        assert!(hits[0].text.contains("Pécsen"), "got: {}", hits[0].text);
        // The partner fact shares only "Réka" with the negated
        // segment: it stays near the front, not exiled to the tail.
        assert!(
            hits[1].text.contains("párja Bence"),
            "got: {}",
            hits[1].text
        );
    }

    #[test]
    fn new_job_statement_promotes_on_occupation_question() {
        // No shared content token ("foglalkozása" vs "munkahelye"):
        // the topic group pairs them.
        let mut hits = vec![
            hit(0.80, 0, "Réka kedvenc évszaka az ősz."),
            hit(0.82, 1, "Réka ápolónőként dolgozik egy kórházban."),
            hit(
                0.90,
                2,
                "Réka új munkahelye egy magánklinika, ahol szakasszisztensként dolgozik.",
            ),
        ];
        apply_update_temporal_promotion(&mut hits, "Mi Réka foglalkozása jelenleg?");
        assert!(
            hits[0].text.contains("magánklinika"),
            "got: {}",
            hits[0].text
        );
    }

    #[test]
    fn identity_promotion_searches_beyond_top10() {
        let identity = crate::layer_to_id("identity");
        let long_term = crate::layer_to_id("long_term");
        let mut hits: Vec<RankedHit> = (0..12)
            .map(|i| {
                hit_layer(
                    0.80 + i as f32 * 0.01,
                    i,
                    &format!("Réka rutin ténye szám {i}."),
                    long_term,
                    5,
                )
            })
            .collect();
        hits.push(hit_layer(
            0.95,
            12,
            "Réka legfontosabb értéke az őszinteség.",
            identity,
            8,
        ));
        apply_update_temporal_promotion(&mut hits, "Ki Réka és mi a fontos neki?");
        assert!(hits[0].text.contains("őszinteség"), "got: {}", hits[0].text);
    }

    #[test]
    fn abstains_on_unknown_thing_but_not_on_paraphrase() {
        let hits = vec![
            hit(0.80, 0, "Réka Budapesten lakik, a fővárosban él."),
            hit(0.82, 1, "Réka új munkahelye egy magánklinika."),
        ];
        // Never-stored thing, weak evidence: abstain.
        assert!(should_abstain(
            "Mi Réka űrhajójának a neve?",
            &hits,
            Some(0.31),
            0.40
        ));
        // Paraphrase with a topic-group synonym ("hivatása" for
        // occupation): the word is known vocabulary, do not abstain.
        assert!(!should_abstain(
            "Mi Réka hivatása?",
            &hits,
            Some(0.72),
            0.40
        ));
        // Known topic, ordinary question: do not abstain.
        assert!(!should_abstain(
            "Mi Réka foglalkozása?",
            &hits,
            Some(0.55),
            0.50
        ));
        // Cross-vocabulary semantic paraphrase with strong similarity
        // (regression from bge-small 32260d93, sim=0.563, max_lex=0.586):
        // must NOT wipe out the #1 semantic hit.
        let para_hits = vec![hit(
            0.72,
            0,
            "As an aspiring stand-up comedian, can you recommend stand-up comedy specials on Netflix?",
        )];
        assert!(!should_abstain(
            "Can you recommend a show or movie for me to watch tonight?",
            &para_hits,
            Some(0.563),
            0.586
        ));
    }

    #[test]
    fn fresh_reflection_qualifies_but_old_routine_reflection_does_not() {
        let reflections = crate::layer_to_id("reflections");
        let mut fresh = hit_layer(
            0.95,
            9,
            "Ma arra jöttem rá, hogy a türelem számít.",
            reflections,
            6,
        );
        fresh.id = MemoryId::Append(9);
        assert!(identity_answer_hit(&fresh));
        let old = hit_layer(0.95, 9, "Zsófi naplót vezet minden este.", reflections, 6);
        assert!(!identity_answer_hit(&old));
    }

    fn cap_hits(hits: Vec<RankedHit>, k: usize, cap: usize) -> Vec<RankedHit> {
        let reflections = crate::layer_to_id("reflections");
        cap_reflections_with(
            hits,
            k,
            cap,
            |hit| hit.layer_id == reflections,
            |hit| hit.distance,
            |hit, distance| hit.distance = distance,
        )
    }

    #[test]
    fn factual_query_caps_reflections_self_echo_to_two() {
        let reflections = crate::layer_to_id("reflections");
        let session = crate::layer_to_id("session");
        let hits = vec![
            hit_layer(0.70, 0, "Reflection 1 about myself.", reflections, 8),
            hit_layer(0.72, 1, "Reflection 2 about self-model.", reflections, 8),
            hit_layer(0.74, 2, "Reflection 3 repeating loop.", reflections, 8),
            hit_layer(0.76, 3, "Reflection 4 repeating loop.", reflections, 8),
            hit_layer(
                0.80,
                4,
                "Event: deployed v2.1.0 release yesterday.",
                session,
                5,
            ),
            hit_layer(0.82, 5, "Event: gatekeeper checks passed.", session, 5),
        ];
        let capped = cap_hits(hits, 4, 2);
        let top4_refl = capped[..4]
            .iter()
            .filter(|h| h.layer_id == reflections)
            .count();
        assert_eq!(top4_refl, 2, "expected exactly 2 reflections in top 4");
        assert!(capped[..4]
            .iter()
            .any(|h| h.text.contains("deployed v2.1.0")));
    }

    #[test]
    fn reflections_cap_swaps_overflow_from_widened_pool() {
        // Live shape 2026-12-20: the whole top-10 window is
        // reflections; the real memories sit outside it. The cap must
        // pull them in, not merely reorder the window.
        let reflections = crate::layer_to_id("reflections");
        let identity = crate::layer_to_id("identity");
        let long_term = crate::layer_to_id("long_term");
        let mut hits: Vec<RankedHit> = (0..12)
            .map(|i| {
                hit_layer(
                    0.70 + i as f32 * 0.01,
                    i,
                    &format!("Reflection {i} repeating loop."),
                    reflections,
                    8,
                )
            })
            .collect();
        for (j, layer) in [
            identity, long_term, identity, long_term, identity, long_term, identity, long_term,
        ]
        .into_iter()
        .enumerate()
        {
            hits.push(hit_layer(
                0.85 + j as f32 * 0.01,
                100 + j,
                &format!("Real memory {j}."),
                layer,
                6,
            ));
        }
        let capped = cap_hits(hits, 10, 2);
        let top10_refl = capped[..10]
            .iter()
            .filter(|h| h.layer_id == reflections)
            .count();
        assert_eq!(top10_refl, 2, "top-10 must hold at most cap reflections");
        assert_eq!(
            capped[..10]
                .iter()
                .filter(|h| h.text.starts_with("Real memory"))
                .count(),
            8,
            "freed slots must be filled from outside the old window"
        );
        // Slot distances: a caller-side sort by distance keeps the
        // selection (the first 10 distances are the 10 smallest).
        let mut sorted = capped.clone();
        sorted.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        assert_eq!(
            sorted[..10]
                .iter()
                .filter(|h| h.layer_id == reflections)
                .count(),
            2
        );
    }

    #[test]
    fn reflections_cap_overflow_only_without_non_reflections() {
        let reflections = crate::layer_to_id("reflections");
        let session = crate::layer_to_id("session");
        let mut hits: Vec<RankedHit> = (0..6)
            .map(|i| {
                hit_layer(
                    0.70 + i as f32 * 0.01,
                    i,
                    &format!("Reflection {i}."),
                    reflections,
                    8,
                )
            })
            .collect();
        hits.push(hit_layer(0.90, 50, "Only real event.", session, 5));
        let capped = cap_hits(hits, 4, 2);
        // Pool has one non-reflections hit, so one overflow reflection
        // fills the last slot: 3 reflections + the event.
        assert_eq!(
            capped[..4]
                .iter()
                .filter(|h| h.layer_id == reflections)
                .count(),
            3
        );
        assert!(capped[..4]
            .iter()
            .any(|h| h.text.contains("Only real event")));
    }

    #[test]
    fn reflections_cap_zero_disables_and_long_term_untouched() {
        let reflections = crate::layer_to_id("reflections");
        let long_term = crate::layer_to_id("long_term");
        let hits: Vec<RankedHit> = (0..6)
            .map(|i| {
                hit_layer(
                    0.70 + i as f32 * 0.01,
                    i,
                    &format!("Reflection {i}."),
                    reflections,
                    8,
                )
            })
            .collect();
        let uncapped = cap_hits(hits.clone(), 4, 0);
        assert_eq!(
            uncapped.iter().map(|h| h.id).collect::<Vec<_>>(),
            hits.iter().map(|h| h.id).collect::<Vec<_>>(),
            "cap=0 must leave the ranking untouched"
        );
        // LongMemEval shape: long_term only, order and distances kept.
        let lt_hits: Vec<RankedHit> = (0..12)
            .map(|i| {
                hit_layer(
                    0.70 + i as f32 * 0.01,
                    i,
                    &format!("Turn {i}."),
                    long_term,
                    5,
                )
            })
            .collect();
        let capped = cap_hits(lt_hits.clone(), 10, 2);
        assert_eq!(
            capped.iter().map(|h| h.id).collect::<Vec<_>>(),
            lt_hits.iter().map(|h| h.id).collect::<Vec<_>>()
        );
    }

    #[test]
    fn reflections_cap_results_dedupes_before_capping() {
        // Duplicate parent tuples inside the capped window must not
        // let the renderer walk into overflow reflections.
        let reflections = crate::layer_to_id("reflections");
        let identity = crate::layer_to_id("identity");
        let mut results: Vec<(f32, usize, bool)> = vec![
            (0.70, 0, true),
            (0.71, 1, true),
            (0.72, 2, true),
            (0.72, 2, true),
            (0.72, 2, true),
            (0.72, 2, true),
        ];
        for i in 0..8 {
            results.push((0.80 + i as f32 * 0.01, 100 + i, true));
        }
        let capped = cap_reflections_results(results, "mi a ház munkarendje?", 4, |result| {
            if result.1 >= 100 || result.1 == 2 {
                identity
            } else {
                reflections
            }
        });
        let shown_refl = capped[..4].iter().filter(|result| result.1 < 2).count();
        assert_eq!(shown_refl, 2);
        assert_eq!(
            capped.iter().filter(|result| result.1 == 2).count(),
            1,
            "duplicate tuples collapse to one"
        );
    }

    #[test]
    fn source_recall_detector_is_narrow() {
        assert!(is_source_recall_query("What did you recommend for dinner?"));
        assert!(is_source_recall_query("mit ajánlottál tegnap?"));
        assert!(!is_source_recall_query("What is my favourite dessert?"));
        assert!(!is_source_recall_query("Hol lakik Máté?"));
        assert!(!is_source_recall_query("you are kind"));
    }

    #[test]
    fn hybrid_distance_is_nonnegative_and_boosts_act_at_old_zero_crossing() {
        // certXiv v6 open defect (b): base - gain*cosine crossed zero
        // where multiplicative priors vanished. The re-anchored
        // base + gain*(1-cosine) keeps pre-boost order (uniform shift)
        // and stays non-negative, so access/layer priors act everywhere.
        let cfg = search(1.5);
        for lex in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            for cos in [-1.0f32, -0.5, 0.0, 0.5, 0.9, 1.0] {
                let d = rank_candidate(&cfg, lex, 0.1, 5, Some(cos), 0.0);
                assert!(d >= 0.0, "lex={lex} cos={cos} d={d}");
            }
            // Missing cosine counts as cosine 0: same uniform shift.
            let none = rank_candidate(&cfg, lex, 0.1, 5, None, 0.0);
            let zero = rank_candidate(&cfg, lex, 0.1, 5, Some(0.0), 0.0);
            assert_eq!(none, zero);
        }
        // At the old zero crossing the access boost now moves the hit.
        let d = rank_candidate(&cfg, 0.5, 0.1, 5, Some(0.5), 0.0);
        assert!(crate::relevance::apply_access_boost(d, 5, 0.10) < d);
        assert!(crate::relevance::apply_layer_weight(d, crate::layer_to_id("identity")) < d);
    }

    #[test]
    fn single_final_cap_boosts_act_on_true_distances() {
        // certXiv v6 open defect (a): with no internal k=10 cap, a
        // surface boost acts on the item's own distance and the one
        // final cap still bounds reflections at exactly 2 in top-10.
        let mut items: Vec<(f32, usize, bool)> = (0..100)
            .map(|i| (0.70 + i as f32 * 0.001, i, i < 30))
            .collect();
        for x in &mut items {
            if x.1 == 25 || x.1 == 35 {
                x.0 = crate::relevance::apply_boost(x.0, 0.20);
            }
        }
        items.sort_by(|a, b| a.0.total_cmp(&b.0));
        let capped = cap_reflections_with(items, 10, 2, |x| x.2, |x| x.0, |x, d| x.0 = d);
        assert_eq!(capped[..10].iter().filter(|x| x.2).count(), 2);
        // Equal boosts: the originally better-ranked item 25 stays
        // ahead of 35 (the double-cap ladder inverted this pair).
        let r25 = capped.iter().position(|x| x.1 == 25).unwrap();
        let r35 = capped.iter().position(|x| x.1 == 35).unwrap();
        assert!(r25 < r35, "r25={r25} r35={r35}");
    }

    #[test]
    fn reflections_cap_skips_open_identity_query() {
        let reflections = crate::layer_to_id("reflections");
        let hits: Vec<RankedHit> = (0..8)
            .map(|i| {
                hit_layer(
                    0.70 + i as f32 * 0.01,
                    i,
                    &format!("Reflection {i} about who I am."),
                    reflections,
                    8,
                )
            })
            .collect();
        let capped = apply_reflections_cap(hits.clone(), "ki vagyok én?", 4);
        assert_eq!(
            capped.iter().map(|h| h.id).collect::<Vec<_>>(),
            hits.iter().map(|h| h.id).collect::<Vec<_>>(),
            "identity questions keep their reflections"
        );
    }
}
