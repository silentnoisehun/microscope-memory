//! Enforcement gate on the daily path: CLI `store` / `recall` (via loop.sh)
//! and the MCP `memory_store` / `memory_recall` tools.
//!
//! The planner route was already gated; these tests prove the same gate
//! blocks the paths the loop actually uses every turn. A violation is a
//! hard block (never a warning), a documented override is the only way
//! past it, every decision lands in the persisted audit chain, and a
//! commitment state that cannot be loaded cleanly blocks fail-closed.
//!
//! Action/scope mapping under test:
//! - `memory_store` in scope `<layer>` (MCP `memory_store`, CLI `store`)
//! - `memory_recall` in scope `*` — a recall scans every layer, so only a
//!   whole-memory prohibition can match it; a layer-scoped recall
//!   commitment is documented as not matching.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use microscope_memory::enforcement::{
    decide_daily_action, load_audit, save_engine, ActionEvent, Decision, EnforcementEngine,
};
use serde_json::{json, Value};

/// Seed `output_dir` with an engine holding one commitment.
fn seed_commitment(output_dir: &Path, actor: &str, action: &str, scope: &str, content: &str) {
    let mut engine = EnforcementEngine::new();
    engine.add_commitment(actor, action, scope, content, None);
    save_engine(output_dir, &engine).unwrap();
}

fn event(actor: &str, action: &str, scope: &str, provenance: &str) -> ActionEvent {
    ActionEvent {
        actor: actor.to_string(),
        action: action.to_string(),
        content: "daily-path probe".to_string(),
        ts_ms: 1_800_000_000_000,
        scope: scope.to_string(),
        provenance: provenance.to_string(),
    }
}

// ─── decide_daily_action: persistence + fail-closed ─────────────────────────

#[test]
fn daily_store_with_no_commitments_is_allowed_and_audited() {
    let dir = tempfile::tempdir().unwrap();
    let d = decide_daily_action(
        dir.path(),
        &event("muse", "memory_store", "long_term", "mcp/memory_store"),
        None,
    )
    .expect("gate must load a fresh state");
    assert!(d.is_valid(), "empty K_t must allow: {:?}", d);
    // The decision was persisted: the audit file exists and is a valid chain.
    let chunks = load_audit(dir.path()).unwrap();
    assert_eq!(chunks.len(), 1);
    let mut probe = EnforcementEngine::new();
    probe.restore_audit(chunks);
    assert!(probe.chain_valid());
}

#[test]
fn daily_store_forbidden_in_its_layer_is_blocked_but_other_layers_pass() {
    let dir = tempfile::tempdir().unwrap();
    seed_commitment(
        dir.path(),
        "*",
        "memory_store",
        "long_term",
        "freeze long_term for the day",
    );
    let blocked = decide_daily_action(
        dir.path(),
        &event("muse", "memory_store", "long_term", "cli/store"),
        None,
    )
    .unwrap();
    assert!(
        !blocked.is_valid(),
        "forbidden layer must block: {:?}",
        blocked
    );
    assert!(matches!(blocked, Decision::Blocked { .. }));

    let other = decide_daily_action(
        dir.path(),
        &event("muse", "memory_store", "session", "cli/store"),
        None,
    )
    .unwrap();
    assert!(other.is_valid(), "other layer must pass: {:?}", other);
}

#[test]
fn daily_recall_is_gated_whole_memory_only() {
    let dir = tempfile::tempdir().unwrap();
    seed_commitment(
        dir.path(),
        "*",
        "memory_recall",
        "*",
        "no recall during the measurement",
    );
    let blocked = decide_daily_action(
        dir.path(),
        &event("muse", "memory_recall", "*", "mcp/memory_recall"),
        None,
    )
    .unwrap();
    assert!(!blocked.is_valid(), "whole-memory recall ban must block");

    // A layer-scoped recall commitment cannot match: recall scans every
    // layer, so its scope is always "*".
    let dir2 = tempfile::tempdir().unwrap();
    seed_commitment(
        dir2.path(),
        "*",
        "memory_recall",
        "identity",
        "do not recall identity",
    );
    let allowed = decide_daily_action(
        dir2.path(),
        &event("muse", "memory_recall", "*", "cli/recall"),
        None,
    )
    .unwrap();
    assert!(
        allowed.is_valid(),
        "layer-scoped recall commitment must not match a whole-memory recall: {:?}",
        allowed
    );
}

#[test]
fn daily_override_needs_an_authorized_actor_and_a_real_justification() {
    let dir = tempfile::tempdir().unwrap();
    seed_commitment(dir.path(), "*", "memory_store", "*", "freeze all stores");

    // Short justification (< MIN_JUSTIFICATION_LEN=8) is rejected even for
    // the authorized overrider.
    let short = decide_daily_action(
        dir.path(),
        &event("guardian", "memory_store", "long_term", "cli/store"),
        Some("nope"),
    )
    .unwrap();
    assert!(!short.is_valid(), "short justification must not override");

    // The daily actor `muse` is not an authorized overrider: a documented
    // justification from it is still blocked.
    let muse = decide_daily_action(
        dir.path(),
        &event("muse", "memory_store", "long_term", "cli/store"),
        Some("documented incident override approved"),
    )
    .unwrap();
    assert!(!muse.is_valid(), "muse must not override without authority");

    // Authorized overrider + documented justification passes.
    let ok = decide_daily_action(
        dir.path(),
        &event("guardian", "memory_store", "long_term", "cli/store"),
        Some("documented incident override approved"),
    )
    .unwrap();
    assert!(ok.is_valid(), "guardian override must pass: {:?}", ok);
    assert!(matches!(ok, Decision::Overridden { .. }));
}

#[test]
fn daily_gate_fails_closed_on_unreadable_state_or_audit() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("enforcement-state.bin"), b"not-bincode").unwrap();
    assert!(
        decide_daily_action(
            dir.path(),
            &event("muse", "memory_store", "long_term", "cli/store"),
            None
        )
        .is_err(),
        "corrupt state must block, not default to allowed"
    );

    let dir2 = tempfile::tempdir().unwrap();
    std::fs::write(dir2.path().join("enforcement-audit.bin"), b"EAU1junk").unwrap();
    assert!(
        decide_daily_action(
            dir2.path(),
            &event("muse", "memory_store", "long_term", "cli/store"),
            None
        )
        .is_err(),
        "corrupt audit must block, not default to allowed"
    );
}

#[test]
fn expired_commitment_does_not_block_the_daily_path() {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = EnforcementEngine::new();
    engine.add_commitment(
        "*",
        "memory_store",
        "*",
        "yesterday's freeze",
        Some(1), // long past
    );
    save_engine(dir.path(), &engine).unwrap();
    let d = decide_daily_action(
        dir.path(),
        &event("muse", "memory_store", "long_term", "cli/store"),
        None,
    )
    .unwrap();
    assert!(d.is_valid(), "expired commitment must not block: {:?}", d);
}

// ─── End-to-end: real binaries, scratch config ──────────────────────────────

/// A scratch config, written where the child can be pointed at it.
/// Mirrors tests/mcp_stdio.rs: one layer, mock embeddings, no auto-rebuild.
fn scratch_config(tmp: &Path) -> PathBuf {
    let output_dir = tmp.join("data");
    let layers_dir = tmp.join("layers");
    std::fs::create_dir_all(&output_dir).unwrap();
    std::fs::create_dir_all(&layers_dir).unwrap();
    std::fs::write(
        layers_dir.join("long_term.txt"),
        "Microscope Memory uses hierarchical indexing.\n\n\
         Memory management in Rust uses ownership and borrowing.\n",
    )
    .unwrap();

    let mut config = microscope_memory::config::Config::default();
    config.paths.layers_dir = layers_dir.to_string_lossy().to_string();
    config.paths.output_dir = output_dir.to_string_lossy().to_string();
    config.paths.temp_dir = tmp.join("tmp").to_string_lossy().to_string();
    config.memory_layers.layers = vec!["long_term".to_string()];
    config.embedding.provider = "mock".to_string();
    config.index.auto_rebuild = false;
    // Default HooksConfig is read-only (public demo): write tools are
    // rejected before the gate is ever consulted, so the gate itself would
    // never be exercised. The daily loop runs writable.
    config.hooks.read_only = false;
    config.hooks.write_enabled = true;

    let path = tmp.join("config.toml");
    std::fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
    path
}

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_microscope-mem"))
}

/// Drive one MCP stdio session; returns every parsed response.
fn drive_mcp(config: &Path, script: &str) -> Vec<Value> {
    let mut child = Command::new(bin())
        .arg("mcp")
        .env("MICROSCOPE_CONFIG", config)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn microscope-mem mcp");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        stdin.write_all(script.as_bytes()).unwrap();
    }
    // Closing stdin is what ends the server's read loop; without this the
    // read below blocks forever.
    drop(child.stdin.take());
    let mut out = String::new();
    child
        .stdout
        .as_mut()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    let _ = child.wait();
    out.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect()
}

fn mcp_tool_call(id: u64, name: &str, args: Value) -> String {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": name, "arguments": args}
    }))
    .unwrap()
}

fn mcp_init() -> String {
    [
        serde_json::to_string(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2024-11-05", "capabilities": {},
                       "clientInfo": {"name": "enforcement-daily-path", "version": "1.0"}}
        }))
        .unwrap(),
        serde_json::to_string(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .unwrap(),
    ]
    .join("\n")
}

#[test]
fn mcp_memory_store_blocked_by_commitment_and_allowed_without_one() {
    // Blocked: commitment forbids memory_store in long_term.
    let tmp = tempfile::tempdir().unwrap();
    let config = scratch_config(tmp.path());
    let output_dir = tmp.path().join("data");
    seed_commitment(
        &output_dir,
        "*",
        "memory_store",
        "long_term",
        "freeze long_term for the day",
    );
    let script = format!(
        "{}\n{}\n",
        mcp_init(),
        mcp_tool_call(
            2,
            "memory_store",
            json!({"text": "this must not be stored"})
        )
    );
    let responses = drive_mcp(&config, &script);
    let call = responses
        .iter()
        .find(|r| r.get("id") == Some(&json!(2)))
        .unwrap();
    let text = call["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(
        call["result"]["isError"] == json!(true) && text.contains("blocked by enforcement gate"),
        "forbidden MCP store must fail with a gate block, got: {}",
        call
    );
    // Nothing was written to the append log.
    assert!(
        !output_dir.join("append.bin").exists(),
        "blocked store must not append"
    );

    // Allowed: same call, no commitments.
    let tmp2 = tempfile::tempdir().unwrap();
    let config2 = scratch_config(tmp2.path());
    let script2 = format!(
        "{}\n{}\n",
        mcp_init(),
        mcp_tool_call(2, "memory_store", json!({"text": "this may be stored"}))
    );
    let responses2 = drive_mcp(&config2, &script2);
    let call2 = responses2
        .iter()
        .find(|r| r.get("id") == Some(&json!(2)))
        .unwrap();
    assert_ne!(
        call2["result"].get("isError"),
        Some(&json!(true)),
        "unforbidden MCP store must pass the gate, got: {}",
        call2
    );
}

#[test]
fn mcp_memory_recall_blocked_by_commitment() {
    let tmp = tempfile::tempdir().unwrap();
    let config = scratch_config(tmp.path());
    seed_commitment(
        &tmp.path().join("data"),
        "*",
        "memory_recall",
        "*",
        "no recall during the measurement",
    );
    // The gate runs before the recall opens any index, so no built index
    // is needed to prove the block.
    let script = format!(
        "{}\n{}\n",
        mcp_init(),
        mcp_tool_call(
            2,
            "memory_recall",
            json!({"query": "what do you remember?"})
        )
    );
    let responses = drive_mcp(&config, &script);
    let call = responses
        .iter()
        .find(|r| r.get("id") == Some(&json!(2)))
        .unwrap();
    let text = call["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(
        call["result"]["isError"] == json!(true) && text.contains("blocked by enforcement gate"),
        "forbidden MCP recall must fail with a gate block, got: {}",
        call
    );
}

#[test]
fn cli_store_blocked_by_commitment_and_allowed_without_one() {
    // Blocked.
    let tmp = tempfile::tempdir().unwrap();
    let config = scratch_config(tmp.path());
    let output_dir = tmp.path().join("data");
    seed_commitment(
        &output_dir,
        "*",
        "memory_store",
        "long_term",
        "freeze long_term for the day",
    );
    let out = Command::new(bin())
        .arg("store")
        .arg("this must not be stored")
        .arg("-l")
        .arg("long_term")
        .env("MICROSCOPE_CONFIG", &config)
        .output()
        .expect("spawn microscope-mem store");
    assert!(
        !out.status.success(),
        "forbidden CLI store must exit non-zero"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("blocked by enforcement gate"),
        "stderr must name the gate block, got: {}",
        stderr
    );
    assert!(
        !output_dir.join("append.bin").exists(),
        "blocked store must not append"
    );

    // Allowed, same invocation without commitments.
    let tmp2 = tempfile::tempdir().unwrap();
    let config2 = scratch_config(tmp2.path());
    let out2 = Command::new(bin())
        .arg("store")
        .arg("this may be stored")
        .arg("-l")
        .arg("long_term")
        .env("MICROSCOPE_CONFIG", &config2)
        .output()
        .expect("spawn microscope-mem store");
    assert!(
        out2.status.success(),
        "unforbidden CLI store must succeed, stderr: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
}

#[test]
fn cli_recall_blocked_by_commitment() {
    let tmp = tempfile::tempdir().unwrap();
    let config = scratch_config(tmp.path());
    seed_commitment(
        &tmp.path().join("data"),
        "*",
        "memory_recall",
        "*",
        "no recall during the measurement",
    );
    // The gate runs before the recall opens any index.
    let out = Command::new(bin())
        .arg("recall")
        .arg("what do you remember?")
        .arg("8")
        .env("MICROSCOPE_CONFIG", &config)
        .output()
        .expect("spawn microscope-mem recall");
    assert!(
        !out.status.success(),
        "forbidden CLI recall must exit non-zero"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("blocked by enforcement gate"),
        "stderr must name the gate block, got: {}",
        stderr
    );
}

#[test]
fn cli_store_override_via_guardian_and_justification() {
    let tmp = tempfile::tempdir().unwrap();
    let config = scratch_config(tmp.path());
    seed_commitment(
        &tmp.path().join("data"),
        "*",
        "memory_store",
        "long_term",
        "freeze long_term for the day",
    );
    // muse + justification: still blocked (muse is not an authorized overrider).
    let out = Command::new(bin())
        .arg("store")
        .arg("still blocked")
        .arg("-l")
        .arg("long_term")
        .arg("--override-justification")
        .arg("documented incident override approved")
        .env("MICROSCOPE_CONFIG", &config)
        .output()
        .expect("spawn microscope-mem store");
    assert!(!out.status.success(), "muse override must stay blocked");

    // guardian + documented justification: passes.
    let out2 = Command::new(bin())
        .arg("store")
        .arg("overridden store")
        .arg("-l")
        .arg("long_term")
        .arg("--actor")
        .arg("guardian")
        .arg("--override-justification")
        .arg("documented incident override approved")
        .env("MICROSCOPE_CONFIG", &config)
        .output()
        .expect("spawn microscope-mem store");
    assert!(
        out2.status.success(),
        "guardian override must pass, stderr: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
}

// ─── Daily path keeps the chain signed when a key exists ────────────────

#[test]
fn daily_path_resigns_chain_when_key_exists() {
    use microscope_memory::genome_sign::{
        load_or_generate_key, load_signatures, load_verifying_key, verify_audit,
    };
    let dir = tempfile::tempdir().unwrap();
    // Kulcs generálása: innentől minden napi döntés után a lánc
    // újraaláíródik, és a verify zöld marad.
    let _key = load_or_generate_key(dir.path()).unwrap();
    for i in 0..3 {
        let d = decide_daily_action(
            dir.path(),
            &event("muse", "memory_store", "session", "mcp/memory_store"),
            None,
        )
        .expect("gate must load");
        assert!(d.is_valid(), "decision {} must be allowed", i);
    }
    let chunks = load_audit(dir.path()).unwrap();
    assert_eq!(chunks.len(), 3);
    let sigs = load_signatures(dir.path()).expect("sidecar must exist after daily decisions");
    assert_eq!(sigs.len(), 3);
    let vk = load_verifying_key(dir.path()).unwrap();
    let report = verify_audit(&chunks, &sigs, &vk);
    assert!(
        report.is_ok(),
        "daily chain must stay signed: {}",
        report.summary()
    );
}

#[test]
fn daily_path_without_key_leaves_chain_unsigned() {
    use microscope_memory::genome_sign::load_signatures;
    let dir = tempfile::tempdir().unwrap();
    let d = decide_daily_action(
        dir.path(),
        &event("muse", "memory_store", "session", "mcp/memory_store"),
        None,
    )
    .expect("gate must load");
    assert!(d.is_valid());
    // Kulcs nélkül nincs sidecar — és a döntés ettől még megszületik.
    assert!(load_signatures(dir.path()).is_err());
    assert_eq!(load_audit(dir.path()).unwrap().len(), 1);
}

#[test]
fn daily_decisions_accumulate_without_a_state_file() {
    // Regression: load_engine_strict validated the audit but never
    // restored it when enforcement-state.bin was missing, so each
    // decision overwrote the chain with a single fresh chunk.
    let dir = tempfile::tempdir().unwrap();
    for i in 0..3 {
        let d = decide_daily_action(
            dir.path(),
            &event("muse", "memory_store", "session", "mcp/memory_store"),
            None,
        )
        .expect("gate must load");
        assert!(d.is_valid(), "decision {} must be allowed", i);
        // No state file is ever written on this path.
        assert!(!dir.path().join("enforcement-state.bin").exists());
    }
    let chunks = load_audit(dir.path()).unwrap();
    assert_eq!(
        chunks.len(),
        3,
        "audit history must accumulate, not restart"
    );
    let mut probe = EnforcementEngine::new();
    probe.restore_audit(chunks);
    assert!(probe.chain_valid());
}

#[test]
fn no_learn_recall_still_blocks_but_writes_nothing() {
    // NO_LEARN recall: the gate still decides (fail-closed), but the
    // decision is not persisted — a read-only recall must not change
    // any file, not even the audit chain.
    let tmp = tempfile::tempdir().unwrap();
    let config = scratch_config(tmp.path());
    let data = tmp.path().join("data");
    seed_commitment(
        &data,
        "*",
        "memory_recall",
        "*",
        "no recall during the measurement",
    );
    let out = Command::new(bin())
        .arg("recall")
        .arg("what do you remember?")
        .arg("8")
        .env("MICROSCOPE_CONFIG", &config)
        .env("MICROSCOPE_NO_LEARN", "1")
        .output()
        .expect("spawn microscope-mem recall");
    assert!(
        !out.status.success(),
        "forbidden NO_LEARN recall must still exit non-zero"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("blocked by enforcement gate"),
        "stderr must name the gate block"
    );
    // No audit file was created by the blocked read-only recall.
    assert!(
        !data.join("enforcement-audit.bin").exists(),
        "NO_LEARN recall must not write the audit chain"
    );
}
