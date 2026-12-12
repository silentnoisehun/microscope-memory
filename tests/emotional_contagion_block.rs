//! Block-level emotional contagion: live probe.
//!
//! Stores a strongly joyful block, links it to a neutral block with a
//! Hebbian co-activation pair, rebuilds (the rebuild runs the contagion
//! step on the freshly built emotions.bin), and checks that the linked
//! block's 21D vector moved toward joy while an unrelated control block
//! did not. The recall top-8 is measured before/after through
//! `rank_candidates` (the path the MCP server uses, with an explicit joy
//! query emotion) — and, as documented at the end of the test, it does
//! NOT move in this probe: the emotional boost is a cosine (direction,
//! not intensity), and the H4/H5 fusion re-derives the final order from
//! ranks/cosine, so a pure intensity infection leaves no trace there.
//!
//! The CLI `recall` command is deliberately NOT used here: it passes
//! `None` for query emotion / emotion lookup, so it cannot see
//! emotions.bin at all.

use std::fs;
use std::path::Path;

fn setup_test_env() -> (tempfile::TempDir, microscope_memory::config::Config) {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let output_dir = tmp.path().join("data");
    let layers_dir = tmp.path().join("layers");
    fs::create_dir_all(&output_dir).unwrap();
    fs::create_dir_all(&layers_dir).unwrap();

    // Three paragraphs -> three blocks. A and B share subject + wording
    // ("Bella the cat"); C is an unrelated control.
    let layer_content = "Bella the cat slept on the warm windowsill all afternoon.\n\nBella the cat chased a red ball across the kitchen floor.\n\nQuantum entanglement links particles across vast distances.";
    fs::write(layers_dir.join("long_term.txt"), layer_content).unwrap();

    let mut config = microscope_memory::config::Config::default();
    config.paths.layers_dir = layers_dir.to_string_lossy().to_string();
    config.paths.output_dir = output_dir.to_string_lossy().to_string();
    config.paths.temp_dir = tmp.path().join("tmp").to_string_lossy().to_string();
    config.memory_layers.layers = vec!["long_term".to_string()];
    config.embedding.provider = "mock".to_string();
    // The emotional recall boost is `emotional_bias_weight * 0.15`; the
    // default weight is 0.0, which switches the whole emotional recall
    // path off. The probe measures with the path switched on (1.0).
    config.search.emotional_bias_weight = 1.0;

    (tmp, config)
}

/// The block recall actually returns for `text`: D3 item blocks and D4
/// sentence blocks can share the exact same text, and `rank_candidates`
/// dedups identical texts — so the infected block must be the visible
/// survivor, not its hidden twin.
fn recalled_index(
    config: &microscope_memory::config::Config,
    reader: &microscope_memory::reader::MicroscopeReader,
    query: &str,
    text: &str,
) -> usize {
    recall_top8(config, reader, query)
        .into_iter()
        .find(|(_, idx)| reader.text(*idx) == text)
        .map(|(_, idx)| idx)
        .unwrap_or_else(|| panic!("recall top-8 has no hit with text {text:?}"))
}

/// Recall top-8 through the shared ranking path, with an explicit joy
/// query emotion. Returns (distance, block index) pairs, best first.
fn recall_top8(
    config: &microscope_memory::config::Config,
    reader: &microscope_memory::reader::MicroscopeReader,
    query: &str,
) -> Vec<(f32, usize)> {
    recall_top8_emotion(config, reader, query, true)
}

fn recall_top8_emotion(
    config: &microscope_memory::config::Config,
    reader: &microscope_memory::reader::MicroscopeReader,
    query: &str,
    with_emotion: bool,
) -> Vec<(f32, usize)> {
    let output_dir = Path::new(&config.paths.output_dir);
    let lookup = microscope_memory::reader::load_emotion_lookup(output_dir);
    let mut joy = [0.0f32; 21];
    joy[0] = 1.0; // dim 0 = joy
    let (qx, qy, qz) = microscope_memory::content_coords_blended_with_config(
        query,
        "long_term",
        config.search.semantic_weight,
        &config.embedding,
    );
    let semantic =
        microscope_memory::retrieval::collect_semantic_candidates(config, reader, query, 8);
    let ranked = microscope_memory::retrieval::rank_candidates(
        config,
        reader,
        &[],
        query,
        &semantic,
        qx,
        qy,
        qz,
        if with_emotion { Some(joy) } else { None },
        if with_emotion {
            lookup.as_deref()
        } else {
            None
        },
    );
    microscope_memory::retrieval::ranked_hits_to_results(ranked)
        .into_iter()
        .take(8)
        .map(|(dist, idx, _)| (dist, idx))
        .collect()
}

#[test]
fn test_block_contagion_live_probe() {
    // Isolate the emotional effect: the recall-frequency access boost
    // would otherwise also move the paired blocks (their activation
    // counts grow when the pair is recorded), confounding the
    // before/after comparison. H5 cosine rerank stays at its shipped
    // default: the comparison below measures the top-8 as the shipped
    // ranking produces it.
    std::env::set_var("MICROSCOPE_ACCESS_BOOST", "0");

    let (_tmp, config) = setup_test_env();
    microscope_memory::build::build(&config, true, true).expect("build failed");
    let output_dir = Path::new(&config.paths.output_dir).to_path_buf();

    let text_a = "Bella the cat slept on the warm windowsill all afternoon.";
    let text_b = "Bella the cat chased a red ball across the kitchen floor.";
    let text_c = "Quantum entanglement links particles across vast distances.";
    let query = "Bella the cat windowsill kitchen joyful happy";

    let reader = microscope_memory::reader::MicroscopeReader::open(&config).expect("open reader");
    assert!(reader.block_count >= 3, "expected >= 3 blocks");
    // Pair the blocks recall actually returns (see `recalled_index`):
    // in real use Hebbian pairs form between top-k hits, not between
    // hidden D3/D4 twins.
    let a = recalled_index(&config, &reader, query, text_a);
    let b = recalled_index(&config, &reader, query, text_b);
    let c = recalled_index(&config, &reader, query, text_c);
    assert_ne!(a, b);
    assert_ne!(a, c);
    assert_ne!(b, c);
    let top8_before = recall_top8(&config, &reader, query);
    for (d, idx) in &top8_before {
        eprintln!(
            "  BEFORE hit dist={d:.4} idx={idx} text={:?}",
            reader.text(*idx)
        );
    }
    let dist_b_before = top8_before
        .iter()
        .find(|(_, idx)| *idx == b)
        .map(|(d, _)| *d)
        .expect("B must be in top-8 before contagion");
    eprintln!("TOP8 BEFORE: {top8_before:?} (B={b} dist={dist_b_before:.4})");
    drop(reader);

    // ── Strong joy on A, via the real emotion-log path ──
    let mut joy = [0.0f32; 21];
    joy[0] = 1.0;
    microscope_memory::reader::append_emotion_log(&output_dir, text_a, &joy)
        .expect("append emotion log");

    // ── Link A-B with a Hebbian co-activation pair ──
    // Three joint activations: count 3 -> strength 3/7 ~= 0.43, so B is
    // expected to catch joy ~= 0.25 * 0.43 ~= 0.107.
    let mut hebb = microscope_memory::hebbian::HebbianState::load_or_init(&output_dir, 3);
    for _ in 0..3 {
        hebb.record_activation(
            &[(a as u32, 1.0), (b as u32, 1.0)],
            microscope_memory::hebbian::query_hash("Bella the cat"),
        );
    }
    hebb.save(&output_dir).expect("save hebbian");

    // ── Rebuild: log -> emotions.bin, then block contagion ──
    microscope_memory::build::build(&config, true, true).expect("rebuild failed");

    // ── Did B's vector move toward A's joy? ──
    let lookup = microscope_memory::reader::load_emotion_lookup(&output_dir)
        .expect("emotions.bin should exist after rebuild");
    let emo_a = lookup(a).expect("A has an emotion vector");
    let emo_b = lookup(b).expect("B has an emotion vector");
    let emo_c = lookup(c).unwrap_or([0.0f32; 21]);
    eprintln!(
        "EMOTIONS joy: A={:.3} B={:.3} C={:.3}",
        emo_a[0], emo_b[0], emo_c[0]
    );
    assert!((emo_a[0] - 1.0).abs() < 1e-6, "source A keeps its joy");
    assert!(
        emo_b[0] > 0.05 && emo_b[0] < 0.2,
        "linked block B should have caught joy ~= 0.107 from A, got {:.3}",
        emo_b[0]
    );
    assert!(
        emo_c[0] == 0.0,
        "unlinked control C must stay neutral, got {:.3}",
        emo_c[0]
    );

    // ── Recall top-8 after contagion ──
    let reader = microscope_memory::reader::MicroscopeReader::open(&config).expect("open reader");
    let top8_after = recall_top8(&config, &reader, query);
    let dist_b_after = top8_after
        .iter()
        .find(|(_, idx)| *idx == b)
        .map(|(d, _)| *d)
        .expect("B must be in top-8 after contagion");
    eprintln!("TOP8 AFTER:  {top8_after:?} (B={b} dist={dist_b_after:.4})");
    // Diagnostic: same index state, same query, with vs without the joy
    // query emotion — isolates whether the emotional boost path acts at all.
    let top8_noemo = recall_top8_emotion(&config, &reader, query, false);
    eprintln!("TOP8 NOEMO:  {top8_noemo:?}");

    // ── What the top-8 does (not) do ──
    // Measured, twice over (weight 1.0 and, in diagnosis, 5.0 and 50.0):
    // the top-8 set and distances are bit-identical before/after
    // contagion, and identical with/without the query emotion on the same
    // state. That is the current behaviour, and it has a mechanism, not
    // a bug in the contagion itself:
    //
    // 1. `emotional_similarity` is a cosine: it measures the DIRECTION
    //    of the 21D vector, not its intensity. Contagion copies the
    //    source's direction onto the target at a damped intensity
    //    (0.107 here), so source and infected target are parallel — a
    //    pure-joy query scores both at similarity 1.0, and both receive
    //    the same boost. The boost therefore cannot separate them.
    // 2. The H4 fusion re-derives the final distances from ranks only
    //    (`hit.distance = 1.0 - score`), and H5 reorders the top-8 by
    //    raw cosine at weight 1.0 — so a boost that does not flip a
    //    hybrid rank leaves no trace in the reported top-8 at all.
    //
    // The vector movement above is the live probe that passes; the
    // recall visibility of a *direction* change (a target that already
    // had its own emotion and catches a different one) is a separate,
    // still-open question. These assertions pin the current behaviour so
    // a future retrieval change that makes the boost visible fails loudly
    // here instead of silently.
    let ids_before: Vec<usize> = top8_before.iter().map(|(_, i)| *i).collect();
    let ids_after: Vec<usize> = top8_after.iter().map(|(_, i)| *i).collect();
    assert_eq!(
        ids_before, ids_after,
        "top-8 set is unchanged by contagion in this probe (see comment above)"
    );
    assert_eq!(
        top8_after, top8_noemo,
        "query emotion does not move this top-8 (see comment above)"
    );
}
