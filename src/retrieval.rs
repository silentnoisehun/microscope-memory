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
    let lexical = reader
        .text_index
        .as_ref()
        .and_then(|index| {
            index.candidates_lexical_min_matches(relevance_query.tokens(), min_matches)
        })
        .unwrap_or_default();
    let candidates = crate::relevance::merge_candidates(
        lexical,
        semantic.main.keys().copied(),
        reader.block_count,
    );
    let emotional_recall_weight = config.search.emotional_bias_weight * 0.15;
    let mut out = Vec::new();
    let mut max_lex = 0.0f32;
    let mut second_lex = 0.0f32;

    for index in candidates {
        let text = reader.text(index);
        if is_superseded_or_inactive(text, &atom_ledger, &observation_state) {
            continue;
        }
        let lexical_score = relevance_query.lexical_score_weighted(text, &idf_weights);
        let similarity = semantic.main_score(index);
        if lexical_score <= 0.0 && similarity.is_none() {
            continue;
        }
        track_lexical_margin(&mut max_lex, &mut second_lex, lexical_score);
        let header = reader.header(index);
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
        out.push(RankedHit {
            id: MemoryId::Main(index),
            distance,
            text: text.to_string(),
        });
    }

    for (index, entry) in appended.iter().enumerate() {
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
        out.push(RankedHit {
            id: MemoryId::Append(index),
            distance,
            text: entry.text.clone(),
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

    if config.search.semantic_rank_gain > 0.0 && !semantic.is_empty() && deduped.len() > 1 {
        const RRF_K: f32 = 20.0;
        let sem_w = sweep_f32("MICROSCOPE_SEM_W", 0.8);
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
            let mut score = lex_trust / (RRF_K + hyb_rank as f32 + 1.0);
            if let (Some(sr), Some(sim)) = (sem_rank_by_pos[hyb_rank], sem_score_by_pos[hyb_rank]) {
                let sem_rrf = sem_w / (RRF_K + sr as f32 + 1.0);
                let sem_norm = if sem_order.len() > 1 {
                    ((sim - sim_min) / sim_span).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                score += sem_rrf + cos_w * sem_norm;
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

    // H2b: Keep depth >= 3 leaf memories (and append entries) ahead of D0-D2
    // structural summary nodes even after caller-side re-sorting in main.rs.
    for hit in &mut deduped {
        let is_summary = match hit.id {
            MemoryId::Main(idx) => reader.header(idx).depth < 3,
            MemoryId::Append(_) => false,
        };
        if is_summary {
            hit.distance += 10.0;
        }
    }
    deduped.sort_by(|a, b| {
        a.distance
            .total_cmp(&b.distance)
            .then_with(|| a.id.cmp(&b.id))
    });
    deduped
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
    match semantic_similarity {
        Some(similarity) => boosted - similarity * search.semantic_rank_gain.clamp(0.0, 8.0),
        None => boosted,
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
            RankedHit {
                id: MemoryId::Append(4),
                distance: 0.2,
                text: "append".to_string(),
            },
            RankedHit {
                id: MemoryId::Main(9),
                distance: 0.1,
                text: "main".to_string(),
            },
        ];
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
        let hits = vec![
            RankedHit {
                id: MemoryId::Main(3),
                distance: 0.1,
                text: "main".to_string(),
            },
            RankedHit {
                id: MemoryId::Append(2),
                distance: 0.2,
                text: "append".to_string(),
            },
        ];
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
            RankedHit {
                id: MemoryId::Main(10),
                distance: 0.2,
                text: "A projekt nyelve Rust.".to_string(),
            },
            RankedHit {
                id: MemoryId::Main(11),
                distance: 0.1,
                text: "  A projekt   nyelve Rust.  ".to_string(),
            },
            RankedHit {
                id: MemoryId::Main(12),
                distance: 0.3,
                text: "A projekt nyelve Python.".to_string(),
            },
        ];
        let unique = deduplicate_ranked_hits(hits);
        assert_eq!(unique.len(), 2);
        assert_eq!(unique[0].id, MemoryId::Main(11));
        assert_eq!(unique[1].id, MemoryId::Main(12));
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
}
