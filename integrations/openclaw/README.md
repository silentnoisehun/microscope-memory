# Microscope Decisions — OpenClaw skill

Built for the OpenClaw Challenge: Round 2 (Workshop Wonders).

An OpenClaw skill that records decisions with their reasons in a local
[Microscope Memory](https://github.com/silentnoisehun/microscope-memory)
home over MCP, recalls them before answering, and corrects them beside the
original — never overwriting. Dreams and guesses go to a separate reverie
layer; fact recall never returns them.

- `microscope-decisions/SKILL.md` — skill definition and rules
- `microscope-decisions/scripts/decisions.py` — MCP client
  (decide / recall / correct / dream / dreams / status)
- `microscope-decisions/scripts/demo.py` — full demo against a fresh mock home

## Try the demo

Needs Python 3 and the `microscope-mem` binary
(`cargo install microscope-memory` or build from this repository):

```bash
export MICROSCOPE_BIN=/path/to/microscope-mem   # or on PATH
python3 microscope-decisions/scripts/demo.py
```

Disclosure: the skill, its MCP client and the demo were built for the
challenge. Microscope Memory itself is pre-existing open-source work
(MIT, this repository). The skill scripts use only the Python standard
library, call no model, and require no paid service; embeddings run
locally (candle) and nothing leaves the machine.

## Microscope Memory — OpenClaw memory plugin

`microscope-memory-plugin/` is Microscope Memory as the OpenClaw **memory
slot owner** (`kind: "memory"`, `plugins.slots.memory = "microscope-memory"`):
`memory_search` / `memory_get` plus `microscope_remember`,
`microscope_correct`, `microscope_dream`, `microscope_status`. Local home
per agent, local binary over MCP, candle embeddings pinned. See its
[README](microscope-memory-plugin/README.md) for install and config.
