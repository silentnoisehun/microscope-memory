//! GrapeShowerGel bug 4: auto-context redaction must preserve the
//! pre-redaction confidence, and the identity fallback must redact
//! embedded revoked claims like the main core path does.

use std::fs;
use std::path::Path;

fn setup() -> (tempfile::TempDir, microscope_memory::config::Config) {
    let tmp = tempfile::tempdir().expect("temp dir");
    let output_dir = tmp.path().join("data");
    let layers_dir = tmp.path().join("layers");
    fs::create_dir_all(&output_dir).unwrap();
    fs::create_dir_all(&layers_dir).unwrap();
    fs::write(layers_dir.join("identity.txt"), "Alap identitás sor.").unwrap();
    fs::write(layers_dir.join("long_term.txt"), "Alap hosszú távú sor.").unwrap();
    let mut config = microscope_memory::config::Config::default();
    config.paths.layers_dir = layers_dir.to_string_lossy().to_string();
    config.paths.output_dir = output_dir.to_string_lossy().to_string();
    config.paths.temp_dir = tmp.path().join("tmp").to_string_lossy().to_string();
    config.memory_layers.layers = vec!["identity".to_string(), "long_term".to_string()];
    config.embedding.provider = "mock".to_string();
    (tmp, config)
}

const SUMMARY: &str =
    "Összefoglaló: A nyitvatartás hétfőn 8 óra. A telephely Baján van, ez az identitás része.";

fn seed_ledger(output_dir: &Path) {
    use microscope_memory::memory_atom::{record_derived, record_revocation, AtomKind};
    let project = microscope_memory::types::ProjectId::GLOBAL;
    let wrong = microscope_memory::memory_atom::record_atom(
        output_dir,
        &project.0,
        "A nyitvatartás hétfőn 8 óra.",
        AtomKind::Fact,
        "nyitvatartás hétfő",
        "test",
        80,
        None,
    )
    .unwrap();
    let right = microscope_memory::memory_atom::record_atom(
        output_dir,
        &project.0,
        "A telephely Baján van, ez az identitás része.",
        AtomKind::Fact,
        "telephely",
        "test",
        90,
        None,
    )
    .unwrap();
    record_derived(
        output_dir,
        &project.0,
        SUMMARY,
        AtomKind::Observation,
        "telephely összefoglaló",
        "test",
        77,
        &[wrong.id, right.id],
    )
    .unwrap();
    record_revocation(output_dir, &project.0, wrong.id, "test", "téves idő").unwrap();
}

#[test]
fn grape_core_redaction_preserves_confidence() {
    let (_tmp, config) = setup();
    microscope_memory::build::build(&config, true, false).expect("build");
    microscope_memory::store_memory(&config, SUMMARY, "long_term", 8).expect("store");
    let output_dir = Path::new(&config.paths.output_dir);
    seed_ledger(output_dir);
    let reader = microscope_memory::reader::MicroscopeReader::open(&config).expect("reader");
    let ctx =
        microscope_memory::auto_context::build_with_config(output_dir, &reader, &config.search);
    let entry = ctx
        .core_memories
        .iter()
        .find(|m| m.text.contains("telephely Baján"))
        .expect("summary in core memories");
    assert!(
        !entry.text.contains("8 óra"),
        "revoked claim must be redacted: {}",
        entry.text
    );
    assert_eq!(
        entry.confidence,
        Some(77),
        "confidence must survive redaction"
    );
}

#[test]
fn grape_identity_fallback_redacts_revoked_claim() {
    let (_tmp, config) = setup();
    microscope_memory::build::build(&config, true, false).expect("build");
    // imp 6 < core threshold, identity layer: only reachable via fallback.
    microscope_memory::store_memory(&config, SUMMARY, "identity", 6).expect("store");
    let output_dir = Path::new(&config.paths.output_dir);
    seed_ledger(output_dir);
    let reader = microscope_memory::reader::MicroscopeReader::open(&config).expect("reader");
    let ctx =
        microscope_memory::auto_context::build_with_config(output_dir, &reader, &config.search);
    let entry = ctx
        .core_memories
        .iter()
        .find(|m| m.text.contains("telephely Baján"))
        .expect("summary via identity fallback");
    assert!(
        !entry.text.contains("8 óra"),
        "fallback must redact revoked claim: {}",
        entry.text
    );
    assert!(entry.text.contains("[visszavonva]"));
}
