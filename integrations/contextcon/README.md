# Corrections, Not Overwrites — shared agent memory that shows its work

ContextCon: Remember Everything submission. Theme: Best auditability ("Show Your Work").

Agents forget *why* a decision was made. A week later they bring back the old
decision, or invent a reason that sounds right.

Two agents, one Meko datapack, one rule: **a correction never overwrites. It
stands beside the original, marked valid, with its reason.**

- Agent A stores a decision in Meko memory (`memory_add`, kind=decision, reason).
- Agent B, fresh session, retrieves it (`context_search`) and shows the memory used.
- Decision changes → correction beside original (kind=correction, supersedes=id);
  original remains as superseded history.
- Decision trace answers "why did the agent do that?" — old → correction → why.
- Dreams/guesses separate (kind=dream), never returned as facts.

## Run the demo

```bash
python3 src/demo.py
```

Offline it uses a local mock datapack with the same tool names, honestly
labelled in output. Against real Meko:

```bash
export MEKO_ENDPOINT=<your datapack MCP/REST endpoint>
export MEKO_API_KEY=<your key>   # env only, never committed
python3 src/demo.py
```

Measured on the mock run: full-context dump ~62 tokens vs context_search
result ~27 tokens for the same answer. Small mock, honest numbers.

## Disclosure

- Built for ContextCon: Meko datapack bridge, two-agent workflow, demo, measurements.
- Pre-existing: Microscope Memory, our open-source local memory engine
  (https://github.com/silentnoisehun/microscope-memory, crates.io
  `microscope-memory`, MCP Registry `io.github.silentnoisehun/microscope-memory`).
  The correction/dream rules come from living in it; the engine is not new.
- Earlier measurement, not a ContextCon result: LongMemEval-S 58.16 vs
  FAISS 52.20, n=470, Microscope v2.1.0, regression published.
- Mock data only, no private data, Meko free tier, no paid service required.
