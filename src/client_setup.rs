//! Client setup snippet printer extracted from `src/main.rs`.

use colored::*;

pub fn print_client_setup(client: &str, config: &microscope_memory::config::Config) {
    let bin_path = std::env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(|s| s.to_string()))
        .unwrap_or_else(|| "microscope-mem".to_string());

    let _cfg_path = std::path::Path::new(&config.paths.output_dir);

    println!();
    println!(
        "{}",
        "════════════════════════════════════════════════════════════"
            .cyan()
            .bold()
    );
    println!(
        "{}",
        format!("  Microscope Memory — Setup for: {}", client)
            .cyan()
            .bold()
    );
    println!(
        "{}",
        "════════════════════════════════════════════════════════════"
            .cyan()
            .bold()
    );
    println!();
    println!("Binary:    {}", bin_path.green());
    println!(
        "Config:    {} (layers={}, output={})",
        "config.toml".green(),
        config.paths.layers_dir,
        config.paths.output_dir
    );
    println!();
    println!("{}", "─ MCP server (stdin/stdout JSON-RPC) ─".yellow());
    println!("Run in background:  {} mcp", bin_path.green());
    println!();

    let mcp_config_json = format!(
        r#"{{
  "mcpServers": {{
    "microscope": {{
      "command": "{}",
      "args": ["mcp"],
      "env": {{ "MICROSCOPE_CONFIG": "{}" }}
    }}
  }}
}}"#,
        bin_path.replace('\\', "/"),
        "config.toml"
    );

    match client {
        "claude" => {
            println!("{}", "── Claude Desktop / Claude Code ──".yellow().bold());
            println!("1. Copy this into your Claude MCP config:");
            println!();
            println!("{}", mcp_config_json);
            println!();
            println!("Config locations:");
            println!("  Windows: %APPDATA%\\Claude\\claude_desktop_config.json");
            println!("  macOS:   ~/Library/Application Support/Claude/claude_desktop_config.json");
            println!();
            println!(
                "{}",
                "── Auto-context hook (Claude Code SessionStart) ──"
                    .yellow()
                    .bold()
            );
            println!("Optional: drop-in hook for universal auto-injection.");
            println!("Install: copy scripts/auto-inject.ps1 to your hooks dir, register in settings.json.");
        }
        "hermes" => {
            println!("{}", "── Hermes Agent ──".yellow().bold());
            println!("Add to ~/.hermes/config.yaml under mcp_servers:");
            println!();
            println!("{}", mcp_config_json);
            println!();
            println!("Auto-context is enabled by default — every memory_recall / memory_store");
            println!("call auto-prepends the session snapshot.");
        }
        "cursor" => {
            println!("{}", "── Cursor ──".yellow().bold());
            println!("1. Cursor → Settings → Features → Model Context Protocol");
            println!("2. Add server:");
            println!();
            println!("  Name: microscope");
            println!("  Command: {}", bin_path);
            println!("  Args: mcp");
            println!();
            println!("3. In any Composer session, ask:");
            println!("   \"Use memory_recall to fetch my last session context\"");
        }
        "cline" => {
            println!("{}", "── Cline (VSCode) ──".yellow().bold());
            println!("1. Cline → MCP Servers → Add:");
            println!("   Name: microscope");
            println!("   Command: {}", bin_path);
            println!("   Args: mcp");
            println!();
            println!("2. Use the auto_context tool at session start, or let any recall/store refresh it.");
        }
        _ => {
            println!("{}", "── Generic LLM wrapper ──".yellow().bold());
            println!("The MCP server is the universal transport. Any client that speaks");
            println!("JSON-RPC over stdin/stdout can use it. Drop-in snippet:");
            println!();
            println!("{}", mcp_config_json);
            println!();
            println!(
                "{}",
                "── Shell wrapper for non-MCP clients ──".yellow().bold()
            );
            println!("Bash / git-bash:");
            println!("    ./scripts/auto-inject.sh --output /tmp/ctx.txt");
            println!("    cat /tmp/ctx.txt   # paste into system prompt");
            println!();
            println!("PowerShell:");
            println!("    .\\scripts\\auto-inject.ps1 -OutputPath C:\\ctx.txt");
            println!("    Get-Content C:\\ctx.txt   # paste into system prompt");
        }
    }
    println!();
    println!("{}", "── Available MCP tools ──".yellow());
    println!("  memory_recall         natural-language query (auto-context prepended)");
    println!("  memory_store          store memory (auto-context appended)");
    println!("  memory_auto_context   full session snapshot (call once at session start)");
    println!("  memory_timeline       chronological recall by window");
    println!("  memory_open_loops     list unresolved tasks");
    println!("  memory_resolve_loop   mark loop resolved");
    println!();
    println!(
        "{}",
        "════════════════════════════════════════════════════════════"
            .cyan()
            .bold()
    );
}
