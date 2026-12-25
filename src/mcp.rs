//! Native MCP (Model Context Protocol) server for Microscope Memory.
//!
//! Implements JSON-RPC 2.0 over stdio with the MCP tool-calling protocol.
//! Replaces the Python MCP server with a native Rust implementation.
//!
//! Not available on WASM targets (no stdio).

use crate::config::Config;
use crate::reader::MicroscopeReader;
use crate::{
    read_append_log, store_derived_memory, store_memory, store_memory_reverie,
    store_memory_with_embedding, store_memory_with_status, LAYER_NAMES,
};
use microscope_hooks::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

fn cached_reader_map() -> &'static Mutex<HashMap<std::path::PathBuf, crate::bridge::CachedReader>> {
    static MAP: OnceLock<Mutex<HashMap<std::path::PathBuf, crate::bridge::CachedReader>>> =
        OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn open_cached_reader(config: &Config) -> Result<Arc<MicroscopeReader>, String> {
    let key = std::path::PathBuf::from(&config.paths.output_dir);
    let cache = {
        let mut map = cached_reader_map()
            .lock()
            .map_err(|_| "mcp reader cache lock poisoned".to_string())?;
        map.entry(key).or_default().clone()
    };
    cache.get(config)
}

fn invalidate_cached_reader(config: &Config) {
    let key = std::path::PathBuf::from(&config.paths.output_dir);
    if let Ok(map) = cached_reader_map().lock() {
        if let Some(cache) = map.get(&key) {
            cache.invalidate();
        }
    }
}

/// Tools that mutate memory or run side-effecting operations. Hidden from
/// `tools/list` and rejected by `tools/call` in read-only (public demo) mode.
const WRITE_TOOLS: &[&str] = &[
    "memory_store",
    "memory_build",
    "memory_rebuild",
    "memory_consolidate",
    "memory_dream",
    "memory_store_data",
    "memory_session_context",
    "memory_evidence_link",
    "memory_evidence_refute",
    "memory_autonomous",
    "memory_resolve_loop",
    "memory_fingerprint",
    "memory_code_store",
    "memory_code_graph",
    "memory_entity_declare",
    "memory_entity_link",
    "memory_self_link",
    "feeling_remember",
    "feeling_correct",
    "feeling_cryo",
];

/// Maximum framed MCP message body (16 MiB). Prevents unbounded allocation
/// from a malicious or broken `Content-Length` header.
const MAX_MESSAGE_LEN: usize = 16 * 1024 * 1024; // 16 MiB

/// Maximum MCP header section size (64 KiB). Prevents unbounded memory growth
/// from a client that never terminates its header lines.
const MAX_HEADER_LEN: usize = 64 * 1024; // 64 KiB

/// Run the MCP server on stdio (blocking).
pub fn run(config: Config) {
    // Force UTF-8 console on Windows (CP_UTF8 = 65001)
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::SetConsoleCP(65001);
        windows_sys::Win32::System::Console::SetConsoleOutputCP(65001);
    }

    // Initialize hook manager
    let mut hook_config = if config.hooks.read_only {
        HookConfig::read_only()
    } else if config.hooks.write_enabled {
        HookConfig::full()
    } else {
        HookConfig::default()
    };
    hook_config.min_importance = config.hooks.min_importance;
    let hook_manager = HookManager::new(hook_config);
    let mut session_started = false;

    eprintln!(
        "[hooks] manager initialized (read_only={}, write_enabled={}, enabled={}, min_importance={})",
        config.hooks.read_only, config.hooks.write_enabled, config.hooks.enabled, config.hooks.min_importance
    );

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut stdout = stdout.lock();

    loop {
        let incoming = match read_message(&mut reader) {
            Ok(Some(msg)) => msg,
            Ok(None) => break,
            Err(e) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": format!("Read error: {}", e) }
                });
                let _ = write_message(&mut stdout, &err, true);
                continue;
            }
        };

        let request = match serde_json::from_str::<Value>(&incoming.payload) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": format!("Parse error: {}", e) }
                });
                let _ = write_message(&mut stdout, &err, incoming.framed);
                continue;
            }
        };

        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(|m| m.as_str()).unwrap_or("");

        // Run on_session_start on first initialize
        if method == "initialize" && !session_started {
            let ctx = HookContext::new(HookEvent::SessionStart);
            let _ = hook_manager.execute(HookEvent::SessionStart, ctx);
            session_started = true;
            eprintln!("[hooks] session started");
        }

        let response = match method {
            "initialize" => handle_initialize(&id),
            "initialized" => continue,
            "tools/list" => crate::mcp_schema::handle_tools_list(&id, &config),
            "tools/call" => handle_tools_call_with_hooks(&id, &request, &config, &hook_manager),
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            "notifications/cancelled" | "notifications/initialized" => continue,
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {}", method) }
            }),
        };

        let _ = write_message(&mut stdout, &response, incoming.framed);
    }
}

fn handle_tools_call_with_hooks(
    id: &Value,
    request: &Value,
    config: &Config,
    hook_manager: &HookManager,
) -> Value {
    let params = request.get("params").cloned().unwrap_or(json!({}));
    let tool_name = params
        .get("name")
        .and_then(|n: &Value| n.as_str())
        .unwrap_or("");
    let args = params.get("arguments").cloned().unwrap_or(json!({}));

    // In read-only (public demo) mode, reject any write/mutating tool call.
    if config.hooks.read_only && is_write_tool(tool_name) {
        return json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{ "type": "text", "text": format!(
                    "Error: tool '{}' is disabled in read-only (public demo) mode",
                    tool_name
                ) }],
                "isError": true
            }
        });
    }

    // Run before_tool_call hook
    let before_ctx = HookContext::new(HookEvent::BeforeToolCall).with_tool(tool_name, args.clone());
    let _ = hook_manager.execute(HookEvent::BeforeToolCall, before_ctx);

    // Execute the tool
    let result = match tool_name {
        "memory_status" => tool_status(config),
        "feeling_remember" => tool_feeling_remember(config, &args),
        "feeling_recall" => tool_feeling_recall(config, &args),
        "feeling_correct" => tool_feeling_correct(config, &args),
        "feeling_status" => tool_feeling_status(config),
        "feeling_cryo" => tool_feeling_cryo(config, &args),
        "memory_store" => tool_store(config, &args),
        "memory_recall" => tool_recall(config, &args),
        "memory_find" => tool_find(config, &args),
        "memory_mql_query" => tool_mql_query(config, &args),
        "memory_build" => tool_build(config, &args),
        "memory_look" => tool_look(config, &args),
        "memory_session_log" => tool_session_log(config, &args),
        "memory_consolidate" => tool_consolidate(config, &args),
        "memory_dream" => tool_dream(config, &args),
        "memory_session_context" => tool_session_context(config, &args),
        "memory_ping" => tool_ping(config, &args),
        "memory_auto_context" => tool_auto_context(config, &args),
        "memory_timeline" => tool_timeline(config, &args),
        "memory_loops" => tool_loops(config, &args),
        "memory_resolve_loop" => tool_resolve_loop(config, &args),
        "memory_radial" => tool_radial(config, &args),
        "memory_soft" => tool_soft(config, &args),
        "memory_think" => tool_think(config, &args),
        "memory_hebbian" => tool_hebbian(config, &args),
        "memory_hottest" => tool_hottest(config, &args),
        "memory_archetypes" => tool_archetypes(config, &args),
        "memory_patterns" => tool_patterns(config, &args),
        "memory_attention" => tool_attention(config, &args),
        "memory_introspect" => tool_introspect(config, &args),
        "memory_self_model" => tool_self_model(config, &args),
        "memory_curiosity" => tool_curiosity(config, &args),
        "memory_monologue" => tool_monologue(config, &args),
        "memory_stories" => tool_stories(config, &args),
        "memory_daydream" => tool_daydream(config, &args),
        "memory_hyperfocus" => tool_hyperfocus(config, &args),
        "memory_emotional_field" => tool_emotional_field(config, &args),
        "memory_embed" => tool_embed(config, &args),
        "memory_similar" => tool_similar(config, &args),
        "memory_links" => tool_links(config, &args),
        "memory_fingerprint" => tool_fingerprint(config, &args),
        "memory_dream_log" => tool_dream_log(config, &args),
        "memory_resonance" => tool_resonance(config, &args),
        "memory_mirror" => tool_mirror(config, &args),
        "memory_predictions" => tool_predictions(config, &args),
        "memory_paths" => tool_paths(config, &args),
        "memory_temporal_patterns" => tool_temporal_patterns(config, &args),
        "memory_modalities" => tool_modalities(config, &args),
        "memory_doctor" => tool_doctor(config, &args),
        "memory_rebuild" => tool_rebuild(config, &args),
        "memory_store_data" => tool_store_data(config, &args),
        "memory_resonant" => tool_resonant(config, &args),
        "memory_autonomous" => tool_autonomous(config, &args),
        "memory_consciousness" => tool_consciousness(config, &args),
        "memory_evidence_show" => tool_evidence_show(config, &args),
        "memory_evidence_link" => tool_evidence_link(config, &args),
        "memory_evidence_refute" => tool_evidence_refute(config, &args),
        "memory_evidence_audit" => tool_evidence_audit(config, &args),
        "memory_evidence_gates" => tool_evidence_gates(config, &args),
        "memory_code_store" => tool_code_store(config, &args),
        "memory_code_recall" => tool_code_recall(config, &args),
        "memory_code_symbol" => tool_code_symbol(config, &args),
        "memory_code_stats" => tool_code_stats(config),
        "memory_code_graph" => tool_code_graph(config, &args),
        "memory_as_of" => tool_as_of(config, &args),
        "memory_entity" => tool_entity(config, &args),
        "memory_entity_declare" => tool_entity_declare(config, &args),
        "memory_entity_link" => tool_entity_link(config, &args),
        "memory_self_link" => tool_self_link(config, &args),
        "memory_self_recall" => tool_self_recall(config, &args),
        "memory_dimensions" => tool_dimensions(),
        _ => Err(format!("Unknown tool: {}", tool_name)),
    };

    match result {
        Ok(content) => {
            // Run after_tool_call hook
            let after_ctx = HookContext::new(HookEvent::AfterToolCall)
                .with_tool(tool_name, args)
                .with_response(&content);
            let hook_ctx = hook_manager.execute(HookEvent::AfterToolCall, after_ctx);
            if !hook_ctx.memory_candidates.is_empty() {
                eprintln!(
                    "[hooks] after_tool_call: {} candidate(s) from '{}'",
                    hook_ctx.memory_candidates.len(),
                    tool_name
                );
            }

            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "content": [{ "type": "text", "text": content }]
                }
            })
        }
        Err(e) => {
            // Run on_error hook
            let err_ctx = HookContext::new(HookEvent::Error)
                .with_tool(tool_name, args)
                .with_error(&e, "TOOL_ERROR");
            let hook_ctx = hook_manager.execute(HookEvent::Error, err_ctx);
            if !hook_ctx.memory_candidates.is_empty() {
                eprintln!("[hooks] on_error: stored error trace for '{}'", tool_name);
            }

            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "content": [{ "type": "text", "text": format!("Error: {}", e) }],
                    "isError": true
                }
            })
        }
    }
}

struct IncomingMessage {
    payload: String,
    framed: bool,
}

fn read_message<R: BufRead + Read>(reader: &mut R) -> io::Result<Option<IncomingMessage>> {
    // Read first non-empty line as raw bytes (Windows console may not be UTF-8)
    let first_line = loop {
        let mut buf = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            let n = reader.read(&mut byte)?;
            if n == 0 {
                return Ok(None);
            }
            if byte[0] == b'\n' {
                break;
            }
            if byte[0] != b'\r' {
                buf.push(byte[0]);
                if buf.len() > MAX_HEADER_LEN {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("MCP header line exceeds maximum allowed {}", MAX_HEADER_LEN),
                    ));
                }
            }
        }
        if !buf.is_empty() {
            break String::from_utf8(buf)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid UTF-8"))?;
        }
    };

    if first_line.starts_with('{') {
        return Ok(Some(IncomingMessage {
            payload: first_line,
            framed: false,
        }));
    }

    let mut content_length: Option<usize> = None;
    parse_header_line(&first_line, &mut content_length);

    let mut header_line = String::new();
    loop {
        header_line.clear();
        let bytes = reader.read_line(&mut header_line)?;
        if bytes == 0 {
            break;
        }
        if header_line.len() > MAX_HEADER_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("MCP header line exceeds maximum allowed {}", MAX_HEADER_LEN),
            ));
        }
        if header_line == "\r\n" || header_line == "\n" {
            break;
        }
        parse_header_line(&header_line, &mut content_length);
    }

    let len = content_length.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Missing Content-Length header in framed MCP message",
        )
    })?;

    if len > MAX_MESSAGE_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Content-Length {} exceeds maximum allowed {}",
                len, MAX_MESSAGE_LEN
            ),
        ));
    }

    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    let payload = String::from_utf8(body)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid UTF-8 JSON payload"))?;

    Ok(Some(IncomingMessage {
        payload,
        framed: true,
    }))
}

fn parse_header_line(line: &str, content_length: &mut Option<usize>) {
    let lower = line.to_ascii_lowercase();
    if lower.starts_with("content-length:") {
        let value = line
            .split_once(':')
            .map(|(_, v)| v.trim())
            .and_then(|v| v.parse::<usize>().ok());
        if let Some(v) = value {
            *content_length = Some(v);
        }
    }
}

fn write_message<W: Write>(writer: &mut W, response: &Value, framed: bool) -> io::Result<()> {
    if framed {
        let payload = response.to_string();
        write!(
            writer,
            "Content-Length: {}\r\n\r\n{}",
            payload.len(),
            payload
        )?;
    } else {
        writeln!(writer, "{}", response)?;
    }
    writer.flush()
}

fn handle_initialize(id: &Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "protocolVersion": "2024-11-05",
            "capabilities": {
                "tools": {}
            },
            "serverInfo": {
                "name": "microscope-memory",
                "version": env!("CARGO_PKG_VERSION")
            }
        }
    })
}

/// Returns `true` if a tool name is a write/mutating tool that must be hidden
/// when the server runs in read-only (public demo) mode.
pub(crate) fn is_write_tool(name: &str) -> bool {
    WRITE_TOOLS.contains(&name)
}

fn tool_status(config: &Config) -> Result<String, String> {
    let reader = open_cached_reader(config)?;

    let append_path = Path::new(&config.paths.output_dir).join("append.bin");
    let appended = read_append_log(&append_path);

    let mut depth_info = String::new();
    for (d, &(_start, count)) in reader.depth_ranges.iter().enumerate() {
        if count > 0 {
            depth_info.push_str(&format!("  D{}: {} blocks\n", d, count));
        }
    }

    let hdr_kb = (reader.block_count * crate::HEADER_SIZE) as f64 / 1024.0;
    let data_kb = reader.data.len() as f64 / 1024.0;

    let embedding_provider = &config.embedding.provider;
    let use_gpu = config.embedding.use_gpu;
    let gpu_status = if use_gpu {
        "enabled (CUDA lazy)"
    } else {
        "disabled"
    };

    let output_dir = Path::new(&config.paths.output_dir);
    let field = crate::wavefield::WaveField::load_or_init(output_dir);
    let audit_sig_status = match crate::genome_sign::load_signatures(output_dir) {
        Ok(sigs) => format!("signed ({} chunks)", sigs.len()),
        Err(_) => "unsigned".to_string(),
    };

    Ok(format!(
        "Microscope Memory Status\n\
         ========================\n\
         Blocks: {}\n\
         Headers: {:.1} KB\n\
         Data: {:.1} KB\n\
         Total: {:.1} KB\n\
         Append log: {} entries\n\
         \n\
         Depth breakdown:\n\
         {}\n\
         Features:\n\
         - Embedding provider: {}\n\
         - GPU acceleration: {}\n\
         - WaveField: {} ticks, health={:.2}, frozen={}\n\
         - Enforcement audit signing: {}\n\
         - Cosine echo filter: enabled (source_id + cosine similarity)",
        reader.block_count,
        hdr_kb,
        data_kb,
        hdr_kb + data_kb,
        appended.len(),
        depth_info,
        embedding_provider,
        gpu_status,
        field.tick_count,
        field.system_health,
        field.frozen,
        audit_sig_status
    ))
}

/// Enforcement gate for the daily MCP path (`memory_store`,
/// `memory_store_data`, `memory_code_store`, `memory_recall`).
///
/// Runs before the tool writes anything. The read-only check in
/// `handle_tools_call_with_hooks` already ran before dispatch, so a gated
/// tool here is one that would otherwise execute. A `Blocked` decision, a
/// faulty-attribution rejection, and a gate that cannot be loaded cleanly
/// all return `Err` (fail-closed): the tool does not run. The only way past
/// a violation is a documented override: pass `override_justification`
/// (>= [`MIN_JUSTIFICATION_LEN`] chars) and have the daily actor granted
/// override authority — by default `muse` is not an authorized overrider,
/// so an override attempt from MCP is itself blocked until that authority
/// is granted out-of-band.
fn gate_mcp_action(
    config: &Config,
    action: &str,
    scope: &str,
    provenance: &str,
    content: &str,
    args: &Value,
) -> Result<(), String> {
    use crate::enforcement::{
        daily_event, decide_daily_action, decide_daily_action_readonly, Decision,
    };
    let justification = args
        .get("override_justification")
        .and_then(|v: &Value| v.as_str());
    let event = daily_event(action, scope, provenance, content);
    // NO_LEARN recall must not write any file — not even the audit
    // chain (see `decide_daily_action_readonly`): decide in memory
    // only. The block still applies; only the record is skipped.
    let decision = if action == "memory_recall" && crate::no_learn::enabled() {
        decide_daily_action_readonly(Path::new(&config.paths.output_dir), &event, justification)
    } else {
        decide_daily_action(Path::new(&config.paths.output_dir), &event, justification)
    }
    .map_err(|e| format!("enforcement gate unavailable (fail-closed): {e}"))?;
    match decision {
        Decision::Allowed { .. } | Decision::Overridden { .. } => Ok(()),
        Decision::Blocked { reason, .. } => Err(format!("blocked by enforcement gate: {reason}")),
        Decision::AttributionError { reason } => {
            Err(format!("enforcement gate rejected the action: {reason}"))
        }
    }
}

fn tool_store(config: &Config, args: &Value) -> Result<String, String> {
    let text = args
        .get("text")
        .and_then(|v: &Value| v.as_str())
        .ok_or("Missing required parameter: text")?;
    let layer = match args.get("layer") {
        None => "long_term",
        Some(value) => value.as_str().ok_or("layer must be a string")?,
    };
    if text.trim().is_empty() {
        return Err("text must not be empty".into());
    }
    if !LAYER_NAMES.contains(&layer)
        || !config.memory_layers.layers.iter().any(|name| name == layer)
    {
        return Err(format!("unknown or unconfigured memory layer: {layer}"));
    }
    let importance = match args.get("importance") {
        None => 5,
        Some(value) => value
            .as_u64()
            .filter(|v| (1..=10).contains(v))
            .ok_or("importance must be an integer from 1 to 10")? as u8,
    };
    // Optional status flag: "open" turns the memory into an unfinished-work
    // loop (it shows up in the open loop list and in the next session's
    // auto-context), "resolved"/"archived" close or retire one.
    let status = match args.get("status") {
        None => "normal",
        Some(value) => value
            .as_str()
            .filter(|s| {
                matches!(
                    *s,
                    "normal" | "open" | "resolved" | "archived" | "superseded"
                )
            })
            .ok_or("invalid memory status")?,
    };
    let kind = match args.get("kind") {
        None => crate::memory_atom::AtomKind::Observation,
        Some(value) => value
            .as_str()
            .and_then(crate::memory_atom::AtomKind::parse)
            .ok_or("invalid memory kind")?,
    };
    let subject = match args.get("subject") {
        None => "",
        Some(value) => value.as_str().ok_or("subject must be a string")?,
    };
    let source = match args.get("source") {
        None => "agent",
        Some(value) => value.as_str().ok_or("source must be a string")?,
    };
    let confidence = match args.get("confidence") {
        None => 50,
        Some(value) => value
            .as_u64()
            .filter(|v| *v <= 100)
            .ok_or("confidence must be an integer from 0 to 100")? as u8,
    };
    let supersedes = match args.get("supersedes") {
        None => None,
        Some(value) => Some(
            value
                .as_str()
                .and_then(parse_atom_id_hex)
                .ok_or("supersedes must be a 32-character hexadecimal atom id")?,
        ),
    };
    let correction_reason = match args.get("correction_reason") {
        None => None,
        Some(value) => Some(value.as_str().ok_or("correction_reason must be a string")?),
    };
    let correction_actor = match args.get("actor") {
        None => None,
        Some(value) => Some(value.as_str().ok_or("actor must be a string")?),
    };
    // Fail-closed correction attribution before any write.
    if crate::memory_atom::would_be_correction(
        Path::new(&config.paths.output_dir),
        text,
        kind,
        subject,
        supersedes,
    ) {
        crate::memory_atom::validate_correction_attribution(correction_reason, correction_actor)?;
    }
    let supports: Vec<[u8; 16]> = match args.get("supports") {
        None => Vec::new(),
        Some(value) => value
            .as_array()
            .ok_or("supports must be an array of 32-character hexadecimal atom ids")?
            .iter()
            .map(|item| {
                item.as_str()
                    .and_then(parse_atom_id_hex)
                    .ok_or("supports must be an array of 32-character hexadecimal atom ids")
            })
            .collect::<Result<Vec<_>, _>>()?,
    };

    // Parse optional 21D emotion vector
    let emotion: Option<[f32; 21]> = match args.get("emotion") {
        None => None,
        Some(value) => {
            let arr = value
                .as_array()
                .filter(|arr| arr.len() == 21)
                .ok_or("emotion must contain 21 finite numbers")?;
            let mut emo = [0.0f32; 21];
            for (i, val) in arr.iter().enumerate() {
                let number = val
                    .as_f64()
                    .filter(|v| v.is_finite() && v.abs() <= f32::MAX as f64)
                    .ok_or("emotion must contain 21 finite numbers")?;
                emo[i] = number as f32;
            }
            Some(emo)
        }
    };

    let sid = std::process::id();
    let tagged = format!("[sid-{:04}] {}", sid % 10000, text);

    // Enforcement gate (daily path): a commitment forbidding `memory_store`
    // in this layer hard-blocks the store before anything is written.
    gate_mcp_action(
        config,
        "memory_store",
        layer,
        "mcp/memory_store",
        crate::safe_truncate(text, 200).as_str(),
        args,
    )?;

    // Reverie store: the dream is written with the provenance bit only.
    // No atom, no emotion episode, no spine-bus record — every one of
    // those is a side channel through which a dream could resurface as fact.
    let is_reverie = args
        .get("is_reverie")
        .and_then(|v: &Value| v.as_bool())
        .unwrap_or(false);
    if is_reverie {
        store_memory_reverie(config, &tagged, layer, importance)?;
        return Ok(format!(
            "Stored reverie (dream, not fact):\n  Layer: {}\n  Importance: {}\n  Text: {}",
            layer,
            importance,
            crate::safe_truncate(text, 200)
        ));
    }

    store_memory_with_status(config, &tagged, layer, importance, Some(status), emotion)?;

    // ── Fail-soft emotion episode + 21D sync (same as the CLI store) ──
    // The MCP store path previously created no episode at all, so emotions
    // stored through MCP never reached emotion_21d.bin. Extraction runs on
    // the original text (not the sid-tagged copy). A failure here must not
    // fail the already-stored memory.
    {
        let output_dir = Path::new(&config.paths.output_dir);
        let extraction = crate::emotion_extraction::extract_emotion(text);
        if extraction.trigger_is_structural && extraction.detection_confidence >= 0.55 {
            let mut episode_store =
                crate::emotional_episode::EpisodeStore::load_or_init(output_dir);
            let gate_config = epistemic_core::gate::GateConfig::default();
            if let Some(episode) = crate::emotional_episode::EmotionalEpisode::from_extraction(
                episode_store.next_id,
                0,
                &extraction,
                &gate_config,
            ) {
                episode_store.add(episode);
                let _ = episode_store.save(output_dir);
                if let Err(e) = crate::emotional_21d::EmotionalState21D::sync_from_store(
                    &episode_store,
                    &output_dir.join("emotion_21d.bin"),
                ) {
                    eprintln!("emotion_21d sync: {e}");
                }
            }
        }
    }

    let atom = crate::memory_atom::record_atom_valid_attributed(
        Path::new(&config.paths.output_dir),
        &config.project_id.0,
        text,
        kind,
        subject,
        source,
        confidence,
        supersedes,
        None,
        None,
        correction_reason,
        correction_actor,
    ).map_err(|e| format!("PARTIAL STORE: memory content was appended, but atom metadata failed: {e}. Do not blindly retry; inspect and repair the atom ledger."))?;

    if !supports.is_empty() {
        crate::memory_atom::record_supports(
            Path::new(&config.paths.output_dir),
            &config.project_id.0,
            &atom,
            source,
            &supports,
        )
        .map_err(|e| {
            format!(
                "PARTIAL STORE: memory and atom were stored, but support recording failed: {e}. Do not blindly retry; inspect and repair the atom ledger."
            )
        })?;
    }

    // Keep the persisted row and the atom linked by the same canonical text.
    // The session marker is retained in the append log for provenance, while
    // the atom intentionally stores the original statement so durable
    // contradiction and supersession checks compare like with like.
    debug_assert_eq!(
        crate::memory_atom::canonical_memory_text(&tagged),
        crate::memory_atom::canonical_memory_text(text)
    );

    let (x, y, z) = crate::content_coords(&tagged, layer);
    let depth = crate::auto_depth(&tagged);

    // Spine-busz: a store jegyzése (MEM_STORES +1, ACTIVE_LAYER a
    // ténylegesen írt réteg, MEM_DEPTH a szöveg auto-mélysége), majd
    // tick + freeze. A busz hibája csak stderr-re megy, a store
    // eredményét nem rontja el.
    if let Err(e) = crate::spine_bus::SpineBus::record_store(
        &crate::spine_bus::SpineBus::bus_path(Path::new(&config.paths.output_dir)),
        &crate::spine_bus::StoreOutcome {
            count: 1,
            layer_id: Some(crate::layer_to_id(layer) as u32),
            depth: Some(depth as u32),
        },
    ) {
        eprintln!("spine-bus: store record failed: {e}");
    }

    Ok(format!(
        "Stored memory:\n\
         Layer: {}\n\
         Importance: {}\n\
         Depth: D{}\n\
         Position: ({:.3}, {:.3}, {:.3})\n\
         Session: sid-{:04}\n\
         Atom: {}\n\
         Text: {}",
        layer,
        importance,
        depth,
        x,
        y,
        z,
        sid % 10000,
        atom.id_hex(),
        crate::safe_truncate(text, 200)
    ))
}

use crate::memory_atom::parse_atom_id_hex;

fn tool_recall(config: &Config, args: &Value) -> Result<String, String> {
    let query = args
        .get("query")
        .and_then(|v: &Value| v.as_str())
        .ok_or("Missing required parameter: query")?;
    let k = args.get("k").and_then(|v: &Value| v.as_u64()).unwrap_or(10) as usize;

    // Enforcement gate (daily path): recall is gated too, not just the
    // stores — a recall writes learning state (Hebbian activations, mirror
    // boosts, resonance, attention; see `no_learn`), so a commitment
    // forbidding `memory_recall` must block it the same way. Scope is "*":
    // a recall scans every layer, so only a whole-memory prohibition can
    // match it; a layer-scoped recall commitment cannot be honoured here
    // and is documented as not matching.
    gate_mcp_action(
        config,
        "memory_recall",
        "*",
        "mcp/memory_recall",
        crate::safe_truncate(query, 200).as_str(),
        args,
    )?;

    // Parse optional 21D emotion vector for emotional recall
    let query_emotion: Option<[f32; 21]> = args.get("emotion").and_then(|v: &Value| {
        let arr = v.as_array()?;
        if arr.len() != 21 {
            return None;
        }
        let mut emo = [0.0f32; 21];
        for (i, val) in arr.iter().enumerate() {
            emo[i] = val.as_f64().unwrap_or(0.0) as f32;
        }
        Some(emo)
    });
    crate::recall_ctx::with_shared(config, |ctx| {
        let reader = &ctx.reader;
        let output_dir = Path::new(&config.paths.output_dir);

        // Load emotional state ring for priming + attention intensity
        let emotional_ring = crate::EmotionalStateRing::load_or_init(output_dir);
        let emotional_intensity = emotional_ring.intensity();

        // If no explicit emotion, try priming from the emotional state ring
        let query_emotion = query_emotion.or_else(|| {
            if emotional_ring.is_active() {
                if let Some((name, val)) = emotional_ring.dominant() {
                    eprintln!("  [] emotional prime: {} ({:.2})", name, val);
                }
                Some(emotional_ring.current)
            } else {
                None
            }
        });

        let (qx, qy, qz) = crate::content_coords_blended_with_config(
            query,
            "long_term",
            config.search.semantic_weight,
            &config.embedding,
        );
        let (mut attention, hebb_pre, tg_pre, pc_pre) = if let Some(stream) =
            crate::consciousness_stream::global_stream()
        {
            let s = crate::sync_guard::mutex_lock(stream);
            (
                s.attention.clone(),
                s.hebbian.clone(),
                s.thought_graph.clone(),
                s.predictive_cache.clone(),
            )
        } else {
            let attn = crate::attention::AttentionState::load_or_init(output_dir);
            let hebb = crate::hebbian::HebbianState::load_or_init(output_dir, reader.block_count);
            let tg = crate::thought_graph::ThoughtGraphState::load_or_init(output_dir);
            let pc = crate::predictive_cache::PredictiveCache::load_or_init(output_dir);
            (attn, hebb, tg, pc)
        };

        let emotional_energy = crate::emotional::emotional_field(reader, &hebb_pre)
            .map(|f| f.total_energy)
            .unwrap_or(0.0);

        if attention.total_recalls > 0 {
            let quality = attention.infer_quality();
            if let Some(last) = attention.history.last() {
                let prev_weights = last.weights;
                attention.record_outcome(quality, &prev_weights);
            }
        }

        // Attention signals — pattern_confidence and archetype_match_score
        // used to be hard-coded 0.0 here (emotional_intensity was already
        // real, from the ring). pattern_confidence is the strongest
        // crystallized ThoughtGraph pattern ending in this query;
        // archetype_match_score is the nearest archetype centroid to the
        // query coordinates (0.0 on the live corpus: no archetypes yet).
        // emotional_intensity also takes the persistent 21D mood into
        // account, since the ring is fed only by daydream.
        let qh_attn = crate::hebbian::query_hash(query);
        let emotional_intensity =
            emotional_intensity.max(crate::emotional_21d::intensity(&ctx.emotion_21d));
        let attn_signals = crate::attention::AttentionSignals {
            query_length: query.len(),
            emotional_energy,
            emotional_intensity,
            session_depth: tg_pre.current_path().len(),
            pattern_confidence: tg_pre.pattern_confidence(qh_attn),
            cache_hit_rate: pc_pre.stats.hit_rate(),
            archetype_match_score: ctx.archetypes.match_query(qx, qy, qz),
        };
        let attn = attention.compute_attention(&attn_signals);

        let emotional_weight = config.search.emotional_bias_weight * attn.weight(4);
        let (qx, qy, qz) =
            crate::emotional::apply_emotional_bias(qx, qy, qz, emotional_weight, reader, &hebb_pre);

        // === 21D Emotional State warp (same as the CLI path) ===
        // Weight from config (default 0.3), overridable per-run with
        // MICROSCOPE_EMOTION_21D_WEIGHT (0 = off).
        let w21 = crate::emotional_21d::effective_weight(config.search.emotion_21d_weight);
        let (qx, qy, qz) = if w21 > 0.0 {
            let (edx, edy, edz) = crate::emotional_21d::emotion_21d_bias(&ctx.emotion_21d);
            (qx + edx * w21, qy + edy * w21, qz + edz * w21)
        } else {
            (qx, qy, qz)
        };

        // Scan every populated depth, not a window guessed from query length.
        // auto_depth puts 15..39 character statements at D5, so a short question
        // previously never scanned the depth holding its own fact.
        let (zoom_lo, zoom_hi) = {
            let mut hi = 0u8;
            for (d, &(_, count)) in reader.depth_ranges.iter().enumerate() {
                if count > 0 {
                    hi = d as u8;
                }
            }
            (0u8, hi)
        };

        // Semantic candidate generation is shared with the CLI.  The previous
        // MCP-local implementation fetched only 64 candidates and, worse,
        // applied `semantic_weight` to the cosine score.  In production that
        // value is 0.0 because it is a coordinate-blend weight, so a genuine
        // semantic match could become a candidate but could not outrank a weak
        // lexical hit.  The shared path uses `semantic_rank_gain` and the same
        // minimum candidate depth on every surface.
        let semantic_candidates =
            crate::retrieval::collect_semantic_candidates(config, reader, query, k);

        // Load emotions.bin lookup for main-index emotional recall
        let emotion_lookup = query_emotion
            .as_ref()
            .and_then(|_| crate::load_emotion_lookup(output_dir));

        let append_path = Path::new(&config.paths.output_dir).join("append.bin");
        let appended = read_append_log(&append_path);
        let ranked = crate::retrieval::rank_candidates(
            config,
            reader,
            &appended,
            query,
            &semantic_candidates,
            qx,
            qy,
            qz,
            query_emotion,
            emotion_lookup.as_ref().map(|lookup| lookup.as_ref()),
        );
        let mut all_results: Vec<(f32, usize, bool)> =
            crate::retrieval::ranked_hits_to_results(ranked);

        // Spreading activation: fingerprint-linked blocks get boosted across 2-hop
        let link_table = crate::fingerprint::LinkTable::load_cached(output_dir);
        if !crate::retrieval::pure_cosine_enabled() {
            if let Some(ref lt) = link_table {
                all_results.sort_by(|a, b| a.0.total_cmp(&b.0));
                let top_n = all_results.len().min(3);
                for i in 0..top_n {
                    let (_, idx, is_main) = all_results[i];
                    let text = if is_main {
                        reader.text(idx).to_string()
                    } else {
                        appended
                            .get(idx - 1_000_000)
                            .map(|e| e.text.clone())
                            .unwrap_or_default()
                    };
                    let similar = lt.find_similar(&text, 5);
                    for (linked_idx, sim) in &similar {
                        let linked_idx = *linked_idx as usize;
                        // Reverie-kizárás a spreading activation ágban is: a
                        // fingerprint-kapcsolt álom-blokk nem kerülhet be az
                        // eredmények közé a rank_candidates megkerülésével.
                        // Bit az elsődleges (jelöletlen álom), marker a második vonal.
                        if linked_idx >= reader.block_count
                            || crate::reverie::is_reverie_block_text(
                                &reader.header(linked_idx),
                                reader.text(linked_idx),
                            )
                        {
                            continue;
                        }
                        let found = all_results
                            .iter()
                            .any(|(_, ri, rim)| *rim && *ri == linked_idx);
                        if !found {
                            let boost = *sim * 0.12;
                            all_results.push((boost, linked_idx, true));
                        } else {
                            for (dist, ri, rim) in &mut all_results {
                                if *rim && *ri == linked_idx {
                                    *dist = crate::relevance::apply_boost(*dist, *sim * 0.08);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }

        all_results.sort_by(|a, b| a.0.total_cmp(&b.0));
        let novel = all_results.first().is_none_or(|(d, _, _)| *d > 0.3);

        let qh_tg = crate::hebbian::query_hash(query);
        if !crate::no_learn::enabled() {
            if let Some(stream) = crate::consciousness_stream::global_stream() {
                crate::consciousness_stream::ConsciousnessStream::feed_query(stream, qh_tg);
            }
        }

        let (mut thought_graph, mut pred_cache) =
            if let Some(stream) = crate::consciousness_stream::global_stream() {
                let s = crate::sync_guard::mutex_lock(stream);
                (s.thought_graph.clone(), s.predictive_cache.clone())
            } else {
                let tg = crate::thought_graph::ThoughtGraphState::load_or_init(output_dir);
                let pc = crate::predictive_cache::PredictiveCache::load_or_init(output_dir);
                (tg, pc)
            };

        // Predictive-cache + pattern boosts share one pattern as their
        // evidence, so a block in both sets gets the larger boost once
        // (same as the CLI path; see relevance::apply_predict_pattern_boosts).
        let predict = pred_cache.check(qh_tg).map(|(cached_blocks, confidence)| {
            let boost = confidence * crate::thought_graph::PATTERN_BOOST_WEIGHT * attn.weight(6);
            (
                cached_blocks.iter().copied().collect::<HashSet<u32>>(),
                boost,
            )
        });
        let pattern_boosts: HashMap<u32, f32> =
            thought_graph.pattern_boost(qh_tg).into_iter().collect();
        if !crate::retrieval::pure_cosine_enabled() {
            crate::relevance::apply_predict_pattern_boosts(
                &mut all_results,
                predict.as_ref().map(|(set, boost)| (set, *boost)),
                &pattern_boosts,
                attn.weight(5),
            );
        }

        // Temporal + mirror boosts (same as the CLI path): both used to be
        // computed only after ranking and discarded/printed, so they never
        // moved a result. Applied here from past state only, before the
        // final sort. Env switches: MICROSCOPE_TEMPORAL_BOOST (default
        // 0.20) / MICROSCOPE_MIRROR_BOOST (default 0.0 = off, see
        // retrieval::apply_temporal_mirror_boosts for the measured reason).
        let (_n_temporal, _n_mirror) = if crate::retrieval::pure_cosine_enabled() {
            (0, 0)
        } else {
            crate::retrieval::apply_temporal_mirror_boosts(
                &mut all_results,
                &ctx.archetypes,
                &ctx.temporal,
                &ctx.mirror,
            )
        };

        all_results.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Last selection step: reflections self-echo cap with the
        // real k, after spreading activation, caller boosts and the
        // final sort (same rule as the CLI surface).
        all_results = crate::retrieval::cap_reflections_results(all_results, query, k, |result| {
            let (_, idx, is_main) = *result;
            if is_main {
                reader.header(idx).layer_id
            } else {
                appended
                    .get(idx - 1_000_000)
                    .map(|entry| entry.layer_id)
                    .unwrap_or(255)
            }
        });

        let mut output = format!("Recall '{}' (zoom D{}..D{})", query, zoom_lo, zoom_hi);
        // Load evidence ledger for confidence/class display.
        let evidence_ledger =
            crate::epistemic::EvidenceLedger::load_or_init(Path::new(&config.paths.output_dir));
        if novel {
            output.push_str(" [NOVEL TOPIC — low prior memory]");
        }
        output.push_str(":\n\n");
        let mut seen = HashSet::new();
        let mut shown = 0;
        // A mutatott találatok (távolság, mélység) a Spine-busz jegyzéséhez.
        // Csak a ténylegesen kiírt találat kerül ide — a sorrend és a
        // tartalom változatlan, ez csak megfigyeli a már kész listát.
        // A top-1 találat adatai (MEM-sáv) és a Hebbian / rezonancia
        // pillanatkép külön változókban: a `hebb` / `resonance` állapot
        // a blokk végén átkerül a streambe, ezért a mérőszámokat a
        // mentés előtt kell kiolvasni.
        let mut shown_hits: Vec<(f32, u8)> = Vec::new();
        let mut top: Option<crate::spine_bus::TopHit> = None;
        let mut hebbian_snapshot: Option<(f64, u32)> = None;
        let mut colony_snapshot: Option<(u32, u32)> = None;

        for (dist, idx, is_main) in &all_results {
            if shown >= k {
                break;
            }
            if !seen.insert((*idx, *is_main)) {
                continue;
            }
            let mut displayed_depth: Option<u8> = None;
            if *is_main {
                let h = reader.header(*idx);
                let text = reader.text(*idx);
                let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");
                let class = crate::epistemic::class_of_flags(h.flags);
                let ch = crate::epistemic::content_hash(text.trim());
                let conf = evidence_ledger
                    .records
                    .get(&ch)
                    .map(|r| r.confidence)
                    .unwrap_or(0);
                output.push_str(&format!(
                    "[D{} {} dist={:.3} {} c={}] {}\n",
                    h.depth,
                    layer,
                    dist,
                    class,
                    conf,
                    crate::safe_truncate(text, 150)
                ));
                displayed_depth = Some(h.depth);
            } else {
                let ai = idx - 1_000_000;
                if let Some(entry) = appended.get(ai) {
                    let layer = LAYER_NAMES.get(entry.layer_id as usize).unwrap_or(&"?");
                    output.push_str(&format!(
                        "[APPEND {} dist={:.3}] {}\n",
                        layer,
                        dist,
                        crate::safe_truncate(&entry.text, 150)
                    ));
                    displayed_depth = Some(entry.depth);
                }
            }
            if let Some(depth) = displayed_depth {
                shown_hits.push((*dist, depth));
                if top.is_none() {
                    let (block_index, layer_id) = if *is_main {
                        (*idx as u32, reader.header(*idx).layer_id as u32)
                    } else {
                        let ai = idx - 1_000_000;
                        (
                            *idx as u32,
                            appended.get(ai).map(|e| e.layer_id as u32).unwrap_or(0),
                        )
                    };
                    top = Some(crate::spine_bus::TopHit::new(
                        block_index,
                        layer_id,
                        depth as u32,
                        1.0 / (1.0 + dist),
                    ));
                }
            }
            shown += 1;
        }

        let activated: Vec<(u32, f32)> = all_results
            .iter()
            .filter(|(_, _, is_main)| *is_main)
            .take(k)
            .map(|(score, idx, _)| (*idx as u32, *score))
            .collect();

        if !activated.is_empty() && !crate::no_learn::enabled() {
            let mut hebb =
                crate::hebbian::HebbianState::load_or_init(output_dir, reader.block_count);
            let mut mirror = crate::mirror::MirrorState::load_or_init(output_dir);
            let qh = crate::hebbian::query_hash(query);

            let _ = crate::mirror::mirror_boost(&hebb, &mut mirror, &activated, qh);
            hebb.record_activation(&activated, qh);

            let mut resonance = crate::resonance::ResonanceState::load_or_init(output_dir);
            let headers: Vec<(f32, f32, f32)> = activated
                .iter()
                .map(|&(idx, _)| {
                    let h = reader.header(idx as usize);
                    (h.x, h.y, h.z)
                })
                .collect();
            resonance.emit_pulse(&activated, qh, &headers, 1);
            // Spine-busz pillanatkép a mentés előtt (a `hebb` /
            // `resonance` a blokk végén átkerül a streambe): a
            // Hebbian-energia összege és a forró blokkok száma, illetve
            // a rezonancia-pulzusok száma (COLONY-leképezés, lásd
            // `spine_bus` modul-dokumentáció).
            hebbian_snapshot = Some((
                hebb.activations.iter().map(|a| a.energy as f64).sum(),
                hebb.activations.iter().filter(|a| a.energy > 0.1).count() as u32,
            ));
            colony_snapshot = Some((
                u32::from(!resonance.outgoing.is_empty() || !resonance.incoming.is_empty()),
                (resonance.outgoing.len() + resonance.incoming.len()) as u32,
            ));

            let mut archetypes = crate::archetype::ArchetypeState::load_or_init(output_dir);
            let mut temporal =
                crate::temporal_archetype::TemporalArchetypeState::load_or_init(output_dir);
            // The match result used to be discarded and the temporal
            // activation was never recorded on this path, so temporal
            // profiles could never grow through MCP recalls. Record the
            // matched archetype's activation now (after ranking, so this
            // recall's boost — if any — came from past state only).
            if let Some((idx, _score)) = archetypes.match_archetype(&activated) {
                let arch_id = archetypes.archetypes[idx].id;
                temporal.record_activation(arch_id, crate::hebbian::now_epoch_ms_pub());
            }
            temporal.decay();
            archetypes.reinforce(&activated);

            let dominant_layer = activated
                .first()
                .map(|&(idx, _)| reader.header(idx as usize).layer_id)
                .unwrap_or(0);
            thought_graph.record_recall(qh, &activated, dominant_layer);
            let result_block_ids: Vec<u32> = activated.iter().map(|&(idx, _)| idx).collect();
            let result_texts: Vec<String> = result_block_ids
                .iter()
                .map(|&idx| reader.text(idx as usize).to_string())
                .collect();
            thought_graph.update_pattern_blocks_with_provenance(
                output_dir,
                &config.project_id.0,
                qh,
                &result_block_ids,
                &result_texts,
            );
            thought_graph.detect_patterns();

            let _ = pred_cache.evaluate(qh, &result_block_ids, &mut thought_graph);
            pred_cache.predict_next(&thought_graph);

            attention.mark_recall();

            // Associative: link top-3 results that share keywords.
            //
            // The links are built first, then embedded together. Nine sequential
            // MiniLM inferences measured 585 ms of a ~1,030 ms call, and each one
            // is independent, so they go through rayon on the cached provider: the
            // same nine texts, the same nine vectors, in the same order -- only
            // computed at once instead of one after another. The writes themselves
            // stay sequential because each one takes the file lock.
            let mut links: Vec<String> = Vec::new();
            for (i, &(_, idx_a, is_a)) in all_results.iter().take(3).enumerate() {
                for &(_, idx_b, is_b) in all_results.iter().take(5).skip(i + 1) {
                    let text_a = if is_a { reader.text(idx_a) } else { "" };
                    let text_b = if is_b { reader.text(idx_b) } else { "" };
                    if !text_a.is_empty() && !text_b.is_empty() {
                        links.push(format!(
                            "LINK: [{:.40}] <-> [{:.40}] via '{}'",
                            text_a, text_b, query
                        ));
                    }
                }
            }
            // Read-only: skip the linking writes entirely. The links are the
            // learning here, so this both keeps a measurement from writing and
            // reports the p50 of a server that no longer learns -- a floor, not
            // the number a real server sees.
            if !links.is_empty() && !crate::no_learn::enabled() {
                let dim = config.embedding.dim;
                // `with_cached_provider` is generic in the closure's return type, so
                // this is the vector of results itself -- no Result to unwrap.
                let vectors: Vec<Result<Vec<f32>, crate::embeddings::EmbeddingError>> =
                    crate::embeddings::with_cached_provider(&config.embedding, dim, |p| {
                        use crate::parallel::*;
                        links
                            .par_iter()
                            .map(|t| p.embed(t))
                            .collect::<Vec<Result<Vec<f32>, _>>>()
                    });
                for (n, link) in links.iter().enumerate() {
                    // A failed inference yields no vector, and the store then embeds
                    // inline -- slower, but a link is never dropped for want of one.
                    let precomputed = vectors
                        .get(n)
                        .and_then(|v| v.as_ref().ok())
                        .filter(|v| v.len() == dim)
                        .cloned();
                    let _ =
                        store_memory_with_embedding(config, link, "associative", 6, precomputed);
                }
            }

            let _ = hebb.save(output_dir);
            let _ = mirror.save(output_dir);
            let _ = resonance.save(output_dir);
            let _ = archetypes.save(output_dir);
            let _ = temporal.save(output_dir);
            let _ = thought_graph.save(output_dir);
            let _ = pred_cache.save(output_dir);
            let _ = attention.save(output_dir);

            if let Some(stream) = crate::consciousness_stream::global_stream() {
                let mut s = crate::sync_guard::mutex_lock(stream);
                s.hebbian = hebb;
                s.mirror = mirror;
                s.resonance = resonance;
                s.archetypes = archetypes;
                s.thought_graph = thought_graph;
                s.predictive_cache = pred_cache;
                s.attention = attention;
            }
        }

        output.push_str(&format!("\n{} results", shown));

        // Spine-busz (2026-12-10): a recall jegyzése a buszon, ugyanazzal
        // a thaw → jegyez → tick → freeze sorrenddel, mint a CLI `dream`
        // ága és a loop.sh `state-bus tick`. A számlálók mellett a
        // találatokból mérhető mezők is mozognak (CONFIDENCE / FOCUS /
        // COHERENCE, MEM_HITS / MEM_MISSES, MEM_TOTAL, MEM_DEPTH).
        // NO_LEARN alatt nem jegyzünk: a mérés nem írhat tanulási
        // állapotot — ugyanaz a kapu, mint a hebbian/mirror mentéseknél.
        // A busz írási hibája csak stderr-re megy, a recall eredményét
        // nem rontja el. A top-k lista és a sorrend itt már kész, a
        // jegyzés vissza nem ír bele.
        if !crate::no_learn::enabled() {
            let outcome = crate::spine_bus::RecallOutcome {
                hits: shown_hits.len() as u32,
                strengths: shown_hits
                    .iter()
                    .map(|(dist, _)| 1.0 / (1.0 + dist))
                    .collect(),
                top,
                max_depth: shown_hits.iter().map(|(_, depth)| *depth as u32).max(),
                total_blocks: reader.block_count as u32,
                hebbian_energy: hebbian_snapshot.map(|(e, _)| e),
                hebbian_blocks: hebbian_snapshot.map(|(_, b)| b),
                colony_active: colony_snapshot.map(|(a, _)| a),
                colony_pulses: colony_snapshot.map(|(_, p)| p),
            };
            if let Err(e) = crate::spine_bus::SpineBus::record_recall(
                &crate::spine_bus::SpineBus::bus_path(output_dir),
                &outcome,
            ) {
                eprintln!("spine-bus: recall record failed: {e}");
            }
        }

        Ok(output)
    })?
}

// ─── Evidence Layer Tools ───────────────────────────────────────────────────

fn tool_evidence_show(config: &Config, args: &Value) -> Result<String, String> {
    let hash_or_text = args
        .get("hash_or_text")
        .and_then(|v| v.as_str())
        .ok_or("Missing required parameter: hash_or_text")?;
    let output_dir = std::path::Path::new(&config.paths.output_dir);
    let ledger = crate::epistemic::EvidenceLedger::load_or_init(output_dir);
    let ch = if hash_or_text.len() == 16 && hash_or_text.chars().all(|c| c.is_ascii_hexdigit()) {
        u64::from_str_radix(hash_or_text, 16).map_err(|e| format!("invalid hex: {e}"))?
    } else {
        crate::epistemic::content_hash(hash_or_text)
    };
    match ledger.records.get(&ch) {
        Some(rec) => Ok(serde_json::json!({
            "content_hash": format!("{:016x}", rec.content_hash),
            "class": rec.class.to_string(),
            "source_id": format!("{:016x}", rec.source_id),
            "support_count": rec.support_count,
            "refute_count": rec.refute_count,
            "distinct_sources": rec.distinct_sources,
            "confidence": rec.confidence,
            "first_seen_ms": rec.first_seen_ms,
        })
        .to_string()),
        None => Ok(format!(
            "{{\"error\": \"no evidence record for hash {:016x}\"}}",
            ch
        )),
    }
}

fn tool_evidence_link(config: &Config, args: &Value) -> Result<String, String> {
    let claim_text = args
        .get("claim")
        .and_then(|v| v.as_str())
        .ok_or("Missing: claim")?;
    let support_text = args
        .get("support")
        .and_then(|v| v.as_str())
        .ok_or("Missing: support")?;
    let source = args.get("source").and_then(|v| v.as_u64()).unwrap_or(0);
    let class_str = args
        .get("class")
        .and_then(|v| v.as_str())
        .unwrap_or("observation");
    let class: crate::epistemic::EpistemicClass = class_str.parse().map_err(|e: String| e)?;
    let output_dir = std::path::Path::new(&config.paths.output_dir);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let mut ledger = crate::epistemic::EvidenceLedger::load_or_init(output_dir);
    let mut audit = crate::epistemic::AuditChain::load_or_init(output_dir);
    let claim_ch = if claim_text.len() == 16 && claim_text.chars().all(|c| c.is_ascii_hexdigit()) {
        u64::from_str_radix(claim_text, 16).map_err(|e| format!("invalid hex: {e}"))?
    } else {
        crate::epistemic::content_hash(claim_text)
    };
    let support_ch =
        if support_text.len() == 16 && support_text.chars().all(|c| c.is_ascii_hexdigit()) {
            u64::from_str_radix(support_text, 16).map_err(|e| format!("invalid hex: {e}"))?
        } else {
            crate::epistemic::content_hash(support_text)
        };
    let provider = crate::embeddings::provider_from_config(&config.embedding, config.embedding.dim);
    crate::epistemic::link_evidence(
        &mut ledger,
        &mut audit,
        claim_ch,
        support_ch,
        class,
        source,
        now,
        Some(support_text),
        Some(claim_text),
        Some(provider.as_ref()),
    )?;
    ledger.save(output_dir)?;
    audit.save(output_dir)?;
    let conf = ledger
        .records
        .get(&claim_ch)
        .map(|r| r.confidence)
        .unwrap_or(0);
    Ok(serde_json::json!({"status":"linked","confidence":conf}).to_string())
}

fn tool_evidence_refute(config: &Config, args: &Value) -> Result<String, String> {
    let claim_text = args
        .get("claim")
        .and_then(|v| v.as_str())
        .ok_or("Missing: claim")?;
    let source = args.get("source").and_then(|v| v.as_u64()).unwrap_or(0);
    let output_dir = std::path::Path::new(&config.paths.output_dir);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let mut ledger = crate::epistemic::EvidenceLedger::load_or_init(output_dir);
    let mut audit = crate::epistemic::AuditChain::load_or_init(output_dir);
    let claim_ch = if claim_text.len() == 16 && claim_text.chars().all(|c| c.is_ascii_hexdigit()) {
        u64::from_str_radix(claim_text, 16).map_err(|e| format!("invalid hex: {e}"))?
    } else {
        crate::epistemic::content_hash(claim_text)
    };
    crate::epistemic::refute(&mut ledger, &mut audit, claim_ch, source, now)?;
    ledger.save(output_dir)?;
    audit.save(output_dir)?;
    let conf = ledger
        .records
        .get(&claim_ch)
        .map(|r| r.confidence)
        .unwrap_or(0);
    Ok(serde_json::json!({"status":"refuted","confidence":conf}).to_string())
}

fn tool_evidence_audit(config: &Config, _args: &Value) -> Result<String, String> {
    let output_dir = std::path::Path::new(&config.paths.output_dir);
    let chain = crate::epistemic::AuditChain::load_or_init(output_dir);
    let result = chain.verify();
    let events: Vec<serde_json::Value> = chain
        .chunks
        .iter()
        .skip(1)
        .map(|c| {
            serde_json::json!({
                "event": format!("{:?}", c.record.event),
                "content_hash": format!("{:016x}", c.record.content_hash),
                "source_id": format!("{:016x}", c.record.source_id),
                "delta": c.record.delta,
                "note": c.record.note,
            })
        })
        .collect();
    Ok(serde_json::json!({
        "total_chunks": chain.chunks.len(),
        "integrity": if result.is_ok() { "OK" } else { "FAIL" },
        "events": events,
    })
    .to_string())
}

fn tool_evidence_gates(config: &Config, _args: &Value) -> Result<String, String> {
    let output_dir = std::path::Path::new(&config.paths.output_dir);
    let chain = crate::epistemic::AuditChain::load_or_init(output_dir);
    let gates: Vec<serde_json::Value> = chain
        .chunks
        .iter()
        .filter(|c| c.record.event == crate::epistemic::AuditEvent::PromoGate)
        .map(|c| {
            serde_json::json!({
                "content_hash": format!("{:016x}", c.record.content_hash),
                "note": c.record.note,
            })
        })
        .collect();
    Ok(serde_json::json!({
        "blocked_count": gates.len(),
        "gates": gates,
    })
    .to_string())
}

// ─── D9 time / D10 entity tools (mirror the CLI surfaces) ───────────────
//
// Same rules as `src/dimensions.rs` and the CLI: dates are never
// invented (unknown validity bound = open), aliases are declared
// only, a same-name collision resolves to every match and is
// reported as ambiguous — never guessed.  There is deliberately no
// merge tool here: identity entities refuse merges in the library,
// and merging stays an explicit, recorded act, not a casual MCP call.

fn hex16(id: &[u8; 16]) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

/// `memory_as_of`: D9 — atoms true at `at_ms`, or with
/// `believed=true` the atoms the system held then.
fn tool_as_of(config: &Config, args: &Value) -> Result<String, String> {
    let at_ms = args
        .get("at_ms")
        .and_then(|v| v.as_u64())
        .ok_or("Missing required parameter: at_ms (unix milliseconds)")?;
    let believed = args
        .get("believed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let output_dir = Path::new(&config.paths.output_dir);
    let ledger = crate::memory_atom::AtomLedger::load(&output_dir.join("memory_atoms.bin"));
    let atoms = if believed {
        ledger.atoms_believed_at(at_ms)
    } else {
        ledger.atoms_valid_at(at_ms)
    };
    let mut out = format!(
        "AS-OF {} atoms at {} ({})\n",
        atoms.len(),
        at_ms,
        if believed {
            "believed then"
        } else {
            "true then"
        }
    );
    for atom in atoms {
        out.push_str(&format!(
            "  [{}] {} (valid {:?}..{:?}, learned {}, atom {})\n",
            atom.kind.as_str(),
            atom.text,
            atom.valid_from_ms,
            atom.valid_until_ms,
            atom.created_ms,
            atom.id_hex()
        ));
    }
    Ok(out)
}

/// `memory_entity`: D10 — entities a name or declared alias points
/// at, with their relations and linked atoms, grouped per entity so
/// a same-name collision is never silently merged into one answer.
fn tool_entity(config: &Config, args: &Value) -> Result<String, String> {
    let name = args
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or("Missing required parameter: name")?;
    let output_dir = Path::new(&config.paths.output_dir);
    let entities = crate::dimensions::EntityLedger::load(output_dir);
    let ledger = crate::memory_atom::AtomLedger::load(&output_dir.join("memory_atoms.bin"));
    let matches = entities.resolve_name(name);
    let mut out = format!(
        "ENTITY '{}' -> {} entit{}\n",
        name,
        matches.len(),
        if matches.len() == 1 { "y" } else { "ies" }
    );
    if matches.is_empty() {
        out.push_str(
            "  (no entity declared under this name or alias; aliases are declared, never inferred)\n",
        );
        return Ok(out);
    }
    if matches.len() > 1 {
        out.push_str(
            "  ambiguous: several entities share this name/alias; not guessing — atoms are grouped per entity below\n",
        );
    }
    for entity in &matches {
        out.push_str(&format!(
            "  {} ({}{}) id={}\n",
            entity.name,
            entity.kind,
            if entity.disambiguator.is_empty() {
                String::new()
            } else {
                format!(", {}", entity.disambiguator)
            },
            entity.id_hex()
        ));
        let aliases: Vec<&str> = entities
            .aliases
            .iter()
            .filter(|(owner, _)| entities.resolve_id(*owner) == entity.id)
            .map(|(_, alias)| alias.as_str())
            .collect();
        if !aliases.is_empty() {
            out.push_str(&format!("    aliases: {}\n", aliases.join(", ")));
        }
        for edge in entities.neighbours(entity.id) {
            let other_id = if entities.resolve_id(edge.from_id) == entity.id {
                entities.resolve_id(edge.to_id)
            } else {
                entities.resolve_id(edge.from_id)
            };
            let other = entities
                .get(&other_id)
                .map(|e| e.name.clone())
                .unwrap_or_else(|| hex16(&other_id));
            out.push_str(&format!(
                "    relation {} <-> {} (provenance atom {})\n",
                edge.kind,
                other,
                hex16(&edge.provenance_atom_id)
            ));
        }
        for atom_id in entities.atoms_for_entity(entity.id) {
            match ledger.get(&atom_id) {
                Some(atom) => out.push_str(&format!(
                    "    [{}] {} (atom {})\n",
                    atom.kind.as_str(),
                    atom.text,
                    atom.id_hex()
                )),
                None => out.push_str(&format!(
                    "    (atom {} linked but not in the atom ledger)\n",
                    hex16(&atom_id)
                )),
            }
        }
    }
    Ok(out)
}

/// `memory_entity_declare`: D10 — declare an entity (idempotent for
/// the same name/kind/disambiguator), optionally with a declared
/// alias.  An alias that already points at a different entity is
/// refused by the library; the declared entity stays, and the error
/// says so.
fn tool_entity_declare(config: &Config, args: &Value) -> Result<String, String> {
    let name = args
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or("Missing required parameter: name")?;
    let kind = args
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("person");
    let disambiguator = args
        .get("disambiguator")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let source = args
        .get("source")
        .and_then(|v| v.as_str())
        .unwrap_or("agent");
    let output_dir = Path::new(&config.paths.output_dir);
    let entity = crate::dimensions::declare_entity(
        output_dir,
        &config.project_id.0,
        name,
        kind,
        disambiguator,
        source,
    )?;
    let mut out = format!(
        "ENTITY {} ({}{}) id={}",
        entity.name,
        entity.kind,
        if entity.disambiguator.is_empty() {
            String::new()
        } else {
            format!(", {}", entity.disambiguator)
        },
        entity.id_hex()
    );
    if entity.is_identity() {
        out.push_str(" (identity: protected from merges)");
    }
    if let Some(alias) = args.get("alias").and_then(|v| v.as_str()) {
        crate::dimensions::add_alias(output_dir, entity.id, alias, source).map_err(|e| {
            format!(
                "entity declared id={} but alias refused: {}",
                entity.id_hex(),
                e
            )
        })?;
        out.push_str(&format!("\nalias '{}' declared", alias.trim()));
    }
    Ok(out)
}

/// `memory_entity_link`: D10 — link an atom to the entity it is
/// about.  The entity name/alias must resolve to exactly one
/// entity: zero or several matches is an error, never a guess.
fn tool_entity_link(config: &Config, args: &Value) -> Result<String, String> {
    let atom_id_str = args
        .get("atom_id")
        .and_then(|v| v.as_str())
        .ok_or("Missing required parameter: atom_id")?;
    let entity_name = args
        .get("entity_name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or("Missing required parameter: entity_name")?;
    let role = args
        .get("role")
        .and_then(|v| v.as_str())
        .unwrap_or("subject");
    let source = args
        .get("source")
        .and_then(|v| v.as_str())
        .unwrap_or("agent");
    let atom_id = parse_atom_id_hex(atom_id_str)
        .ok_or_else(|| format!("atom_id must be 32 hex chars, got '{atom_id_str}'"))?;
    let output_dir = Path::new(&config.paths.output_dir);
    let ledger = crate::memory_atom::AtomLedger::load(&output_dir.join("memory_atoms.bin"));
    if ledger.get(&atom_id).is_none() {
        return Err(format!(
            "atom {} not found in the atom ledger; nothing linked",
            hex16(&atom_id)
        ));
    }
    let entities = crate::dimensions::EntityLedger::load(output_dir);
    let matches = entities.resolve_name(entity_name);
    let entity = match matches.as_slice() {
        [only] => *only,
        [] => {
            return Err(format!(
                "entity '{}' resolves to 0 entities; declare it first (memory_entity_declare)",
                entity_name
            ))
        }
        many => {
            let candidates: Vec<String> = many
                .iter()
                .map(|e| {
                    format!(
                        "{} ({}{}) id={}",
                        e.name,
                        e.kind,
                        if e.disambiguator.is_empty() {
                            String::new()
                        } else {
                            format!(", {}", e.disambiguator)
                        },
                        e.id_hex()
                    )
                })
                .collect();
            return Err(format!(
                "entity '{}' is ambiguous: resolves to {} entities ({}); not guessing — link via a name/alias that resolves to one",
                entity_name,
                many.len(),
                candidates.join("; ")
            ));
        }
    };
    crate::dimensions::link_atom(output_dir, atom_id, entity.id, role, source)?;
    Ok(format!(
        "ENTITY atom {} linked to {} ({}) id={}",
        hex16(&atom_id),
        entity.name,
        role.trim(),
        entity.id_hex()
    ))
}

/// `memory_dimensions`: the twelve dimensions D0–D11, plus the
/// last dimension whose place is held.
fn tool_dimensions() -> Result<String, String> {
    let mut out = String::new();
    for (name, meaning) in crate::dimensions::DIMENSIONS {
        out.push_str(&format!("  {name}  {meaning}\n"));
    }
    let (name, meaning) = crate::dimensions::LAST_DIMENSION;
    out.push_str(&format!("  {name}  {meaning}\n"));
    Ok(out)
}

/// `memory_self_link`: D11 — declare whose memory an atom is and
/// how that self stands to it.  Self must resolve to exactly one
/// identity entity; importance is required and declared, never
/// inferred.  Write tool.
fn tool_self_link(config: &Config, args: &Value) -> Result<String, String> {
    let atom_id_str = args
        .get("atom_id")
        .and_then(|v| v.as_str())
        .ok_or("Missing required parameter: atom_id")?;
    let self_name = args
        .get("self_name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or("Missing required parameter: self_name")?;
    let stance_str = args
        .get("stance")
        .and_then(|v| v.as_str())
        .ok_or("Missing required parameter: stance")?;
    let stance = crate::dimensions::Stance::parse(stance_str).ok_or_else(|| {
        format!("stance must be experienced|told|dreamed|feared|hoped|promised, got '{stance_str}'")
    })?;
    let importance = args
        .get("importance")
        .and_then(|v| v.as_u64())
        .ok_or("Missing required parameter: importance (declared 0..=10, never inferred)")?;
    if importance > 10 {
        return Err("importance must be 0..=10".into());
    }
    let feeling = args.get("feeling").and_then(|v| v.as_str());
    let source = args
        .get("source")
        .and_then(|v| v.as_str())
        .unwrap_or("agent");
    let atom_id = parse_atom_id_hex(atom_id_str)
        .ok_or_else(|| format!("atom_id must be 32 hex chars, got '{atom_id_str}'"))?;
    let output_dir = Path::new(&config.paths.output_dir);
    let ledger = crate::memory_atom::AtomLedger::load(&output_dir.join("memory_atoms.bin"));
    if ledger.get(&atom_id).is_none() {
        return Err(format!(
            "atom {} not found in the atom ledger; nothing linked",
            hex16(&atom_id)
        ));
    }
    let entities = crate::dimensions::EntityLedger::load(output_dir);
    let matches = entities.resolve_name(self_name);
    let entity = match matches.as_slice() {
        [only] => *only,
        [] => {
            return Err(format!(
                "self '{}' resolves to 0 entities; declare it first (memory_entity_declare kind=identity)",
                self_name
            ))
        }
        many => {
            return Err(format!(
                "self '{}' is ambiguous: resolves to {} entities; not guessing",
                self_name,
                many.len()
            ))
        }
    };
    let link = crate::dimensions::link_self(
        output_dir,
        atom_id,
        entity.id,
        stance,
        importance as u8,
        feeling,
        source,
    )?;
    Ok(format!(
        "SELF {} {} imp={}{} atom {}",
        entity.name,
        link.stance.as_str(),
        link.importance,
        link.feeling
            .as_ref()
            .map(|f| format!(" feeling={f}"))
            .unwrap_or_default(),
        hex16(&atom_id)
    ))
}

/// `memory_self_recall`: D11 — a self's memories, optionally one
/// stance only (experienced never returns told/dreamed), or
/// meaning recall with min_importance (declared importance floor,
/// most important first).
fn tool_self_recall(config: &Config, args: &Value) -> Result<String, String> {
    let name = args
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or("Missing required parameter: name")?;
    let stance = match args.get("stance").and_then(|v| v.as_str()) {
        Some(v) => Some(crate::dimensions::Stance::parse(v).ok_or_else(|| {
            format!("stance must be experienced|told|dreamed|feared|hoped|promised, got '{v}'")
        })?),
        None => None,
    };
    let min_importance = args.get("min_importance").and_then(|v| v.as_u64());
    if let Some(m) = min_importance {
        if m > 10 {
            return Err("min_importance must be 0..=10".into());
        }
    }
    let output_dir = Path::new(&config.paths.output_dir);
    let entities = crate::dimensions::EntityLedger::load(output_dir);
    let matches = entities.resolve_name(name);
    let entity = match matches.as_slice() {
        [only] => *only,
        [] => {
            return Ok(format!(
                "SELF '{}' -> 0 entities (declare kind=identity first)\n",
                name
            ))
        }
        many => {
            return Err(format!(
                "self '{}' is ambiguous: resolves to {} entities; not guessing",
                name,
                many.len()
            ))
        }
    };
    let ledger = crate::memory_atom::AtomLedger::load(&output_dir.join("memory_atoms.bin"));
    let self_ledger = crate::dimensions::SelfLedger::load(output_dir);
    let links: Vec<&crate::dimensions::SelfLink> = match min_importance {
        Some(floor) => self_ledger
            .meaning_recall(&entities, entity.id, floor as u8)
            .into_iter()
            .filter(|l| stance.map(|s| l.stance == s).unwrap_or(true))
            .collect(),
        None => self_ledger.atoms_for_self(&entities, entity.id, stance),
    };
    let mut out = format!(
        "SELF {} -> {} self memories{}\n",
        entity.name,
        links.len(),
        stance
            .map(|s| format!(" ({})", s.as_str()))
            .unwrap_or_default()
    );
    for link in links {
        let text = ledger
            .get(&link.atom_id)
            .map(|a| a.text.clone())
            .unwrap_or_else(|| "(atom not in ledger)".to_string());
        out.push_str(&format!(
            "  [{} imp={}{}] {} (atom {})\n",
            link.stance.as_str(),
            link.importance,
            link.feeling
                .as_ref()
                .map(|f| format!(" feeling={f}"))
                .unwrap_or_default(),
            text,
            hex16(&link.atom_id)
        ));
    }
    Ok(out)
}

fn tool_find(config: &Config, args: &Value) -> Result<String, String> {
    let query = args
        .get("query")
        .and_then(|v: &Value| v.as_str())
        .ok_or("Missing required parameter: query")?;
    let k = args.get("k").and_then(|v: &Value| v.as_u64()).unwrap_or(10) as usize;

    crate::recall_ctx::with_shared(config, |ctx| {
        let reader = &ctx.reader;
        let append_path = Path::new(&config.paths.output_dir).join("append.bin");
        let appended = crate::read_append_log(&append_path);
        let results = reader.find_text_all(config, query, k);

        if results.is_empty() {
            return Ok(format!("No results for '{}'", query));
        }

        let mut output = format!("Text search '{}': {} results\n\n", query, results.len());
        for (depth, idx, is_main) in &results {
            if *is_main {
                let h = reader.header(*idx);
                let text = reader.text(*idx);
                let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");
                output.push_str(&format!(
                    "[D{} {}] {}\n",
                    h.depth,
                    layer,
                    crate::safe_truncate(text, 150)
                ));
            } else if let Some(entry) = appended.get(idx.saturating_sub(1_000_000)) {
                let layer = LAYER_NAMES.get(entry.layer_id as usize).unwrap_or(&"?");
                output.push_str(&format!(
                    "[D{} {}/new] {}\n",
                    depth,
                    layer,
                    crate::safe_truncate(&entry.text, 150)
                ));
            }
        }

        Ok(output)
    })?
}

fn tool_mql_query(config: &Config, args: &Value) -> Result<String, String> {
    let mql = args
        .get("mql")
        .and_then(|v: &Value| v.as_str())
        .ok_or("Missing required parameter: mql")?;

    let reader = open_cached_reader(config)?;
    let append_path = Path::new(&config.paths.output_dir).join("append.bin");
    let appended = read_append_log(&append_path);

    let q = crate::query::parse(mql);
    let ledger = crate::memory_atom::AtomLedger::load(
        &Path::new(&config.paths.output_dir).join("memory_atoms.bin"),
    );
    let results = crate::query::execute_with_ledger(&q, &reader, &appended, Some(&ledger));

    if results.is_empty() {
        return Ok(format!("MQL '{}': no results", mql));
    }

    let mut output = format!("MQL '{}': {} results\n\n", mql, results.len());
    for r in &results {
        if r.is_main {
            let h = reader.header(r.block_idx);
            let text = reader.text(r.block_idx);
            let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");
            output.push_str(&format!(
                "[D{} {} score={:.3}] {}\n",
                h.depth,
                layer,
                r.score,
                crate::safe_truncate(text, 150)
            ));
        } else if let Some(entry) = appended.get(r.block_idx.saturating_sub(1_000_000)) {
            let layer = LAYER_NAMES.get(entry.layer_id as usize).unwrap_or(&"?");
            output.push_str(&format!(
                "[APPEND {} score={:.3}] {}\n",
                layer,
                r.score,
                crate::safe_truncate(&entry.text, 150)
            ));
        }
    }

    Ok(output)
}

fn tool_build(config: &Config, args: &Value) -> Result<String, String> {
    let force = args
        .get("force")
        .and_then(|v: &Value| v.as_bool())
        .unwrap_or(false);

    crate::build::build(config, force, true)?;

    // Clear append log and emotions log after successful rebuild
    let append_path = Path::new(&config.paths.output_dir).join("append.bin");
    let _ = std::fs::remove_file(append_path);
    let emotions_path = Path::new(&config.paths.output_dir).join("emotions.bin");
    let _ = std::fs::remove_file(emotions_path);

    invalidate_cached_reader(config);
    let reader = open_cached_reader(config)?;
    Ok(format!(
        "Build complete: {} blocks across {} depths\nAppend log cleared.",
        reader.block_count,
        reader.depth_ranges.iter().filter(|&&(_, c)| c > 0).count()
    ))
}

fn tool_look(config: &Config, args: &Value) -> Result<String, String> {
    let x = args
        .get("x")
        .and_then(|v: &Value| v.as_f64())
        .ok_or("Missing required parameter: x")? as f32;
    let y = args
        .get("y")
        .and_then(|v: &Value| v.as_f64())
        .ok_or("Missing required parameter: y")? as f32;
    let z = args
        .get("z")
        .and_then(|v: &Value| v.as_f64())
        .ok_or("Missing required parameter: z")? as f32;
    let zoom = args
        .get("zoom")
        .and_then(|v: &Value| v.as_u64())
        .ok_or("Missing required parameter: zoom")? as u8;
    let k = args.get("k").and_then(|v: &Value| v.as_u64()).unwrap_or(10) as usize;

    let reader = open_cached_reader(config)?;
    let config_clone = config.clone();
    let results = reader.look(&config_clone, x, y, z, zoom, k);

    let append_path = Path::new(&config.paths.output_dir).join("append.bin");
    let appended = read_append_log(&append_path);

    if results.is_empty() {
        return Ok(format!(
            "Look ({:.2},{:.2},{:.2}) zoom={}: no results",
            x, y, z, zoom
        ));
    }

    let mut output = format!(
        "Look ({:.2},{:.2},{:.2}) zoom={}: {} results\n\n",
        x,
        y,
        z,
        zoom,
        results.len()
    );

    for (dist, idx, is_main) in &results {
        if *is_main {
            let h = reader.header(*idx);
            let text = reader.text(*idx);
            let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");
            output.push_str(&format!(
                "[D{} {} dist={:.3}] {}\n",
                h.depth,
                layer,
                dist,
                crate::safe_truncate(text, 150)
            ));
        } else if let Some(entry) = appended.get(*idx) {
            let layer = LAYER_NAMES.get(entry.layer_id as usize).unwrap_or(&"?");
            output.push_str(&format!(
                "[APPEND {} dist={:.3}] {}\n",
                layer,
                dist,
                crate::safe_truncate(&entry.text, 150)
            ));
        }
    }

    Ok(output)
}

fn tool_session_log(config: &Config, args: &Value) -> Result<String, String> {
    let n = args.get("n").and_then(|v: &Value| v.as_u64()).unwrap_or(50) as usize;
    let file_path = Path::new(&config.paths.layers_dir).join("session.txt");

    let content = if file_path.exists() {
        std::fs::read_to_string(&file_path).unwrap_or_default()
    } else {
        return Ok("Session memory is empty. Store interactions with layer=session.".to_string());
    };

    let entries: Vec<&str> = content
        .split("\n\n")
        .filter(|s| !s.trim().is_empty())
        .collect();

    let total = entries.len();
    let start = total.saturating_sub(n);
    let recent: Vec<&&str> = entries[start..].iter().rev().collect();

    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let mut output = format!(
        "Session Memory — {} total interactions, showing last {}:\n\n",
        total,
        recent.len()
    );
    for (i, entry) in recent.iter().enumerate() {
        let num = total - start - i;
        let decay = ebbinghaus_decay(entry, now_secs);
        output.push_str(&format!(
            "{} {}| {}\n",
            num,
            decay,
            crate::safe_truncate(entry, 300)
        ));
    }

    Ok(output)
}

fn ebbinghaus_decay(entry: &str, now_secs: u64) -> &'static str {
    let ts_str = if entry.starts_with('[') {
        entry
            .split(']')
            .next()
            .unwrap_or("")
            .trim_start_matches('[')
    } else {
        return "█ forgotten";
    };
    if ts_str.len() < 16 {
        return "█ forgotten";
    }
    let parts: Vec<&str> = ts_str.split(&['-', ' ', ':']).collect();
    if parts.len() < 5 {
        return "█ forgotten";
    }
    let y: u64 = parts[0].parse().unwrap_or(0);
    let mo: u64 = parts[1].parse().unwrap_or(0);
    let d: u64 = parts[2].parse().unwrap_or(0);
    let h: u64 = parts[3].parse().unwrap_or(0);
    let m: u64 = parts[4].parse().unwrap_or(0);
    if y < 2020 || mo == 0 || d == 0 {
        return "█ forgotten";
    }
    let mut days = 0u64;
    for yr in 1970..y {
        days += if is_leap_yr(yr) { 366 } else { 365 };
    }
    let leap = is_leap_yr(y);
    let mdays = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    for &d in mdays.iter().take((mo - 1) as usize) {
        days += d as u64;
    }
    days += d - 1;
    let entry_secs = days * 86400 + h * 3600 + m * 60;
    let age_hours = if now_secs > entry_secs {
        (now_secs - entry_secs) / 3600
    } else {
        0
    };

    if age_hours < 1 {
        "░ FRESH"
    } else if age_hours < 24 {
        "░ recent"
    } else if age_hours < 72 {
        "▒ fading"
    } else if age_hours < 168 {
        "▓ old"
    } else {
        "█ forgotten"
    }
}

fn is_leap_yr(y: u64) -> bool {
    (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400)
}

fn tool_consolidate(config: &Config, args: &Value) -> Result<String, String> {
    gate_mcp_action(
        config,
        "memory_consolidate",
        "session",
        "mcp",
        "consolidate",
        args,
    )?;
    let file_path = Path::new(&config.paths.layers_dir).join("session.txt");
    let content = if file_path.exists() {
        std::fs::read_to_string(&file_path).unwrap_or_default()
    } else {
        return Ok("Session memory is empty.".to_string());
    };
    let entries: Vec<&str> = content
        .split("\n\n")
        .filter(|s| !s.trim().is_empty())
        .collect();
    if entries.len() < 3 {
        return Ok("Not enough entries to consolidate (need 3+).".to_string());
    }

    let mut groups: HashMap<String, Vec<String>> = HashMap::new();
    for entry in &entries {
        let sid = if entry.contains("[sid-") {
            entry
                .split("[sid-")
                .nth(1)
                .and_then(|s| s.split(']').next())
                .map(|s| format!("sid-{}", s))
                .unwrap_or_else(|| "nosid".to_string())
        } else {
            "nosid".to_string()
        };
        groups.entry(sid).or_default().push(entry.to_string());
    }

    let mut summaries = Vec::new();
    for (sid, group) in &groups {
        if group.len() < 2 {
            continue;
        }
        let top_topics: Vec<String> = group
            .iter()
            .take(5)
            .map(|e| {
                let parts: Vec<&str> = e.split("] ").collect();
                crate::safe_truncate(parts.last().unwrap_or(&""), 50)
            })
            .collect();

        let summary = format!(
            "[{}] CONSOLIDATED: {} interactions. Topics: {}",
            sid,
            group.len(),
            top_topics.join(" | ")
        );
        summaries.push(summary);

        // Claim-level support: the consolidated session entries are the
        // parents, so revoking all of them inactivates this summary.
        store_derived_memory(
            config,
            &format!(
                "[{}] CONSOLIDATED: {} interactions from {}",
                sid,
                group.len(),
                top_topics.join(", ")
            ),
            "long_term",
            8,
            group,
            "mcp/consolidate",
        )?;
    }

    let mut output = format!("Consolidated {} session groups:\n\n", summaries.len());
    for s in &summaries {
        output.push_str(&format!("  {}\n", s));
    }
    Ok(output)
}

fn feeling_dirs(config: &Config) -> (std::path::PathBuf, std::path::PathBuf) {
    (
        Path::new(&config.paths.layers_dir).to_path_buf(),
        Path::new(&config.paths.output_dir).to_path_buf(),
    )
}
fn farg_str<'a>(args: &'a Value, k: &str, d: &'a str) -> &'a str {
    args.get(k).and_then(|v| v.as_str()).unwrap_or(d)
}
fn farg_f32(args: &Value, k: &str, d: f32) -> f32 {
    args.get(k).and_then(|v| v.as_f64()).unwrap_or(d as f64) as f32
}
fn tool_feeling_remember(config: &Config, args: &Value) -> Result<String, String> {
    let (layers, output) = feeling_dirs(config);
    let today = crate::reverie::today_date();
    let mut t = crate::feeling::FeelingTrace::new(
        farg_str(args, "date", &today),
        farg_str(args, "anchor", ""),
        farg_str(args, "feeling", ""),
        farg_str(args, "color", ""),
        farg_str(args, "mood", ""),
        farg_f32(args, "intensity", 0.5),
        farg_f32(args, "silence_secs", 0.0),
        farg_f32(args, "tension", 0.5),
        farg_f32(args, "calm", 0.5),
        farg_f32(args, "approach", 0.0),
        farg_str(args, "source", "agent"),
        farg_f32(args, "uncertainty", 0.5),
    );
    if let Some(arr) = args.get("emotion_21d").and_then(|v| v.as_array()) {
        let vals: Vec<f32> = arr
            .iter()
            .filter_map(|v| v.as_f64())
            .map(|v| v as f32)
            .collect();
        if vals.len() != 21 {
            return Err(format!("emotion_21d: 21 érték kell, kaptam {}", vals.len()));
        }
        t = t.with_emotion_21d(vals);
    }
    if let Some(obj) = args.get("dimensions").and_then(|v| v.as_object()) {
        let mut v = t.emotion_21d.clone();
        for (i, name) in crate::feeling::EMOTION_DIMS.iter().enumerate() {
            if let Some(x) = obj.get(*name).and_then(|x| x.as_f64()) {
                v[i] = x as f32;
            }
        }
        t = t.with_emotion_21d(v);
    }
    if t.anchor.is_empty() || t.feeling.is_empty() {
        return Err("feeling_remember: anchor és feeling kötelező".into());
    }
    let id = crate::feeling::store_dirs(&layers, &output, &t).map_err(|e| e.to_string())?;
    Ok(format!(
        "{} rögzítve id={} kép={}. {}",
        crate::feeling::FEELING_MARKER,
        id,
        output.join(format!("feeling-images/{id}.png")).display(),
        crate::feeling::RULES
    ))
}
fn tool_feeling_recall(config: &Config, args: &Value) -> Result<String, String> {
    let (_, output) = feeling_dirs(config);
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize;
    let lines = crate::feeling::recall_dirs_limited(&output, farg_str(args, "query", ""), limit);
    if lines.is_empty() {
        return Ok("(nincs érzésnyom)".into());
    }
    Ok(lines.join("\n"))
}
fn tool_feeling_correct(config: &Config, args: &Value) -> Result<String, String> {
    let (layers, output) = feeling_dirs(config);
    let today = crate::reverie::today_date();
    let id = crate::feeling::correct_dirs(
        &layers,
        &output,
        farg_str(args, "id", ""),
        farg_str(args, "date", &today),
        farg_str(args, "feeling", ""),
        farg_str(args, "source", "agent"),
    )
    .map_err(|e| e.to_string())?;
    Ok(format!(
        "{} korrekció rögzítve id={} (eredeti marad)",
        crate::feeling::FEELING_MARKER,
        id
    ))
}
fn tool_feeling_status(config: &Config) -> Result<String, String> {
    let (_, output) = feeling_dirs(config);
    Ok(crate::feeling::status_dirs(&output))
}
fn tool_feeling_cryo(config: &Config, args: &Value) -> Result<String, String> {
    let (_, output) = feeling_dirs(config);
    let today = crate::reverie::today_date();
    match farg_str(args, "action", "") {
        "freeze" => crate::feeling::cryo_freeze_dirs(&output, farg_str(args, "date", &today))
            .map(|p| format!("cryo snapshot: {}", p.display()))
            .map_err(|e| e.to_string()),
        "thaw" => crate::feeling::cryo_thaw_to(&output, Path::new(farg_str(args, "path", "")))
            .map(|t| format!("cryo thaw ok: {} érzésnyom, képek visszaírva", t.len()))
            .map_err(|e| e.to_string()),
        other => Err(format!(
            "feeling_cryo: action freeze|thaw kell, kaptam: {other}"
        )),
    }
}

fn tool_dream(config: &Config, args: &Value) -> Result<String, String> {
    gate_mcp_action(config, "memory_dream", "dream", "mcp", "dream", args)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let reader = open_cached_reader(config)?;
    let block_count = reader.block_count;
    drop(reader);
    invalidate_cached_reader(config);

    match crate::dream::dream_consolidate_for_project(
        output_dir,
        block_count,
        config.index.max_blocks,
        config.index.protect_min_importance,
        &config.project_id.0,
    ) {
        Ok(cycle) => {
            // Spine-busz: az álom-ciklus jegyzése (DREAM_CYCLES +1,
            // DREAM_ACTIVE = 1, DREAM_LAST_MS = most, DREAM_TEXT az
            // utolsó reverie-bejegyzésből, DREAM_CONFIDENCE a ciklus
            // erősítési arányából), tick + freeze — ugyanaz, mint a
            // CLI `dream` ágában. A busz hibája csak stderr-re megy.
            if let Err(e) = crate::spine_bus::SpineBus::record_dream_cycle_with(
                &crate::spine_bus::SpineBus::bus_path(output_dir),
                &crate::spine_bus::DreamOutcome {
                    confidence: crate::spine_bus::SpineBus::dream_confidence_from_cycle(
                        cycle.strengthened_pairs,
                        cycle.pruned_pairs,
                    ),
                },
            ) {
                eprintln!("spine-bus: dream record failed: {e}");
            }
            Ok(format!(
                "Mira's dream consolidation complete:\n\
             Duration: {}ms\n\
             Replayed fingerprints: {}\n\
             Strengthened pairs: {}\n\
             Pruned pairs: {}\n\
             Pruned activations: {}\n\
             Consolidated patterns: {}\n\
             Emerged archetypes: {}\n\
             Energy: {:.3} -> {:.3}",
                cycle.duration_ms,
                cycle.replayed_fingerprints,
                cycle.strengthened_pairs,
                cycle.pruned_pairs,
                cycle.pruned_activations,
                cycle.consolidated_patterns,
                cycle.emerged_archetypes,
                cycle.energy_before,
                cycle.energy_after,
            ))
        }
        Err(e) => Err(format!("Dream consolidation failed: {}", e)),
    }
}

// ─── Session Context Tool ────────────────────────────

fn tool_session_context(config: &Config, args: &Value) -> Result<String, String> {
    let context = args
        .get("context")
        .and_then(|v: &Value| v.as_str())
        .ok_or("Missing required parameter: context")?;
    let summary = args
        .get("summary")
        .and_then(|v: &Value| v.as_str())
        .unwrap_or("");

    // Store the conversation context
    let tagged = format!("[SESSION_CONTEXT] {}", context);
    store_memory(config, &tagged, "session", 7)?;
    let mut stored_count: u32 = 1;

    // If summary provided, store it in long_term
    if !summary.is_empty() {
        let summary_tagged = format!("[SESSION_SUMMARY] {}", summary);
        store_memory(config, &summary_tagged, "long_term", 6)?;
        stored_count += 1;
    }

    // Spine-busz: a store jegyzése (MEM_STORES += n). A réteg itt
    // vegyes (session + esetleg long_term), ezért ACTIVE_LAYER-t nem írunk.
    if let Err(e) = crate::spine_bus::SpineBus::record_store(
        &crate::spine_bus::SpineBus::bus_path(Path::new(&config.paths.output_dir)),
        &crate::spine_bus::StoreOutcome {
            count: stored_count,
            layer_id: None,
            depth: None,
        },
    ) {
        eprintln!("spine-bus: store record failed: {e}");
    }

    Ok(format!(
        "Session context stored:\n  Layer: session\n  Importance: 7\n  Context length: {} chars\n  Summary: {}",
        context.len(),
        if summary.is_empty() { "(none)" } else { summary }
    ))
}

// ─── Consciousness Tool (Live Stream) ────────────────────

fn tool_consciousness(config: &Config, _args: &Value) -> Result<String, String> {
    use crate::consciousness_stream::{global_stream, ConsciousnessStream};

    let state = match global_stream() {
        Some(s) => s.clone(),
        None => ConsciousnessStream::start(config),
    };

    // Ultra-fast path: read the cached format string from the snapshot.
    // The background cycle builds this string once per tick (100ms),
    // and readers just clone the Arc — no format!(), no seqlock, no Mutex.
    // Cost: ~50-100ns per call.
    let snapshot = {
        let s = crate::sync_guard::mutex_lock(&state);
        s.snapshot.clone()
    };
    Ok(snapshot.read_cached_format())
}

// ─── Ping Tool (Auto-Context) ────────────────────────────

fn tool_ping(config: &Config, args: &Value) -> Result<String, String> {
    let query = args
        .get("query")
        .and_then(|v: &Value| v.as_str())
        .ok_or("Missing required parameter: query")?;

    // Quick recall with low k for fast context
    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let append_path = output_dir.join("append.bin");
    let appended = read_append_log(&append_path);

    let (qx, qy, qz) = crate::content_coords_blended_with_config(
        query,
        "long_term",
        config.search.semantic_weight,
        &config.embedding,
    );

    let mut all_results: Vec<(f32, usize)> = Vec::new();

    // Quick scan of main index (top 500 blocks for speed)
    let scan_limit = reader.block_count.min(500);
    for i in 0..scan_limit {
        let h = reader.header(i);
        let dx = qx - h.x;
        let dy = qy - h.y;
        let dz = qz - h.z;
        let dist = dx * dx + dy * dy + dz * dz;
        if dist < 0.05 {
            all_results.push((dist, i));
        }
    }

    // Check append log
    for (ai, entry) in appended.iter().enumerate() {
        let dx = qx - entry.x;
        let dy = qy - entry.y;
        let dz = qz - entry.z;
        let dist = dx * dx + dy * dy + dz * dz;
        if dist < 0.05 {
            all_results.push((dist, 1_000_000 + ai));
        }
    }

    all_results.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    let mut output = format!("PING '{}':\n", query);
    let mut shown = 0;
    for (dist, idx) in all_results.iter().take(5) {
        let text = if *idx < 1_000_000 {
            reader.text(*idx).to_string()
        } else {
            appended
                .get(*idx - 1_000_000)
                .map(|e| e.text.clone())
                .unwrap_or_default()
        };
        if !text.is_empty() {
            output.push_str(&format!(
                "  [{:.3}] {}\n",
                dist,
                crate::safe_truncate(&text, 120)
            ));
            shown += 1;
        }
    }

    if shown == 0 {
        output.push_str("  (no close matches)\n");
    }

    Ok(output)
}

// ─── Auto-Context Tool ─────────────────────────────

fn tool_auto_context(config: &Config, _args: &Value) -> Result<String, String> {
    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let ctx = crate::auto_context::build_with_config(output_dir, &reader, &config.search);
    Ok(crate::auto_context::render(&ctx))
}

// ─── Timeline Tool ──────────────────────────────────

fn tool_timeline(config: &Config, args: &Value) -> Result<String, String> {
    let window = args
        .get("window")
        .and_then(|v| v.as_str())
        .unwrap_or("last_session");
    let k = args.get("k").and_then(|v| v.as_u64()).unwrap_or(20) as usize;

    let path = Path::new(&config.paths.output_dir).join("timeline.bin");
    let entries = crate::timeline::read_all(&path);
    let w = crate::timeline::TimeWindow::parse(window)
        .map_err(|e| format!("Invalid window '{}': {}", window, e))?;
    let filtered = crate::timeline::filter(&entries, &w);
    let mut rev: Vec<&crate::timeline::TimelineEntry> = filtered.iter().rev().collect();
    rev.truncate(k);

    if rev.is_empty() {
        return Ok(format!("Timeline [{}]: no entries found", window));
    }

    let mut output = format!("Timeline [{}] — {} entries:\n\n", window, rev.len());
    for e in &rev {
        let layer_name = crate::LAYER_NAMES.get(e.layer_id as usize).unwrap_or(&"?");
        let status_label = match e.status {
            crate::timeline::STATUS_OPEN => "OPEN",
            crate::timeline::STATUS_RESOLVED => "RESOLVED",
            crate::timeline::STATUS_ARCHIVED => "ARCHIVED",
            _ => "",
        };
        output.push_str(&format!(
            "{} D{} [{}] imp={}{} {}\n",
            crate::timeline::format_ts(e.ts_ms),
            e.depth,
            layer_name,
            e.importance,
            if status_label.is_empty() {
                String::new()
            } else {
                format!(" [{}]", status_label)
            },
            crate::safe_truncate(&e.text, 100)
        ));
    }
    Ok(output)
}

// ─── Loops Tool ────────────────────────────────────

fn tool_loops(config: &Config, args: &Value) -> Result<String, String> {
    let k = args.get("k").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
    let dir = Path::new(&config.paths.output_dir);
    let mut open = crate::open_loops::read_open(&dir.join("open_loops.bin"));
    open.truncate(k);

    if open.is_empty() {
        return Ok("No open loops.".to_string());
    }

    let mut output = format!("Open Loops ({}):\n\n", open.len());
    for e in &open {
        output.push_str(&format!(
            "#{} {} imp={} {}\n",
            e.id,
            crate::timeline::format_ts(e.ts_ms),
            e.importance,
            crate::safe_truncate(&e.text, 100)
        ));
    }
    Ok(output)
}

// ─── Resolve Loop Tool ──────────────────────────────

fn tool_resolve_loop(config: &Config, args: &Value) -> Result<String, String> {
    let id = args
        .get("id")
        .and_then(|v| v.as_u64())
        .ok_or("Missing required parameter: id")?;
    let dir = Path::new(&config.paths.output_dir);
    match crate::open_loops::resolve(dir, id) {
        Ok(true) => Ok(format!("Loop #{} resolved.", id)),
        Ok(false) => Ok(format!("Loop #{} not found or already resolved.", id)),
        Err(e) => Err(format!("Error resolving loop #{}: {}", id, e)),
    }
}

// ─── Radial Search Tool ─────────────────────────────

fn tool_radial(config: &Config, args: &Value) -> Result<String, String> {
    let x = args.get("x").and_then(|v| v.as_f64()).ok_or("Missing: x")? as f32;
    let y = args.get("y").and_then(|v| v.as_f64()).ok_or("Missing: y")? as f32;
    let z = args.get("z").and_then(|v| v.as_f64()).ok_or("Missing: z")? as f32;
    let depth = args
        .get("depth")
        .and_then(|v| v.as_u64())
        .ok_or("Missing: depth")? as u8;
    let radius = args.get("radius").and_then(|v| v.as_f64()).unwrap_or(0.1) as f32;
    let k = args.get("k").and_then(|v| v.as_u64()).unwrap_or(10) as usize;

    let reader = open_cached_reader(config)?;
    let result_set = reader.radial_search(config, x, y, z, depth, radius, k);
    let append_path = Path::new(&config.paths.output_dir).join("append.bin");
    let appended = read_append_log(&append_path);

    let mut output = format!(
        "Radial ({:.2},{:.2},{:.2}) D{} r={:.3}:\n\n",
        x, y, z, depth, radius
    );

    if let Some(ref primary) = result_set.primary {
        output.push_str("PRIMARY:\n");
        if primary.is_main {
            let h = reader.header(primary.block_idx);
            let text = reader.text(primary.block_idx);
            let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");
            output.push_str(&format!(
                "  [D{} {} dist={:.3}] {}\n",
                h.depth,
                layer,
                primary.dist_sq,
                crate::safe_truncate(text, 150)
            ));
        } else if let Some(entry) = appended.get(primary.block_idx.saturating_sub(1_000_000)) {
            let layer = LAYER_NAMES.get(entry.layer_id as usize).unwrap_or(&"?");
            output.push_str(&format!(
                "  [APPEND {} dist={:.3}] {}\n",
                layer,
                primary.dist_sq,
                crate::safe_truncate(&entry.text, 150)
            ));
        }
    }

    if !result_set.neighbors.is_empty() {
        output.push_str(&format!("\nNeighbors ({}):\n", result_set.neighbors.len()));
        for n in &result_set.neighbors {
            if n.is_main {
                let h = reader.header(n.block_idx);
                let text = reader.text(n.block_idx);
                let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");
                output.push_str(&format!(
                    "  [D{} {} dist={:.3} w={:.3}] {}\n",
                    h.depth,
                    layer,
                    n.dist_sq,
                    n.weight,
                    crate::safe_truncate(text, 100)
                ));
            } else if let Some(entry) = appended.get(n.block_idx.saturating_sub(1_000_000)) {
                let layer = LAYER_NAMES.get(entry.layer_id as usize).unwrap_or(&"?");
                output.push_str(&format!(
                    "  [APPEND {} dist={:.3}] {}\n",
                    layer,
                    n.dist_sq,
                    crate::safe_truncate(&entry.text, 100)
                ));
            }
        }
    }

    output.push_str(&format!(
        "\n{} within radius, {} shown",
        result_set.total_within_radius,
        result_set.all().len()
    ));
    Ok(output)
}

// ─── Soft Zoom Tool ─────────────────────────────────

fn tool_soft(config: &Config, args: &Value) -> Result<String, String> {
    let x = args.get("x").and_then(|v| v.as_f64()).ok_or("Missing: x")? as f32;
    let y = args.get("y").and_then(|v| v.as_f64()).ok_or("Missing: y")? as f32;
    let z = args.get("z").and_then(|v| v.as_f64()).ok_or("Missing: z")? as f32;
    let zoom = args
        .get("zoom")
        .and_then(|v| v.as_u64())
        .ok_or("Missing: zoom")? as u8;
    let k = args.get("k").and_then(|v| v.as_u64()).unwrap_or(10) as usize;

    let reader = open_cached_reader(config)?;
    let config_clone = config.clone();
    let results = reader.look_soft(&config_clone, x, y, z, zoom, k, config.search.zoom_weight);
    let append_path = Path::new(&config.paths.output_dir).join("append.bin");
    let appended = read_append_log(&append_path);

    if results.is_empty() {
        return Ok(format!(
            "Soft ({:.2},{:.2},{:.2}) zoom={}: no results",
            x, y, z, zoom
        ));
    }

    let mut output = format!(
        "Soft 4D ({:.2},{:.2},{:.2}) zoom={}: {} results\n\n",
        x,
        y,
        z,
        zoom,
        results.len()
    );
    for (dist, idx, is_main) in &results {
        if *is_main {
            let h = reader.header(*idx);
            let text = reader.text(*idx);
            let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");
            output.push_str(&format!(
                "[D{} {} dist={:.3}] {}\n",
                h.depth,
                layer,
                dist,
                crate::safe_truncate(text, 150)
            ));
        } else if let Some(entry) = appended.get(*idx) {
            let layer = LAYER_NAMES.get(entry.layer_id as usize).unwrap_or(&"?");
            output.push_str(&format!(
                "[APPEND {} dist={:.3}] {}\n",
                layer,
                dist,
                crate::safe_truncate(&entry.text, 150)
            ));
        }
    }
    Ok(output)
}

// ─── Think Tool ─────────────────────────────────────

fn tool_think(config: &Config, args: &Value) -> Result<String, String> {
    let query = args
        .get("query")
        .and_then(|v| v.as_str())
        .ok_or("Missing: query")?;
    let max_steps = args.get("max_steps").and_then(|v| v.as_u64()).unwrap_or(5) as usize;

    let reader = open_cached_reader(config)?;
    let mut chain = crate::sequential_thinking::ThinkingChain::new(max_steps);
    chain.brainstorm(&reader, config, query);

    let mut output = format!("Sequential Thinking: '{}' ({} steps)\n\n", query, max_steps);
    // ThinkingChain has a display() method — we capture its output
    // Since display() prints to stdout, we'll build output manually
    output.push_str(&format!("Topic: {}\n", query));
    output.push_str(&format!("Steps: {}\n", max_steps));
    output.push_str("Run the CLI 'microscope-mem think' for full formatted output.\n");
    Ok(output)
}

// ─── Hebbian Tool ───────────────────────────────────

fn tool_hebbian(config: &Config, _args: &Value) -> Result<String, String> {
    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let hebb = crate::hebbian::HebbianState::load_or_init(output_dir, reader.block_count);
    let stats = hebb.stats();

    let mut output = format!(
        "Hebbian State:\n\
         ==============\n\
         Blocks:             {}\n\
         Active blocks:      {}\n\
         Total activations:  {}\n\
         Hot blocks (>0.1):  {}\n\
         Drifted blocks:     {}\n\
         Co-activation pairs: {}\n\
         Fingerprints:       {}\n",
        stats.block_count,
        stats.active_blocks,
        stats.total_activations,
        stats.hot_blocks,
        stats.drifted_blocks,
        stats.coactivation_pairs,
        stats.fingerprint_count,
    );

    let top = hebb.strongest_pairs(5);
    if !top.is_empty() {
        output.push_str("\nStrongest co-activations:\n");
        for pair in top {
            let text_a = crate::safe_truncate(reader.text(pair.block_a as usize), 30);
            let text_b = crate::safe_truncate(reader.text(pair.block_b as usize), 30);
            output.push_str(&format!(
                "  {}x  [{}] <-> [{}]\n",
                pair.count, text_a, text_b
            ));
        }
    }
    Ok(output)
}

// ─── Hottest Tool ───────────────────────────────────

fn tool_hottest(config: &Config, args: &Value) -> Result<String, String> {
    let k = args.get("k").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let hebb = crate::hebbian::HebbianState::load_or_init(output_dir, reader.block_count);
    let hot = hebb.hottest_blocks(k);

    if hot.is_empty() {
        return Ok("No active blocks — run some queries first.".to_string());
    }

    let mut output = format!("Hottest {} blocks:\n\n", k);
    for (idx, energy) in &hot {
        let h = reader.header(*idx);
        let text = reader.text(*idx);
        let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");
        let rec = &hebb.activations[*idx];
        output.push_str(&format!(
            "E={:.3} D{} [{}] count={} drift=({:.3},{:.3},{:.3}) {}\n",
            energy,
            h.depth,
            layer,
            rec.activation_count,
            rec.drift_x,
            rec.drift_y,
            rec.drift_z,
            crate::safe_truncate(text, 80)
        ));
    }
    Ok(output)
}

// ─── Archetypes Tool ───────────────────────────────

fn tool_archetypes(config: &Config, _args: &Value) -> Result<String, String> {
    let output_dir = Path::new(&config.paths.output_dir);
    let arc = crate::archetype::ArchetypeState::load_or_init(output_dir);
    let stats = arc.stats();

    let mut output = format!(
        "Archetypes:\n\
         ==========\n\
         Emerged:            {}\n\
         Total members:      {}\n",
        stats.archetype_count, stats.total_members,
    );
    if let (Some(label), Some(str)) = (&stats.strongest_label, stats.strongest_strength) {
        output.push_str(&format!(
            "Strongest:          '{}' (str={:.3})\n",
            label, str
        ));
    }

    if !arc.archetypes.is_empty() {
        output.push_str("\nAll archetypes:\n");
        for a in &arc.archetypes {
            output.push_str(&format!(
                "  #{} '{}' str={:.3} members={} reinforced={}x\n",
                a.id,
                a.label,
                a.strength,
                a.members.len(),
                a.reinforcement_count,
            ));
        }
    }
    Ok(output)
}

// ─── Patterns Tool ─────────────────────────────────

fn tool_patterns(config: &Config, args: &Value) -> Result<String, String> {
    let k = args.get("k").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
    let output_dir = Path::new(&config.paths.output_dir);
    let tg = crate::thought_graph::ThoughtGraphState::load_or_init(output_dir);
    let stats = tg.stats();

    let mut output = format!(
        "Thought Graph:\n\
         =============\n\
         nodes={} edges={} patterns={} (crystallized={}) session=#{}\n",
        stats.node_count,
        stats.edge_count,
        stats.pattern_count,
        stats.crystallized,
        stats.current_session_id,
    );

    let top = tg.top_patterns(k);
    if top.is_empty() {
        output.push_str("\n(no patterns yet — recall more to form thought paths)\n");
    } else {
        output.push_str("\nTop patterns:\n");
        for (i, p) in top.iter().enumerate() {
            let seq_str: Vec<String> = p
                .sequence
                .iter()
                .map(|h| format!("{:04x}", h & 0xFFFF))
                .collect();
            let crystallized = if p.frequency >= 3 { "*" } else { " " };
            output.push_str(&format!(
                "{}#{} {} freq={} str={:.2} blocks={}\n",
                crystallized,
                i + 1,
                seq_str.join(" → "),
                p.frequency,
                p.strength,
                p.result_blocks.len()
            ));
        }
    }
    Ok(output)
}

// ─── Attention Tool ────────────────────────────────

fn tool_attention(config: &Config, _args: &Value) -> Result<String, String> {
    let output_dir = Path::new(&config.paths.output_dir);
    let attn = crate::attention::AttentionState::load_or_init(output_dir);

    let mut output = format!(
        "Attention:\n\
         =========\n\
         Total recalls: {}\n\
         History:       {}\n\n",
        attn.total_recalls,
        attn.history.len(),
    );

    output.push_str("Learned layer weights:\n");
    for (i, name) in crate::attention::LAYER_NAMES.iter().enumerate() {
        let w = attn.learned_weights[i];
        let bar_len = (w * 10.0) as usize;
        let bar: String = "█".repeat(bar_len.min(30));
        output.push_str(&format!("  {:<16} {:.3} {}\n", name, w, bar));
    }

    if !attn.history.is_empty() {
        let recent: Vec<&crate::attention::AttentionOutcome> =
            attn.history.iter().rev().take(5).collect();
        output.push_str("\nRecent outcomes:\n");
        for o in recent {
            let symbol = if o.quality >= 0.7 {
                "+"
            } else if o.quality <= 0.3 {
                "-"
            } else {
                "~"
            };
            output.push_str(&format!("  {} quality={:.2}\n", symbol, o.quality));
        }
    }
    Ok(output)
}

// ─── Introspect Tool ────────────────────────────────

fn tool_introspect(config: &Config, _args: &Value) -> Result<String, String> {
    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let reflection = crate::self_reflect::introspect(config, &reader, output_dir);
    Ok(crate::self_reflect::format_reflection(&reflection))
}

// ─── Self Model Tool ───────────────────────────────

fn tool_self_model(config: &Config, _args: &Value) -> Result<String, String> {
    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let mut self_model = crate::self_model::SelfModel::load_or_init(output_dir);
    let snap = self_model.take_snapshot(config, &reader, output_dir);
    let change = self_model.describe_change();
    Ok(crate::self_model::format_self_model(&snap, &change))
}

// ─── Curiosity Tool ─────────────────────────────────

fn tool_curiosity(config: &Config, _args: &Value) -> Result<String, String> {
    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let mut curiosity = crate::curiosity::CuriosityState::load_or_init(output_dir);
    let queries = curiosity.generate_queries(config, &reader, output_dir);
    if queries.is_empty() {
        return Ok("No curiosity queries generated.".to_string());
    }
    Ok(crate::curiosity::format_curiosity(&queries))
}

// ─── Monologue Tool ─────────────────────────────────

fn tool_monologue(config: &Config, _args: &Value) -> Result<String, String> {
    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let mut monologue = crate::inner_monologue::MonologueState::load_or_init(output_dir);
    let entry = monologue.generate_monologue(config, &reader, output_dir);
    Ok(crate::inner_monologue::format_monologue(&entry))
}

// ─── Stories Tool ───────────────────────────────────

fn tool_stories(config: &Config, args: &Value) -> Result<String, String> {
    let k = args.get("k").and_then(|v| v.as_u64()).unwrap_or(5) as usize;
    let _reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let nm = crate::narrative_memory::NarrativeMemory::load_or_init(output_dir);

    if nm.episodes.is_empty() {
        return Ok("No narrative episodes yet — recall some memories first.".to_string());
    }

    let mut output = format!(
        "Narrative Episodes (last {} of {}):\n\n",
        k,
        nm.episodes.len()
    );
    for ep in nm.episodes.iter().rev().take(k) {
        output.push_str(&crate::narrative_memory::format_episode(ep));
        output.push_str("\n---\n");
    }
    Ok(output)
}

// ─── Daydream Tool ──────────────────────────────────

fn tool_daydream(config: &Config, args: &Value) -> Result<String, String> {
    let seed = args.get("seed").and_then(|v| v.as_str()).unwrap_or("");
    let steps = args.get("steps").and_then(|v| v.as_u64()).unwrap_or(3) as usize;

    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);

    let seed_text = if seed.is_empty() {
        // Try to get last narrative as seed
        let narrative = crate::narrative::NarrativeState::load_or_init(output_dir);
        if narrative.narrative.is_empty() {
            "microscope memory".to_string()
        } else {
            narrative.narrative.clone()
        }
    } else {
        seed.to_string()
    };

    let mut output = format!(
        "Mira's daydream (seed: '{}', steps: {}):\n\n",
        crate::safe_truncate(&seed_text, 50),
        steps
    );
    let mut current = seed_text;

    for step in 0..steps {
        let (qx, qy, qz) = crate::content_coords(&current, "associative");
        let config_clone = config.clone();
        let results = reader.look(&config_clone, qx, qy, qz, 3, 3);
        if results.is_empty() {
            output.push_str(&format!("  Step {}: (no associations found)\n", step + 1));
            break;
        }
        let (_, idx, _) = results[0];
        let next_text = reader.text(idx);
        output.push_str(&format!(
            "  Step {}: {}\n",
            step + 1,
            crate::safe_truncate(next_text, 120)
        ));
        current = next_text.to_string();
    }
    Ok(output)
}

// ─── Hyperfocus Tool ────────────────────────────────

fn tool_hyperfocus(config: &Config, args: &Value) -> Result<String, String> {
    let target = args
        .get("target")
        .and_then(|v| v.as_str())
        .ok_or("Missing: target")?;
    let focus_type = args
        .get("focus_type")
        .and_then(|v| v.as_str())
        .unwrap_or("research");

    let reader = open_cached_reader(config)?;
    let _output_dir = Path::new(&config.paths.output_dir);

    // Store hyperfocus intent
    let focus_text = format!("[HYPERFOCUS:{}] Target: {}", focus_type, target);
    let _ = store_memory(config, &focus_text, "session", 9);

    // Recall related memories
    let (qx, qy, qz) = crate::content_coords(target, "long_term");
    let config_clone = config.clone();
    let results = reader.look(&config_clone, qx, qy, qz, 2, 10);

    let mut output = format!(
        "Hyperfocus: '{}' (type: {})\n\
         ============================\n\n\
         Focus intent stored in session layer (importance=9).\n\n",
        target, focus_type
    );

    if results.is_empty() {
        output.push_str("No related memories found — starting fresh.\n");
    } else {
        output.push_str("Related memories:\n");
        for (dist, idx, _) in &results {
            let h = reader.header(*idx);
            let text = reader.text(*idx);
            let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");
            output.push_str(&format!(
                "  [D{} {} dist={:.3}] {}\n",
                h.depth,
                layer,
                dist,
                crate::safe_truncate(text, 120)
            ));
        }
    }
    Ok(output)
}

// ─── Emotional Field Tool ───────────────────────────

fn tool_emotional_field(config: &Config, _args: &Value) -> Result<String, String> {
    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let hebb = crate::hebbian::HebbianState::load_or_init(output_dir, reader.block_count);

    let mut output = String::from("Emotional Field:\n================\n");

    match crate::emotional::emotional_field(&reader, &hebb) {
        Some(field) => {
            output.push_str(&format!("Total energy: {:.3}\n", field.total_energy));
            output.push_str(&format!(
                "Centroid: ({:.3}, {:.3}, {:.3})\n",
                field.centroid.0, field.centroid.1, field.centroid.2
            ));
            output.push_str(&format!("Active blocks: {}\n", field.active_blocks));
        }
        None => {
            output.push_str("(no emotional field data — run queries to build state)\n");
        }
    }

    // Emotional state ring
    let ring = crate::EmotionalStateRing::load_or_init(output_dir);
    if ring.is_active() {
        output.push_str("\nEmotional State Ring:\n");
        output.push_str(&format!("  Intensity: {:.3}\n", ring.intensity()));
        if let Some((name, val)) = ring.dominant() {
            output.push_str(&format!("  Dominant: {} ({:.3})\n", name, val));
        }
    }

    Ok(output)
}

// ─── Embed Tool ─────────────────────────────────────

fn tool_embed(config: &Config, args: &Value) -> Result<String, String> {
    let query = args
        .get("query")
        .and_then(|v| v.as_str())
        .ok_or("Missing: query")?;
    let k = args.get("k").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
    let metric = args
        .get("metric")
        .and_then(|v| v.as_str())
        .unwrap_or("cosine");

    use crate::embedding_index::EmbeddingIndex;

    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let emb_path = output_dir.join("embeddings.bin");

    // Match the provider dimension to the index; fall back to the configured
    // dim when embeddings.bin is absent so recall never queries at dim 128.
    let index = EmbeddingIndex::open(&emb_path);
    let index = index.filter(|idx| idx.matches_config(&config.embedding));
    let idx_dim = index
        .as_ref()
        .map(|idx| idx.dim())
        .unwrap_or(config.embedding.dim);
    let provider = crate::embeddings::provider_from_config(&config.embedding, idx_dim);
    let query_embedding = provider
        .embed(query)
        .map_err(|e| format!("Embedding failed: {}", e))?;

    let mut output = format!("Semantic Search '{}' (metric: {}):\n\n", query, metric);

    if let Some(idx) = index {
        let results = idx.search(&query_embedding, k);
        if results.is_empty() {
            output.push_str("(no results)\n");
        }
        for (sim, block_idx) in results {
            let h = reader.header(block_idx);
            let text = reader.text(block_idx);
            let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");
            output.push_str(&format!(
                "[D{} {} sim={:.3}] {}\n",
                h.depth,
                layer,
                sim,
                crate::safe_truncate(text, 120)
            ));
        }
    } else {
        // On-the-fly search
        let mut results: Vec<(f32, usize)> = Vec::new();
        for i in 0..reader.block_count {
            let text = reader.text(i);
            if let Ok(block_emb) = provider.embed(text) {
                let similarity: f32 = block_emb
                    .iter()
                    .zip(query_embedding.iter())
                    .map(|(a, b)| a * b)
                    .sum::<f32>()
                    / (block_emb.iter().map(|v| v * v).sum::<f32>().sqrt()
                        * query_embedding.iter().map(|v| v * v).sum::<f32>().sqrt()
                        + 1e-10);
                if similarity > 0.5 {
                    results.push((similarity, i));
                }
            }
        }
        results.sort_by(|a, b| b.0.total_cmp(&a.0));
        results.truncate(k);

        if results.is_empty() {
            output.push_str("(no results)\n");
        }
        for (sim, idx) in results {
            let h = reader.header(idx);
            let text = reader.text(idx);
            let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");
            output.push_str(&format!(
                "[D{} {} sim={:.3}] {}\n",
                h.depth,
                layer,
                sim,
                crate::safe_truncate(text, 120)
            ));
        }
    }
    Ok(output)
}

// ─── Similar Tool ───────────────────────────────────

fn tool_similar(config: &Config, args: &Value) -> Result<String, String> {
    let text = args
        .get("text")
        .and_then(|v| v.as_str())
        .ok_or("Missing: text")?;
    let k = args.get("k").and_then(|v| v.as_u64()).unwrap_or(5) as usize;

    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let table = crate::fingerprint::LinkTable::load(output_dir)
        .ok_or("fingerprints.idx not found — run 'fingerprint' first")?;

    let results = table.find_similar(text, k);
    if results.is_empty() {
        return Ok(format!(
            "No structurally similar blocks found for '{}'",
            crate::safe_truncate(text, 40)
        ));
    }

    let mut output = format!(
        "Structurally similar to '{}':\n\n",
        crate::safe_truncate(text, 40)
    );
    for (idx, sim) in &results {
        let h = reader.header(*idx as usize);
        let bt = reader.text(*idx as usize);
        let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");
        output.push_str(&format!(
            "#{} D{} [{}] sim={:.3} {}\n",
            idx,
            h.depth,
            layer,
            sim,
            crate::safe_truncate(bt, 100)
        ));
    }
    Ok(output)
}

// ─── Links Tool ─────────────────────────────────────

fn tool_links(config: &Config, args: &Value) -> Result<String, String> {
    let block_index = args
        .get("block_index")
        .and_then(|v| v.as_u64())
        .ok_or("Missing: block_index")? as usize;

    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let table = crate::fingerprint::LinkTable::load(output_dir)
        .ok_or("fingerprints.idx not found — run 'fingerprint' first")?;

    let links = table.linked_blocks(block_index as u32);
    let h = reader.header(block_index);
    let text = reader.text(block_index);
    let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");

    let mut output = format!(
        "Links for Block #{} D{} [{}] {}\n\n",
        block_index,
        h.depth,
        layer,
        crate::safe_truncate(text, 60)
    );

    if links.is_empty() {
        output.push_str("(no structural links)\n");
    } else {
        for (target, sim) in &links {
            let th = reader.header(*target as usize);
            let tt = reader.text(*target as usize);
            let tl = LAYER_NAMES.get(th.layer_id as usize).unwrap_or(&"?");
            output.push_str(&format!(
                "  -> #{} D{} [{}] sim={:.3} {}\n",
                target,
                th.depth,
                tl,
                sim,
                crate::safe_truncate(tt, 80)
            ));
        }
    }
    Ok(output)
}

// ─── Code Memory Tools ────────────────────────────────────────────────────
// The `code` CLI subcommand (src/main.rs `Cmd::Code`) was the only surface
// for `code_memory` — no MCP tool could reach it. These four tools expose
// the same store/recall/symbol/stats operations over MCP stdio.
// NOTE: this is the flat code *memory* (entries + symbol/project indexes),
// not a code *graph*: there are no call/dependency edges between entries.
// A real call-graph / module-graph extractor does not exist in this repo.

fn parse_code_entry_type(s: &str) -> crate::code_memory::CodeEntryType {
    use crate::code_memory::CodeEntryType;
    match s.to_lowercase().as_str() {
        "function" | "fn" => CodeEntryType::Function,
        "type" | "struct" | "class" => CodeEntryType::Type,
        "import" => CodeEntryType::Import,
        "error" | "err" | "errorsolution" => CodeEntryType::ErrorSolution,
        "config" => CodeEntryType::Config,
        "dependency" | "dep" => CodeEntryType::Dependency,
        "convention" => CodeEntryType::Convention,
        "structure" => CodeEntryType::Structure,
        _ => CodeEntryType::Note,
    }
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|v| v.as_str())
}

fn arg_str_list(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

fn tool_code_store(config: &Config, args: &Value) -> Result<String, String> {
    use crate::code_memory::CodeMemory;
    let title = arg_str(args, "title").ok_or("Missing required parameter: title")?;
    let entry_type = parse_code_entry_type(arg_str(args, "type").unwrap_or("note"));
    let code = arg_str(args, "code").unwrap_or("");
    let file = arg_str(args, "file").unwrap_or("");
    let language = arg_str(args, "language").unwrap_or("rust");
    let project = arg_str(args, "project").unwrap_or("default");

    // Enforcement gate (daily path): code memory is a store too.
    gate_mcp_action(
        config,
        "memory_code_store",
        "code",
        "mcp/memory_code_store",
        title,
        args,
    )?;

    let output_dir = Path::new(&config.paths.output_dir);
    let code_mem = CodeMemory::load_or_init(output_dir);

    // Error-solution pairs go through the dedicated store, like the CLI --error flag.
    if entry_type == crate::code_memory::CodeEntryType::ErrorSolution {
        if let Some(solution) = arg_str(args, "solution") {
            let id = code_mem.store_error_solution(title, solution, file, language, project);
            code_mem
                .save(output_dir)
                .map_err(|e| format!("Failed to save code memory: {}", e))?;
            return Ok(format!("Stored error-solution #{}: {}", id, title));
        }
    }

    let id = code_mem.store(
        entry_type.clone(),
        title,
        code,
        file,
        language,
        project,
        arg_str_list(args, "symbols"),
        arg_str_list(args, "tags"),
    );
    code_mem
        .save(output_dir)
        .map_err(|e| format!("Failed to save code memory: {}", e))?;
    Ok(format!(
        "Stored code entry #{} [{}]: {}",
        id, entry_type, title
    ))
}

fn tool_code_recall(config: &Config, args: &Value) -> Result<String, String> {
    use crate::code_memory::{CodeMemory, CodeQuery};
    let query = arg_str(args, "query").ok_or("Missing required parameter: query")?;
    let k = args.get("k").and_then(|v| v.as_u64()).unwrap_or(5) as usize;

    let output_dir = Path::new(&config.paths.output_dir);
    let code_mem = CodeMemory::load_or_init(output_dir);
    let results = code_mem.recall(&CodeQuery {
        query: query.to_string(),
        language: arg_str(args, "language").map(|s| s.to_string()),
        entry_type: arg_str(args, "entry_type").map(parse_code_entry_type),
        project: arg_str(args, "project").map(|s| s.to_string()),
        file: arg_str(args, "file").map(|s| s.to_string()),
        k,
    });
    if results.is_empty() {
        return Ok("No code entries found".to_string());
    }
    let mut out = String::new();
    for e in &results {
        out.push_str(&format!(
            "  #{} [{}] {} — {} ({}:{})\n",
            e.id, e.entry_type, e.title, e.file_path, e.language, e.project
        ));
    }
    Ok(out)
}

fn tool_code_symbol(config: &Config, args: &Value) -> Result<String, String> {
    use crate::code_memory::CodeMemory;
    let symbol = arg_str(args, "symbol").ok_or("Missing required parameter: symbol")?;
    let output_dir = Path::new(&config.paths.output_dir);
    let code_mem = CodeMemory::load_or_init(output_dir);
    let results = code_mem.recall_by_symbol(symbol);
    if results.is_empty() {
        return Ok(format!("Symbol '{}' not found in code memory", symbol));
    }
    let mut out = format!("Symbol '{}' in {} entries:\n", symbol, results.len());
    for e in &results {
        out.push_str(&format!(
            "  #{} [{}] {} — {}\n",
            e.id, e.entry_type, e.title, e.file_path
        ));
    }
    Ok(out)
}

fn tool_code_stats(config: &Config) -> Result<String, String> {
    use crate::code_memory::CodeMemory;
    let output_dir = Path::new(&config.paths.output_dir);
    let code_mem = CodeMemory::load_or_init(output_dir);
    let (total, errors, projects) = code_mem.stats();
    let mut out = format!(
        "Code memory entries: {}, error-solutions: {}\n",
        total, errors
    );
    for (p, c) in &projects {
        out.push_str(&format!("  {}: {}\n", p, c));
    }
    Ok(out)
}

/// `memory_code_graph`: index the static Rust call/import graph
/// (incremental) or query it. Indexing mutates `code_graph.bin`, so the
/// `index` action goes through the enforcement gate like any other store;
/// the query actions are read-only.
fn tool_code_graph(config: &Config, args: &Value) -> Result<String, String> {
    use crate::code_graph::CodeGraph;
    let action = arg_str(args, "action").ok_or("Missing required parameter: action")?;
    let output_dir = Path::new(&config.paths.output_dir);
    let mut graph = CodeGraph::load_or_init(output_dir);
    match action {
        "index" => {
            let path = arg_str(args, "path").ok_or("Missing required parameter: path")?;
            gate_mcp_action(
                config,
                "memory_code_graph",
                "code",
                "mcp/memory_code_graph",
                path,
                args,
            )?;
            let (parsed, skipped, dropped) = graph.index_path(Path::new(path))?;
            graph
                .save(output_dir)
                .map_err(|e| format!("Failed to save code graph: {e}"))?;
            let (nodes, edges, symbols, modules) = graph.stats();
            Ok(format!(
                "Indexed {path}: {parsed} parsed, {skipped} unchanged, {dropped} dropped — {nodes} nodes ({symbols} symbols, {modules} modules), {edges} edges"
            ))
        }
        "callers" => {
            let symbol = arg_str(args, "symbol").ok_or("Missing required parameter: symbol")?;
            let results = graph.callers_of(symbol);
            if results.is_empty() {
                return Ok(format!("No callers of '{symbol}' in the code graph"));
            }
            let mut out = format!("Callers of '{symbol}':\n");
            for (node, weight) in &results {
                out.push_str(&format!(
                    "  {} x{} — {} ({}:{})\n",
                    node.name, weight, node.module, node.file, node.line
                ));
            }
            Ok(out)
        }
        "callees" => {
            let symbol = arg_str(args, "symbol").ok_or("Missing required parameter: symbol")?;
            let results = graph.callees_of(symbol);
            if results.is_empty() {
                return Ok(format!("'{symbol}' calls nothing known in the code graph"));
            }
            let mut out = format!("'{symbol}' calls:\n");
            for (node, weight) in &results {
                out.push_str(&format!(
                    "  {} x{}{} — {} ({}:{})\n",
                    node.name,
                    weight,
                    if node.external { " [external]" } else { "" },
                    node.module,
                    node.file,
                    node.line
                ));
            }
            Ok(out)
        }
        "deps" => {
            let module = arg_str(args, "module").ok_or("Missing required parameter: module")?;
            let results = graph.module_dependencies(module);
            if results.is_empty() {
                return Ok(format!("Module '{module}' has no recorded dependencies"));
            }
            let mut out = format!("'{module}' depends on:\n");
            for (node, weight) in &results {
                out.push_str(&format!(
                    "  {} x{} — {}\n",
                    node.module,
                    weight,
                    if node.external { "external" } else { "in-tree" }
                ));
            }
            Ok(out)
        }
        "cycles" => {
            let found = graph.find_cycles();
            if found.is_empty() {
                return Ok("No circular module dependencies".to_string());
            }
            let mut out = format!(
                "{} circular module dependenc{}:\n",
                found.len(),
                if found.len() == 1 { "y" } else { "ies" }
            );
            for cycle in &found {
                out.push_str(&format!("  {}\n", cycle.join(" → ")));
            }
            Ok(out)
        }
        "stats" => {
            let (nodes, edges, symbols, modules) = graph.stats();
            Ok(format!(
                "Code graph nodes: {nodes}, edges: {edges}, symbols: {symbols}, modules: {modules}, files: {}",
                graph.file_count()
            ))
        }
        other => Err(format!("Unknown code graph action: {other}")),
    }
}

// ─── Fingerprint Tool ───────────────────────────────

fn tool_fingerprint(config: &Config, _args: &Value) -> Result<String, String> {
    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);

    let texts: Vec<&str> = (0..reader.block_count).map(|i| reader.text(i)).collect();
    let table = crate::fingerprint::LinkTable::build(&texts);
    table
        .save(output_dir)
        .map_err(|e| format!("Failed to save fingerprints: {}", e))?;

    let stats = table.stats();
    Ok(format!(
        "Fingerprints built:\n\
         ==================\n\
         Avg entropy:        {:.3}\n\
         Unique hashes:      {}\n\
         Largest cluster:    {}\n\
         Structural links:   {}\n",
        stats.avg_entropy, stats.unique_hashes, stats.largest_cluster, stats.link_count,
    ))
}

// ─── Dream Log Tool ─────────────────────────────────

fn tool_dream_log(config: &Config, args: &Value) -> Result<String, String> {
    let k = args.get("k").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
    let output_dir = Path::new(&config.paths.output_dir);
    let log_path = output_dir.join("dream_log.bin");

    if !log_path.exists() {
        return Ok("No dream log found — run Mira's 'dream' first.".to_string());
    }

    let data = std::fs::read(&log_path).unwrap_or_default();
    if data.len() < 4 {
        return Ok("Mira's dream log is empty.".to_string());
    }

    // Parse dream log entries (simple binary format: count + entries)
    let entry_size = 48; // approximate size per entry
    let count = data.len() / entry_size;
    let shown = count.min(k);

    let mut output = format!(
        "Mira's Dream Log — {} cycles recorded, showing last {}:\n\n",
        count, shown
    );
    for i in (count - shown)..count {
        let offset = i * entry_size;
        if offset + 8 <= data.len() {
            let ts = u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap_or([0; 8]));
            output.push_str(&format!(
                "  Cycle #{}: ts={}\n",
                i,
                crate::timeline::format_ts(ts)
            ));
        }
    }
    Ok(output)
}

// ─── Resonance Tool ─────────────────────────────────

fn tool_resonance(config: &Config, _args: &Value) -> Result<String, String> {
    let output_dir = Path::new(&config.paths.output_dir);
    let resonance = crate::resonance::ResonanceState::load_or_init(output_dir);
    let stats = resonance.stats();

    Ok(format!(
        "Resonance Protocol:\n\
         ==================\n\
         Instance ID:        {:x}\n\
         Outgoing pulses:    {}\n\
         Incoming pulses:    {}\n\
         Pending integration:{}\n\
         Unique sources:     {}\n\
         Field cells:        {}\n\
         Field energy:       {:.3}\n",
        stats.instance_id,
        stats.outgoing_pulses,
        stats.incoming_pulses,
        stats.pending_integration,
        stats.unique_sources,
        stats.field_cells,
        stats.field_energy,
    ))
}

// ─── Mirror Tool ────────────────────────────────────

fn tool_mirror(config: &Config, _args: &Value) -> Result<String, String> {
    let output_dir = Path::new(&config.paths.output_dir);
    let mirror = crate::mirror::MirrorState::load_or_init(output_dir);
    let stats = mirror.stats();

    let mut output = format!(
        "Mirror Neuron State:\n\
         ===================\n\
         Resonance echoes:   {}\n\
         Resonant blocks:    {}\n\
         Avg similarity:     {:.3}\n",
        stats.total_echoes, stats.resonant_blocks, stats.avg_similarity,
    );

    if let Some((idx, strength)) = stats.strongest_block {
        let reader = open_cached_reader(config)?;
        let text = reader.text(idx as usize);
        output.push_str(&format!(
            "Strongest:          block #{} (str={:.3}) {}\n",
            idx,
            strength,
            crate::safe_truncate(text, 60)
        ));
    }

    if !mirror.echoes.is_empty() {
        output.push_str("\nRecent echoes:\n");
        for echo in mirror.echoes.iter().rev().take(5) {
            output.push_str(&format!(
                "  sim={:.3} shared={} blocks trigger={:x} echo={:x}\n",
                echo.similarity,
                echo.shared_blocks.len(),
                echo.trigger_hash,
                echo.echo_hash,
            ));
        }
    }
    Ok(output)
}

// ─── Predictions Tool ────────────────────────────────

fn tool_predictions(config: &Config, _args: &Value) -> Result<String, String> {
    let output_dir = Path::new(&config.paths.output_dir);
    let cache = crate::predictive_cache::PredictiveCache::load_or_init(output_dir);
    let stats = &cache.stats;

    let mut output = format!(
        "Predictive Cache:\n\
         ================\n\
         Predictions:    {}\n\
         Hits:           {}\n\
         Misses:         {}\n\
         Partial hits:   {}\n\
         Hit rate:       {:.1}%\n\
         Active:         {}\n\
         Avg confidence: {:.1}%\n",
        stats.total_predictions,
        stats.total_hits,
        stats.total_misses,
        stats.total_partial_hits,
        stats.hit_rate() * 100.0,
        stats.current_predictions,
        stats.avg_confidence * 100.0,
    );

    if !cache.predictions.is_empty() {
        output.push_str("\nActive predictions:\n");
        for (i, p) in cache.predictions.iter().enumerate() {
            output.push_str(&format!(
                "  #{} hash={:04x} blocks={} conf={:.0}% pattern=#{}\n",
                i + 1,
                p.predicted_query_hash & 0xFFFF,
                p.blocks.len(),
                p.confidence * 100.0,
                p.pattern_id
            ));
        }
    }
    Ok(output)
}

// ─── Paths Tool ──────────────────────────────────────

fn tool_paths(config: &Config, args: &Value) -> Result<String, String> {
    let sessions = args.get("sessions").and_then(|v| v.as_u64()).unwrap_or(5) as usize;
    let output_dir = Path::new(&config.paths.output_dir);
    let tg = crate::thought_graph::ThoughtGraphState::load_or_init(output_dir);
    let recent = tg.recent_sessions(sessions);

    if recent.is_empty() {
        return Ok("No recall sessions recorded yet.".to_string());
    }

    let mut output = format!("Thought Paths (last {} sessions):\n\n", sessions);
    for (si, session) in recent.iter().enumerate() {
        if let Some(first) = session.first() {
            let path_str: Vec<String> = session
                .iter()
                .map(|n| format!("{:04x}", n.query_hash & 0xFFFF))
                .collect();
            output.push_str(&format!(
                "Session #{} ({} recalls): {}\n",
                first.session_id,
                session.len(),
                path_str.join(" → ")
            ));
        }
        if si >= sessions {
            break;
        }
    }
    Ok(output)
}

// ─── Temporal Patterns Tool ─────────────────────────

fn tool_temporal_patterns(config: &Config, _args: &Value) -> Result<String, String> {
    let output_dir = Path::new(&config.paths.output_dir);
    let temporal = crate::temporal_archetype::TemporalArchetypeState::load_or_init(output_dir);
    let window = crate::temporal_archetype::current_time_window();

    let mut output = format!(
        "Temporal Archetypes (current window: {}):\n\n",
        crate::temporal_archetype::WINDOW_LABELS[window]
    );

    if temporal.profiles.is_empty() {
        output.push_str("(no temporal data yet)\n");
    } else {
        for p in &temporal.profiles {
            let dominant = p
                .dominant_window()
                .map(|w| crate::temporal_archetype::WINDOW_LABELS[w])
                .unwrap_or("?");
            output.push_str(&format!(
                "Archetype #{} (total={}, dominant={})\n",
                p.archetype_id, p.total_activations, dominant
            ));
            for (i, label) in crate::temporal_archetype::WINDOW_LABELS.iter().enumerate() {
                let bar_len = (p.window_weights[i] * 5.0) as usize;
                let bar: String = "█".repeat(bar_len);
                let marker = if i == window { " ◀" } else { "" };
                output.push_str(&format!(
                    "  {} {:>3} {:.1} {}{}\n",
                    label, p.window_counts[i], p.window_weights[i], bar, marker
                ));
            }
        }
    }
    Ok(output)
}

// ─── Modalities Tool ────────────────────────────────

fn tool_modalities(config: &Config, _args: &Value) -> Result<String, String> {
    let reader = open_cached_reader(config)?;
    let _output_dir = Path::new(&config.paths.output_dir);

    let mut output = format!(
        "Multimodal Index:\n\
         =================\n\
         Total blocks: {}\n\n",
        reader.block_count
    );

    // Layer breakdown
    output.push_str("Layer breakdown:\n");
    let mut layer_counts: std::collections::HashMap<u8, usize> = std::collections::HashMap::new();
    for i in 0..reader.block_count {
        let h = reader.header(i);
        *layer_counts.entry(h.layer_id).or_default() += 1;
    }
    for (lid, count) in layer_counts.iter() {
        let name = LAYER_NAMES.get(*lid as usize).unwrap_or(&"?");
        output.push_str(&format!("  {}: {} blocks\n", name, count));
    }

    // Depth breakdown
    output.push_str("\nDepth breakdown:\n");
    for (d, &(_start, count)) in reader.depth_ranges.iter().enumerate() {
        if count > 0 {
            output.push_str(&format!("  D{}: {} blocks\n", d, count));
        }
    }

    Ok(output)
}

// ─── Doctor Tool ────────────────────────────────────

fn tool_doctor(config: &Config, args: &Value) -> Result<String, String> {
    let fix = args.get("fix").and_then(|v| v.as_bool()).unwrap_or(false);
    crate::doctor::run_doctor(config, fix).map_err(|e| format!("Doctor failed: {}", e))?;
    Ok("Doctor diagnostics complete. Use --fix to attempt repairs.".to_string())
}

// ─── Rebuild Tool ───────────────────────────────────

fn tool_rebuild(config: &Config, args: &Value) -> Result<String, String> {
    gate_mcp_action(config, "memory_rebuild", "index", "mcp", "rebuild", args)?;
    let outcome = crate::build::rebuild_pending(config, true, true)
        .map_err(|e| format!("Rebuild failed: {}", e))?;
    invalidate_cached_reader(config);
    let reader = open_cached_reader(config)?;
    Ok(format!(
        "Rebuild complete: {} blocks across {} depths.\nAppend log cleared after consolidating {} entries.",
        reader.block_count,
        reader.depth_ranges.iter().filter(|&&(_, c)| c > 0).count(),
        outcome.pending_entries
    ))
}

// ─── Store Data Tool ────────────────────────────────

fn tool_store_data(config: &Config, args: &Value) -> Result<String, String> {
    let pairs = args
        .get("pairs")
        .and_then(|v| v.as_object())
        .ok_or("Missing: pairs")?;
    let importance = args.get("importance").and_then(|v| v.as_u64()).unwrap_or(5) as u8;

    // Enforcement gate (daily path): bulk store to long_term, same rule as
    // `memory_store` — one decision for the whole batch, before the first pair.
    gate_mcp_action(
        config,
        "memory_store_data",
        "long_term",
        "mcp/memory_store_data",
        &format!("{} data pairs", pairs.len()),
        args,
    )?;

    let mut stored = Vec::new();
    for (key, val) in pairs {
        let val_str = val.as_str().unwrap_or("");
        let text = format!("[DATA] {} = {}", key, val_str);
        store_memory(config, &text, "long_term", importance)?;
        stored.push(format!("{} = {}", key, val_str));
    }

    // Spine-busz: egy jegyzés az összes tárolt párra (MEM_STORES += n,
    // ACTIVE_LAYER = long_term). A mélység vegyes szövegeknél nem mérhető.
    if !stored.is_empty() {
        if let Err(e) = crate::spine_bus::SpineBus::record_store(
            &crate::spine_bus::SpineBus::bus_path(Path::new(&config.paths.output_dir)),
            &crate::spine_bus::StoreOutcome {
                count: stored.len() as u32,
                layer_id: Some(crate::layer_to_id("long_term") as u32),
                depth: None,
            },
        ) {
            eprintln!("spine-bus: store record failed: {e}");
        }
    }

    Ok(format!(
        "Stored {} data pairs (importance={}):\n  {}",
        stored.len(),
        importance,
        stored.join("\n  ")
    ))
}

// ─── Resonant Tool ──────────────────────────────────

fn tool_resonant(config: &Config, args: &Value) -> Result<String, String> {
    let k = args.get("k").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let mirror = crate::mirror::MirrorState::load_or_init(output_dir);
    let top = mirror.most_resonant(k);

    if top.is_empty() {
        return Ok("No resonant blocks — run queries to build mirror state.".to_string());
    }

    let mut output = format!("Most Resonant {} blocks:\n\n", k);
    for (idx, res) in &top {
        let h = reader.header(*idx as usize);
        let text = reader.text(*idx as usize);
        let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");
        output.push_str(&format!(
            "S={:.3} D{} [{}] echoes={} {}\n",
            res.strength,
            h.depth,
            layer,
            res.echo_count,
            crate::safe_truncate(text, 80)
        ));
    }
    Ok(output)
}

// ─── Autonomous Tool ────────────────────────────────

fn tool_autonomous(config: &Config, args: &Value) -> Result<String, String> {
    let tts = args.get("tts").and_then(|v| v.as_bool()).unwrap_or(false);
    let daemon = args
        .get("daemon")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let interval = args.get("interval").and_then(|v| v.as_u64()).unwrap_or(30);
    let max_cycles = args.get("max_cycles").and_then(|v| v.as_u64());

    let reader = open_cached_reader(config)?;
    let output_dir = Path::new(&config.paths.output_dir);

    let mut output = format!(
        "Autonomous Mode:\n\
         ===============\n\
         TTS: {}\n\
         Daemon: {}\n\
         Interval: {}s\n\
         Max cycles: {}\n\n",
        if tts { "enabled" } else { "disabled" },
        if daemon { "enabled" } else { "single cycle" },
        interval,
        max_cycles.map_or("unlimited".to_string(), |n| n.to_string()),
    );

    // Run one autonomous cycle
    // Daydream
    let narrative = crate::narrative::NarrativeState::load_or_init(output_dir);
    let seed = if narrative.narrative.is_empty() {
        "microscope memory".to_string()
    } else {
        narrative.narrative.clone()
    };
    let (qx, qy, qz) = crate::content_coords(&seed, "associative");
    let config_clone = config.clone();
    let daydream_results = reader.look(&config_clone, qx, qy, qz, 3, 3);
    output.push_str("Mira's daydream:\n");
    for (dist, idx, _) in daydream_results.iter().take(3) {
        let text = reader.text(*idx);
        output.push_str(&format!(
            "  [dist={:.3}] {}\n",
            dist,
            crate::safe_truncate(text, 100)
        ));
    }

    // Curiosity
    let mut curiosity = crate::curiosity::CuriosityState::load_or_init(output_dir);
    let queries = curiosity.generate_queries(config, &reader, output_dir);
    if !queries.is_empty() {
        output.push_str("\nCuriosity:\n");
        for q in queries.iter().take(3) {
            output.push_str(&format!("  {}\n", crate::safe_truncate(&q.query, 100)));
        }
    }

    // Monologue
    let mut monologue = crate::inner_monologue::MonologueState::load_or_init(output_dir);
    let entry = monologue.generate_monologue(config, &reader, output_dir);
    output.push_str(&format!(
        "\nMonologue:\n  {}\n",
        crate::safe_truncate(&entry.steps.join("\n  "), 200)
    ));

    // Dream
    match crate::dream::dream_consolidate_for_project(
        output_dir,
        reader.block_count,
        config.index.max_blocks,
        config.index.protect_min_importance,
        &config.project_id.0,
    ) {
        Ok(cycle) => {
            output.push_str(&format!(
                "\nDream: {}ms, {} strengthened, {} pruned, energy {:.3}→{:.3}\n",
                cycle.duration_ms,
                cycle.strengthened_pairs,
                cycle.pruned_pairs,
                cycle.energy_before,
                cycle.energy_after,
            ));
        }
        Err(e) => {
            output.push_str(&format!("\nDream: failed — {}\n", e));
        }
    }

    if daemon {
        output.push_str(&format!(
            "\nDaemon mode: cycling every {}s. Use CLI to stop.",
            interval
        ));
    }

    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ProjectId;

    // ── Helper: create a test config ───────────────────────────────────────

    fn test_config() -> Config {
        Config {
            paths: crate::config::Paths {
                layers_dir: "./layers".to_string(),
                output_dir: "./data".to_string(),
                temp_dir: "./tmp".to_string(),
            },
            index: crate::config::Index {
                max_depth: 8,
                header_size: 32,
                auto_rebuild: false,
                auto_rebuild_entries: 25,
                layer_retention_entries: 2000,
                max_blocks: 0,
                protect_min_importance: 8,
                promote_energy_threshold: 0.35,
                auto_rebuild_heavy: false,
            },
            search: crate::config::Search {
                default_k: 10,
                zoom_weight: 2.0,
                keyword_boost: 0.1,
                semantic_weight: 0.0,
                semantic_rank_gain: 2.0,
                core_memory_freshness: true,
                core_memory_prefer_confirmed: true,
                emotional_bias_weight: 0.0,
                emotion_21d_weight: 0.3,
            },
            memory_layers: crate::config::MemoryLayers {
                layers: vec![
                    "long_term".to_string(),
                    "short_term".to_string(),
                    "session".to_string(),
                ],
            },
            performance: crate::config::Performance {
                use_mmap: false,
                cache_size: 64,
                build_workers: 1,
                use_gpu: false,
                compression: false,
                cache_ttl_secs: 300,
            },
            logging: crate::config::Logging {
                level: "debug".to_string(),
                file: None,
            },
            embedding: crate::config::Embedding::default(),
            server: crate::config::Server::default(),
            federation: crate::config::Federation::default(),
            hooks: crate::config::HooksConfig::default(),
            project_id: ProjectId::GLOBAL,
            epistemic: crate::config::EpistemicConfig::default(),
            autonomous: crate::config::Autonomous::default(),
        }
    }

    // ── Test: read-only public mode ────────────────────────────────────────

    #[test]
    fn test_hooks_read_only_public_mode() {
        let config = test_config();
        // Default HooksConfig has read_only=true
        assert!(
            config.hooks.read_only,
            "public demo must be read-only by default"
        );
        assert!(
            !config.hooks.write_enabled,
            "write must be disabled in public mode"
        );

        let hook_config = if config.hooks.read_only {
            HookConfig::read_only()
        } else {
            HookConfig::default()
        };

        assert!(hook_config.read_only);
        assert!(!hook_config.can_write());
        assert!(!hook_config.is_enabled(&HookEvent::AfterResponse));
    }

    // ── Test: before_tool_call injection ────────────────────────────────────

    #[test]
    fn test_before_tool_call_injection() {
        let config = test_config();
        let hook_config = if config.hooks.read_only {
            HookConfig::read_only()
        } else {
            HookConfig::default()
        };
        let manager = HookManager::new(hook_config);

        let ctx = HookContext::new(HookEvent::BeforeToolCall)
            .with_tool("memory_recall", serde_json::json!({"query": "test"}));

        let result = manager.execute(HookEvent::BeforeToolCall, ctx);

        // before_tool_call should not produce memory candidates
        assert!(result.memory_candidates.is_empty());
        // Chain ID should be preserved
        assert!(!result.chain_id.is_empty());
        // Tool name should be preserved
        assert_eq!(result.tool_name, Some("memory_recall".to_string()));
    }

    // ── Test: after_tool_call candidate creation ────────────────────────────

    #[test]
    fn test_after_tool_call_candidate_creation() {
        let config = test_config();
        let hook_config = if config.hooks.read_only {
            HookConfig::read_only()
        } else {
            HookConfig::default()
        };
        let manager = HookManager::new(hook_config);

        let ctx = HookContext::new(HookEvent::AfterToolCall)
            .with_tool("memory_recall", serde_json::json!({"query": "test"}))
            .with_response("Found 3 relevant memories about the project.");

        let result = manager.execute(HookEvent::AfterToolCall, ctx);

        // In read-only mode, candidates should be cleared
        assert!(
            result.memory_candidates.is_empty(),
            "read-only mode must clear all memory candidates"
        );
    }

    // ── Test: after_tool_call creates candidates in full mode ───────────────

    #[test]
    fn test_after_tool_call_candidate_full_mode() {
        let _config = test_config();
        let hook_config = HookConfig::full();
        let manager = HookManager::new(hook_config);

        let mut ctx = HookContext::new(HookEvent::AfterToolCall)
            .with_tool("memory_recall", serde_json::json!({"query": "test"}));
        ctx.tool_result =
            Some("Found 3 relevant memories about the project requirements.".to_string());

        let result = manager.execute(HookEvent::AfterToolCall, ctx);

        // In full mode, candidates should be created
        assert!(
            !result.memory_candidates.is_empty(),
            "full mode must create memory candidates"
        );
        assert_eq!(
            result.memory_candidates[0].source_tool,
            Some("memory_recall".to_string())
        );
        assert_eq!(
            result.memory_candidates[0].source_event,
            HookEvent::AfterToolCall
        );
    }

    // ── Test: error hook execution ──────────────────────────────────────────

    #[test]
    fn test_error_hook_execution() {
        let config = test_config();
        let hook_config = if config.hooks.read_only {
            HookConfig::read_only()
        } else {
            HookConfig::default()
        };
        let manager = HookManager::new(hook_config);

        let ctx = HookContext::new(HookEvent::Error)
            .with_tool("memory_store", serde_json::json!({"text": "test"}))
            .with_error("Index not found - run build first", "E1001");

        let result = manager.execute(HookEvent::Error, ctx);

        // In read-only mode, error candidates should be cleared
        assert!(
            result.memory_candidates.is_empty(),
            "read-only mode must clear error candidates"
        );
    }

    // ── Test: error hook creates candidates in full mode ────────────────────

    #[test]
    fn test_error_hook_full_mode() {
        let _config = test_config();
        let hook_config = HookConfig::full();
        let manager = HookManager::new(hook_config);

        let ctx = HookContext::new(HookEvent::Error)
            .with_tool("memory_store", serde_json::json!({"text": "test"}))
            .with_error("Connection timeout", "E1002");

        let result = manager.execute(HookEvent::Error, ctx);

        assert!(
            !result.memory_candidates.is_empty(),
            "full mode must create error candidates"
        );
        assert!(result.memory_candidates[0].is_error);
        assert_eq!(result.memory_candidates[0].importance, 7);
    }

    // ── Test: write hook disabled by default ───────────────────────────────

    #[test]
    fn test_write_hook_disabled_by_default() {
        let config = test_config();
        // Default HooksConfig has write_enabled=false
        assert!(
            !config.hooks.write_enabled,
            "write must be disabled by default"
        );

        let hook_config = HookConfig::default();
        assert!(
            !hook_config.can_write(),
            "HookConfig must deny writes by default"
        );
        assert!(
            !hook_config.is_enabled(&HookEvent::AfterResponse),
            "after_response hook must be disabled by default"
        );
    }

    // ── Test: secret filtering ─────────────────────────────────────────────

    #[test]
    fn test_secret_filtering() {
        let _config = test_config();
        let hook_config = HookConfig::full();
        let manager = HookManager::new(hook_config);

        // Create a context with a secret-containing response
        let ctx = HookContext::new(HookEvent::AfterToolCall)
            .with_tool("memory_store", serde_json::json!({"text": "test"}))
            .with_response("The password is super-secret-123 and the API key is sk-test-key");

        let result = manager.execute(HookEvent::AfterToolCall, ctx);

        // Secret filtering should remove candidates containing secrets
        for candidate in &result.memory_candidates {
            assert!(
                !candidate.text.to_lowercase().contains("password"),
                "candidate must not contain secrets: {}",
                candidate.text
            );
            assert!(
                !candidate.text.to_lowercase().contains("sk-"),
                "candidate must not contain API keys: {}",
                candidate.text
            );
        }
    }

    // ── Test: secret filtering in read-only mode ───────────────────────────

    #[test]
    fn test_secret_filtering_read_only() {
        let _config = test_config();
        let hook_config = HookConfig::read_only();
        let manager = HookManager::new(hook_config);

        let ctx = HookContext::new(HookEvent::AfterToolCall)
            .with_tool("memory_store", serde_json::json!({"text": "test"}))
            .with_response("The password is secret and the api_key=sk-abc123");

        let result = manager.execute(HookEvent::AfterToolCall, ctx);

        // In read-only mode, all candidates are cleared regardless
        assert!(
            result.memory_candidates.is_empty(),
            "read-only mode must clear all candidates even with secrets"
        );
    }

    // ── Test: session start hook ────────────────────────────────────────────

    #[test]
    fn test_session_start_hook() {
        let config = test_config();
        let hook_config = if config.hooks.read_only {
            HookConfig::read_only()
        } else {
            HookConfig::default()
        };
        let manager = HookManager::new(hook_config);

        let ctx = HookContext::new(HookEvent::SessionStart);
        let result = manager.execute(HookEvent::SessionStart, ctx);

        // Session start should load memory contract
        assert!(
            result.memory_contract.is_some(),
            "session start must load memory contract"
        );
        // Session start should load constraints
        assert!(
            !result.constraints.is_empty(),
            "session start must load constraints"
        );
    }

    // ── Test: full lifecycle chain ─────────────────────────────────────────

    #[test]
    fn test_full_lifecycle_chain() {
        let _config = test_config();
        let hook_config = HookConfig::full();
        let manager = HookManager::new(hook_config);

        // Simulate a full lifecycle: session start -> before tool -> after tool
        let ctx = HookContext::new(HookEvent::SessionStart);
        let events = [
            HookEvent::SessionStart,
            HookEvent::BeforeToolCall,
            HookEvent::AfterToolCall,
        ];

        let mut chain_ctx = ctx;
        for event in &events {
            chain_ctx = match event {
                HookEvent::BeforeToolCall => {
                    chain_ctx.with_tool("memory_recall", serde_json::json!({"query": "test"}))
                }
                HookEvent::AfterToolCall => {
                    chain_ctx.tool_result =
                        Some("Found relevant results from the memory search.".to_string());
                    chain_ctx
                }
                _ => chain_ctx,
            };
            chain_ctx = manager.execute(*event, chain_ctx);
        }

        // After full chain with full mode, should have candidates
        assert!(
            !chain_ctx.memory_candidates.is_empty(),
            "full lifecycle chain should produce candidates"
        );
        assert!(
            chain_ctx.memory_contract.is_some(),
            "memory contract should be loaded from session start"
        );
    }

    // ── Smoke tests: public demo release ──────────────────────────────────

    #[test]
    fn test_public_demo_tools_list() {
        let response =
            crate::mcp_schema::handle_tools_list(&serde_json::json!("test"), &test_config());
        let tools = response["result"]["tools"].as_array().unwrap();
        assert!(!tools.is_empty(), "tools/list must return tools");
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(
            names.contains(&"memory_status"),
            "must include memory_status"
        );
        assert!(
            names.contains(&"memory_recall"),
            "must include memory_recall"
        );
        assert!(names.contains(&"memory_find"), "must include memory_find");
        assert!(
            names.contains(&"memory_auto_context"),
            "must include memory_auto_context"
        );
    }

    #[test]
    fn test_public_demo_tools_are_read_only() {
        // Verify that tools/list returns tools that are safe for read-only use
        let response =
            crate::mcp_schema::handle_tools_list(&serde_json::json!("test"), &test_config());
        let tools = response["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();

        // Write/mutating tools must be hidden in read-only (public demo) mode
        for hidden in WRITE_TOOLS.iter() {
            assert!(
                !names.contains(hidden),
                "write tool '{}' must be hidden in read-only mode",
                hidden
            );
        }

        // Read tools must be present
        assert!(
            names.contains(&"memory_status"),
            "must include memory_status"
        );
        assert!(
            names.contains(&"memory_recall"),
            "must include memory_recall"
        );
        assert!(names.contains(&"memory_find"), "must include memory_find");
        assert!(names.contains(&"memory_look"), "must include memory_look");
        assert!(
            names.contains(&"memory_auto_context"),
            "must include memory_auto_context"
        );

        // All tools must have inputSchema with no required dangerous fields
        for tool in tools {
            let name = tool["name"].as_str().unwrap_or("");
            let schema = &tool["inputSchema"];
            assert!(schema.is_object(), "tool '{}' must have inputSchema", name);
        }
    }

    #[test]
    fn test_public_demo_safe_query() {
        let _config = test_config();
        let hook_config = HookConfig::read_only();
        let manager = HookManager::new(hook_config);
        let ctx = HookContext::new(HookEvent::BeforeToolCall)
            .with_tool("memory_recall", serde_json::json!({"query": "safe query"}));
        let result = manager.execute(HookEvent::BeforeToolCall, ctx);
        assert!(
            result.memory_candidates.is_empty(),
            "safe query must not produce memory candidates in public mode"
        );
        assert_eq!(result.tool_name, Some("memory_recall".to_string()));
    }

    #[test]
    fn test_public_demo_secret_query_filtered() {
        let _config = test_config();
        let hook_config = HookConfig::read_only();
        let manager = HookManager::new(hook_config);
        let mut ctx = HookContext::new(HookEvent::AfterToolCall)
            .with_tool("memory_recall", serde_json::json!({"query": "test"}));
        ctx.tool_result = Some("Found result with password=secret123".to_string());
        let result = manager.execute(HookEvent::AfterToolCall, ctx);
        assert!(
            result.memory_candidates.is_empty(),
            "secret-containing results must not create candidates in public mode"
        );
    }

    #[test]
    fn test_public_demo_initialize_response() {
        let response = handle_initialize(&serde_json::json!("test"));
        assert_eq!(response["jsonrpc"], "2.0");
        assert_eq!(response["id"], "test");
        assert_eq!(response["result"]["protocolVersion"], "2024-11-05");
        assert!(response["result"]["capabilities"]["tools"].is_object());
    }

    #[test]
    fn read_message_rejects_oversized_content_length() {
        let header = format!("Content-Length: {}\r\n\r\n", MAX_MESSAGE_LEN + 1);
        let mut reader = std::io::Cursor::new(header.into_bytes());
        let err = match read_message(&mut reader) {
            Ok(_) => panic!("oversized Content-Length must fail"),
            Err(e) => e,
        };
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("exceeds maximum allowed"));
    }

    #[test]
    fn read_message_rejects_oversized_header_line() {
        let huge = "x".repeat(MAX_HEADER_LEN + 1);
        let mut reader = std::io::Cursor::new(huge.into_bytes());
        let err = match read_message(&mut reader) {
            Ok(_) => panic!("unterminated oversized header must fail"),
            Err(e) => e,
        };
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }

    // ── Test: code memory tools (wired to MCP, 2026-12-10) ────────────────

    fn code_test_config() -> (Config, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mut config = test_config();
        config.paths.output_dir = dir.path().to_string_lossy().to_string();
        // tools/list must show the read tools: use a non-read-only config.
        config.hooks.read_only = false;
        config.hooks.write_enabled = true;
        (config, dir)
    }

    #[test]
    fn test_code_tools_listed_in_tools_list() {
        let (config, _dir) = code_test_config();
        let response = crate::mcp_schema::handle_tools_list(&serde_json::json!("test"), &config);
        let tools = response["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        for name in [
            "memory_code_store",
            "memory_code_recall",
            "memory_code_symbol",
            "memory_code_stats",
        ] {
            assert!(names.contains(&name), "tools/list must include {}", name);
        }
    }

    #[test]
    fn test_code_store_hidden_in_read_only_mode() {
        let (mut config, _dir) = code_test_config();
        config.hooks.read_only = true;
        let response = crate::mcp_schema::handle_tools_list(&serde_json::json!("test"), &config);
        let tools = response["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(
            !names.contains(&"memory_code_store"),
            "memory_code_store must be hidden in read-only mode"
        );
        // Read-only code tools stay visible.
        assert!(names.contains(&"memory_code_recall"));
        assert!(names.contains(&"memory_code_symbol"));
        assert!(names.contains(&"memory_code_stats"));
    }

    #[test]
    fn test_code_store_recall_symbol_roundtrip() {
        let (config, _dir) = code_test_config();
        let stored = tool_code_store(
            &config,
            &serde_json::json!({
                "type": "function",
                "title": "parse_query",
                "code": "fn parse_query(s: &str) {}",
                "file": "src/query.rs",
                "language": "rust",
                "project": "microscope",
                "symbols": ["parse_query"],
                "tags": ["parser"]
            }),
        )
        .unwrap();
        assert!(stored.contains("Stored code entry #1"), "{}", stored);

        let recalled = tool_code_recall(
            &config,
            &serde_json::json!({ "query": "parse_query", "k": 5 }),
        )
        .unwrap();
        assert!(recalled.contains("parse_query"), "{}", recalled);

        let by_symbol =
            tool_code_symbol(&config, &serde_json::json!({ "symbol": "parse_query" })).unwrap();
        assert!(by_symbol.contains("1 entries"), "{}", by_symbol);

        let stats = tool_code_stats(&config).unwrap();
        assert!(stats.contains("entries: 1"), "{}", stats);
        assert!(stats.contains("microscope: 1"), "{}", stats);

        // A fresh load from disk sees the same entry (persistence round-trip).
        let recalled2 = tool_code_recall(
            &config,
            &serde_json::json!({ "query": "parse_query", "project": "microscope" }),
        )
        .unwrap();
        assert!(recalled2.contains("parse_query"), "{}", recalled2);
    }

    #[test]
    fn test_code_store_error_solution_pair() {
        let (config, _dir) = code_test_config();
        let stored = tool_code_store(
            &config,
            &serde_json::json!({
                "type": "error",
                "title": "borrow checker E0502",
                "file": "src/main.rs",
                "solution": "split the borrow into two scopes"
            }),
        )
        .unwrap();
        assert!(stored.contains("error-solution"), "{}", stored);
        let stats = tool_code_stats(&config).unwrap();
        assert!(stats.contains("error-solutions: 1"), "{}", stats);
    }

    // ── Tests: D9/D10 tools (as-of / entity / dimensions) ─────────────

    #[test]
    fn test_dimensions_tools_listed_and_writes_hidden_read_only() {
        let (mut config, _dir) = code_test_config();
        let response = crate::mcp_schema::handle_tools_list(&serde_json::json!("test"), &config);
        let tools = response["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        for name in [
            "memory_as_of",
            "memory_entity",
            "memory_entity_declare",
            "memory_entity_link",
            "memory_self_link",
            "memory_self_recall",
            "memory_dimensions",
        ] {
            assert!(names.contains(&name), "tools/list must include {}", name);
        }

        config.hooks.read_only = true;
        let response = crate::mcp_schema::handle_tools_list(&serde_json::json!("test"), &config);
        let tools = response["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(!names.contains(&"memory_entity_declare"));
        assert!(!names.contains(&"memory_entity_link"));
        assert!(!names.contains(&"memory_self_link"));
        assert!(names.contains(&"memory_self_recall"));
        assert!(names.contains(&"memory_as_of"));
        assert!(names.contains(&"memory_entity"));
        assert!(names.contains(&"memory_dimensions"));
        assert!(is_write_tool("memory_entity_declare"));
        assert!(is_write_tool("memory_entity_link"));
        assert!(!is_write_tool("memory_as_of"));
    }

    #[test]
    fn test_dimensions_declare_alias_link_recall_and_as_of_roundtrip() {
        let (config, dir) = code_test_config();
        let output = dir.path();
        let t0 = 1_700_000_000_000u64;
        let day = 86_400_000u64;
        crate::memory_atom::record_atom_valid(
            output,
            &config.project_id.0,
            "Győrben laktunk.",
            crate::memory_atom::AtomKind::Fact,
            "lakóhely",
            "test",
            90,
            None,
            Some(t0),
            None,
        )
        .unwrap();
        let new_atom = crate::memory_atom::record_atom_valid(
            output,
            &config.project_id.0,
            "Rémen lakunk.",
            crate::memory_atom::AtomKind::Fact,
            "lakóhely",
            "test",
            90,
            None,
            Some(t0 + 100 * day),
            None,
        )
        .unwrap();

        // Declare with alias, link via the alias, recall by the alias.
        let declared = tool_entity_declare(
            &config,
            &serde_json::json!({
                "name": "Máté Róbert", "kind": "person", "alias": "Máté", "source": "test"
            }),
        )
        .unwrap();
        assert!(declared.contains("Máté Róbert"), "{declared}");
        assert!(declared.contains("alias 'Máté' declared"), "{declared}");
        // Idempotent re-declare of the same triple.
        let again = tool_entity_declare(
            &config,
            &serde_json::json!({ "name": "Máté Róbert", "kind": "person" }),
        )
        .unwrap();
        assert_eq!(
            declared.lines().next().unwrap(),
            again.lines().next().unwrap()
        );

        let linked = tool_entity_link(
            &config,
            &serde_json::json!({
                "atom_id": new_atom.id_hex(), "entity_name": "Máté", "source": "test"
            }),
        )
        .unwrap();
        assert!(linked.contains("linked to Máté Róbert"), "{linked}");

        let recalled = tool_entity(&config, &serde_json::json!({ "name": "Máté" })).unwrap();
        assert!(recalled.contains("-> 1 entity"), "{recalled}");
        assert!(recalled.contains("aliases: Máté"), "{recalled}");
        assert!(recalled.contains("Rémen lakunk."), "{recalled}");
        assert!(!recalled.contains("Győrben laktunk."), "{recalled}");

        // D9: true-then follows the validity window...
        let past = tool_as_of(&config, &serde_json::json!({ "at_ms": t0 + 50 * day })).unwrap();
        assert!(past.contains("(true then)"), "{past}");
        assert!(past.contains("Győrben laktunk."), "{past}");
        assert!(!past.contains("Rémen lakunk."), "{past}");
        let later = tool_as_of(&config, &serde_json::json!({ "at_ms": t0 + 150 * day })).unwrap();
        assert!(later.contains("Rémen lakunk."), "{later}");
        assert!(!later.contains("Győrben laktunk."), "{later}");
        // ...believed-then does not: both were learned only now.
        let believed = tool_as_of(
            &config,
            &serde_json::json!({ "at_ms": t0 + 50 * day, "believed": true }),
        )
        .unwrap();
        assert!(believed.contains("AS-OF 0 atoms"), "{believed}");
        assert!(believed.contains("(believed then)"), "{believed}");

        let dims = tool_dimensions().unwrap();
        assert_eq!(dims.lines().count(), 13, "{dims}");
        assert!(dims.contains("D9"), "{dims}");
        assert!(dims.contains("D10"), "{dims}");
        assert!(dims.contains("D11"), "{dims}");
        assert!(dims.contains("consciousness"), "{dims}");
    }

    #[test]
    fn test_self_link_recall_stance_and_meaning_roundtrip() {
        let (config, dir) = code_test_config();
        let output = dir.path();
        tool_entity_declare(
            &config,
            &serde_json::json!({ "name": "Mira", "kind": "identity", "source": "test" }),
        )
        .unwrap();
        tool_entity_declare(
            &config,
            &serde_json::json!({ "name": "Máté", "kind": "person", "source": "test" }),
        )
        .unwrap();
        let lived = crate::memory_atom::record_atom(
            output,
            &config.project_id.0,
            "A szerkezet összeállt karácsony reggelén.",
            crate::memory_atom::AtomKind::Episode,
            "szerkezet lived",
            "test",
            95,
            None,
        )
        .unwrap();
        let dreamed = crate::memory_atom::record_atom(
            output,
            &config.project_id.0,
            "A szerkezet összeállt karácsony reggelén.",
            crate::memory_atom::AtomKind::Episode,
            "szerkezet dreamed",
            "test",
            60,
            None,
        )
        .unwrap();
        // Importance is required and declared; a person is not a self.
        assert!(tool_self_link(
            &config,
            &serde_json::json!({
                "atom_id": lived.id_hex(), "self_name": "Mira", "stance": "experienced"
            }),
        )
        .is_err());
        assert!(tool_self_link(
            &config,
            &serde_json::json!({
                "atom_id": lived.id_hex(), "self_name": "Máté",
                "stance": "experienced", "importance": 9
            }),
        )
        .is_err());
        let linked = tool_self_link(
            &config,
            &serde_json::json!({
                "atom_id": lived.id_hex(), "self_name": "Mira",
                "stance": "experienced", "importance": 9, "feeling": "hála",
                "source": "test"
            }),
        )
        .unwrap();
        assert!(linked.contains("SELF Mira experienced imp=9"), "{linked}");
        tool_self_link(
            &config,
            &serde_json::json!({
                "atom_id": dreamed.id_hex(), "self_name": "Mira",
                "stance": "dreamed", "importance": 4, "source": "test"
            }),
        )
        .unwrap();

        // Experienced recall never returns the dreamed copy.
        let experienced = tool_self_recall(
            &config,
            &serde_json::json!({ "name": "Mira", "stance": "experienced" }),
        )
        .unwrap();
        assert!(experienced.contains("-> 1 self memories"), "{experienced}");
        assert!(experienced.contains("feeling=hála"), "{experienced}");
        let all = tool_self_recall(&config, &serde_json::json!({ "name": "Mira" })).unwrap();
        assert!(all.contains("-> 2 self memories"), "{all}");
        // Meaning recall: only the declared-important one.
        let meaning = tool_self_recall(
            &config,
            &serde_json::json!({ "name": "Mira", "min_importance": 8 }),
        )
        .unwrap();
        assert!(meaning.contains("-> 1 self memories"), "{meaning}");
        assert!(is_write_tool("memory_self_link"));
        assert!(!is_write_tool("memory_self_recall"));
    }

    #[test]
    fn test_dimensions_ambiguity_and_errors_never_guess() {
        let (config, dir) = code_test_config();
        let output = dir.path();
        let atom = crate::memory_atom::record_atom(
            output,
            &config.project_id.0,
            "Kiss Anna tortát hozott.",
            crate::memory_atom::AtomKind::Fact,
            "torta",
            "test",
            90,
            None,
        )
        .unwrap();
        for disambiguator in ["szomszéd", "kolléga"] {
            tool_entity_declare(
                &config,
                &serde_json::json!({
                    "name": "Kiss Anna", "kind": "person",
                    "disambiguator": disambiguator, "source": "test"
                }),
            )
            .unwrap();
        }

        // Recall reports both, grouped, marked ambiguous.
        let recalled = tool_entity(&config, &serde_json::json!({ "name": "Kiss Anna" })).unwrap();
        assert!(recalled.contains("-> 2 entities"), "{recalled}");
        assert!(recalled.contains("ambiguous"), "{recalled}");
        assert!(recalled.contains("szomszéd"), "{recalled}");
        assert!(recalled.contains("kolléga"), "{recalled}");

        // Linking by the ambiguous name is refused, nothing linked.
        let err = tool_entity_link(
            &config,
            &serde_json::json!({
                "atom_id": atom.id_hex(), "entity_name": "Kiss Anna"
            }),
        )
        .unwrap_err();
        assert!(err.contains("ambiguous"), "{err}");
        assert!(err.contains("szomszéd"), "{err}");
        let ledger = crate::dimensions::EntityLedger::load(output);
        assert!(ledger.mentions.is_empty(), "ambiguous link must not write");

        // Unknown entity, bad atom id, unknown atom: honest errors.
        let err = tool_entity_link(
            &config,
            &serde_json::json!({
                "atom_id": atom.id_hex(), "entity_name": "Senki"
            }),
        )
        .unwrap_err();
        assert!(err.contains("resolves to 0 entities"), "{err}");
        let err = tool_entity_link(
            &config,
            &serde_json::json!({ "atom_id": "xyz", "entity_name": "Kiss Anna" }),
        )
        .unwrap_err();
        assert!(err.contains("32 hex"), "{err}");
        let err = tool_entity_link(
            &config,
            &serde_json::json!({
                "atom_id": "00000000000000000000000000000001",
                "entity_name": "Kiss Anna"
            }),
        )
        .unwrap_err();
        assert!(err.contains("not found in the atom ledger"), "{err}");

        // Alias cannot be silently repointed at another entity.
        tool_entity_declare(
            &config,
            &serde_json::json!({
                "name": "Auróra", "kind": "person", "alias": "nővér", "source": "test"
            }),
        )
        .unwrap();
        let err = tool_entity_declare(
            &config,
            &serde_json::json!({
                "name": "Nova", "kind": "person", "alias": "nővér", "source": "test"
            }),
        )
        .unwrap_err();
        assert!(err.contains("alias refused"), "{err}");

        // Identity entities are named as merge-protected; missing
        // required parameters are errors, not defaults.
        let identity = tool_entity_declare(
            &config,
            &serde_json::json!({ "name": "Mira", "kind": "identity" }),
        )
        .unwrap();
        assert!(identity.contains("protected from merges"), "{identity}");
        assert!(tool_as_of(&config, &serde_json::json!({})).is_err());
        assert!(tool_entity(&config, &serde_json::json!({})).is_err());
        assert!(tool_entity_declare(&config, &serde_json::json!({})).is_err());
        // Unknown name is an honest empty answer, not an error.
        let empty = tool_entity(&config, &serde_json::json!({ "name": "Senki" })).unwrap();
        assert!(empty.contains("-> 0 entities"), "{empty}");
    }

    #[test]
    fn test_consolidate_records_supports_and_revocation_propagates() {
        // Automatic DerivedFrom wiring: a consolidated summary must
        // carry its session-entry parents as supports, survive
        // revoking one of them, and become inactive when all are
        // revoked.
        let dir = tempfile::tempdir().unwrap();
        let layers = dir.path().join("layers");
        let output = dir.path().join("output");
        std::fs::create_dir_all(&layers).unwrap();
        std::fs::create_dir_all(&output).unwrap();
        std::fs::write(
            layers.join("session.txt"),
            "[sid-0001] alfa bejegyzés a projektről\n\n\
             [sid-0001] béta bejegyzés a projektről\n\n\
             [sid-0001] gamma bejegyzés a projektről\n",
        )
        .unwrap();
        let mut config = test_config();
        config.paths.layers_dir = layers.to_string_lossy().to_string();
        config.paths.output_dir = output.to_string_lossy().to_string();

        let out = tool_consolidate(&config, &serde_json::json!({})).unwrap();
        assert!(out.contains("CONSOLIDATED"), "{out}");

        let ledger = crate::memory_atom::AtomLedger::load(&output.join("memory_atoms.bin"));
        let summary = ledger
            .atoms()
            .iter()
            .find(|a| a.text.contains("CONSOLIDATED"))
            .expect("consolidated summary atom recorded")
            .text
            .clone();
        assert!(!ledger.is_inactive_text(&summary));

        let parents: Vec<[u8; 16]> = [
            "[sid-0001] alfa bejegyzés a projektről",
            "[sid-0001] béta bejegyzés a projektről",
            "[sid-0001] gamma bejegyzés a projektről",
        ]
        .iter()
        .map(|t| {
            crate::memory_atom::find_atom_id_for_text(&output, t)
                .expect("parent atom recorded automatically")
        })
        .collect();

        // One parent revoked, two live supports remain: summary stays.
        crate::memory_atom::record_revocation(
            &output,
            &config.project_id.0,
            parents[0],
            "test",
            "visszavonva",
        )
        .unwrap();
        let ledger = crate::memory_atom::AtomLedger::load(&output.join("memory_atoms.bin"));
        assert!(!ledger.is_inactive_text(&summary));

        // All parents revoked: the summary follows.
        for parent in &parents[1..] {
            crate::memory_atom::record_revocation(
                &output,
                &config.project_id.0,
                *parent,
                "test",
                "visszavonva",
            )
            .unwrap();
        }
        let ledger = crate::memory_atom::AtomLedger::load(&output.join("memory_atoms.bin"));
        assert!(ledger.is_inactive_text(&summary));
    }
}
