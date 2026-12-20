//! Cognitive regression gate: synthetic store with known structural hazards
//! (replay inflation, A->A / A->B->A thought-graph loops, thin core without
//! identity fallback) asserted against deterministic thresholds in CI.

use microscope_memory::archetype::ArchetypeState;
use microscope_memory::auto_context::build as build_auto_context;
use microscope_memory::build::build as build_index;
use microscope_memory::config::Config;
use microscope_memory::dream::dream_consolidate;
use microscope_memory::hebbian::{ActivationFingerprint, CoactivationPair, HebbianState};
use microscope_memory::predictive_cache::PredictiveCache;
use microscope_memory::reader::MicroscopeReader;
use microscope_memory::resonance::ResonanceState;
use microscope_memory::store_memory;
use microscope_memory::thought_graph::ThoughtGraphState;
use std::collections::HashMap;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[test]
fn cognitive_audit_gate_blocks_loops_inflation_and_thin_core() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let layers = tmp.path().join("layers");
    let output = tmp.path().join("output");
    let work = tmp.path().join("tmp");
    fs::create_dir_all(&layers).unwrap();
    fs::create_dir_all(&output).unwrap();
    fs::create_dir_all(&work).unwrap();

    fs::write(
        layers.join("long_term.txt"),
        "System rule alpha priority override.\nSystem rule beta audit policy.\nSystem rule gamma memory bus.\n",
    )
    .unwrap();
    fs::write(
        layers.join("identity.txt"),
        "User identity: builds deterministic local-first tools.\n",
    )
    .unwrap();

    let mut cfg = Config::default();
    cfg.paths.layers_dir = layers.to_string_lossy().into_owned();
    cfg.paths.output_dir = output.to_string_lossy().into_owned();
    cfg.paths.temp_dir = work.to_string_lossy().into_owned();
    cfg.memory_layers.layers = vec!["long_term".to_string(), "identity".to_string()];
    cfg.embedding.provider = "mock".to_string();

    build_index(&cfg, true, false).expect("build synthetic index");

    // 1. Seed high-importance system notes + low-importance identity note -> core must still include identity.
    store_memory(&cfg, "System note one.", "long_term", 9).unwrap();
    store_memory(&cfg, "System note two.", "long_term", 9).unwrap();
    store_memory(&cfg, "System note three.", "long_term", 9).unwrap();
    store_memory(
        &cfg,
        "Identity anchor: prefers honesty over hype.",
        "identity",
        5,
    )
    .unwrap();

    let reader = MicroscopeReader::open(&cfg).expect("open reader");
    let ctx = build_auto_context(&output, &reader);
    assert!(
        ctx.core_memories.iter().any(|c| c.layer == "identity"),
        "core memories must retain at least one identity fallback entry: {:?}",
        ctx.core_memories
    );

    // 2. Inject self-loops (A->A, A->B->A) into thought_graph -> detect_patterns must filter them out.
    let mut tg = ThoughtGraphState::load_or_init(&output);
    for h in [0x1111u64, 0x1111, 0x2222, 0x3333, 0x2222, 0x3333, 0x2222] {
        tg.record_recall(h, &[(0, 0.8)], 1);
        tg.detect_patterns();
    }
    assert!(
        tg.patterns
            .iter()
            .all(|p| !p.sequence.windows(2).any(|w| w[0] == w[1])
                && !p.sequence.windows(3).any(|w| w[0] == w[2])),
        "thought_graph must reject direct and A->B->A self-loops"
    );
    tg.save(&output).unwrap();

    // 3. Inject repeated fingerprints + co-activation pair -> 15 dream cycles must stay bounded (<= 32).
    let ts = now_ms();
    let mut hebb = HebbianState {
        activations: Vec::new(),
        coactivations: HashMap::new(),
        fingerprints: (0..4)
            .map(|i| ActivationFingerprint {
                timestamp_ms: ts - i * 1000,
                query_hash: 500 + i,
                activations: vec![(0, 0.6), (1, 0.5)],
            })
            .collect(),
    };
    hebb.coactivations.insert(
        (0, 1),
        CoactivationPair {
            block_a: 0,
            block_b: 1,
            count: 5,
            last_ts_ms: ts,
        },
    );
    hebb.save(&output).unwrap();
    PredictiveCache::load_or_init(&output)
        .save(&output)
        .unwrap();
    ResonanceState::load_or_init(&output).save(&output).unwrap();
    ArchetypeState::load_or_init(&output).save(&output).unwrap();

    for _ in 0..15 {
        dream_consolidate(&output, 8, 0, 8).unwrap();
    }
    let hebb_after = HebbianState::load_or_init(&output, 8);
    let count = hebb_after
        .coactivations
        .get(&(0, 1))
        .map(|p| p.count)
        .unwrap_or(0);
    assert!(
        count <= 32,
        "dream replay coactivation count must stay bounded <= 32, got {count}"
    );
}
