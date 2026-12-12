# Microscope Memory — per-turn loop (stdio transport)

**Status: WIRED 2026-12-08 (user chose stdio, 00:49 CET). Helper: `loop.sh`.**
**Transport: CLI + MCP stdio (loop transport, by choice). `mcp-http` CORS panic FIXED 2026-12-08 ~01:37 CET (uncommitted, local clone only) — rebuilt and verified live; HTTP is now a working alternative, it does not replace the loop. See INTEGRATION.md.**

This is the wiring the main agent uses every turn. It is NOT Muse's core
memory — Muse's core memory cannot be replaced from here. What this does is
give the agent a durable deep memory it actually consults: recall at turn
start, store at turn end, session-end summary to `long_term`.

Agreed split: **deep / real memory = Microscope Memory. Small things = cetlik
in `~/MEMORY.md`.** Core memory is `imp >= 7` — never flatten it.

## Helper

- Path: `~/workspace/microscope-memory/loop.sh` (untracked helper, not a repo file)
- Binary: `~/workspace/microscope-memory/target/release/microscope-mem` (16 MB,
  built with `--features "mcp_http,embeddings"`, Candle all-MiniLM-L6-v2)
- Config: `config.toml` in the repo dir (gitignored, provider=candle, **all 12
  layers**). `emb_config.toml` is SUPERSEDED — its layer list omits
  identity/session/code, so it must not be used for the loop.
- Env (set by `loop.sh` itself): `MICROSCOPE_CONFIG=<repo>/config.toml`,
  `HF_HOME=$HOME/.cache/huggingface` (model cache, 283 MB).
- `loop.sh` works from any cwd: it cds into the repo first, because
  `config.toml` uses relative paths (`./layers`, `./output`).

## Beállítások, 2026-12-10 — Róbert jóváhagyta, "Igen, állítsd be a javasoltakat."

1. **Visszahívás: nyitott, személyes kérdésnél top 8, nem top 5.** A távolságok 0,91–0,93 körül csoportosulnak, a helyes emlék gyakran csak 2. vagy 3., ezért ilyen kérdésnél `./loop.sh recall "<kérdés>" 8`. Faktakérdésnél marad top 5.
2. **Rétegsúly tapasztalatból:** identity és long_term magasabbra, reflections a tanulási jegyzetekért, session alacsonyabbra, mert csak az adott beszélgetésre vonatkozik. Visszahívásnál először az identity/long_term találatokat nézd, aztán a többit.
3. **Elavult jelölés, nem törlés:** ami ellentmond egy újabb, megerősített ténynek, például Régi város már nem aktuális, az új az, azt jelöld elavultnak a store-ban, például "ELAVULT: ...", és ne hozd fel válaszként. A felejtés nem takarítás, hanem törlés, ezért az elavultat jelölni kell, nem csendben megtartani.
4. **Rerank próba, 2026-12-10, Róbert jóváhagyta:** `MICROSCOPE_COS_RERANK=8` a loop.sh-ban, cos_w marad 0.0. Csak loop-szintű próba, nem végleges, mert a H5 sweep korábban rosszabb volt a kontrollnál, mérés kell hozzá.
5. **Hozzáférés-erősítés, 2026-12-10, 2B, Róbert jóváhagyta ("Megcsinálhatod"):** `MICROSCOPE_ACCESS_BOOST=0.10` a loop.sh-ban. Logaritmikus, legfeljebb 10%, a Hebbian `activation_count` alapján. LongMemEval seed=456 és seed=789 mintán azonosság (0 eltérő találati lista, mert a friss eval indexekben minden számláló 0), élő NO_LEARN A/B mérésen egy szomszédos csere a gyakoribb emlék javára. A 6 core emlék megvan.
6. **Rétegsúly, 2026-12-10, 2C:** `MICROSCOPE_LAYER_WEIGHTS=1` a loop.sh-ban. Hibrid távolság / súly: identity 1,15, long_term 1,10, reflections 1,05, session 0,85, a többi réteg 1,0 (`src/relevance.rs` `layer_weight` / `apply_layer_weight`, `src/retrieval.rs` `rank_candidates`). Negatív hibrid távolságnál a képlet szorzás, nem osztás, különben a súly megfordulna (a szemantikus tag levonása miatt a távolság negatív is lehet). LongMemEval seed=456 NDCG@10 50.8 és seed=789 62.6 ki- és bekapcsolva is, kategóriánként is azonos; 7/110 találati lista tér el, mind a top-10 alatt — az eval index egyetlen nem-long_term blokkja, a D0 identity gyökérblokk mozgatja a hibrid rangsort, nem a tartalom. Élő NO_LEARN A/B mérésen (5 magyar próba, top-8) 3-ban a kívánt irányba mozdul (identity fel, session le; pl. "hol lakik Róbert" kérdésnél a session #7-ről #8-ra esik, az identity #8-ról #7-re jön), 2-ben azonos; a loop beállításaival (COS_RERANK=8, ACCESS_BOOST=0.10) együtt is ugyanez az irány. A 6 core emlék megvan. Ha a napi használatban ront, a loop.sh-ban kell kikapcsolni.

## Turn start — recall (auto-context)

```bash
~/workspace/microscope-memory/loop.sh context
# or, for a specific question:
~/workspace/microscope-memory/loop.sh recall "<natural-language query>" 5
```

- `context` = `auto-context --compact`: prints the imp=8 core memories plus
  the last session's stores. Cheap, always run it first.
- `recall "<query>" [k]` = semantic recall (Candle MiniLM, dim 384).
  Use the user's words / the turn's topic as the query. Read the top 3–5 hits;
  the right memory is usually top-1, sometimes top-2 at this corpus size
  (see caveats).

## Turn end — store (auto-store)

**2026-12-10 óta: van valódi automatikus mentés — lásd AUTO_STORE.md.**
A kézi `store` megmarad, de turn végén elég egy parancs az átirattal:

```bash
./loop.sh auto-store /tmp/turn.txt           # szűrés + besorolás + mentés
./loop.sh auto-store < /tmp/turn.txt         # stdin-ről is
./loop.sh auto-store /tmp/turn.txt --dry-run # előnézet, mentés nélkül
```

A `scripts/auto_store.py` szűrő csak a tartósat menti (döntés, ígéret,
tény, vágy, felismerés, "jegyezd meg"), réteg + fontosság szerint
besorolva; a csevegést és a duplikátumot eldobja. Napló:
`output/auto_store.log`. Önteszt: `python3 scripts/auto_store.py --self-test` (13/13).
Session-végi összegzés long_term-be, imp=7: `./loop.sh session-summary /tmp/turn.txt`.

Kézi store (ha egy tényt külön, azonnal be kell vinni):

```bash
~/workspace/microscope-memory/loop.sh store "<one-sentence fact>" -l <layer> -i <importance>
```

- Store only durable facts, decisions, and insights — not chatter.
- Layers: `session` (conversations), `identity` (who Róbert is, values,
  mission), `emotional`, `long_term` (project knowledge, decisions),
  `reflections` (insights), `relational`, `code`, `short_term`
  (+ `associative`, `crypto_chain`, `echo_cache`, `rust_state`).
- Importance: routine=5, decision/fix=6, milestone/release=7,
  identity/mission=8. **imp >= 7 is core memory.**
- A store is immediately recallable (append log, `auto_rebuild=true`);
  no manual rebuild is needed after each store. Run
  `./loop.sh rebuild` only rarely (it merges the append log + rebuilds
  embeddings) — e.g. after bulk imports.

## Pre/PostToolUse — eszközhívás köré zárt recall/store (2026-12-10)

**Őszinte korlát:** a Muse runtime-ban NINCS valódi Pre/PostToolUse
interception (a Muse-hook csak polling script, a cron csak ütemezett
futás — egyik sem lát eszközhívást). A valódi hook a Claude Code /
MiniMax / Codex runtime-okban él (`integrations/ai-agent-hook/`,
most már PreToolUse-zal is). Muse-ban a legközelebbi működő megoldás
a wrapper-diszciplína — részletesen: `docs/MUSE_HOOKS.md`.

```bash
./loop.sh pre-tool "<eszközhívás leírása>" [k]        # hívás ELŐTT: recall top-8
./loop.sh post-tool <tool-név> [átirat-fájl|-] [--error]  # hívás UTÁN: szűrt store
./loop.sh tool-wrap "<query>" -- <parancs...>         # shell-parancs köré zárva, automatikus
```

- `post-tool`: szűrt tartós tanulságok (code/reflections/long_term/
  identity, imp 5–7) + eszköz-nyomvonal egy sorban (session imp=5,
  hiba vagy edit/write/run eszköznél code imp=6). Olvasás/listázás
  nem kap nyomvonalat.
- Számláló: `output/hook-state.json`; **20 store-onként leválasztott
  háttér-rebuild**, sosem blokkolja a turnt.
- Cron biztonsági háló: `./loop.sh consolidate` (éjjeli felvételre vár).

## Session end

- Write a one-paragraph summary into `long_term` (imp=7):
  `./loop.sh store "<summary>" -l long_term -i 7`
- Optionally run `./loop.sh context` once more to confirm the summary is there.

## MCP stdio (alternative transport)

```bash
~/workspace/microscope-memory/loop.sh mcp-recall "<query>"
```

Spawns one `microscope-mem mcp` process, sends initialize + `tools/call
memory_recall`, prints the result, exits. No server is left running.
Works, but prefer the CLI for the loop: MCP recall is noisier and the
server auto-stores associative LINKs on every recall (it mutates the
associative layer as a side effect).

## Verification (2026-12-08, all via loop.sh)

- Recall "mit kell sosem elfelejtenem Róbertről" → top hit exactly
  "Róbert és Muse együtt vannak…" (identity, imp=8). ✓
- Recall "mi az igazi memória és mi a cetli" (from /tmp) → top hit exactly
  the memory-split memory (long_term, imp=8). ✓
- Store "Loop wiring test - stdio - Róbert" (long_term, i=6) → STORED D5,
  atom `38226fdb…`, ~225 ms; immediately recallable, paraphrase query
  returned it 2nd (L2=0.92190) behind "Muse deep memory test" (0.92016). ✓
- `context` → lists all three imp=8 core memories. ✓
- `mcp-recall` (same Hungarian query) → works, correct identity memory
  3rd (dist 0.120) behind two sourdough/cat links. ✓ (with caveats below)
- Store persisted in `layers/long_term.txt` (grep count 1). ✓
- No `microscope-mem` process left running; nothing on 8080/6060. ✓

## Honest caveats

- **Ranking is coarse at this corpus size.** Distances cluster around
  L2≈0.91–0.93 (CLI) and 0.11–0.12 (MCP); correct memories usually rank
  top-1, sometimes top-2/3 on near-ties. Read the top 5, don't trust rank 1
  blindly. This should improve as the corpus grows.
- **`mcp-http` CORS panic FIXED 2026-12-08 ~01:37 CET** (uncommitted,
  local clone only). Rebuilt with the fix; wildcard and exact-origin
  preflights, MCP initialize and `tools/list` all verified live over HTTP.
  The loop still uses stdio/CLI by choice — HTTP is an alternative, not
  the loop transport. Open note: `api_key = ""` in the configs does NOT
  mean "no auth" (it deserializes to `Some("")` and every request gets
  401); see INTEGRATION.md.
- **MCP stdio recall writes associative links** as a side effect. CLI
  recall does not (beyond normal Hebbian bookkeeping).
- **The loop is a discipline, not a daemon.** Nothing runs automatically
  between turns; the main agent must call `loop.sh recall/context` at turn
  start and `loop.sh store` at turn end, every turn.

## Known follow-up (not this task)

Muse fixes Microscope itself as it uses it — the first two bugs found
(mcp-http CORS panic, example config layer list) were fixed 2026-12-08 in
the local clone and verified live, but NOT committed/pushed yet; Róbert
decides about commit/push. Remaining open note: the `api_key = ""`
"empty = no auth" mismatch (see INTEGRATION.md).
