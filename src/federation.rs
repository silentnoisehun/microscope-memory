//! Multi-index federation for Microscope Memory.
//!
//! Query multiple microscope indices in parallel and merge results.
//! Enables cross-project memory search.

use crate::config::Config;
use crate::reader::MicroscopeReader;
use crate::{content_coords_blended_with_config, read_append_log, LAYER_NAMES};
use std::path::Path;

/// A single result from a federated search, tagged with its source index.
#[derive(Clone)]
pub struct FederatedResult {
    pub text: String,
    pub depth: u8,
    pub layer: String,
    pub score: f32,
    pub source_index: String,
    pub is_append: bool,
}

/// Federated search across multiple microscope indices.
pub struct FederatedSearch {
    /// (name, config, weight) for each index
    indices: Vec<(String, Config, f32)>,
}

impl FederatedSearch {
    /// Create from the main config's federation section.
    pub fn from_config(config: &Config) -> Result<Self, String> {
        let mut indices = Vec::new();

        for entry in &config.federation.indices {
            let idx_config = Config::load(&entry.config_path).map_err(|e| {
                format!(
                    "Failed to load federated index '{}' from '{}': {}",
                    entry.name, entry.config_path, e
                )
            })?;
            indices.push((entry.name.clone(), idx_config, entry.weight));
        }

        if indices.is_empty() {
            return Err("No federated indices configured".to_string());
        }

        Ok(Self { indices })
    }

    /// Recall query across all federated indices in parallel.
    pub fn recall(&self, query: &str, k: usize) -> Vec<FederatedResult> {
        let results: Vec<Vec<FederatedResult>> = std::thread::scope(|s| {
            let handles: Vec<_> = self
                .indices
                .iter()
                .map(|(name, config, weight)| {
                    let name = name.clone();
                    let weight = *weight;
                    s.spawn(move || recall_single(&name, config, query, k, weight))
                })
                .collect();

            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        });

        merge_results(results, k)
    }

    /// Text search across all federated indices in parallel.
    pub fn find_text(&self, query: &str, k: usize) -> Vec<FederatedResult> {
        let results: Vec<Vec<FederatedResult>> = std::thread::scope(|s| {
            let handles: Vec<_> = self
                .indices
                .iter()
                .map(|(name, config, weight)| {
                    let name = name.clone();
                    let weight = *weight;
                    s.spawn(move || find_single(&name, config, query, k, weight))
                })
                .collect();

            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        });

        merge_results(results, k)
    }

    /// MQL query across all federated indices in parallel.
    pub fn mql_query(&self, mql: &str, k: usize) -> Vec<FederatedResult> {
        let results: Vec<Vec<FederatedResult>> = std::thread::scope(|s| {
            let handles: Vec<_> = self
                .indices
                .iter()
                .map(|(name, config, weight)| {
                    let name = name.clone();
                    let weight = *weight;
                    s.spawn(move || mql_single(&name, config, mql, k, weight))
                })
                .collect();

            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        });

        merge_results(results, k)
    }

    /// Get names and status of all federated indices.
    pub fn status(&self) -> Vec<(String, Result<usize, String>)> {
        self.indices
            .iter()
            .map(|(name, config, _)| {
                let result = MicroscopeReader::open(config).map(|r| r.block_count);
                (name.clone(), result)
            })
            .collect()
    }
}

/// Recall from a single index.
fn recall_single(
    name: &str,
    config: &Config,
    query: &str,
    k: usize,
    weight: f32,
) -> Vec<FederatedResult> {
    let reader = match MicroscopeReader::open(config) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };

    let (qx, qy, qz) = content_coords_blended_with_config(
        query,
        "long_term",
        config.search.semantic_weight,
        &config.embedding,
    );
    let relevance_query = crate::relevance::RelevanceQuery::new(query);

    let (zoom_lo, zoom_hi) = match query.len() {
        0..=10 => (0u8, 3u8),
        11..=40 => (3, 6),
        _ => (6, 8),
    };

    let mut results: Vec<(f32, FederatedResult)> = Vec::new();

    for zoom in zoom_lo..=zoom_hi {
        let (start, count) = reader.depth_ranges[zoom as usize];
        let (start, count) = (start as usize, count as usize);
        for i in start..(start + count) {
            let text = reader.text(i);
            let lexical = relevance_query.lexical_score(text);
            if lexical > 0.0 {
                let h = reader.header(i);
                let dx = h.x - qx;
                let dy = h.y - qy;
                let dz = h.z - qz;
                let dist = dx * dx + dy * dy + dz * dz;
                let score = crate::relevance::rank_distance_from_score(
                    lexical,
                    dist,
                    config.search.keyword_boost,
                    h.importance,
                ) / weight.max(0.01);
                results.push((
                    score,
                    FederatedResult {
                        text: text.to_string(),
                        depth: h.depth,
                        layer: LAYER_NAMES
                            .get(h.layer_id as usize)
                            .unwrap_or(&"?")
                            .to_string(),
                        score,
                        source_index: name.to_string(),
                        is_append: false,
                    },
                ));
            }
        }
    }

    // Also search append log
    let append_path = Path::new(&config.paths.output_dir).join("append.bin");
    let appended = read_append_log(&append_path);
    for entry in &appended {
        let dx = entry.x - qx;
        let dy = entry.y - qy;
        let dz = entry.z - qz;
        let dist = dx * dx + dy * dy + dz * dz;
        let lexical = relevance_query.lexical_score(&entry.text);
        if dist < 0.1 || lexical > 0.0 {
            let score = crate::relevance::rank_distance_from_score(
                lexical,
                dist,
                config.search.keyword_boost,
                entry.importance,
            ) / weight.max(0.01);
            results.push((
                score,
                FederatedResult {
                    text: entry.text.clone(),
                    depth: entry.depth,
                    layer: LAYER_NAMES
                        .get(entry.layer_id as usize)
                        .unwrap_or(&"?")
                        .to_string(),
                    score,
                    source_index: name.to_string(),
                    is_append: true,
                },
            ));
        }
    }

    results.sort_by(|a, b| a.0.total_cmp(&b.0));
    results.truncate(k);
    results.into_iter().map(|(_, r)| r).collect()
}

/// Text search from a single index.
fn find_single(
    name: &str,
    config: &Config,
    query: &str,
    k: usize,
    weight: f32,
) -> Vec<FederatedResult> {
    let reader = match MicroscopeReader::open(config) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };

    let append_path = Path::new(&config.paths.output_dir).join("append.bin");
    let appended = read_append_log(&append_path);
    let results = reader.find_text_all(config, query, k);
    results
        .iter()
        .enumerate()
        .filter_map(|(rank, &(depth, idx, is_main))| {
            let (text, layer) = if is_main {
                let h = reader.header(idx);
                (
                    reader.text(idx).to_string(),
                    LAYER_NAMES
                        .get(h.layer_id as usize)
                        .unwrap_or(&"?")
                        .to_string(),
                )
            } else {
                let entry = appended.get(idx.saturating_sub(1_000_000))?;
                (
                    entry.text.clone(),
                    LAYER_NAMES
                        .get(entry.layer_id as usize)
                        .unwrap_or(&"?")
                        .to_string(),
                )
            };
            Some(FederatedResult {
                text,
                depth,
                layer,
                score: rank as f32 / weight,
                source_index: name.to_string(),
                is_append: !is_main,
            })
        })
        .collect()
}

/// MQL query from a single index.
fn mql_single(
    name: &str,
    config: &Config,
    mql: &str,
    k: usize,
    weight: f32,
) -> Vec<FederatedResult> {
    let reader = match MicroscopeReader::open(config) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };

    let append_path = Path::new(&config.paths.output_dir).join("append.bin");
    let appended = read_append_log(&append_path);
    let q = crate::query::parse(mql);
    let ledger = crate::memory_atom::AtomLedger::load(
        &Path::new(&config.paths.output_dir).join("memory_atoms.bin"),
    );
    let mut results = crate::query::execute_with_ledger(&q, &reader, &appended, Some(&ledger));
    results.truncate(k);

    results
        .iter()
        .filter_map(|r| {
            if r.is_main {
                let h = reader.header(r.block_idx);
                Some(FederatedResult {
                    text: reader.text(r.block_idx).to_string(),
                    depth: h.depth,
                    layer: LAYER_NAMES
                        .get(h.layer_id as usize)
                        .unwrap_or(&"?")
                        .to_string(),
                    score: r.score / weight,
                    source_index: name.to_string(),
                    is_append: false,
                })
            } else {
                let entry = appended.get(r.block_idx.saturating_sub(1_000_000))?;
                Some(FederatedResult {
                    text: entry.text.clone(),
                    depth: entry.depth,
                    layer: LAYER_NAMES
                        .get(entry.layer_id as usize)
                        .unwrap_or(&"?")
                        .to_string(),
                    score: r.score / weight,
                    source_index: name.to_string(),
                    is_append: true,
                })
            }
        })
        .collect()
}

/// Merge results from multiple indices, sort by score, truncate to k.
fn merge_results(all: Vec<Vec<FederatedResult>>, k: usize) -> Vec<FederatedResult> {
    let mut merged: Vec<FederatedResult> = all.into_iter().flatten().collect();
    merged.sort_by(|a, b| a.score.total_cmp(&b.score));
    merged.truncate(k);
    merged
}

// ─── Mirror Neuron Pulse Exchange ───────────────────

/// Exchange resonance pulses across federated indices.
/// Each index exports its outgoing pulses, and imports others' pulses.
/// Returns total pulses exchanged.
pub fn exchange_pulses(config: &Config) -> Result<usize, String> {
    use crate::resonance::ResonanceState;

    let output_dir = Path::new(&config.paths.output_dir);
    let mut local = ResonanceState::load_or_init(output_dir);

    // Export our outgoing pulses
    let our_pulses = local.export_pulses();
    let mut total_exchanged = 0usize;

    // Read local headers for proximity matching
    let reader = MicroscopeReader::open(config).map_err(|e| format!("open reader: {}", e))?;
    let local_headers: Vec<(f32, f32, f32)> = (0..reader.block_count)
        .map(|i| {
            let h = reader.header(i);
            (h.x, h.y, h.z)
        })
        .collect();

    // For each federated index, exchange pulses
    for idx_config in &config.federation.indices {
        let idx_cfg =
            Config::load(&idx_config.config_path).map_err(|e| format!("load config: {}", e))?;
        let idx_dir = Path::new(&idx_cfg.paths.output_dir);

        // Load the other index's resonance state
        let mut other = ResonanceState::load_or_init(idx_dir);

        // Send our pulses to them
        let their_headers: Vec<(f32, f32, f32)> = {
            if let Ok(r) = MicroscopeReader::open(&idx_cfg) {
                (0..r.block_count)
                    .map(|i| {
                        let h = r.header(i);
                        (h.x, h.y, h.z)
                    })
                    .collect()
            } else {
                continue;
            }
        };

        let our_decoded = ResonanceState::import_pulses(&our_pulses);
        for pulse in our_decoded {
            other.receive_pulse(pulse, &their_headers, 0.05);
            total_exchanged += 1;
        }

        // Receive their pulses
        let their_pulses = other.export_pulses();
        let their_decoded = ResonanceState::import_pulses(&their_pulses);
        for pulse in their_decoded {
            local.receive_pulse(pulse, &local_headers, 0.05);
            total_exchanged += 1;
        }

        // Save the other index's updated state
        let _ = other.save(idx_dir);
    }

    // Save our updated state
    local
        .save(output_dir)
        .map_err(|e| format!("save resonance: {}", e))?;

    Ok(total_exchanged)
}

// ─── Cross-Instance Learning ────────────────────────

/// Exchange thought patterns and predictive cache stats across federated indices.
/// Returns total patterns exchanged.
pub fn exchange_patterns(config: &Config) -> Result<usize, String> {
    use crate::predictive_cache::PredictiveCache;
    use crate::thought_graph::ThoughtGraphState;

    let output_dir = Path::new(&config.paths.output_dir);
    let mut local_tg = ThoughtGraphState::load_or_init(output_dir);
    let mut local_pc = PredictiveCache::load_or_init(output_dir);

    let our_patterns: Vec<_> = local_tg.export_patterns().into_iter().cloned().collect();
    let (_our_preds, _our_hits, _our_misses, our_hit_rate) = local_pc.export_stats();

    let mut total_exchanged = 0usize;

    for idx_config in &config.federation.indices {
        let idx_cfg =
            Config::load(&idx_config.config_path).map_err(|e| format!("load config: {}", e))?;
        let idx_dir = Path::new(&idx_cfg.paths.output_dir);

        let mut other_tg = ThoughtGraphState::load_or_init(idx_dir);
        let mut other_pc = PredictiveCache::load_or_init(idx_dir);

        let their_patterns: Vec<_> = other_tg.export_patterns().into_iter().cloned().collect();
        let (their_preds, their_hits, their_misses, their_hit_rate) = other_pc.export_stats();

        // Send our patterns to them (trust = our hit rate * their federation weight)
        let trust_for_them = our_hit_rate * idx_config.weight;
        other_tg.import_patterns(&our_patterns, trust_for_them);
        total_exchanged += our_patterns.len();

        // Receive their patterns (trust = their hit rate * their federation weight)
        let trust_for_us = their_hit_rate * idx_config.weight;
        local_tg.import_patterns(&their_patterns, trust_for_us);
        total_exchanged += their_patterns.len();

        // Merge stats
        local_pc.merge_stats(their_preds, their_hits, their_misses);
        other_pc.merge_stats(_our_preds, _our_hits, _our_misses);

        let _ = other_tg.save(idx_dir);
        let _ = other_pc.save(idx_dir);
    }

    local_tg
        .save(output_dir)
        .map_err(|e| format!("save thought_graph: {}", e))?;
    local_pc
        .save(output_dir)
        .map_err(|e| format!("save predictive_cache: {}", e))?;

    Ok(total_exchanged)
}
