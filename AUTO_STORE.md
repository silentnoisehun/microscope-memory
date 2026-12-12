# Microscope Memory — automatikus mentés (AUTO-STORE)

**Állapot: BEÉPÍTVE 2026-12-10, élő próbával igazolva. Semmi commit, semmi push.**

Máté kérdése: *nem lehet beállítani, hogy automatikusan mentsen?*
Válasz: igen — de őszintén: a turnök között ezen a gépen semmi nem fut
magától. Ami automatikus lett: a **szűrés + besorolás + mentés**.
A fő agentnek turnönként **egyszer** kell bedobnia az átiratot egy
paranccsal; tényenként már nem kell kézzel `store`-t írnia.

## Hogyan működik

```
turn vége → ./loop.sh auto-store <átirat>     # 1 parancs
              └─ scripts/auto_store.py filter  # determinisztikus szűrő
                   ├─ pontozza a mondatokat (döntés/ígéret/tény/vágy/
                   │   felismerés/"jegyezd meg" = tartós; köszönés,
                   │   "ok", puszta kérdés, csevegés = eldobva)
                   ├─ besorolja: réteg + fontosság
                   │   identity (Máté tényei, i=7–8) · long_term (döntés/
                   │   ígéret/tény, i=6–7) · reflections (felismerés, i=6)
                   │   code (kód-tanulság, i=6) · emotional (érzelem, i=5)
                   ├─ duplikátum-szűrés: ami már a layers/*.txt-ben van
                   │   (6-szavas átfedés), nem menti újra
                   └─ a loop.sh minden jelöltre meghívja a bináris
                       `store`-ját → azonnal recallálható
              └─ napló: output/auto_store.log

session vége → ./loop.sh session-summary <átirat>
              a legmagasabb pontszámú tartós mondatokból egy bekezdés,
              long_term-be, imp=7-tel (ez a LOOP.md-beli session-végi
              összegzés automatizált változata).

éjjel (cron) → ./loop.sh consolidate
              a layers/session.txt tartós bejegyzéseit felviszi a
              tartós rétegekbe, ha még nincsenek ott. Ez az egyetlen ág,
              ami emberi hívás nélkül is futhat.
```

## Használat (a fő agentnek)

Turn végén, az átiratot fájlba írva vagy stdin-en:

```bash
# átirat fájlból (MÁTÉ: / MIRA: sorok, vagy sima szöveg)
./loop.sh auto-store /tmp/turn.txt
# stdin-ről
./loop.sh auto-store < /tmp/turn.txt
# előnézet mentés nélkül
./loop.sh auto-store /tmp/turn.txt --dry-run
# session-végi összegzés long_term-be (i=7)
./loop.sh session-summary /tmp/turn.txt
```

## Éjjeli konszolidáció (cron)

```bash
# napi 02:30 — a session réteg tartós bejegyzéseinek felvitele
./loop.sh consolidate
```

Cron-bejegyzés (a fő agentnél, `crontab -e`):

```
30 2 * * * cd ~/workspace/microscope-memory && ./loop.sh consolidate >> output/auto_store.log 2>&1
```

## Mi számít tartósnak — és mi nem

| Mentendő | Példa |
|---|---|
| döntés | "Eldöntöttem, hogy a Microscope automatikusan mentsen." |
| ígéret / vállalás | "Megígérem, hogy holnap megcsinálom a panelt." |
| tény / identitás | "Kisvárosban lakom, folyó mellett, Annával." |
| vágy / cél | "Szeretnék egy olyan memóriát, ami tényleg emlékszik rám." |
| felismerés | "Rájöttem, hogy a távolságok 0,91 körül csoportosulnak." |
| explicit kérés | "Jegyezd meg: a Microscope a valódi memória." |

| Eldobva | Példa |
|---|---|
| köszönés / nyugtázás | "Szia!", "Ok, rendben, köszi." |
| puszta kérdés | "Máté, mit gondolsz erről?" |
| rövid csevegés | "Aha, értem." |
| duplikátum | ami már a rétegekben van |

A szűrő determinisztikus szabályrendszer (stdlib Python, nem LLM):
`scripts/auto_store.py --self-test` — 13/13 eset (2026-12-10).

## Élő próba (2026-12-10, 22:04 CET, újraépített embeddinges bináris)

1. próba-átirat (7 sor: köszönés + döntés + ígéret + nyugtázás):
   `./loop.sh auto-store` → **2 mentve, 5 eldobva, 0 sikertelen**.
   Recall top-8, "Máté eldöntötte automatikus mentés Microscope turn végén"
   → a mentett döntés **TOP-1** (D3, L2=0.91429); az ígéretre feltett
   parafrázis-kérdés is **TOP-1** (D4, L2=0.91429).
2. próba-átirat (VIN-döntés + PartsLink-ígéret + felismerés):
   `./loop.sh auto-store` → **3 mentve, 4 eldobva, 0 sikertelen**
   (döntés és ígéret → long_term i=6; felismerés → reflections).
   `./loop.sh session-summary` → **STORED D3 long_term i=7** (a 3 tartós
   mondat egy bekezdésben). Recall top-8 mindkét kérdésre **TOP-1**
   (L2=0.91429).
3. `python3 scripts/auto_store.py --self-test` → **13/13 OK**.
4. `cargo test --release --features "mcp_http,embeddings" --no-fail-fast`
   → **763 passed, 0 failed** (29 suite, lib 619 — benne a
   `spine_bus` tesztek is, köztük az átnevezett
   `dream_confidence_from_cycle` és a `record_recall` tesztek).
   2 benchmark suite futása szakadt meg környezet-hiba miatt, nem
   kód-hiba: `hungarian_embedding_benchmark` (nincs `python` bináris,
   csak `python3` — az INTEGRATION.md-ben is dokumentált, régi hiba) és
   `long_horizon_benchmark` (a `paraphrase-multilingual-MiniLM-L12-v2`
   modellt le akarná tölteni a Hugging Face-ről, de a hálózat itt
   blokkolva van). Mindkettő független a mostani változtatásoktól.

Két szűrő-hiba, amit az élő próba talált és javítottam (a próba előtt
a döntés `code`-ba, az ígéret `identity`-be került — az utóbbi a
"megígérem" szóban lévő "rem" részszó-egyezés miatt):
- a döntés/ígéret besorolása megelőzi a code-réteget;
- a szólisták szó eleji egyezéssel dolgoznak (`\b` + tő), így a
  "rajottem" illeszkedik "rajott"-ra, de a "megigerem" nem "rem"-re.

## Mi kellett a javításhoz — a candle/embedding hiba

2026-12-10 este a `target/release/microscope-mem` **embedding nélkül**
volt buildelve (9,9 MB, 2026-12-10 21:50): a `store` és a `recall` is
ezzel hibázott:

```
ERROR: embedding provider 'candle' requires a feature not compiled into this binary
```

A config (`config.toml`) `provider = "candle"`-t vár, a binárisban viszont
nem volt benne a `embeddings` feature. Javítás: újrabuild embeddings-szel:

```bash
export PATH="$HOME/.cargo/bin:$PATH"
CARGO_BUILD_JOBS=2 cargo build --release --features "mcp_http,embeddings"
```

Közben két, a nem-commitolt working tree-ben lévő fordítási hiba is
előjött — ezeket minimálisan javítottam (szemantika változatlan,
semmi commit):

1. `src/spine_bus.rs`: `dream_confidence` duplán definiálva (metódus
   `(&self)` + társfüggvény `(u32, u32)`) — a társfüggvény új neve
   `dream_confidence_from_cycle`, a 4 hívóhely
   (`src/bridge.rs`, `src/mcp.rs`, `src/main.rs`, tesztek) átnevezve.
2. `src/spine_bus.rs` + `src/mcp.rs`: a `RecallOutcome` structból
   hiányzott a `max_depth` mező, amit két recall-jegyző hely
   (`src/mcp.rs`, `src/mcp_http.rs`) már használt — a mező
   (`Option<u32>`) bekerült a structba, az `mcp.rs`-beli literál
   kitölti a mutatott találatok legmélyebb mélységével.

Újrabuild után a bináris ~16 MB, és a `store`/`recall` candle-lel működik.

## Nyitva

- A turn-végi `auto-store` hívást a fő agent loopjába kell beépíteni
  (turnönként egy parancs + átirat) — a turnök között nincs daemon,
  ez a hívás nem váltható ki innen.
- A szűrő szabály-alapú: finomhangolása a napi használat során, a
  `output/auto_store.log` eldobott tételei alapján történhet
  (hamis pozitív / hamis negatív arány).
- A `consolidate` cron-bejegyzést a fő agentnek kell felvennie
  (fent a sor) — ez a subagent nem vett fel ütemezett feladatot.
