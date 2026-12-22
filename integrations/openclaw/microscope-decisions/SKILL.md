---
name: microscope-decisions
description: Remember decisions and their reasons in Microscope Memory, recall them later, and correct them without overwriting. Use when a decision is made, revisited, or changed.
homepage: https://github.com/silentnoisehun/microscope-memory
metadata: {"openclaw": {"requires": {"bins": ["python3", "microscope-mem"]}}}
---

# Microscope Decisions

Your agent forgets *why* you decided something, then helpfully brings back the
old decision. This skill gives OpenClaw a local memory home — Microscope
Memory, over MCP — with one rule that changes everything: **a correction never
overwrites. It stands beside the original, marked as the valid one.**

## When to use

- A decision is made in conversation ("we'll ship on Friday because…").
- A past decision comes up again ("why did we choose this?").
- A decision changes ("actually, we moved it to Monday").
- A guess, dream or assumption is mentioned — it must be stored as what it is,
  never as fact.

## How it works

All memory operations go through `{baseDir}/scripts/decisions.py`, a small
MCP client that talks to a local `microscope-mem mcp` server (stdio). The
memory home is a plain folder you own; nothing leaves the machine.

Environment:
- `MICROSCOPE_BIN` — path to the `microscope-mem` binary (default: on PATH).
- `MICROSCOPE_HOME` — memory home folder (default: `./microscope-home`).

### 1. Record a decision with its reason

```bash
python3 {baseDir}/scripts/decisions.py decide \
  --topic "release day" \
  --decision "Ship the workshop build on Friday" \
  --reason "The venue demo is Saturday morning; Friday leaves a buffer day."
```

### 2. Recall before answering about a past decision

```bash
python3 {baseDir}/scripts/decisions.py recall --topic "release day"
```

Always recall first, then answer from what memory returned — and **show the
memory you used** in your reply (topic, decision, reason, date). If recall
returns a correction, the correction is the valid decision; name the old one
as superseded, do not present it as current.

### 3. Correct a decision — beside it, never over it

```bash
python3 {baseDir}/scripts/decisions.py correct \
  --topic "release day" \
  --decision "Ship the workshop build on Monday" \
  --reason "Venue moved the demo to Tuesday; Monday keeps the buffer."
```

The original stays in the ledger. Recall returns the correction first, marked
valid, with the superseded original after it. History is not rewritten.

### 4. Dreams and guesses are not facts

```bash
python3 {baseDir}/scripts/decisions.py dream \
  --text "Dreamed the demo hall was made of glass and everyone could see the memory."
```

Dreams go to the reverie layer. Normal recall never returns them as facts;
they are only listed when explicitly asked (`decisions.py dreams`).

## Rules

1. **No past claim without recall.** If you did not recall it, say you don't
   remember — never invent a decision, date or reason.
2. **Correction wins, original remains.** Present the correction as valid and
   the original as superseded history.
3. **Dream ≠ fact.** A dream or guess is never evidence for a decision.
4. **Show your source.** When a memory shapes your answer, quote the memory
   you used.
5. **Local only.** The memory home stays on this machine; never send its
   contents anywhere unless the user asks.

## Try the demo

```bash
python3 {baseDir}/scripts/demo.py
```

Runs the whole story against a fresh mock home: decide → recall in a new
session → correct → recall shows correction valid, original superseded →
dream stored separately, absent from fact recall.
