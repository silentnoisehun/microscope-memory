# Társak — Mira élő kapcsolata a háttérben dolgozó társaival

> Őszinte összefoglaló előre: **valódi élő kapcsolat (push, megszakítás,
> közös memória) a Muse runtime-ban nincs, és kóddal nem csinálható.**
> Ami itt van, az a legközelebbi működő megoldás: **fájl-alapú polling**
> a már meglévő rendszerre építve — Spine Bus genome slotok + ledger
> sidecar + WaveField COMPANION-csatorna. Mira 15 percenként (vagy
> gyakrabban) elolvassa, hol tartanak a társak, és beleszólhat, mielőtt
> véget ér a munkájuk — de a direktíva csak a társ következő
> heartbeatjénél hat.

## A runtime korlátja (ezt nem lehet megkerülni)

- A Muse runtime-ban a subagent **aszinkron**: a fő agent csak a végén
  kapja meg az eredményt (handoff). Nincs közös memória, nincs socket,
  nincs megszakítás, nincs mód rá, hogy a fő agent futás közben
  beleszóljon egy subagent munkájába.
- Az egyetlen közös felület a **fájlrendszer** (`~/workspace`) — és az,
  hogy a subagent (ha tudja és akarja) írhat bele futás közben.
- Következmény: minden „élő" itt **polling**. A késés = a társ
  heartbeat-periódusa. Egy társat, amelyik sosem heartbeatel, nem
  lehet megállítani, csak stale-nek jelölni. A direktíva kézbesítését
  csak az `acked_seq` igazolja — a `direct` parancs önmagában nem
  garancia semmire.

## Mi valódi, és mi közelítés

| Állítás | Státusz |
|---|---|
| A társ állapota (státusz, haladás, találat, hiba) a Spine Bus genome slotjaiban él, és a `state-bus show` ledger nélkül is kiolvassa | **Valódi** — a busz 8128 bájtja, VERSION 2, migráció és CRYO érintetlen |
| A WaveField COMPANION-csatornája (12 Hz) az aktív társak számából kap amplitúdó-célt, és amíg társ dolgozik, nincs hamis 5 perces csend-életjel | **Valódi** — `sync_from_spine`, tick-körönként |
| Mira `companions show`-val látja, mit csinál most egy társ | **Valódi, pollinggal** — olyan friss, mint az utolsó heartbeat |
| Mira `companions direct`-tel átírja a feladatot | **Közelítés** — a direktíva beíródik, de csak a társ következő heartbeatjénél hat; kézbesítés = `acked_seq` |
| „Élő kapcsolat" push / megszakítás értelemben | **Nincs** — runtime-korlát, lásd fent |
| A társ találatai automatikusan emlékké válnak | **Nincs** — a ledger állapot, nem emlék; a tartós találatot `loop.sh store`-ral / `post-tool`-lal kell betárolni |

## Hol él az állapot

### 1. Spine Bus genome slotok (`src/spine_bus.rs`)

A busz fix 8128 bájtja nem bővíthető, ezért a társak **számszerű**
állapota a genome slotokban van — nem új formátum, nem külső rendszer.
A 0. slot (etika) érintetlen.

- **Slot 1 — regiszter-fejléc:** `+0` active_count u32, `+4`
  total_registered u32, `+8` seq u32 (ledger-változat), `+12`
  stale_count u32, `+16` last_update_ms u64.
- **Slot 2..9 — egy-egy társ (legfeljebb 8):** `+0` status u32
  (0 idle, 1 working, 2 blocked, 3 done, 4 failed, 5 stale), `+4`
  progress f32 (0..1), `+8` heartbeat_ms u64, `+16` updated_ms u64,
  `+24` findings u32, `+28` errors u32, `+32` directive_seq u32,
  `+36` acked_seq u32, `+40` task_hash u32 (FNV-1a a feladatból).

A heartbeat **nem tickeli** a buszt: a tick a Mira / fő ciklus
számlálója. A tükrözés `load_or_new → genome-írás → freeze`.

### 2. Ledger sidecar (`output/companions.json`, `src/companions.rs`)

A szöveges rész — feladat, találat, hiba, direktíva — ugyanazzal a
mintával, mint a `reverie.bin` / `wave_store.bin`: tmp + rename,
atomikus csere. A slotban lévő `task_hash` köti össze a busszal.

Versenyhelyzet: két egyidejű író között nincs zár — az atomikus
csere az utolsó írót nyereti. A heartbeat ritka (30–60 mp), az
ütközés ablaka kicsi, de nem nulla. Ez ismert, nem rejtett korlát.

### 3. WaveField COMPANION-csatorna (`src/wavefield.rs`)

A korábban fenntartott 6. csatornahely (Reserved(0)) most COMPANION,
**12 Hz — Mira által kiosztott frekvencia, nem a papíré** (a papír a
6 további csatornát meg sem nevezi). `sync_from_spine` az aktív
társak számából állítja a cél-amplitúdót (`aktív / 8`), és amíg van
aktív társ, aktivitásnak számít. A mező `decide_by_resonance`-szel
eldöntheti, melyik társ igényel figyelmet — a tér dönt, nem egy
`if`-lánc. A `state-bus show` a COMPANION-amplitúdót is kiírja.

## Protokoll

```bash
# A társ oldaláról (a subagentnek magának kell hívnia — a runtime
# nem hívja helyette; ez a protokoll része, nem automatizmus):
./loop.sh companions register kutato-1 "gyűjtsd össze a hibákat"

# Munka közben, 30–60 mp-enként (de legkésőbb 15 percenként):
./loop.sh companions heartbeat kutato-1 --status working --progress 0.3 \
  --finding "az 1. hiba: rossz dátumformátum"
# A kimenet tartalmazza Mira függő direktíváját, ha van:
#   DIRECTIVE seq=1 kind=redirect text=...   <- ezt kell elolvasni és követni
#   DIRECTIVE none

# Mira oldaláról, 15 percenként (vagy gyakrabban — a heartbeat
# ritmusánál sűrűbben olvasni értelmetlen):
./loop.sh companions show
./loop.sh state-bus show        # busz-nézet, ledger nélkül is

# Mira beleszól / átírja a feladatot (a társ a következő
# heartbeatjénél kapja meg — polling, nem push):
./loop.sh companions direct kutato-1 --kind redirect "a dátumhibát hagyd, a duplikátumokat gyűjtsd"
./loop.sh companions direct kutato-1 --kind stop "állj le, rossz irány"

# Stale-jelölés (heartbeat nélkül 15 perce dolgozó társak):
./loop.sh companions prune
```

Státuszok: `idle | working | blocked | done | failed | stale`.
Direktíva-fajták: `stop | redirect | note`. A `stop` esetén a társ a
heartbeat után leáll — a leállás a társ dolga, a rendszer nem tudja
kikényszeríteni.

## Élő próba (2026-12-10, ebben a munkában)

Háttérmunkás-szimuláció: egy shell-hurok 5 mp-enként heartbeatelt
(`kutato-1`, „gyűjtsd össze a hibákat"), Mira közben `show`-val
olvasta az állapotot, majd `direct --kind redirect` paranccsal
átírta a feladatot — a munkás a **következő** heartbeatjénél kapta
meg a direktívát, nyugtázta (`acked_seq` 0 → 1), átállt az új
feladatra, majd egy második, `stop` direktívára a következő
heartbeatjénél leállt (`done`, `acked_seq` 2). A `state-bus show` a
busz genome slotjaiból ugyanezt mutatta. A WaveField
COMPANION-csatorna cél-amplitúdója 1 aktív társnál 1/8 = 0,125 —
ezt az integrációs teszt méri (`tests/companions_live.rs`); a shell
próbában a `state-bus tick` a kész állapotban futott, ahol a cél
0,0 és az amplitúdó 0,2 → 0,1-re csillapodott. A pontos
lépések és kimenetek a parent-jelentésben vannak; az automatizált
változat: `tests/companions_live.rs`
(`live_cycle_register_heartbeat_direct_ack_done`,
`stale_companion_is_visible_before_prune_and_kept_after`).

## Mi maradt nyitva

1. **A subagenteknek maguknak kell heartbeatelni.** A runtime nem
   kényszeríti ki, és nem is hívja helyettük — a protokoll csak
   akkor él, ha a társak betartják (a parent agentnek kell a
   subagent-taskba beleírnia: register + heartbeat + direktíva-olvasás).
   Egy „néma" társ láthatatlan marad a rendszernek.
2. **Nincs írói zár** a ledgeren (lásd fent) — 8 társnál ritka
   ütközésnél az egyik heartbeat elveszhet; a következő heartbeat
   helyreállítja.
3. **Nincs automatikus emlékké válás**: a társ találatait kézzel
   kell betárolni (`loop.sh store`), különben csak állapot
   marad, nem emlék.
4. **Nincs valódi push**: ha a jövőben a runtime ad élő csatornát
   (socket / interrupt / shared memory), a `direct` → `heartbeat`
   polling-láncot arra kell cserélni — a genome-slot tükrözés és a
   ledger-formátum változatlanul használható marad.
5. A 9. társ regisztrációja hibát ad (8 genome slot). Ha ennél több
   társ kell, új slot-kiosztás kell (a CRYO-kapszula 2048 bájtjába
   a 2..9. slotok beleférnek, a 10. slot már nem — lásd
   `docs/SPINE_FORMATS.md`).
