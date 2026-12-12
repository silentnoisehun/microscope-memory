//! Reverie provenance: an unmarked dream stored with the `is_reverie` bit
//! must never surface as fact in any read path, while a fact stored next to
//! it stays recallable. Covers rank_candidates (recall top-8), find_text*,
//! radial_search, auto-context (timeline + core memories), the store side
//! channels (layer file, timeline, embedding sidecar), consolidation, and
//! the `migrate-reverie` migration for marker-tagged blocks.

use std::fs;
use std::path::Path;

fn setup_test_env() -> (tempfile::TempDir, microscope_memory::config::Config) {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let output_dir = tmp.path().join("data");
    let layers_dir = tmp.path().join("layers");
    fs::create_dir_all(&output_dir).unwrap();
    fs::create_dir_all(&layers_dir).unwrap();
    fs::write(
        layers_dir.join("long_term.txt"),
        "Réka Pécsen dolgozik egy autóalkatrész-boltban.\n\nA bolt Pécs belvárosában van.",
    )
    .unwrap();
    let mut config = microscope_memory::config::Config::default();
    config.paths.layers_dir = layers_dir.to_string_lossy().to_string();
    config.paths.output_dir = output_dir.to_string_lossy().to_string();
    config.paths.temp_dir = tmp.path().join("tmp").to_string_lossy().to_string();
    config.memory_layers.layers = vec!["long_term".to_string()];
    config.embedding.provider = "mock".to_string();
    (tmp, config)
}

const FACT: &str = "Réka Pécsen dolgozik egy autóalkatrész-boltban, értékesítőként";
const DREAM: &str = "Réka álmában repülő autóval közlekedett";

fn recall_top8(
    config: &microscope_memory::config::Config,
    reader: &microscope_memory::reader::MicroscopeReader,
    query: &str,
) -> Vec<(f32, usize, bool)> {
    let appended =
        microscope_memory::read_append_log(&Path::new(&config.paths.output_dir).join("append.bin"));
    let (qx, qy, qz) = microscope_memory::content_coords_blended_with_config(
        query,
        "long_term",
        config.search.semantic_weight,
        &config.embedding,
    );
    let semantic =
        microscope_memory::retrieval::collect_semantic_candidates(config, reader, query, 8);
    let ranked = microscope_memory::retrieval::rank_candidates(
        config, reader, &appended, query, &semantic, qx, qy, qz, None, None,
    );
    microscope_memory::retrieval::ranked_hits_to_results(ranked)
        .into_iter()
        .take(8)
        .collect()
}

#[test]
fn unmarked_dream_never_recalled_as_fact() {
    let (_tmp, config) = setup_test_env();
    microscope_memory::build::build(&config, true, false).expect("build failed");

    microscope_memory::store_memory(&config, FACT, "long_term", 8).expect("store fact");
    microscope_memory::store_memory_reverie(&config, DREAM, "long_term", 5).expect("store dream");

    // The append log carries the provenance bit on the dream only.
    let append_path = Path::new(&config.paths.output_dir).join("append.bin");
    let entries = microscope_memory::read_append_log(&append_path);
    assert_eq!(entries.len(), 2);
    let dream_entry = entries
        .iter()
        .find(|e| e.text == DREAM)
        .expect("dream entry");
    assert!(dream_entry.is_reverie, "dream entry must carry the bit");
    assert!(entries.iter().any(|e| e.text == FACT && !e.is_reverie));

    // Store side channels: no layer mirror, no timeline row for the dream.
    let layers =
        fs::read_to_string(Path::new(&config.paths.layers_dir).join("long_term.txt")).unwrap();
    assert!(
        !layers.contains(DREAM),
        "dream must not reach the layer file"
    );
    assert!(layers.contains(FACT), "fact must be mirrored");
    let timeline = microscope_memory::timeline::read_all(
        &Path::new(&config.paths.output_dir).join("timeline.bin"),
    );
    assert!(timeline.iter().any(|e| e.text.contains("Pécsen dolgozik")));
    assert!(
        !timeline.iter().any(|e| e.text.contains("repülő autóval")),
        "dream must not reach the timeline"
    );

    let reader = microscope_memory::reader::MicroscopeReader::open(&config).expect("open reader");

    // find_text* — both the plain and the ranked/all variants.
    let mut reader_mut = microscope_memory::reader::MicroscopeReader::open(&config).unwrap();
    assert!(
        reader.find_text("repülő autóval", 10).is_empty(),
        "find_text must not return the dream"
    );
    assert!(
        !reader.find_text("Pécsen dolgozik", 10).is_empty(),
        "find_text must return the fact"
    );
    assert!(
        reader_mut
            .find_text_all_ranked(&config, "repülő autóval", 10)
            .is_empty(),
        "find_text_all_ranked must not return the dream"
    );
    assert!(
        !reader_mut
            .find_text_all_ranked(&config, "Pécsen dolgozik", 10)
            .is_empty(),
        "find_text_all_ranked must return the fact"
    );
    assert!(
        reader
            .find_text_all(&config, "repülő autóval", 10)
            .is_empty(),
        "find_text_all must not return the dream"
    );

    // radial_search around the dream's own coordinates.
    let (dx, dy, dz) = microscope_memory::content_coords_blended_with_config(
        DREAM,
        "long_term",
        config.search.semantic_weight,
        &config.embedding,
    );
    let depth = microscope_memory::auto_depth(DREAM);
    let radial = reader.radial_search(&config, dx, dy, dz, depth, 10.0, 10);
    for hit in radial.all() {
        let text = if hit.is_main {
            reader.text(hit.block_idx).to_string()
        } else {
            entries
                .get(hit.block_idx - 1_000_000)
                .map(|e| e.text.clone())
                .unwrap_or_default()
        };
        assert!(
            !text.contains("repülő autóval"),
            "radial_search must not return the dream, got: {text}"
        );
    }

    // rank_candidates — the shared recall top-8 path.
    let top8 = recall_top8(&config, &reader, "repülő autóval");
    for (_, idx, is_main) in &top8 {
        let text = if *is_main {
            reader.text(*idx).to_string()
        } else {
            entries
                .get(idx - 1_000_000)
                .map(|e| e.text.clone())
                .unwrap_or_default()
        };
        assert!(
            !text.contains("repülő autóval"),
            "recall top-8 must not contain the dream, got: {text}"
        );
    }
    let top8_fact = recall_top8(&config, &reader, "Pécsen dolgozik");
    assert!(
        top8_fact.iter().any(|(_, idx, is_main)| {
            let text = if *is_main {
                reader.text(*idx)
            } else {
                entries
                    .get(idx - 1_000_000)
                    .map(|e| e.text.as_str())
                    .unwrap_or("")
            };
            text.contains("Pécsen dolgozik")
        }),
        "recall top-8 must return the fact"
    );

    // Auto-context: no dream in timeline entries or core memories.
    let output_dir = Path::new(&config.paths.output_dir);
    let ctx =
        microscope_memory::auto_context::build_with_config(output_dir, &reader, &config.search);
    assert!(
        !ctx.timeline_entries
            .iter()
            .any(|e| e.text.contains("repülő autóval")),
        "auto-context timeline must not contain the dream"
    );
    assert!(
        !ctx.core_memories
            .iter()
            .any(|m| m.text.contains("repülő autóval")),
        "auto-context core memories must not contain the dream"
    );
    assert!(
        ctx.core_memories
            .iter()
            .any(|m| m.text.contains("Pécsen dolgozik")),
        "auto-context core memories must contain the fact"
    );
}

#[test]
fn reverie_survives_consolidation_without_becoming_fact() {
    let (_tmp, config) = setup_test_env();
    microscope_memory::build::build(&config, true, false).expect("build failed");
    microscope_memory::store_memory(&config, FACT, "long_term", 8).expect("store fact");
    microscope_memory::store_memory_reverie(&config, DREAM, "long_term", 5).expect("store dream");

    let outcome =
        microscope_memory::build::rebuild_pending(&config, true, false).expect("consolidate");
    assert!(outcome.rebuilt);

    // The append log now holds only the dream (facts were consolidated).
    let append_path = Path::new(&config.paths.output_dir).join("append.bin");
    let entries = microscope_memory::read_append_log(&append_path);
    assert_eq!(entries.len(), 1, "only the dream may survive in the log");
    assert_eq!(entries[0].text, DREAM);
    assert!(entries[0].is_reverie);
    assert!(
        fs::read(&append_path).unwrap().starts_with(b"APv4"),
        "surviving log must be APv4"
    );

    // The rebuilt index has the fact, not the dream.
    let reader = microscope_memory::reader::MicroscopeReader::open(&config).expect("open reader");
    assert!(
        reader.find_text("repülő autóval", 10).is_empty(),
        "rebuilt index must not contain the dream"
    );
    assert!(
        !reader.find_text("Pécsen dolgozik", 10).is_empty(),
        "rebuilt index must contain the fact"
    );
    // And the dream is still invisible through the surviving append log.
    let mut reader_mut = microscope_memory::reader::MicroscopeReader::open(&config).unwrap();
    assert!(reader_mut
        .find_text_all_ranked(&config, "repülő autóval", 10)
        .is_empty());
}

/// Hand-build a minimal MSC4 index: one marker-tagged dream block and one
/// fact block. The migration must stamp the bit on the dream block only.
fn write_mini_index(output_dir: &Path, dream_marker: bool) {
    let fact = "Róbert Pécsen dolgozik";
    let dream = if dream_marker {
        "[ÁLOM] üvegváros a tengerparton"
    } else {
        "üvegváros a tengerparton"
    };
    let mut data: Vec<u8> = Vec::new();
    let mut headers: Vec<u8> = Vec::new();
    for (i, text) in [fact, dream].iter().enumerate() {
        let bytes = text.as_bytes();
        let offset = data.len() as u32;
        data.extend_from_slice(bytes);
        let mut hdr = [0u8; 50];
        hdr[0..4].copy_from_slice(&0.25f32.to_le_bytes());
        hdr[4..8].copy_from_slice(&0.25f32.to_le_bytes());
        hdr[8..12].copy_from_slice(&0.25f32.to_le_bytes());
        hdr[12..16].copy_from_slice(&0.5f32.to_le_bytes()); // zoom = depth/8
        hdr[16] = 4; // depth
        hdr[17] = 3; // layer long_term
        hdr[18..22].copy_from_slice(&offset.to_le_bytes());
        hdr[22..24].copy_from_slice(&(bytes.len() as u16).to_le_bytes());
        hdr[24..28].copy_from_slice(&0u32.to_le_bytes()); // parent
        hdr[28..30].copy_from_slice(&0u16.to_le_bytes()); // child_count
        hdr[32..48].copy_from_slice(&[0u8; 16]); // project GLOBAL
        hdr[48] = 5; // importance
        hdr[49] = 0; // flags
        let _ = i;
        headers.extend_from_slice(&hdr);
    }
    fs::write(output_dir.join("data.bin"), &data).unwrap();
    fs::write(output_dir.join("microscope.bin"), &headers).unwrap();
    let mut meta: Vec<u8> = Vec::new();
    meta.extend_from_slice(b"MSC4");
    meta.extend_from_slice(&4u32.to_le_bytes());
    meta.extend_from_slice(&2u32.to_le_bytes()); // block_count
    meta.extend_from_slice(&9u32.to_le_bytes()); // depth_count
    for d in 0..9 {
        if d == 4 {
            meta.extend_from_slice(&0u32.to_le_bytes());
            meta.extend_from_slice(&2u32.to_le_bytes());
        } else {
            meta.extend_from_slice(&0u32.to_le_bytes());
            meta.extend_from_slice(&0u32.to_le_bytes());
        }
    }
    meta.extend_from_slice(&[0u8; 32]); // merkle root (unused by reader)
    meta.extend_from_slice(&[0u8; 32]); // layers hash
    fs::write(output_dir.join("meta.bin"), &meta).unwrap();
}

#[test]
fn migrate_reverie_stamps_marker_blocks_and_append_log() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let output_dir = tmp.path().join("data");
    fs::create_dir_all(&output_dir).unwrap();
    let mut config = microscope_memory::config::Config::default();
    config.paths.output_dir = output_dir.to_string_lossy().to_string();
    config.paths.layers_dir = tmp.path().join("layers").to_string_lossy().to_string();
    config.paths.temp_dir = tmp.path().join("tmp").to_string_lossy().to_string();

    write_mini_index(&output_dir, true);
    // A V3 append log with a marker-tagged dream and a fact.
    let append_path = output_dir.join("append.bin");
    let mut buf: Vec<u8> = Vec::new();
    buf.extend_from_slice(b"APv3");
    for text in ["[ÁLOM] holdfényes kert", "Róbert Pécsen dolgozik"] {
        let tb = text.as_bytes();
        buf.extend_from_slice(&(tb.len() as u32).to_le_bytes());
        buf.push(3);
        buf.push(5);
        buf.push(4);
        buf.extend_from_slice(&[0u8; 16]);
        buf.extend_from_slice(&0.1f32.to_le_bytes());
        buf.extend_from_slice(&0.2f32.to_le_bytes());
        buf.extend_from_slice(&0.3f32.to_le_bytes());
        buf.extend_from_slice(tb);
    }
    fs::write(&append_path, &buf).unwrap();

    let outcome = microscope_memory::reader::migrate_reverie(&config).expect("migrate");
    assert_eq!(outcome.blocks_total, 2);
    assert_eq!(
        outcome.blocks_stamped, 1,
        "only the marker block is stamped"
    );
    assert_eq!(outcome.blocks_skipped_legacy, 0);
    assert_eq!(outcome.append_total, 2);
    assert_eq!(outcome.append_stamped, 1);

    // Idempotent: a second run stamps nothing new.
    let outcome2 = microscope_memory::reader::migrate_reverie(&config).expect("migrate again");
    assert_eq!(outcome2.blocks_stamped, 0);
    assert_eq!(
        outcome2.append_stamped, 1,
        "already-stamped entries stay counted"
    );

    // The stamped block now carries the bit, and find_text still excludes it.
    let reader = microscope_memory::reader::MicroscopeReader::open(&config).expect("open reader");
    assert!(reader.header(1).is_reverie());
    assert!(!reader.header(0).is_reverie());
    assert!(reader.find_text("üvegváros", 10).is_empty());
    assert!(!reader.find_text("Pécsen dolgozik", 10).is_empty());
    let entries = microscope_memory::read_append_log(&append_path);
    assert!(entries[0].is_reverie);
    assert!(!entries[1].is_reverie);
}

#[test]
fn stored_dream_is_listable_from_reverie_ledger() {
    // Regression 2026-12-11: store_memory_reverie wrote only the flagged
    // append entry, never the reverie ledger, so `reverie` listing was
    // empty after a successful dream store.
    let (_tmp, config) = setup_test_env();
    microscope_memory::build::build(&config, true, false).expect("build failed");
    microscope_memory::store_memory_reverie(&config, DREAM, "long_term", 5).expect("store dream");

    let output_dir = Path::new(&config.paths.output_dir);
    let entries = microscope_memory::reverie::load_entries(output_dir);
    assert_eq!(entries.len(), 1, "dream must be in the reverie ledger");
    assert_eq!(entries[0].meaning, DREAM);

    // Same dream stored again the same day does not duplicate the listing.
    microscope_memory::store_memory_reverie(&config, DREAM, "long_term", 5).expect("store again");
    let entries = microscope_memory::reverie::load_entries(output_dir);
    assert_eq!(entries.len(), 1, "ledger dedup by (date, meaning)");
}
