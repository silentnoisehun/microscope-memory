# Pre/PostToolUse bekötés — mi valódi hook, mi közelítés

Dátum: 2026-12-10. Semmi commit, semmi push — a változások a helyi
munkapéldányban vannak.

## A kérdés

Máté kérdése: be kell kötni a PreToolUse-t és a PostToolUse-t is, mert
akkor Mirának nem kellene folyton kézzel csinálnia a recall/store-t,
és így veszti a fókuszt.

## Őszinte válasz, röviden

**A Muse runtime-ban nincs valódi Pre/PostToolUse hook.** A Muse
dokumentációja (`~/docs/chat/scheduling-and-watching.md`) csak két
háttér-mechanizmust ismer:

- **Cron** — ütemezetten futó agent-feladat (pl. éjjeli konszolidáció).
- **Hook** — könnyű polling script (`~/hooks/scripts/`), ami egy
  feltétel teljesülésekor ébreszt egy agentet.

Egyik sem lát eszközhívást, egyik sem tud egy tool-call elé vagy mögé
beékelődni. Nincs olyan Muse-beállítás, ahová PreToolUse/PostToolUse
parancsot lehetne regisztrálni — a `~/.claude/settings.json`-szerű
hook-felület a Muse-ban nem létezik. Ezért **itt a teljes
automatizálás nem megcsinálható**: ami megcsinálható, az a legközelebbi
működő megoldás, lásd lent. Ez nem papír-hook, hanem tényleg fut —
de a diszciplína része az agenten marad.

## 1. VALÓDI hook — Claude Code / MiniMax / Codex / Goose runtime-ok

Ezekben a runtime-okban a Pre/PostToolUse interception létezik, és
a repo `integrations/ai-agent-hook/` rétege pont erre épül.
Itt a bekötés **valódi**, nem közelítés.

| Esemény | Fájl | Működés |
|---|---|---|
| SessionStart | `hooks.json` + `microscope-hook.js session-start` | auto-context injektálás (core imp≥7) |
| UserPromptSubmit | `hooks.json` + `microscope-hook.js prompt` | teljes kérdés recall, top-4, NO_LEARN |
| **PreToolUse** | `hooks.json` + `microscope-hook.js pre-tool` | **ÚJ 2026-12-10**: recall az eszköz nevéből + argumentumaiból, top-4, NO_LEARN, csak olvas |
| PostToolUse | `hooks.json` + `microscope-hook.js tool-result` | automatikus store: session imp=5, edit/write/run vagy hiba esetén code imp=6; olvasó/listázó eszköz kimarad |
| Stop | `hooks.json` + `microscope-hook.js stop` | csak naplózás |
| Rebuild | `microscope-hook.js rebuild` | 20 sikeres store-onként leválasztott háttér-rebuild, sosem blokkolja a turnt |

A PreToolUse eddig hiányzott a `hooks.json`-ből (csak SessionStart,
UserPromptSubmit, PostToolUse, Stop volt benne) — 2026-12-10-én
bekerült, a `microscope-hook.js`-be pedig az `onPreToolUse` kezelő
és a `pre-tool` / `pretooluse` dispatch. A recall ugyanazt a
szűrést használja, mint a prompt-hook: csak D3 teljes blokkok és
`/new` pending rekordok kerülnek be, a D0–D2 származtatott
összefoglalók (elavult tényt tartalmazhatnak) nem. Minden kezelő
fail-silent: hibánál 0-val tér vissza, sosem töri el az agent turnt.

Teszt: `node --test integrations/ai-agent-hook/test/hook.test.mjs`
(fake CLI-s wiring-teszt + `MICROSCOPE_TEST_BIN`-nel valódi bináris).

## 2. KÖZELÍTÉS — Muse runtime: `loop.sh` wrapper

Mivel a Muse nem tud interceptiont, a `loop.sh` három új parancsot
kapott. Ezek **tényleg futnak** (lásd az élő próbát lent), de az
agentnek kell őket hívnia — a wrapper nem tudja magától elkapni
Mira eszközhívásait.

```bash
./loop.sh pre-tool "<eszközhívás leírása / query>" [k]   # default k=8
./loop.sh post-tool <tool-név> [átirat-fájl|-] [--error] [--dry-run]
./loop.sh tool-wrap "<query>" -- <parancs...>
```

### `pre-tool` — eszközhívás előtti recall

- `recall "<query>" 8` + Spine-busz tick (`--recall`).
- Csak olvas: a CLI recall nem ír asszociatív linket (az MCP
  recallal ellentétben).
- Kimenet: `[MICROSCOPE PRE-TOOL]` fejléc + top-8 találat.

### `post-tool` — eszközhívás utáni automatikus store

Két rétegben, a `hooks.json` PostToolUse ágának tükörképeként:

1. **Szűrt tartós tanulságok** az átiratból (`scripts/auto_store.py`
   filter, determinisztikus szabály-szűrő, nem LLM): döntés, ígéret,
   tény, felismerés, kód-tanulság kerül be — csevegés és duplikátum
   nem. Besorolás: code imp=6 / reflections imp=6 / long_term imp=6 /
   identity imp=7 (a szűrő `classify` logikája szerint).
2. **Eszköz-nyomvonal egy sorban** (`Tool <név>: SUCCESS/FAILED.`):
   session imp=5, hibánál vagy edit/write/run eszköznél code imp=6.
   Olvasó/listázó eszköz (read/list/status/recall/context/pre-tool)
   nem kap nyomvonalat — a zaj nem kerül be.

- Számláló: `output/hook-state.json` (`store_count`, `last_store`).
- **20 store-onként leválasztott háttér-rebuild**
  (`nohup microscope-mem rebuild`, `disown`) — ugyanaz a minta,
  mint a `microscope-hook.js` detached rebuild workere. A rebuild
  sosem blokkolja a turnt; a napló az `output/auto_store.log`-ban van.

### `tool-wrap` — az egyetlen tényleg automatikus forma Muse-ban

```bash
./loop.sh tool-wrap "microscope hook próba" -- cargo test --lib
```

Egy shell-parancs köré zárja a pre-tool recallt és a post-tool
store-t. Ami a wrappen átmegy, annál nem kell kézzel recall/store.
A parancs kilépési kódja a wrapper kilépési kódja. A store-ba csak
az kerül, amit a szűrő tartósnak talál — a puszta parancskimenet
nem emlék, a tanulság igen. (Ez a korlát őszinte: a wrapper nem
tudja, mi volt a parancs *értelme*, csak a szövegét látja.)

### Cron biztonsági háló (már megvolt, nem kell hozzá új kód)

- `./loop.sh consolidate [--dry-run]` — a `layers/session.txt`
  tartós bejegyzéseit felviszi a tartós rétegekbe. Ez az egyetlen
  ág, ami emberi hívás nélkül is futhat cronból.
- Javasolt cron (még NINCS felvéve — jóváhagyás kell hozzá):
  éjjeli `consolidate` + heti `rebuild`. A pontos parancs:
  `cd ~/workspace/microscope-memory && ./loop.sh consolidate`.

## 3. Mit kell Mirának kézzel csinálnia ezután is

- Minden **nem shell** eszközhívás előtt: `./loop.sh pre-tool "<miről szól a hívás>"`.
- Minden eszközhívás után: `./loop.sh post-tool <tool-név> <átirat>`.
- Shell-parancsoknál ehelyett: `./loop.sh tool-wrap "<query>" -- <parancs>`.
- Turn elején továbbra is `context` / `recall`, turn végén
  `auto-store` / `session-summary` — a pre/post-tool a turnön
  *belüli* eszközhívásokat fedi, nem váltja ki a turn-szintű loopot.

Ez a maradék kézi rész nem szüntethető meg a Muse runtime-ban —
nincs interception-pont, amire rá lehetne akasztani. Ha a Muse
később kap Pre/PostToolUse felületet, a `microscope-hook.js`
`pre-tool` / `tool-result` módjai készen állnak: ugyanaz a
parancs kell majd oda is.

## Élő próba (2026-12-10, 22:19–23:3x CET) — eredmény

Egyedi marker: `kekvillam-hookproba-20261210` (előtte sehol nem
szerepelt a rétegekben).

1. **Pre-tool baseline** `./loop.sh pre-tool "kekvillam-hookproba
   PreToolUse" 8` → top-8 valós szemantikus recall (L2 0,914–0,936),
   marker nincs benne. Első hívás 796 ms (modell-betöltés), utána
   ~200 ms.
2. **Tool-wrap** `./loop.sh tool-wrap "kekvillam-hookproba PreToolUse"
   -- printf 'MIRA: Megtanultam, hogy a kekvillam-hookproba-20261210
   PreToolUse bekötés ...'` → előtte pre-tool recall, utána
   post-tool: `2 mentve, 1 eldobva (szűrés), 0 sikertelen`.
3. **Azonnali recall top-8** `./loop.sh recall "kekvillam-hookproba" 8`
   → a marker-tanulság **#1** (D3, L2=0,91429, `[reflections/new]`),
   183 ms alatt. A store azonnal visszajön.
4. **Réteg-ellenőrzés**: `layers/reflections.txt`-ben a marker 1×
   (`grep -c` = 1); a naplóban `POST-TOOL [reflections i=6]` +
   `POST-TOOL-TRACE [session i=5] Tool printf: SUCCESS.`
5. **Számláló**: `output/hook-state.json` → `store_count: 2`,
   `last_store: 2026-12-10T22:24:50`.
6. **Valódi hook.js pre-tool valódi binárissal**: Claude-stílusú
   JSON payload (`write_file` + `kekvillam-hookproba`) →
   `node microscope-hook.js pre-tool` a release binárissal a
   marker-tanulságot **#1** jelöltként injektálta (top-4).
7. **Duplikátum-szűrés**: `post-tool --dry-run` ugyanarra az
   átiratra → a tanulság `duplikátum — már a rétegekben van`,
   nem mentődik újra.
8. **Tesztek a próba után**: `cargo test` (lib: 612 passed;
   egyetlen hiba a `hungarian_embedding_benchmark`, lásd lent),
   node hook-teszt 5/6 pass + 1 skip (`MICROSCOPE_TEST_BIN`-nel
   6/6 pass, valódi CLI-vel is), záró recall top-8: marker
   továbbra is #1.

## A próba közben talált két hiba (javítva, nem a hook része)

1. **A release bináris `embeddings` feature nélkül volt buildelve.**
   A `target/release/microscope-mem` (~10 MB) recallra és store-ra is
   azt mondta: `provider = "candle" requires the 'embeddings' feature,
   but the binary was built without it`. A LOOP.md szerinti bináris
   16 MB, `--features "mcp_http,embeddings"` build — a lemezen lévő
   nem az volt (valaki/vagy egy korábbi kör feature nélkül
   újrabuildelte). Javítás: `cargo build --release --features
   "mcp_http,embeddings"` — ezután működik a recall/store. A debug
   bináris (81 MB) végig rendben volt, a `cargo test` is azt használja.
2. **f-string backslash-hiba a `loop.sh` JSON-kinyerésében.**
   Az auto-store / post-tool / consolidate ágakban a
   `python3 -c '... f"{c[\"text\"]} ..."'` Python <3.12 alatt
   `SyntaxError: unexpected character after line continuation
   character` — a backslash az f-string kifejezésben tiltott, ezért
   a jelöltek sosem jutottak el a store-ig (a szűrő JSON-ja jó volt,
   a kinyerés halt el). Javítás mindhárom helyen: sima
   konkatenáció `c["text"]+"\t"+...` — ezután a próba-átiratból a
   tanulság `reflections imp=6`-ként kinyerhető, a zaj-mondat
   eldobva. Ez a hiba a turn-végi auto-store ágat is érintette,
   nem csak a post-toolt.

## Nyitva maradt

- Cron felvétele (`consolidate` éjjeli) — jóváhagyásra vár, nincs
  felvéve.
- A Muse runtime Pre/PostToolUse felületének hiánya — nem a
  repóban javítható; ha lesz ilyen, a hook.js módok készen állnak.
- `tool-wrap` csak shell-parancsokat fed; a Muse natív
  eszközhívásai (read/write/exec a Muse-on belül) továbbra is
  kézi pre/post-tool hívást igényelnek.
- A 20-as rebuild-küszöb élesben még nem érte el a 20-at
  (számláló `output/hook-state.json`-ben) — a leválasztott
  rebuild-indítás logikája megvan, éles 20-as átlépés még nem
  történt.
