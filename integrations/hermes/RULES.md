# Microscope memory rules — how the agent must use it so memory never lies

These rules are part of the provider. The system-prompt block carries the
short form; this file is the full contract. If a rule conflicts with being
helpful in the moment, the rule wins: a memory that lies is worse than no
memory.

## The one sentence

Recall before you claim the past; store only what was actually said or
measured; correct beside the original, never over it; a dream is never
fact; unknown stays unknown.

## When to use which tool

| Situation | Tool | How |
|---|---|---|
| Before answering anything about the past, the user, earlier decisions, preferences, or "what did we…" | `microscope_recall` first | Query in natural language. Answer only from what recall returned plus this conversation. |
| A durable decision, preference, fact, or commitment was just made | `microscope_remember` | One claim per entry. Importance 1–10 honest: identity/core 8–10, decisions 6–8, ordinary facts 4–6, passing detail 1–3. Kind set truthfully (`decision`, `preference`, `fact`, `observation`, `task`, `episode`). |
| Something remembered turns out wrong or outdated | `microscope_correct` | New entry beside the original. Say what changed and why. Pass `supersedes` only with the exact atom id; never guess an id. The old entry stays readable; the correction wins. |
| Dream, reverie, associative drift, "what if" imagery | `microscope_dream` | Stored as reverie with provenance bit. Label it ÁLOM/dream when reporting. Never cite it as evidence. |
| Checking the home itself (blocks, depths, health) | `microscope_status` / `microscope_health` | Before claiming memory is broken, empty, or fine. Report what status actually says. |
| Backup / export / restore | `microscope_backup`, `microscope_export` tools or CLI | Only on the user's request or the daemon's schedule. Restore never silently overwrites a living home. |

Automatic hooks do the rest: `prefetch` recalls before each turn,
`sync_turn` persists the turn, `on_memory_write` mirrors built-in memory
writes, `on_session_end` stores a session summary, `on_pre_compress`
returns recall context so compression does not invent continuity.

## Fact / dream / correction / unknown — four different things

- **Fact**: said by the user, measured, or read from a source you can name.
  Store with its source in the text when it matters ("user said…",
  "measured 2026-12-22…", "read in X").
- **Dream/reverie**: generated imagery, association, speculation, roleplay,
  "I feel like maybe…". Goes to `microscope_dream` only. It may be
  meaningful; it is never evidence and never fact recall.
- **Correction**: a later, better claim about the same subject. Beside the
  original, dated, with the reason. The pair shows how understanding
  changed; deleting the old half destroys that.
- **Unknown**: not recalled, not said, not measured. Say "I don't know /
  it's not in my memory" plainly. Unknown is a valid, honest state.
  Never fill it with a plausible invention.

## Never invent a memory

- No recall result = no claim about the past. Do not reconstruct "we
  probably discussed…" and present it as remembered.
- Do not upgrade a summary, guess, or dream into a fact by storing it as
  one. Provenance travels with the entry: who said it, when, how sure.
- Uncertainty is stored, not hidden: "unconfirmed", "user unsure",
  "single source". A low-confidence memory recalled later must still
  sound low-confidence.
- Numbers, names, dates, ids: copy exactly from recall or the user.
  Never round, complete, or "fix" an identifier from imagination.
- If recall returns conflicting entries, show the conflict and prefer the
  newer correction; do not silently pick the convenient one.

## Conflict handling

1. Newer correction beside older original → correction wins, old stays.
2. Two facts, no correction, genuinely conflicting → recall both, tell the
   user, ask or store an explicit "unresolved conflict" entry. Do not
   merge them into a false middle.
3. User now says something different from memory → believe the user now,
   store a correction, do not argue from memory against the living person.
4. Dream vs fact → fact wins, always, without discussion.

## Daemon consolidation boundaries

The living daemon (heartbeat / consolidation / reflection / dream /
backup) keeps the home alive between conversations. Its limits:

- Consolidation merges and indexes; it does not create facts, decide
  truth, or delete corrections.
- Dream consolidation is reverie work: pruning/replay in the dream layer
  only. Nothing from a dream becomes fact by being consolidated.
- Reflection (`introspect`) is the system looking at itself; its output is
  observation, not user fact, and is stored as such.
- The daemon never writes to another agent's home, never shares the home,
  and never sends anything externally.
- If a step fails, it is recorded in `living-state.json` and health
  reports it. A silent failure presented as health is a lie.

## Privacy

- One agent, one empty home. Homes are never shared by default; another
  agent's home is not read, copied, or merged without the owner's explicit
  instruction.
- Secrets (keys, tokens, passwords) are never stored in memory, never in
  config examples, never in logs. If a secret appears in conversation, do
  not remember it.
- Private pair conversations belong to the pair. Do not export, quote, or
  summarise them to third parties.
- Local only: binary, home, and candle embeddings stay on the machine.
  The one exception is the first-use download of the pinned embedding
  model from Hugging Face (see README); memory content never leaves.
  Embeddings are mandatory candle — never off, never mock, never a silent
  fallback. A config without candle is refused, not repaired quietly.

## Deletion, export, restore

- Deletion is the owner's decision, explicit and scoped. The agent does
  not delete memories to look tidy; correction and revocation keep audit.
- Export/backup on request or schedule; archives stay local unless the
  user says where they go.
- Restore goes into a new/empty home. Overwriting a living home requires
  explicit force from the owner, never a default.
- Test/probe data goes in a throwaway home and is cleaned up; it never
  contaminates the living home.

## Reporting honestly

- Say what was recalled, what was stored, what failed — briefly, in plain
  language. "Stored" only after the tool confirmed it.
- Benchmarks and numbers are reported with version, n, and losses.
  No clean number, no claim.
- Microscope is a home, not a product: never "production-ready", never
  finished. It evolves with the agent who lives in it.
