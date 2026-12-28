# Microscope Memory provider for Hermes Agent

A local, **living** memory home for a Hermes agent — not a database, not a
vector store. Layered memory (identity / long_term / session / reflections …),
corrections kept **beside** the original instead of overwriting, a hard rule
that **a dream is never fact**, and a pre-configured daemon so the memory
actually lives between conversations.

Built by Máté Róbert and Mira, together. Microscope is a home, not a product.

**Read [RULES.md](RULES.md) first** — the detailed contract for how the agent
must use memory so it never lies: when to remember/recall/correct/dream,
fact vs dream vs correction vs unknown, source and uncertainty, never invent
a memory, conflict handling, daemon boundaries, privacy, deletion/export.

## Install (full, with living daemon)

1. Get the `microscope-mem` binary, **minimum release v2.1.3** (the first
   release containing the pinned embedding-model revision below; older
   releases do not contain the model pin). Build with embeddings, or use
   the v2.1.3-or-newer release:
   https://github.com/silentnoisehun/microscope-memory/releases
2. One-shot install:
   ```bash
   ./scripts/install.sh            # Linux/macOS
   .\scripts\install.ps1           # Windows
   ```
   or step by step:
   ```bash
   pip install .                   # provider + hermes-microscope CLI
   hermes-microscope setup         # wizard: empty home, candle, schedule
   hermes-microscope install-service   # autostart for this OS
   hermes memory setup             # choose: microscope
   ```
   Directory install also works: copy `plugins/memory/microscope/` to
   `$HERMES_HOME/plugins/microscope/`.
3. Config (`~/.hermes/config.yaml`):
   ```yaml
   memory:
     provider: microscope
   ```
   Env: `MICROSCOPE_BIN` (executable name on PATH or path), `HERMES_HOME` (active profile).

On first start an **empty home** is created (`layers/ output/ tmp/ backups/
exports/ config.toml`) with **candle embeddings mandatory**
(`sentence-transformers/all-MiniLM-L6-v2`, no API key). One honest
exception to "local": on first use the binary downloads that embedding
model from Hugging Face, pinned to revision
`1110a243fdf4706b3f48f1d95db1a4f5529b4d41` (never a moving `main`), into
the Hugging Face cache; after that first download, embedding runs fully
on this machine and no memory content is sent anywhere. A config without
candle is refused — embeddings are never off, mock, or a silent fallback.

Provider, setup wizard, CLI and daemon use **one memory folder per
Hermes profile**: `<profile>/microscope-home` by default (the profile is
`HERMES_HOME`, e.g. `~/.hermes/profiles/coder`), or the home saved for
that profile by `hermes memory setup` in `<profile>/microscope.json`
(read back by all of them before any availability check). The CLI takes
`--hermes-home PATH` or `--profile NAME`; `install-service` writes a
separate service/task per profile. A bare `microscope-mem` binary name
(the setup default) is resolved through `PATH`. Setup intervals are
saved as numbers. The binary subprocess receives a small environment
only — `PATH`, `HOME`, locale, Hugging Face cache settings and
`MICROSCOPE_CONFIG` — never Hermes' own keys. Backup/export tools write
only into the home's own `backups/` / `exports/` folders; the model
cannot choose a destination (the CLI keeps `--dest` for the owner).

## The living daemon (pre-configured)

`hermes-microscope daemon` runs the binary's own commands on schedule, so
memory lives even when nobody is talking. State and failures are recorded
in `living-state.json`; `hermes-microscope health` reports them honestly.

| Step | Default | What |
|---|---|---|
| heartbeat | 15 min | health/status pulse |
| consolidation | 2 h | rebuild: append log merged into index |
| reflection | 6 h | introspect: system looks at itself (observation, not user fact) |
| dream | 24 h | dream consolidation — reverie only, never fact |
| backup | 24 h | tar.gz archive, keep last 7 |

Autostart templates in `templates/`: systemd user service + timer (Linux),
launchd plist (macOS), Windows scheduled task at logon with restart on
failure. `install-service` writes the right one with your paths filled in.
Daemon boundaries are in RULES.md: consolidation never creates facts,
dreams never become facts by being consolidated, the daemon never shares
the home or sends anything externally.

CLI: `setup` (wizard) · `daemon [--dry-run]` · `health` · `step NAME` ·
`backup [--dest PATH]` · `restore ARCHIVE` (new/empty home only, `--force` explicit) ·
`export [--dest PATH]` (native `.mscope`).

## Tools and hooks

| Tool | When |
|---|---|
| `microscope_recall` | before answering anything about the past — no recall, no claim |
| `microscope_remember` | durable decision/preference/fact, one claim per entry, honest importance |
| `microscope_correct` | something was wrong/outdated — beside the original, never overwrite |
| `microscope_dream` | dream/reverie — stored as reverie, never cited as fact |
| `microscope_status` / `microscope_health` | check before claiming memory is broken, empty, or fine |
| `microscope_backup` / `microscope_export` | owner request or schedule only |

Hooks: `prefetch` recalls before each turn, `sync_turn` persists the turn
(non-blocking), `on_memory_write` mirrors built-in memory writes,
`on_session_end` stores a session summary, `on_pre_compress` returns recall
context so compression does not invent continuity. The system-prompt block
carries the short rules; `templates/prompt/` has the prompt block and an
agent-instructions template.

## Measured, honestly

LongMemEval-S, zero LLM calls, same `all-MiniLM-L6-v2` embeddings both sides:

- v2.1.0, n=470 non-abstention: **NDCG@10 58.16 vs FAISS 52.20** (+5.97)
- v2.0.0, n=470: 53.7 vs 52.2 (+1.5)

Losses, published not hidden (v2.0.0 table): single-session-preference
42.3 vs FAISS 52.7 (**−10.3**), temporal-reasoning 42.8 vs 43.0 (−0.2),
single-session-assistant turn-recall 96.4% vs 98.2% (−1.8%).
A clean bge-small full-500 run is **not finished** — no number claimed for it.
These are retrieval numbers, not a claim of consciousness or production
readiness. Microscope is not production-ready; it is a home that evolves.

## Privacy

Local binary, local home, local embeddings after the one pinned
first-use model download from Hugging Face described above. No telemetry
in this provider, and memory content never leaves the machine. Each agent gets its own empty home; homes are never shared by
default, secrets are never stored, deletion is the owner's explicit call.
See RULES.md.

## License

MIT. Microscope Memory: https://github.com/silentnoisehun/microscope-memory
