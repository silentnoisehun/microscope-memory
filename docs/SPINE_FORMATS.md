# Spine-formátumok — valóság vs. papír

> Dátum: 2026-12-10. A kódot **nem** írtuk át a papírra. Ez a dokumentum
> azt rögzíti, mi a valós formátum, mi a papír formátuma, és mi a kettő
> közötti migrációs út. A papír (`CRYO_THAW_WHITEPAPER.md`) a repóban
> nem található meg; az alábbi papír-specifikáció a feladatleírásból
> rekonstruált.

## 1. A három formátum

|  | Papír Spine / CRYO-kapszula | Valós állapot-busz | Valós stream-Spine |
|---|---|---|---|
| Hol | papír (nincs a repóban) | `src/spine_bus.rs`, `state_bus.bin` | `src/spine.rs`, `spine.bin` |
| Méret | **2176 B** = 128 B fejléc + 2048 B Spine | **8128 B**, fejléc nélkül, nyers puffer | `Slot::WalStart + 8` lap × **16 KiB** |
| Magic | `CRYO` (0x4352594F) | `RONGYASS` (u64 LE) | `0x4D31_4353_5031_4E45` |
| Verzió | version mező | VERSION = 1 (a puffer 8. bájtján) | superblock |
| Meta | session_id, timestamp, spine_size = 2048, 64 B note | tick, timestamp_ms a pufferben (12., 20. bájt) | laponkénti fejléc, seqlock |
| Ellenőrzés | CRC32 (IEEE 802.3) | csak hossz (8128) + MAGIC + VERSION | seqlock + `spine.publish` flock-zár |
| Freeze / thaw | papír szerint 1,3 ms / 6,3 ms | mért értékek: lásd 4. pont | n/a (mmap, nem kapszula) |
| Lock-free? | — | egy folyamaton belüli puffer | **nem lock-free**: `spine.publish` flock + mapping mutex |

A papír 2048 B / 48 slot Spine-ja és a kód 8128 B busza **nem
ugyanaz a formátum**: más méret, más magic, más mezők, más ellenőrzés.
A két Spine a kódban is külön él, és nem keveredik:

- `SpineBus` (`src/spine_bus.rs`, 849 sor): a rendszer pillanatnyi
  állapota (tension, focus, genome slotok, számlálók). Soha nem olvas
  és nem ír memória-blokkot. A `loop.sh` minden recall / store /
  context végén `state-bus tick`-et hív rá.
- `Spine` (`src/spine.rs`, 2723 sor): a stream réteg-fejléceinek
  megosztott mmap-fájlja, 16 KiB-os lapok, rétegenként fejléc-oldal,
  seqlock a félbeírt lap ellen, `spine.publish` flock-zárral a
  folyamatok közötti publikáláshoz. Nem lock-free — a dokumentációja
  ezt expliciten kimondja (`src/spine.rs` fejléc).

## 2. A papír-kapszula — ennek a repónak az olvasata

A papír a mezőket megnevezi, az **offszeteket nem**. Az alábbi
elrendezés a `src/cryo.rs` rögzített olvasata (little-endian):

```text
  0..4    magic        b"CRYO" (0x4352594F big-endian olvasatban)
  4..8    version      u32 = 1
  8..16   session_id   u64
 16..24   timestamp_ms u64, ms since epoch
 24..28   spine_size   u32 = 2048
 28..32   crc32        u32, CRC32/IEEE 802.3 a 2048 B payloadon
 32..96   note         [u8; 64], UTF-8, NUL-parnazott
 96..128  reserved     0
128..2176 payload      2048 B "papir-Spine"
```

Ha a papír egy későbbi változata más offszeteket ad meg, a `cryo.rs`
konstansait kell hozzáigazítani — a CRC-ellenőrzés és a konverzió
logikája változatlan marad.

## 3. Migrációs út (dokumentált, veszteséges)

A 2048 B kapszula nem tudja hordozni a 8128 B buszt. Az irány:

- **Busz → kapszula** (`CryoCapsule::from_bus`, CLI:
  `state-bus cryo-export --out kapszula.cryo [--note "..."]`):
  a payload a busz **első 2048 bájtja** (nevesített mezők + genome
  slotok 0..27). A busz 2048..8128 tartománya (genome slotok 28..122)
  **elvész**. CRC32 a payloadon.
- **Kapszula → busz** (`CryoCapsule::to_bus`, CLI:
  `state-bus cryo-import --capsule kapszula.cryo [--out state_bus.bin]`):
  friss alap-busz, a payload visszakerül az első 2048 bájtba. Csak
  akkor sikerül, ha a payload egy valós busz eleje (`RONGYASS` +
  VERSION 1) — máskülönben hiba, nincs találgatás. A 2048..8128
  tartomány alapértékeket kap (confidence 0.5, coherence 1.0,
  genome_ethics 1.0, …).

Szabályok, amiket a kód betart:

1. Hibás kapszula (rossz hossz / magic / verzió / spine_size / CRC)
   → hiba, soha nem csendes javítás.
2. Idegen papír-Spine (nem `RONGYASS`-szal kezdődik) nem válhat
   busszá → `CryoError::NotABusPayload`.
3. A busz saját `freeze`/`thaw`-ja változatlanul a nyers 8128 B
   formátumot használja; a CRYO-kapszula külön, választható
   export/import formátum.

Aki a teljes buszt akarja megőrizni, a nyers `state_bus.bin`-t
mentse — a CRYO-kapszula nem teljes mentés, hanem a papír szerinti
csereszabatos, ellenőrzött (CRC32) részleges pillanatkép.

## 4. Élő mérés (2026-12-10, ez a gép)

A `cargo test --lib cryo -- --nocapture` futtatása méri is a 2176 B kapszula
írását/olvasását (`file_roundtrip_and_live_timing` teszt):

- kapszula-írás (freeze, 2176 B + CRC32): **0,066 ms** (mért 2026-12-10).
- kapszula-olvasás (thaw, CRC32-ellenőrzéssel): **0,044 ms** (mért 2026-12-10).

A papír 1,3 / 6,3 ms számai a papíréi, nem a kódéi; a fenti mérés
azt mutatja, hogy a valós kapszula-művelet nagyságrendileg ugyanott
van, de a számok nem a papírból vannak átmásolva.

## 5. Mi maradt nyitva

- A papír-fájl (`CRYO_THAW_WHITEPAPER.md`) nincs a repóban: ha
  előkerül, a 2. pont offszetjeit össze kell vetni vele, és ha
  eltér, a `cryo.rs` konstansait kell javítani.
- A stream-Spine (`spine.rs`) és a busz (`spine_bus.rs`) közötti
  viszony változatlan: két külön formátum, külön fájl, nincs
  konverzió köztük — a CRYO-híd csak a buszhoz készült.
- Dilithium/Kyber, SGX/SEV, FHE: nem része ennek a feladatnak.

## 6. Auróra Spine-bus táblázat — v2 (2026-12-10)

Máté küldte az Auróra Spine-bus mező-táblázatát (slot-konstansok).
A busz ehhez lett egyeztetve: **VERSION 1 → 2**, a MEM- és
DREAM-sáv az alábbi elrendezés szerint (a táblázat csak
tartományokat adott meg, nem mezőnkénti offszeteket — az alábbi
olvasat a táblázattal kompatibilis, illesztett elrendezés; a
`src/spine_bus.rs` modul-dokumentációja a mérvadó):

| Offszet | Mező | Típus | Forrás (mérhető) |
|---|---|---|---|
| 0 | MAGIC | u64 | `b"RONGYASS"` |
| 8 | VERSION | u32 | 2 |
| 12 | TICK | u64 | ciklusszámláló |
| 20 | TIMESTAMP | u64 | utolsó tick, ms |
| 32/36/40/44 | TENSION / FOCUS / FRUSTRATION / CONFIDENCE | f32 | FOCUS/CONFIDENCE: recall-erősségből; TENSION/FRUSTRATION: `state-bus set` / wavefield |
| 48/52/56/60 | PSI_FREQUENCY / PSI_PHASE / PSI_AMPLITUDE / PHI | f32 | WaveField (`inner_life`) |
| 64 | AWARENESS | f32 | `state-bus set` / más modul |
| 68 | ACTIVE_LAYER | u32 | store-nál a tényleges réteg |
| 72/76/80 | VALENCE / AROUSAL / EMOTION_ID | f32/f32/u32 | `state-bus set` / más modul |
| 84/88 | COHERENCE / IDENTITY_STABILITY | f32 | COHERENCE: recall-erősségből |
| 92 | MEM_BLOCK_INDEX | u32 | a legutóbbi recall top-1 találatának blokk-indexe (append: `1_000_000 + idx`) |
| 96 | MEM_LAYER | u32 | a top-1 találat `layer_id`-je |
| 100 | MEM_DEPTH | u32 | a top-1 találat mélysége (v1-ben a legmélyebb mutatott találaté volt) |
| 104 | MEM_TIMESTAMP | u64 | a legutóbbi recall ideje ms-ben |
| 112 | MEM_SCORE | f32 | a top-1 találat erőssége (`1/(1+dist)`) |
| 116 | MEM_TOTAL | u32 | a fő-index blokkszáma az utolsó recall idején |
| 124 | DREAM_CONFIDENCE | f32 | `strengthened / (strengthened + pruned)` az álom-ciklusból |
| 128 | DREAM_ACTIVE | u32 | 1, ha az utolsó jegyzett ciklusban álom futott |
| 132 | DREAM_TEXT | [u8; 48] | az utolsó reverie-bejegyzés `meaning` mezője (álom, nem tény) |
| 180 | DREAM_LAST_MS | u64 | az utolsó álom-ciklus ideje (v1-ben a 132. bájton) |
| 188 | HEBBIAN_ENERGY | f64 | a Hebbian-aktivációk energia-összege |
| 196 | HEBBIAN_BLOCKS | u32 | a forró blokkok száma (energia > 0.1) |
| 200 | COLONY_ACTIVE | u32 | 1, ha van ismert rezonancia-pulzus |
| 204 | COLONY_PULSES | u32 | az ismert rezonancia-pulzusok száma (kimenő + bejövő) |
| 208/212/216/220/224 | MEM_RECALLS / MEM_STORES / MEM_HITS / MEM_MISSES / MEM_ACTIVE | u32 | v1-ből költözött számlálók (v1: 100/104/108/112/96) |
| 228 | DREAM_CYCLES | u32 | v1-ből költözött (v1: 124) |

### Eltérések a v1-hez képest (mind rendezve)

1. **VERSION 1 → 2** (8. bájt).
2. **MEM-sáv átrendezve (92..120):** v1-ben `MEM_TOTAL 92,
   MEM_ACTIVE 96, MEM_RECALLS 100, MEM_STORES 104, MEM_HITS 108,
   MEM_MISSES 112, MEM_DEPTH 116` volt; v2-ben `MEM_BLOCK_INDEX 92,
   MEM_LAYER 96, MEM_DEPTH 100, MEM_TIMESTAMP 104 (u64),
   MEM_SCORE 112, MEM_TOTAL 116`. A v1 számlálók nem vesztek el:
   a **208..232** sávba költöztek (lásd a táblázatot).
3. **DREAM-sáv átrendezve (124..188):** v1-ben `DREAM_CYCLES 124,
   DREAM_ACTIVE 128, DREAM_LAST_MS 132 (u64)` volt; v2-ben
   `DREAM_CONFIDENCE 124 (f32), DREAM_ACTIVE 128,
   DREAM_TEXT 132 (48 bájt), DREAM_LAST_MS 180 (u64)`.
   `DREAM_CYCLES` a 228. bájtra költözött.
4. **HEBBIAN / COLONY (188..208) változatlan** — de v1-ben
   egyetlen írójuk sem volt (a mezők mindig 0-n álltak); v2-ben
   az MCP `memory_recall` jegyzi őket a már betöltött
   Hebbian- / rezonancia-állapotból.
5. **MEM_DEPTH jelentésváltás:** v1-ben a legmélyebb mutatott
   találat mélysége, v2-ben a top-1 találaté (a MEM-sáv a top-1
   találatot írja le).
6. **CRYO:** a kapszula-ellenőrzés (`cryo.rs::to_bus`) a v1
   payloadot is elfogadja, és a busz migrációja v2-re képezi le.

### Migráció v1 → v2 (veszteségmentes)

`SpineBus::from_bytes` / `thaw` / `load_or_new` a v1 kapszulát
automatikusan v2-re képezi le (a leképezést a
`SpineBus::migrate_v1` végzi, tesztelve:
`v1_capsule_migrates_losslessly_to_v2`); a következő `freeze`
már v2-t ír ki. Expliciten: `state-bus migrate [--path ...]`.
Az élő `output/state_bus.bin` így lett migrálva (a migráció előtti
v1 másolat: `/tmp/state_bus.v1.pre-migrate.bak`). Az új v2 mezők
a migrációkor 0 / üres értéket kapnak — a múltbeli recallok
top-1 találatát nem lehet visszamenőleg kitalálni —, és az első
v2-es recall / álom tölti őket mérhető forrásból.

### Nyitott pontok (v2 után is)

- **MEM_TIMESTAMP:** a recall eseményének ideje, nem a blokk
  keletkezési ideje — a `BlockHeader` nem tárol időbélyeget, és
  az `AppendEntry` sem. Ha az Auróra-táblázat blokk-időbélyeget
  értett rajta, ahhoz az indexnek időbélyeg-melléklet kellene.
- **COLONY:** a repóban nincs külön colony-modul; a
  `COLONY_ACTIVE / COLONY_PULSES` a `ResonanceState` ismert
  pulzusaira van leképezve (dokumentált közelítés). Ha Auróra
  külön colony-állapotot küld, azt kell ide kötni.
- **DREAM_ACTIVE:** a jegyzés 1-re állítja, amikor álom futott;
  egyetlen író sem nullázza vissza (v1-ben sem írta senki).
- **MEM_ACTIVE:** a v1-ből megőrzött számláló; jelenleg egyetlen
  jegyző sem írja.
- **DREAM_CONFIDENCE telítődése:** a mért álom-ciklusokban a
  vágás 0, ezért az arány 1.0-ra telítődik — a képlet becsületes,
  de a jelenlegi ciklusokon nem diszkriminál.
