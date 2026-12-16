# Security

## Reporting Vulnerabilities

Please open a GitHub issue tagged `security`. Do not include exploit details in public issues.

---

## Threat Model

Microscope Memory is a **single-user, on-device** memory engine. It runs as a
local CLI / MCP server / Node.js addon and only reads/writes inside its own
`output/` directory. It does not open network listeners by default and does not
phone home.

| Surface | Exposure |
|---------|----------|
| Filesystem | `output/` (configurable via `config.toml`) |
| Network    | Optional `microscope-mem serve` on `127.0.0.1:6060` (off by default) |
| Native addon | `native/index.win32-x64-msvc.node` exposes 8 typed functions to JS/TS |
| MCP server | stdio only, no TCP/UDP listening |

## Codebase Hygiene

- **`unsafe` surface is inventoried, not absent** — see `UNSAFE.md` for the
  full inventory: 66 `unsafe` blocks in 12 files, 26 with an adjacent safety
  note and 40 without one. Nothing in that inventory has been run under Miri
  or a sanitizer, and the Windows-only paths have not been exercised on a
  live system. Do not read this codebase as safe Rust outside one file.
- **Merkle + CRC16 verification** on every block at load time; see
  `microscope-mem verify` and `microscope-mem verify-merkle`.
- **Atomic append log** (`append.bin`) — repairs on crash via
  `microscope-mem doctor --fix`.
- **Key stores are NOT encrypted** — `keys.bin` (`src/keystore.rs`) and
  `zen_keys.bin` (`src/zen_keystore.rs`) are plain bincode. The binary format
  is not encryption: anyone who can read the file can read the API keys in
  it. Protect them with filesystem permissions, and treat a copied key-store
  file as copied credentials. No credential is built into the source;
  optional Google Drive folder listing reads its API key from the
  `MICROSCOPE_GOOGLE_API_KEY` (or `GOOGLE_API_KEY`) environment variable.
- **No third-party network calls** during build, recall, or dream — all I/O is
  local file or mmap.

## Dependencies of Note

| Crate | Used for | Risk surface |
|-------|----------|--------------|
| `windows-sys` | `VirtualQuery` on Windows for mmap protection check | Read-only memory info |
| `memmap2`     | mmap the binary index | Standard, no parsing |
| `reqwest`     | `federation.rs` cross-instance recall (opt-in) | TLS, only to peers you configure |
| `axum`        | legacy HTTP bridge (not started by `spine` CLI) | Disabled by default |
| `pyo3`        | Python bindings (only with `--features python`) | Not compiled in default build |

## What's NOT in the Codebase

For full transparency, the following capabilities are **not** present and are
not planned:

- No anti-VM, anti-sandbox, or anti-debug detection
- No direct syscalls or IAT camouflage
- No code or string obfuscation
- No polymorphic build signatures
- No network beaconing or telemetry
- No process memory reading (`NtReadVirtualMemory` and similar)

If you find any of the above in the source tree, please open a security issue.
