# Microscope Memory — OpenClaw memory plugin

Microscope Memory as the OpenClaw **memory slot owner** (`kind: "memory"`,
`plugins.slots.memory = "microscope-memory"`), not just a skill.

- A correction never overwrites: it stands beside the original, marked valid.
- Dreams/guesses live in reverie; fact recall never returns them. A dream is not a fact.
- Local home folder per agent, local `microscope-mem` binary over MCP (stdio),
  candle embeddings pinned on — the plugin refuses a home whose config does
  not pin `provider = "candle"`. Nothing leaves the machine, no paid service.

Tools: `memory_search`, `memory_get` (OpenClaw-compatible), plus
`microscope_remember`, `microscope_correct`, `microscope_dream`,
`microscope_status`. The plugin also calls `api.registerMemoryCapability`
(prompt builder + deterministic recall tool) when the host exposes it.

## Requirements

- Node >= 22.19, OpenClaw with plugin API >= 2026.3.24-beta.2 (experimental API).
- `microscope-mem` binary: https://github.com/silentnoisehun/microscope-memory
  (crates.io `microscope-memory`, MCP Registry `io.github.silentnoisehun/microscope-memory`).

## Install

Local (today):

```bash
openclaw plugins install ./openclaw-memory-plugin
openclaw plugins inspect microscope-memory --runtime --json
```

Config (`openclaw.json`):

```json
{
  "plugins": {
    "slots": { "memory": "microscope-memory" },
    "entries": {
      "microscope-memory": {
        "enabled": true,
        "config": {
          "binaryPath": "/path/to/microscope-mem",
          "homeDir": "/path/to/microscope-homes"
        }
      }
    }
  }
}
```

Each `agentId` gets an isolated sub-home under `homeDir` (sanitized, no path
traversal). An optional `token` config value is passed to the local binary via
environment only and never logged.

## Publish (ClawHub / npm)

Per OpenClaw docs, external plugins do not need a PR to the OpenClaw repo:
publish to ClawHub (primary discovery) and/or npm.

```bash
npm i -g clawhub
clawhub login
clawhub package publish . --name silentnoisehun/openclaw-microscope-memory \
  --source-repo silentnoisehun/microscope-memory --source-commit <sha> \
  --source-path integrations/openclaw/microscope-memory-plugin --dry-run
# users: openclaw plugins install clawhub:silentnoisehun/openclaw-microscope-memory
```

Or npm: `npm publish --access public`, then
`openclaw plugins install npm:openclaw-microscope-memory`.

## Test

```bash
MICROSCOPE_BIN=/path/to/microscope-mem npm test
```

Tests use a fresh empty temp home: remember → search → correct → search,
dream stored separately and absent from fact recall, candle pinned.

## Disclosure

Pre-existing work: Microscope Memory engine (open source, MIT). This plugin is
a new OpenClaw memory-slot wrapper on top of it. No model is called by the
plugin itself; it runs with whatever model OpenClaw is configured with.
