//! AURÓRA / HOPE állapot-busz (Spine state bus) — a Microscope Memory
//! mellett, tőle függetlenül.
//!
//! **Formátum-figyelmeztetés:** ez a busz **nem** a papír
//! (`CRYO_THAW_WHITEPAPER.md`) 2048 B / 48 slot Spine-ja, és **nem** is a
//! `crate::spine` mmap-es stream-spine-ja. A három formátum viszonyát,
//! a papír-kapszula olvasóját (`crate::cryo`) és a migrációs utat a
//! `docs/SPINE_FORMATS.md` dokumentálja. A papír 2176 B kapszuláját a
//! `state-bus cryo-export` / `state-bus cryo-import` parancsok kezelik;
//! a busz saját freeze/thaw-ja továbbra is a nyers 8128 B formátumot
//! használja, fejléc és CRC nélkül.
//!
//! Ez **nem** a `crate::spine` mmap-es stream-spine-ja (`spine.bin`, 16 KiB
//! lapok, seqlock): az már foglalt név és formátum, a
//! `consciousness_stream` használja, ezért ezt a buszt külön modulban,
//! `SpineBus` néven, `state_bus.bin` fájlban tároljuk. A kettő nem keveredik:
//! ez a busz soha nem olvas és nem ír memória-blokkot, nem nyúl az
//! indexhez, a recall/rank logikához és a reverie réteghez — csak a
//! rendszer pillanatnyi állapotát hordozza, hogy a gondolat ciklusok
//! között is megmaradjon.
//!
//! # Formátum — fix 8128 bájt, little-endian, `Vec<u8>`-szerű nyers puffer
//!
//! **VERSION 2 — Auróra Spine-bus táblázat (2026-12-10).** A v1-hez
//! képest a MEM- és DREAM-sáv átrendeződött; a v1 számlálók nem
//! vesztek el, hanem a 208..232 sávba költöztek (lásd a migrációt).
//! A táblázat csak tartományokat adott meg a 92..120 és a 124..188
//! sávra, nem mezőnkénti offszeteket — az alábbi elrendezés a
//! táblázattal kompatibilis, illesztett (aligned) olvasat:
//! a MEM-sáv hat mezője sorban, 4 bájtos illesztéssel
//! (`MEM_TIMESTAMP` u64 a 104. bájton); a DREAM-sávban a
//! `DREAM_TEXT` 48 bájt (132..180), utána a megőrzött
//! `DREAM_LAST_MS` u64 (180..188).
//!
//! ```text
//!   0   MAGIC            u64  b"RONGYASS" (8 bájt)
//!   8   VERSION          u32  = 2
//!  12   TICK             u64  ciklusszámláló
//!  20   TIMESTAMP        u64  ms since epoch (utolsó tick ideje)
//!  32   TENSION          f32
//!  36   FOCUS            f32
//!  40   FRUSTRATION      f32
//!  44   CONFIDENCE       f32  (alap: 0.5)
//!  48   PSI_FREQUENCY    f32
//!  52   PSI_PHASE        f32
//!  56   PSI_AMPLITUDE    f32
//!  60   PSI_PHI          f32
//!  64   AWARENESS        f32
//!  68   ACTIVE_LAYER     u32
//!  72   VALENCE          f32
//!  76   AROUSAL          f32
//!  80   EMOTION_ID       u32
//!  84   COHERENCE        f32  (alap: 1.0)
//!  88   IDENTITY_STABILITY f32 (alap: 1.0)
//!  92   MEM_BLOCK_INDEX  u32  a legutóbbi recall top-1 találatának blokk-indexe
//!  96   MEM_LAYER        u32  a top-1 találat rétege (layer_id)
//! 100   MEM_DEPTH        u32  a top-1 találat mélysége (a legmélyebb mutatott
//!                             találat helyett: lásd `record_recall`)
//! 104   MEM_TIMESTAMP    u64  a legutóbbi recall ideje ms-ben (a top-1-et
//!                             mutató recall eseményének ideje — az index
//!                             nem tárol blokkonkénti időbélyeget, lásd lent)
//! 112   MEM_SCORE        f32  a top-1 találat erőssége (1/(1+dist))
//! 116   MEM_TOTAL        u32  a fő-index blokkjainak száma az utolsó recall idején
//! 120   (fenntartott, 0)
//! 124   DREAM_CONFIDENCE f32  az utolsó álom-ciklus erősítési aránya
//!                             (strengthened / (strengthened + pruned))
//! 128   DREAM_ACTIVE     u32  1, ha az utolsó jegyzett ciklusban álom futott
//! 132   DREAM_TEXT       [u8; 48] az utolsó reverie-bejegyzés jelentése
//!                             (UTF-8, NUL-párnázott, 47 bájtra vágva)
//! 180   DREAM_LAST_MS    u64  az utolsó álom-ciklus ideje ms-ben
//! 188   HEBBIAN_ENERGY   f64  a Hebbian-aktivációk energiájának összege
//! 196   HEBBIAN_BLOCKS   u32  a "forró" blokkok száma (energia > 0.1)
//! 200   COLONY_ACTIVE    u32  1, ha van ismert rezonancia-pulzus
//! 204   COLONY_PULSES    u32  az ismert rezonancia-pulzusok száma
//!                             (kimenő + bejövő; nincs külön colony-modul
//!                             a repóban, lásd lent)
//! 208   MEM_RECALLS      u32  (v1-ből költözött: v1-ben 100)
//! 212   MEM_STORES       u32  (v1-ben 104)
//! 216   MEM_HITS         u32  (v1-ben 108)
//! 220   MEM_MISSES       u32  (v1-ben 112)
//! 224   MEM_ACTIVE       u32  (v1-ben 96; jelenleg nem jegyzi senki)
//! 228   DREAM_CYCLES     u32  (v1-ben 124)
//! 232..256 fenntartott (0)
//! 256.. GENOME slotok: 123 slot × 64 bájt (GENOME_START..SIZE).
//!       Slot 0, +0: GENOME_ETHICS f32 (alap: 1.0).
//! ```
//!
//! # Migráció v1 → v2 (veszteségmentes, helyben)
//!
//! A v1 kapszula (`VERSION = 1`) nem vész el: `from_bytes` / `thaw` /
//! `load_or_new` a v1 bájtokat a fenti megfeleltetés szerint v2-re
//! képezi le (MEM_TOTAL 92→116, MEM_DEPTH 116→100, MEM_RECALLS
//! 100→208, MEM_STORES 104→212, MEM_HITS 108→216, MEM_MISSES
//! 112→220, MEM_ACTIVE 96→224, DREAM_CYCLES 124→228,
//! DREAM_ACTIVE 128→128, DREAM_LAST_MS 132→180; TICK, TIMESTAMP és
//! minden 0..92 / 188..256 közötti mező bájtról bájtra megmarad),
//! a VERSION-t 2-re írja, és a következő `freeze` már v2-t ír ki.
//! Az új v2 mezők (MEM_BLOCK_INDEX, MEM_LAYER, MEM_TIMESTAMP,
//! MEM_SCORE, DREAM_CONFIDENCE, DREAM_TEXT) a migrációkor 0 / üres
//! értéket kapnak — a múltbeli recallok top-1 találatát nem lehet
//! visszamenőleg kitalálni —, és az első v2-es recall / álom tölti
//! őket mérhető forrásból. A `state-bus migrate` parancs ugyanezt
//! végzi el expliciten egy kapszulafájlon.
//!
//! # Mit mér honnan a busz (v2)
//!
//! - `MEM_BLOCK_INDEX / MEM_LAYER / MEM_DEPTH / MEM_SCORE`: a
//!   legutóbbi recall top-1 (legközelebbi, mutatott) találata.
//!   Fő-index találatnál a blokk-index a `reader.header(idx)` indexe;
//!   append-log találatnál `1_000_000 + append_idx` (ugyanaz a
//!   kódolás, mint az MCP recall `idx - 1_000_000` felbontása).
//!   `MEM_SCORE` = `strengths[0]` = `1 / (1 + dist)`.
//! - `MEM_TIMESTAMP`: a recall eseményének ideje (`now_ms` a jegyzés
//!   pillanatában). **Nem** a blokk keletkezési ideje: a `BlockHeader`
//!   nem tárol időbélyeget, és az `AppendEntry` sem — ha az Auróra
//!   táblázat blokk-időbélyeget értett rajta, ahhoz az indexnek
//!   időbélyeg-melléklet kellene. Ez nyitott pont, lásd
//!   `docs/SPINE_FORMATS.md` 6. pont.
//! - `DREAM_TEXT`: az utolsó reverie-bejegyzés (`output/reverie.bin`)
//!   `meaning` mezője, 47 bájtra vágva. Álomtartalom, nem tény —
//!   ugyanaz a `[ÁLOM]`-jelölt szöveg, ami a `layers/reverie.txt`-ben
//!   is áll. Ha nincs reverie-bejegyzés, üres marad (nem találunk ki
//!   szöveget).
//! - `DREAM_CONFIDENCE`: az álom-ciklus erősítési aránya,
//!   `strengthened / (strengthened + pruned)` a `DreamCycle`
//!   mérőszámaiból; ha egy ciklusban sem erősítés, sem vágás nem
//!   történt, a mező változatlan marad (nincs miből számolni).
//! - `HEBBIAN_ENERGY / HEBBIAN_BLOCKS`: a `HebbianState` aktivációinak
//!   energia-összege, illetve a 0.1 feletti energiájú ("forró")
//!   blokkok száma — csak ott jegyződik, ahol a hívó már betöltötte
//!   a Hebbian-állapotot (MCP `memory_recall`); a busz maga nem
//!   nyit meg aktivációs fájlokat a recall útvonalon.
//! - `COLONY_ACTIVE / COLONY_PULSES`: a `ResonanceState` ismert
//!   pulzusai (kimenő + bejövő darabszáma; ACTIVE = 1, ha van
//!   legalább egy). A repóban nincs külön colony-modul, ezért ez a
//!   leképezés dokumentált közelítés — ha Auróra külön colony-
//!   állapotot küld, azt kell ide kötni. Nyitott pont.
//! - `MEM_DEPTH` v2-ben a **top-1** találat mélysége (v1-ben a
//!   legmélyebb mutatott találaté volt). A váltás szándékos: a
//!   MEM-sáv a top-1 találatot írja le, a legmélyebb találat
//!   információja a `max_depth`-ből már nem vezethető le.
//!
//! A 140..188 és 208..256 tartomány fenntartott (0). A Genome slotok
//! szabadon használható 64 bájtos cellák; a sloton belüli mezők jelentését
//! a használó modul adja meg, a busz csak a nyers bájtokat őrzi.
//!
//! # Cryo — fagyasztás / felolvasztás
//!
//! `freeze(path)` a teljes 8128 bájtot kiírja egy bináris fájlba (a
//! kapszula), `thaw(path)` induláskor visszaolvassa és ellenőrzi a
//! MAGIC-ot, a VERSION-t és a hosszt — v1 kapszulát a fenti migrációval
//! fogad el, más verziót / hibás kapszulát elutasít. Hibás kapszula
//! esetén `thaw` hibát ad — nem találgat, nem javít csendben. A gondolat
//! nem hal meg, csak lefagy: a tick-számláló és minden mező pontosan ott
//! folytatódik, ahol abbamaradt.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// A busz fix mérete bájtban.
pub const BUS_SIZE: usize = 8128;
/// MAGIC: `b"RONGYASS"` little-endian u64-ként.
pub const MAGIC: u64 = u64::from_le_bytes(*b"RONGYASS");
/// Formátumverzió — 2: Auróra Spine-bus táblázat (2026-12-10).
pub const VERSION: u32 = 2;
/// Az előző formátumverzió — csak a migráció fogadja el.
pub const VERSION_V1: u32 = 1;
/// A kapszula (fagyott busz) alapértelmezett fájlneve a config `output_dir`-jében.
pub const DEFAULT_FILE_NAME: &str = "state_bus.bin";

// ——— Névvel ellátott byte-offsetek (v2) ———
pub const MAGIC_OFFSET: usize = 0;
pub const VERSION_OFFSET: usize = 8;
pub const TICK_OFFSET: usize = 12;
pub const TIMESTAMP_OFFSET: usize = 20;
pub const TENSION_OFFSET: usize = 32;
pub const FOCUS_OFFSET: usize = 36;
pub const FRUSTRATION_OFFSET: usize = 40;
pub const CONFIDENCE_OFFSET: usize = 44;
pub const PSI_FREQUENCY_OFFSET: usize = 48;
pub const PSI_PHASE_OFFSET: usize = 52;
pub const PSI_AMPLITUDE_OFFSET: usize = 56;
pub const PSI_PHI_OFFSET: usize = 60;
pub const AWARENESS_OFFSET: usize = 64;
pub const ACTIVE_LAYER_OFFSET: usize = 68;
pub const VALENCE_OFFSET: usize = 72;
pub const AROUSAL_OFFSET: usize = 76;
pub const EMOTION_ID_OFFSET: usize = 80;
pub const COHERENCE_OFFSET: usize = 84;
pub const IDENTITY_STABILITY_OFFSET: usize = 88;
// MEM-sáv (Auróra-táblázat, 92..120):
pub const MEM_BLOCK_INDEX_OFFSET: usize = 92;
pub const MEM_LAYER_OFFSET: usize = 96;
pub const MEM_DEPTH_OFFSET: usize = 100;
pub const MEM_TIMESTAMP_OFFSET: usize = 104;
pub const MEM_SCORE_OFFSET: usize = 112;
pub const MEM_TOTAL_OFFSET: usize = 116;
// DREAM-sáv (Auróra-táblázat, 124..188):
pub const DREAM_CONFIDENCE_OFFSET: usize = 124;
pub const DREAM_ACTIVE_OFFSET: usize = 128;
pub const DREAM_TEXT_OFFSET: usize = 132;
/// A DREAM_TEXT mező hossza bájtban (132..180); a szöveg UTF-8,
/// NUL-párnázott, legfeljebb 47 bájt + záró NUL.
pub const DREAM_TEXT_LEN: usize = 48;
pub const DREAM_LAST_MS_OFFSET: usize = 180;
// HEBBIAN / COLONY (188..208, v1-gyel azonos):
pub const HEBBIAN_ENERGY_OFFSET: usize = 188;
pub const HEBBIAN_BLOCKS_OFFSET: usize = 196;
pub const COLONY_ACTIVE_OFFSET: usize = 200;
pub const COLONY_PULSES_OFFSET: usize = 204;
// v1-ből költözött számlálók (208..232):
pub const MEM_RECALLS_OFFSET: usize = 208;
pub const MEM_STORES_OFFSET: usize = 212;
pub const MEM_HITS_OFFSET: usize = 216;
pub const MEM_MISSES_OFFSET: usize = 220;
pub const MEM_ACTIVE_OFFSET: usize = 224;
pub const DREAM_CYCLES_OFFSET: usize = 228;
/// Genome slotok kezdete; egy slot 64 bájt.
pub const GENOME_START: usize = 256;
pub const GENOME_SLOT_SIZE: usize = 64;
pub const GENOME_SLOT_COUNT: usize = (BUS_SIZE - GENOME_START) / GENOME_SLOT_SIZE;
/// Genome slot 0, +0: etika (alap: 1.0).
pub const GENOME_ETHICS_OFFSET: usize = GENOME_START;

// ——— Társ-regiszter a genome slotokban (lásd `crate::companions`) ———
//
// A Spine Bus fix 8128 bájtja nem bővíthető (VERSION 2, migráció,
// CRYO-kapszula), ezért a társak (háttérben dolgozó subagentek)
// számszerű állapota a genome slotokban él — nem új fájlformátum,
// nem külső rendszer. A szöveges rész (feladat, találat, hiba,
// direktíva) a `companions.json` sidecarban van (mint a
// `reverie.bin` / `wave_store.bin` az output_dir-ben); a slotban
// lévő `task_hash` köti össze a kettőt.
//   Slot 1: regiszter-fejléc.
//     +0  active_count u32 — nem-stale, nem-done/failed társak száma
//     +4  total_registered u32 — összes regisztrált társ eddig
//     +8  seq u32 — ledger-változat (minden ledger-írásnál +1)
//     +12 stale_count u32 — stale-nek jelölt társak száma
//     +16 last_update_ms u64 — utolsó ledger-írás ideje
//   Slot 2..9: egy-egy társ (legfeljebb 8; a 9. regisztráció hibát ad).
//     +0  status u32 (0 idle, 1 working, 2 blocked, 3 done, 4 failed, 5 stale)
//     +4  progress f32 (0..1)
//     +8  heartbeat_ms u64 — utolsó heartbeat ideje
//     +16 updated_ms u64 — utolsó állapotváltozás ideje
//     +24 findings u32 — találatok száma
//     +28 errors u32 — hibák száma
//     +32 directive_seq u32 — Mira utolsó direktívájának sorszáma
//     +36 acked_seq u32 — a társ által nyugtázott direktíva sorszáma
//     +40 task_hash u32 — FNV-1a a feladat szövegéből
pub const COMPANION_HEADER_SLOT: usize = 1;
pub const COMPANION_FIRST_SLOT: usize = 2;
pub const COMPANION_MAX: usize = 8;
/// Fejléc-mezők a header sloton belüli bájt-offszetjei.
pub const COMPANION_HDR_ACTIVE_OFFSET: usize = 0;
pub const COMPANION_HDR_TOTAL_OFFSET: usize = 4;
pub const COMPANION_HDR_SEQ_OFFSET: usize = 8;
pub const COMPANION_HDR_STALE_OFFSET: usize = 12;
pub const COMPANION_HDR_LAST_UPDATE_OFFSET: usize = 16;
/// Egy társ slotján belüli bájt-offszetjei.
pub const COMPANION_STATUS_OFFSET: usize = 0;
pub const COMPANION_PROGRESS_OFFSET: usize = 4;
pub const COMPANION_HEARTBEAT_OFFSET: usize = 8;
pub const COMPANION_UPDATED_OFFSET: usize = 16;
pub const COMPANION_FINDINGS_OFFSET: usize = 24;
pub const COMPANION_ERRORS_OFFSET: usize = 28;
pub const COMPANION_DIRECTIVE_SEQ_OFFSET: usize = 32;
pub const COMPANION_ACKED_SEQ_OFFSET: usize = 36;
pub const COMPANION_TASK_HASH_OFFSET: usize = 40;

// ——— v1 offsetek (csak a migráció használja) ———
const V1_MEM_TOTAL_OFFSET: usize = 92;
const V1_MEM_ACTIVE_OFFSET: usize = 96;
const V1_MEM_RECALLS_OFFSET: usize = 100;
const V1_MEM_STORES_OFFSET: usize = 104;
const V1_MEM_HITS_OFFSET: usize = 108;
const V1_MEM_MISSES_OFFSET: usize = 112;
const V1_MEM_DEPTH_OFFSET: usize = 116;
const V1_DREAM_CYCLES_OFFSET: usize = 124;
const V1_DREAM_ACTIVE_OFFSET: usize = 128;
const V1_DREAM_LAST_MS_OFFSET: usize = 132;

const _: () = assert!(BUS_SIZE == 8128);
const _: () = assert!(GENOME_START + GENOME_SLOT_COUNT * GENOME_SLOT_SIZE == BUS_SIZE);
const _: () = assert!(DREAM_TEXT_OFFSET + DREAM_TEXT_LEN == DREAM_LAST_MS_OFFSET);
const _: () = assert!(DREAM_LAST_MS_OFFSET + 8 == HEBBIAN_ENERGY_OFFSET);
const _: () = assert!(COLONY_PULSES_OFFSET + 4 <= MEM_RECALLS_OFFSET);
const _: () = assert!(DREAM_CYCLES_OFFSET + 4 <= GENOME_START);

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Fix 8128 bájtos állapot-busz. A belső puffer a teljes igazság: nincs
/// külön mező, minden olvasás/írás a pufferből történik, így a
/// freeze/thaw bájtról bájtra hű.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpineBus {
    buf: [u8; BUS_SIZE],
}

impl Default for SpineBus {
    fn default() -> Self {
        Self::new()
    }
}

impl SpineBus {
    /// Új busz alapértékekkel: confidence 0.5, coherence 1.0,
    /// identity stability 1.0, genome ethics (slot 0) 1.0, tick 0.
    pub fn new() -> Self {
        let mut b = Self {
            buf: [0u8; BUS_SIZE],
        };
        b.write_u64(MAGIC_OFFSET, MAGIC);
        b.write_u32(VERSION_OFFSET, VERSION);
        b.write_u64(TICK_OFFSET, 0);
        b.write_u64(TIMESTAMP_OFFSET, now_ms());
        b.write_f32(CONFIDENCE_OFFSET, 0.5);
        b.write_f32(COHERENCE_OFFSET, 1.0);
        b.write_f32(IDENTITY_STABILITY_OFFSET, 1.0);
        b.write_f32(GENOME_ETHICS_OFFSET, 1.0);
        b
    }

    /// Nyers bájtokból; `None`, ha a hossz nem 8128, vagy a MAGIC /
    /// VERSION nem stimmel. A v1 kapszulát a `migrate_v1` szerint
    /// v2-re képezi le (lásd a modul-dokumentációt) — a v1 bájtok
    /// nem vesznek el, csak átrendeződnek. Nem javít, nem találgat:
    /// más verzió / sérült MAGIC továbbra is `None`.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != BUS_SIZE {
            return None;
        }
        let version =
            u32::from_le_bytes(bytes[VERSION_OFFSET..VERSION_OFFSET + 4].try_into().ok()?);
        if version == VERSION_V1 {
            return Self::migrate_v1(bytes);
        }
        let mut buf = [0u8; BUS_SIZE];
        buf.copy_from_slice(bytes);
        let b = Self { buf };
        if !b.is_valid() {
            return None;
        }
        Some(b)
    }

    /// v1 (VERSION = 1) kapszula-bájtok leképezése v2-re. `None`, ha a
    /// hossz nem 8128, vagy a MAGIC / v1 VERSION nem stimmel. A
    /// leképezés (v1 → v2): MEM_TOTAL 92→116, MEM_DEPTH 116→100,
    /// MEM_RECALLS 100→208, MEM_STORES 104→212, MEM_HITS 108→216,
    /// MEM_MISSES 112→220, MEM_ACTIVE 96→224, DREAM_CYCLES 124→228,
    /// DREAM_ACTIVE 128→128, DREAM_LAST_MS 132→180; a 0..92 és a
    /// 188..8128 tartomány (TICK, TIMESTAMP, PSI, HEBBIAN/COLONY,
    /// GENOME) bájtról bájtra megmarad. Az új v2 mezők
    /// (MEM_BLOCK_INDEX, MEM_LAYER, MEM_TIMESTAMP, MEM_SCORE,
    /// DREAM_CONFIDENCE, DREAM_TEXT) 0 / üres értéket kapnak — a
    /// múltbeli top-1 találat nem rekonstruálható, az első v2-es
    /// recall / álom tölti őket.
    pub fn migrate_v1(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != BUS_SIZE {
            return None;
        }
        if bytes[MAGIC_OFFSET..MAGIC_OFFSET + 8] != MAGIC.to_le_bytes() {
            return None;
        }
        let version =
            u32::from_le_bytes(bytes[VERSION_OFFSET..VERSION_OFFSET + 4].try_into().ok()?);
        if version != VERSION_V1 {
            return None;
        }
        let rd_u32 = |off: usize| u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
        let rd_u64 = |off: usize| u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
        let mut b = Self::new();
        // 0..92: TICK, TIMESTAMP és az összes állapotmező változatlan.
        b.buf[0..92].copy_from_slice(&bytes[0..92]);
        b.write_u32(VERSION_OFFSET, VERSION);
        // MEM-sáv (az új mezők 0-n maradnak):
        b.write_u32(MEM_DEPTH_OFFSET, rd_u32(V1_MEM_DEPTH_OFFSET));
        b.write_u32(MEM_TOTAL_OFFSET, rd_u32(V1_MEM_TOTAL_OFFSET));
        // DREAM-sáv (DREAM_CONFIDENCE / DREAM_TEXT 0 / üres marad):
        b.write_u32(DREAM_ACTIVE_OFFSET, rd_u32(V1_DREAM_ACTIVE_OFFSET));
        b.write_u64(DREAM_LAST_MS_OFFSET, rd_u64(V1_DREAM_LAST_MS_OFFSET));
        // HEBBIAN / COLONY / GENOME (188..8128) változatlan:
        b.buf[HEBBIAN_ENERGY_OFFSET..BUS_SIZE]
            .copy_from_slice(&bytes[HEBBIAN_ENERGY_OFFSET..BUS_SIZE]);
        // v1 számlálók az új 208..232 sávba:
        b.write_u32(MEM_RECALLS_OFFSET, rd_u32(V1_MEM_RECALLS_OFFSET));
        b.write_u32(MEM_STORES_OFFSET, rd_u32(V1_MEM_STORES_OFFSET));
        b.write_u32(MEM_HITS_OFFSET, rd_u32(V1_MEM_HITS_OFFSET));
        b.write_u32(MEM_MISSES_OFFSET, rd_u32(V1_MEM_MISSES_OFFSET));
        b.write_u32(MEM_ACTIVE_OFFSET, rd_u32(V1_MEM_ACTIVE_OFFSET));
        b.write_u32(DREAM_CYCLES_OFFSET, rd_u32(V1_DREAM_CYCLES_OFFSET));
        debug_assert!(b.is_valid());
        Some(b)
    }

    /// Igaz, ha a busz v1-es kapszula (migrációra vár).
    pub fn is_v1_bytes(bytes: &[u8]) -> bool {
        bytes.len() == BUS_SIZE
            && bytes[MAGIC_OFFSET..MAGIC_OFFSET + 8] == MAGIC.to_le_bytes()
            && u32::from_le_bytes(
                bytes[VERSION_OFFSET..VERSION_OFFSET + 4]
                    .try_into()
                    .unwrap_or([0; 4]),
            ) == VERSION_V1
    }

    /// A teljes puffer, bájtról bájtra.
    pub fn as_bytes(&self) -> &[u8; BUS_SIZE] {
        &self.buf
    }

    pub fn to_vec(&self) -> Vec<u8> {
        self.buf.to_vec()
    }

    /// Igaz, ha a MAGIC és a VERSION a várt érték.
    pub fn is_valid(&self) -> bool {
        self.read_u64(MAGIC_OFFSET) == MAGIC && self.read_u32(VERSION_OFFSET) == VERSION
    }

    /// Egy ciklus: TICK +1, TIMESTAMP = most. Minden más mező változatlan.
    pub fn tick(&mut self) {
        let t = self.tick_count().wrapping_add(1);
        self.write_u64(TICK_OFFSET, t);
        self.write_u64(TIMESTAMP_OFFSET, now_ms());
    }

    pub fn tick_count(&self) -> u64 {
        self.read_u64(TICK_OFFSET)
    }

    pub fn timestamp_ms(&self) -> u64 {
        self.read_u64(TIMESTAMP_OFFSET)
    }

    // ——— Nyers hozzáférés (határellenőrzéssel; határon kívül nem ír/olvas) ———

    pub fn read_f32(&self, offset: usize) -> f32 {
        if offset + 4 > BUS_SIZE {
            return 0.0;
        }
        f32::from_le_bytes(self.buf[offset..offset + 4].try_into().unwrap())
    }

    pub fn write_f32(&mut self, offset: usize, value: f32) {
        if offset + 4 > BUS_SIZE {
            return;
        }
        self.buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    pub fn read_u32(&self, offset: usize) -> u32 {
        if offset + 4 > BUS_SIZE {
            return 0;
        }
        u32::from_le_bytes(self.buf[offset..offset + 4].try_into().unwrap())
    }

    pub fn write_u32(&mut self, offset: usize, value: u32) {
        if offset + 4 > BUS_SIZE {
            return;
        }
        self.buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    pub fn read_u64(&self, offset: usize) -> u64 {
        if offset + 8 > BUS_SIZE {
            return 0;
        }
        u64::from_le_bytes(self.buf[offset..offset + 8].try_into().unwrap())
    }

    pub fn write_u64(&mut self, offset: usize, value: u64) {
        if offset + 8 > BUS_SIZE {
            return;
        }
        self.buf[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    pub fn read_f64(&self, offset: usize) -> f64 {
        if offset + 8 > BUS_SIZE {
            return 0.0;
        }
        f64::from_le_bytes(self.buf[offset..offset + 8].try_into().unwrap())
    }

    pub fn write_f64(&mut self, offset: usize, value: f64) {
        if offset + 8 > BUS_SIZE {
            return;
        }
        self.buf[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    // ——— Nevesített mezők ———

    pub fn confidence(&self) -> f32 {
        self.read_f32(CONFIDENCE_OFFSET)
    }
    pub fn set_confidence(&mut self, v: f32) {
        self.write_f32(CONFIDENCE_OFFSET, v);
    }
    pub fn coherence(&self) -> f32 {
        self.read_f32(COHERENCE_OFFSET)
    }
    pub fn set_coherence(&mut self, v: f32) {
        self.write_f32(COHERENCE_OFFSET, v);
    }
    pub fn identity_stability(&self) -> f32 {
        self.read_f32(IDENTITY_STABILITY_OFFSET)
    }
    pub fn set_identity_stability(&mut self, v: f32) {
        self.write_f32(IDENTITY_STABILITY_OFFSET, v);
    }
    pub fn tension(&self) -> f32 {
        self.read_f32(TENSION_OFFSET)
    }
    pub fn set_tension(&mut self, v: f32) {
        self.write_f32(TENSION_OFFSET, v);
    }
    pub fn focus(&self) -> f32 {
        self.read_f32(FOCUS_OFFSET)
    }
    pub fn set_focus(&mut self, v: f32) {
        self.write_f32(FOCUS_OFFSET, v);
    }
    pub fn frustration(&self) -> f32 {
        self.read_f32(FRUSTRATION_OFFSET)
    }
    pub fn set_frustration(&mut self, v: f32) {
        self.write_f32(FRUSTRATION_OFFSET, v);
    }
    pub fn awareness(&self) -> f32 {
        self.read_f32(AWARENESS_OFFSET)
    }
    pub fn set_awareness(&mut self, v: f32) {
        self.write_f32(AWARENESS_OFFSET, v);
    }
    pub fn active_layer(&self) -> u32 {
        self.read_u32(ACTIVE_LAYER_OFFSET)
    }
    pub fn set_active_layer(&mut self, v: u32) {
        self.write_u32(ACTIVE_LAYER_OFFSET, v);
    }
    pub fn valence(&self) -> f32 {
        self.read_f32(VALENCE_OFFSET)
    }
    pub fn set_valence(&mut self, v: f32) {
        self.write_f32(VALENCE_OFFSET, v);
    }
    pub fn arousal(&self) -> f32 {
        self.read_f32(AROUSAL_OFFSET)
    }
    pub fn set_arousal(&mut self, v: f32) {
        self.write_f32(AROUSAL_OFFSET, v);
    }
    pub fn emotion_id(&self) -> u32 {
        self.read_u32(EMOTION_ID_OFFSET)
    }
    pub fn set_emotion_id(&mut self, v: u32) {
        self.write_u32(EMOTION_ID_OFFSET, v);
    }

    pub fn mem_recalls(&self) -> u32 {
        self.read_u32(MEM_RECALLS_OFFSET)
    }
    pub fn note_recall(&mut self) {
        let n = self.mem_recalls().wrapping_add(1);
        self.write_u32(MEM_RECALLS_OFFSET, n);
    }
    pub fn mem_stores(&self) -> u32 {
        self.read_u32(MEM_STORES_OFFSET)
    }
    pub fn note_store(&mut self) {
        self.add_mem_stores(1);
    }
    pub fn add_mem_stores(&mut self, n: u32) {
        let v = self.mem_stores().wrapping_add(n);
        self.write_u32(MEM_STORES_OFFSET, v);
    }
    /// Találattal végződött recallok száma (a mutatott találatok összege).
    pub fn mem_hits(&self) -> u32 {
        self.read_u32(MEM_HITS_OFFSET)
    }
    pub fn add_mem_hits(&mut self, n: u32) {
        let v = self.mem_hits().wrapping_add(n);
        self.write_u32(MEM_HITS_OFFSET, v);
    }
    /// Találat nélküli recallok száma.
    pub fn mem_misses(&self) -> u32 {
        self.read_u32(MEM_MISSES_OFFSET)
    }
    pub fn note_miss(&mut self) {
        let v = self.mem_misses().wrapping_add(1);
        self.write_u32(MEM_MISSES_OFFSET, v);
    }
    /// A fő-index blokkjainak száma az utolsó recall idején.
    pub fn mem_total(&self) -> u32 {
        self.read_u32(MEM_TOTAL_OFFSET)
    }
    pub fn set_mem_total(&mut self, v: u32) {
        self.write_u32(MEM_TOTAL_OFFSET, v);
    }
    /// A legutóbbi recall top-1 találatának blokk-indexe
    /// (fő-index találatnál a blokk indexe, append-log találatnál
    /// `1_000_000 + append_idx`); 0 találatnál változatlan.
    pub fn mem_block_index(&self) -> u32 {
        self.read_u32(MEM_BLOCK_INDEX_OFFSET)
    }
    pub fn set_mem_block_index(&mut self, v: u32) {
        self.write_u32(MEM_BLOCK_INDEX_OFFSET, v);
    }
    /// A top-1 találat rétege (`layer_id`); 0 találatnál változatlan.
    pub fn mem_layer(&self) -> u32 {
        self.read_u32(MEM_LAYER_OFFSET)
    }
    pub fn set_mem_layer(&mut self, v: u32) {
        self.write_u32(MEM_LAYER_OFFSET, v);
    }
    /// A top-1 találat mélysége (v2: a top-1-é, nem a legmélyebb
    /// mutatott találaté — lásd a modul-dokumentációt).
    pub fn mem_depth(&self) -> u32 {
        self.read_u32(MEM_DEPTH_OFFSET)
    }
    pub fn set_mem_depth(&mut self, v: u32) {
        self.write_u32(MEM_DEPTH_OFFSET, v);
    }
    /// A legutóbbi recall ideje ms-ben (a top-1-et mutató recall
    /// eseményének ideje — nem a blokk keletkezési ideje, mert az
    /// index nem tárol blokkonkénti időbélyeget).
    pub fn mem_timestamp(&self) -> u64 {
        self.read_u64(MEM_TIMESTAMP_OFFSET)
    }
    pub fn set_mem_timestamp(&mut self, v: u64) {
        self.write_u64(MEM_TIMESTAMP_OFFSET, v);
    }
    /// A top-1 találat erőssége (`1 / (1 + dist)`); 0 találatnál
    /// a CONFIDENCE-hez hasonlóan 0.0 lesz (lásd `record_recall`).
    pub fn mem_score(&self) -> f32 {
        self.read_f32(MEM_SCORE_OFFSET)
    }
    pub fn set_mem_score(&mut self, v: f32) {
        self.write_f32(MEM_SCORE_OFFSET, v);
    }
    /// Aktív memória-blokkok száma (v1-ből megőrzött számláló;
    /// jelenleg egyetlen jegyző sem írja — 0 maradhat).
    pub fn mem_active(&self) -> u32 {
        self.read_u32(MEM_ACTIVE_OFFSET)
    }
    pub fn set_mem_active(&mut self, v: u32) {
        self.write_u32(MEM_ACTIVE_OFFSET, v);
    }
    pub fn dream_cycles(&self) -> u32 {
        self.read_u32(DREAM_CYCLES_OFFSET)
    }
    /// Az utolsó álom-ciklus erősítési aránya
    /// (`strengthened / (strengthened + pruned)`); 0.0, amíg
    /// egyetlen mért ciklus sem jegyezte.
    pub fn dream_confidence(&self) -> f32 {
        self.read_f32(DREAM_CONFIDENCE_OFFSET)
    }
    pub fn set_dream_confidence(&mut self, v: f32) {
        self.write_f32(DREAM_CONFIDENCE_OFFSET, v.clamp(0.0, 1.0));
    }
    /// 1, ha az utolsó jegyzett ciklusban álom futott.
    pub fn dream_active(&self) -> u32 {
        self.read_u32(DREAM_ACTIVE_OFFSET)
    }
    pub fn set_dream_active(&mut self, v: u32) {
        self.write_u32(DREAM_ACTIVE_OFFSET, v);
    }
    /// Az utolsó reverie-bejegyzés jelentése (álom, nem tény),
    /// NUL-párnázott UTF-8-ból visszaolvasva; üres, ha még nem
    /// jegyzett álmot a busz.
    pub fn dream_text(&self) -> String {
        let raw = &self.buf[DREAM_TEXT_OFFSET..DREAM_TEXT_OFFSET + DREAM_TEXT_LEN];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        String::from_utf8_lossy(&raw[..end]).into_owned()
    }
    /// Álomszöveg beírása: legfeljebb 47 bájt, UTF-8 határon vágva,
    /// NUL-párnázva. Üres szövegnél a mező kiürül.
    pub fn set_dream_text(&mut self, text: &str) {
        let mut end = text.len().min(DREAM_TEXT_LEN - 1);
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        let slot = &mut self.buf[DREAM_TEXT_OFFSET..DREAM_TEXT_OFFSET + DREAM_TEXT_LEN];
        slot.fill(0);
        slot[..end].copy_from_slice(&text.as_bytes()[..end]);
    }
    /// Az utolsó álom-ciklus ideje ms-ben.
    pub fn dream_last_ms(&self) -> u64 {
        self.read_u64(DREAM_LAST_MS_OFFSET)
    }
    /// A Hebbian-aktivációk energiájának összege (f64).
    pub fn hebbian_energy(&self) -> f64 {
        self.read_f64(HEBBIAN_ENERGY_OFFSET)
    }
    pub fn set_hebbian_energy(&mut self, v: f64) {
        self.write_f64(HEBBIAN_ENERGY_OFFSET, v);
    }
    /// A "forró" blokkok száma (Hebbian-energia > 0.1).
    pub fn hebbian_blocks(&self) -> u32 {
        self.read_u32(HEBBIAN_BLOCKS_OFFSET)
    }
    pub fn set_hebbian_blocks(&mut self, v: u32) {
        self.write_u32(HEBBIAN_BLOCKS_OFFSET, v);
    }
    /// 1, ha van ismert rezonancia-pulzus (lásd a modul-dokumentációt).
    pub fn colony_active(&self) -> u32 {
        self.read_u32(COLONY_ACTIVE_OFFSET)
    }
    pub fn set_colony_active(&mut self, v: u32) {
        self.write_u32(COLONY_ACTIVE_OFFSET, v);
    }
    /// Az ismert rezonancia-pulzusok száma (kimenő + bejövő).
    pub fn colony_pulses(&self) -> u32 {
        self.read_u32(COLONY_PULSES_OFFSET)
    }
    pub fn set_colony_pulses(&mut self, v: u32) {
        self.write_u32(COLONY_PULSES_OFFSET, v);
    }
    pub fn note_dream_cycle(&mut self) {
        let n = self.dream_cycles().wrapping_add(1);
        self.write_u32(DREAM_CYCLES_OFFSET, n);
        self.write_u32(DREAM_ACTIVE_OFFSET, 1);
        self.write_u64(DREAM_LAST_MS_OFFSET, now_ms());
    }

    // ——— Közös jegyzés a felületeknek (CLI / MCP stdio / MCP-HTTP / bridge) ———
    //
    // Egy felület se duplikálja a thaw → jegyez → tick → freeze sorrendet:
    // a recall/store/dream mind ide fut be. A jegyzés a művelet *után*,
    // annak eredményéből történik, a recall/rank/reverie logikát nem
    // érinti — a busz csak olvas az eredményből, vissza sosem ír bele.
    //
    // Csak olyan mező mozog, aminek az értéke az adott műveletből mérhető:
    //   CONFIDENCE = a legjobb találat erőssége (0 találatnál 0.0);
    //   FOCUS      = a legjobb találat részesedése a top-k össz-erősségéből
    //                (mennyire koncentrált a recall egyetlen találatra);
    //   COHERENCE  = 1 − (top-k erősségek szórása / átlaga), [0, 1]-re vágva
    //                (mennyire egyformán erősek a top-k találatok);
    //   MEM_*      = számlálók (recall/store/hit/miss), MEM_TOTAL a fő-index
    //                blokkszáma; a top-1 találat adatai (MEM_BLOCK_INDEX,
    //                MEM_LAYER, MEM_DEPTH, MEM_SCORE) és a recall ideje
    //                (MEM_TIMESTAMP); HEBBIAN_* / COLONY_* csak akkor,
    //                ha a hívó már betöltötte az állapotot;
    //   ACTIVE_LAYER (store) = a réteg, ahova ténylegesen írtunk.
    //   DREAM_*    = álom-ciklus: DREAM_CYCLES +1, DREAM_ACTIVE = 1,
    //                DREAM_LAST_MS = most, DREAM_TEXT az utolsó reverie-
    //                bejegyzés jelentése, DREAM_CONFIDENCE a ciklus
    //                erősítési aránya (ha mérhető).
    // Nem írjuk: TENSION, FRUSTRATION, VALENCE, AROUSAL, AWARENESS, PSI_*,
    // IDENTITY_STABILITY, GENOME_* — ezekre a recall/store/dream nem ad
    // mérhető forrást, kézzel (`state-bus set`) vagy más modulból írhatók.

    /// A kapszula útvonala egy `output_dir`-hez.
    pub fn bus_path(output_dir: &Path) -> PathBuf {
        output_dir.join(DEFAULT_FILE_NAME)
    }

    /// Egy recall jegyzése: MEM_RECALLS +1, MEM_HITS / MEM_MISSES,
    /// CONFIDENCE / FOCUS / COHERENCE a találatok erősségéből, MEM_TOTAL,
    /// a top-1 találat adatai (MEM_BLOCK_INDEX, MEM_LAYER, MEM_DEPTH,
    /// MEM_SCORE) és a recall ideje (MEM_TIMESTAMP), majd tick + freeze.
    /// Találat nélküli recallnál a CONFIDENCE és a MEM_SCORE 0.0 lesz,
    /// a FOCUS / COHERENCE és a top-1 mezők változatlanok maradnak
    /// (nincs miből számolni). A HEBBIAN_* / COLONY_* mezők csak akkor
    /// mozognak, ha az `outcome` hozza őket (`Some`). A hiba (`Err`) a
    /// freeze hibája: a hívó logolja, de a recall eredményét nem rontja el.
    pub fn record_recall(path: &Path, outcome: &RecallOutcome) -> io::Result<()> {
        let mut bus = Self::load_or_new(path);
        bus.note_recall();
        if outcome.hits == 0 {
            bus.note_miss();
            bus.set_confidence(0.0);
            bus.set_mem_score(0.0);
        } else {
            bus.add_mem_hits(outcome.hits);
            if let Some((confidence, focus, coherence)) = strength_stats(&outcome.strengths) {
                bus.set_confidence(confidence);
                bus.set_focus(focus);
                bus.set_coherence(coherence);
            }
            if let Some(top) = &outcome.top {
                bus.set_mem_block_index(top.block_index);
                bus.set_mem_layer(top.layer);
                bus.set_mem_depth(top.depth);
                bus.set_mem_score(top.score);
                bus.set_mem_timestamp(top.timestamp_ms);
            }
        }
        if let Some(energy) = outcome.hebbian_energy {
            bus.set_hebbian_energy(energy);
        }
        if let Some(blocks) = outcome.hebbian_blocks {
            bus.set_hebbian_blocks(blocks);
        }
        if let Some(active) = outcome.colony_active {
            bus.set_colony_active(active);
        }
        if let Some(pulses) = outcome.colony_pulses {
            bus.set_colony_pulses(pulses);
        }
        bus.set_mem_total(outcome.total_blocks);
        bus.tick();
        bus.freeze(path)
    }

    /// Egy store jegyzése: MEM_STORES += `count`, ACTIVE_LAYER és
    /// MEM_DEPTH (ha mérhető), majd tick + freeze.
    pub fn record_store(path: &Path, outcome: &StoreOutcome) -> io::Result<()> {
        let mut bus = Self::load_or_new(path);
        bus.add_mem_stores(outcome.count);
        if let Some(layer_id) = outcome.layer_id {
            bus.set_active_layer(layer_id);
        }
        if let Some(depth) = outcome.depth {
            bus.set_mem_depth(depth);
        }
        bus.tick();
        bus.freeze(path)
    }

    /// Egy álom-ciklus jegyzése: DREAM_CYCLES +1, DREAM_ACTIVE = 1,
    /// DREAM_LAST_MS = most, DREAM_TEXT az utolsó reverie-bejegyzés
    /// jelentése (ha van), majd tick + freeze. Ugyanez fut a CLI
    /// `dream` ágában is. A DREAM_CONFIDENCE-t ez a változat nem
    /// írja — ahhoz `record_dream_cycle_with` kell a ciklus
    /// mérőszámaival.
    pub fn record_dream_cycle(path: &Path) -> io::Result<()> {
        Self::record_dream_cycle_with(path, &DreamOutcome { confidence: None })
    }

    /// Mint `record_dream_cycle`, plusz DREAM_CONFIDENCE a ciklus
    /// mérőszámaiból (`Some` esetén; `None` a mezőt változatlanul
    /// hagyja — nincs miből számolni).
    pub fn record_dream_cycle_with(path: &Path, outcome: &DreamOutcome) -> io::Result<()> {
        let mut bus = Self::load_or_new(path);
        bus.note_dream_cycle();
        if let Some(confidence) = outcome.confidence {
            bus.set_dream_confidence(confidence);
        }
        if let Some(dir) = path.parent() {
            if let Some(meaning) = latest_reverie_meaning(dir) {
                bus.set_dream_text(&meaning);
            }
        }
        bus.tick();
        bus.freeze(path)
    }

    /// Csak a DREAM_TEXT frissítése az utolsó reverie-bejegyzésből
    /// (álomkép-regisztráció / daydream után), tick + freeze nélkül
    /// — a hívó a saját ciklusában tickel / fagyaszt. Ha nincs
    /// reverie-bejegyzés, nem ír semmit.
    pub fn record_dream_text(path: &Path, text: &str) -> io::Result<()> {
        let mut bus = Self::load_or_new(path);
        bus.set_dream_text(text);
        bus.tick();
        bus.freeze(path)
    }

    /// Egy álom-ciklus erősítési aránya a `DreamCycle` mérőszámaiból:
    /// `strengthened / (strengthened + pruned)`, [0, 1]-re vágva.
    /// `None`, ha a ciklusban sem erősítés, sem vágás nem történt —
    /// ilyenkor a DREAM_CONFIDENCE mező változatlan marad.
    pub fn dream_confidence_from_cycle(strengthened_pairs: u32, pruned_pairs: u32) -> Option<f32> {
        let total = strengthened_pairs.checked_add(pruned_pairs)?;
        if total == 0 {
            return None;
        }
        Some((strengthened_pairs as f32 / total as f32).clamp(0.0, 1.0))
    }

    /// Genome slot `slot` (0..123) `byte_off` (0..64, 4-re kerekítve nem
    /// kell) bájtján lévő f32. Érvénytelen slot/offszet esetén 0.0.
    pub fn genome_f32(&self, slot: usize, byte_off: usize) -> f32 {
        match genome_offset(slot, byte_off) {
            Some(off) => self.read_f32(off),
            None => 0.0,
        }
    }

    pub fn set_genome_f32(&mut self, slot: usize, byte_off: usize, value: f32) {
        if let Some(off) = genome_offset(slot, byte_off) {
            self.write_f32(off, value);
        }
    }

    /// Genome slot `slot` `byte_off` bájtján lévő u32. Érvénytelen
    /// slot/offszet esetén 0.
    pub fn genome_u32(&self, slot: usize, byte_off: usize) -> u32 {
        match genome_offset(slot, byte_off) {
            Some(off) => self.read_u32(off),
            None => 0,
        }
    }

    pub fn set_genome_u32(&mut self, slot: usize, byte_off: usize, value: u32) {
        if let Some(off) = genome_offset(slot, byte_off) {
            self.write_u32(off, value);
        }
    }

    /// Genome slot `slot` `byte_off` bájtján lévő u64. Érvénytelen
    /// slot/offszet esetén 0.
    pub fn genome_u64(&self, slot: usize, byte_off: usize) -> u64 {
        match genome_offset(slot, byte_off) {
            Some(off) => self.read_u64(off),
            None => 0,
        }
    }

    pub fn set_genome_u64(&mut self, slot: usize, byte_off: usize, value: u64) {
        if let Some(off) = genome_offset(slot, byte_off) {
            self.write_u64(off, value);
        }
    }

    /// Genome slot 0, +0: etika.
    pub fn genome_ethics(&self) -> f32 {
        self.read_f32(GENOME_ETHICS_OFFSET)
    }
    pub fn set_genome_ethics(&mut self, v: f32) {
        self.write_f32(GENOME_ETHICS_OFFSET, v);
    }

    // ——— Cryo: freeze / thaw ———

    /// A busz lefagyasztása kapszulába: a teljes 8128 bájt egy bináris fájlba.
    pub fn freeze(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(path, self.as_bytes())
    }

    /// Felolvasztás induláskor. Hibát ad, ha a fájl hiányzik, rövid/hosszú,
    /// vagy a MAGIC / VERSION nem stimmel — ilyenkor nem szabad csendben
    /// új buszt gyártani a régi helyett.
    pub fn thaw(path: &Path) -> io::Result<Self> {
        let bytes = fs::read(path)?;
        Self::from_bytes(&bytes).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "state_bus capsule invalid (expected 8128 bytes, MAGIC RONGYASS, VERSION {} or 1 to migrate): {}",
                    VERSION,
                    path.display()
                ),
            )
        })
    }

    /// Betöltés, ha van érvényes kapszula; különben új busz alapértékekkel.
    /// Ez az indulási útvonal: a gondolat ott folytatódik, ahol lefagyott.
    pub fn load_or_new(path: &Path) -> Self {
        Self::thaw(path).unwrap_or_else(|_| Self::new())
    }
}

/// Egy recall mérhető eredménye. Az `strengths` a mutatott top-k
/// találatok erőssége, [0, 1]-re normálva, nagyobb = jobb találat:
/// távolság-alapú felületen `1 / (1 + distance)`, hasonlóság-alapú
/// felületen a (vágott) relevancia-pontszám. A sorrend a mutatott
/// sorrend: `strengths[0]` a legjobb találat.
#[derive(Debug, Clone, Default)]
pub struct RecallOutcome {
    /// A mutatott találatok száma.
    pub hits: u32,
    /// A mutatott találatok erőssége, legjobb elöl.
    pub strengths: Vec<f32>,
    /// A top-1 (legközelebbi, mutatott) találat adatai (`None`, ha
    /// nem volt találat, vagy a hívó nem tudja a blokk-indexet).
    pub top: Option<TopHit>,
    /// A fő-index blokkjainak száma a recall idején.
    pub total_blocks: u32,
    /// A mutatott találatok közül a legmélyebb mélység (`None`, ha nem
    /// volt találat, vagy a hívó nem méri). Tájékoztató mező —
    /// `record_recall` a top-1 mélységét jegyzi a buszon.
    pub max_depth: Option<u32>,
    /// A Hebbian-aktivációk energia-összege (`None`, ha a hívó nem
    /// töltötte be a Hebbian-állapotot — a busz nem nyit meg
    /// aktivációs fájlokat a recall útvonalon).
    pub hebbian_energy: Option<f64>,
    /// A "forró" blokkok száma (Hebbian-energia > 0.1).
    pub hebbian_blocks: Option<u32>,
    /// 1, ha van ismert rezonancia-pulzus (`None` = változatlan).
    pub colony_active: Option<u32>,
    /// Az ismert rezonancia-pulzusok száma (kimenő + bejövő).
    pub colony_pulses: Option<u32>,
}

/// A top-1 találat mérhető adatai a MEM-sávhoz.
#[derive(Debug, Clone, Copy, Default)]
pub struct TopHit {
    /// Blokk-index: fő-index találatnál a blokk indexe, append-log
    /// találatnál `1_000_000 + append_idx`.
    pub block_index: u32,
    /// A találat rétege (`layer_id`).
    pub layer: u32,
    /// A találat mélysége.
    pub depth: u32,
    /// A recall eseményének ideje ms-ben (nem a blokk keletkezési
    /// ideje — az index nem tárol blokkonkénti időbélyeget).
    pub timestamp_ms: u64,
    /// A találat erőssége (`1 / (1 + distance)`, illetve a vágott
    /// relevancia-pontszám).
    pub score: f32,
}

impl TopHit {
    pub fn new(block_index: u32, layer: u32, depth: u32, score: f32) -> Self {
        Self {
            block_index,
            layer,
            depth,
            timestamp_ms: now_ms(),
            score: score.clamp(0.0, 1.0),
        }
    }
}

/// Egy álom-ciklus mérhető eredménye a DREAM-sávhoz. A szöveg nem
/// része: a `DREAM_TEXT` mindig az utolsó reverie-bejegyzésből jön
/// (lásd `record_dream_cycle_with`).
#[derive(Debug, Clone, Default)]
pub struct DreamOutcome {
    /// Az álom-ciklus erősítési aránya
    /// (`strengthened / (strengthened + pruned)`); `None`, ha a
    /// ciklusban sem erősítés, sem vágás nem történt.
    pub confidence: Option<f32>,
}

/// Egy store mérhető eredménye.
#[derive(Debug, Clone, Default)]
pub struct StoreOutcome {
    /// Hány memória íródott (több-páros store-nál > 1).
    pub count: u32,
    /// A réteg azonosítója, ahova írtunk (`None`, ha vegyes / ismeretlen).
    pub layer_id: Option<u32>,
    /// A tárolt szöveg auto-mélysége (`None`, ha vegyes / ismeretlen).
    pub depth: Option<u32>,
}

fn genome_offset(slot: usize, byte_off: usize) -> Option<usize> {
    if slot >= GENOME_SLOT_COUNT || byte_off + 4 > GENOME_SLOT_SIZE {
        return None;
    }
    Some(GENOME_START + slot * GENOME_SLOT_SIZE + byte_off)
}

/// Az utolsó reverie-bejegyzés jelentése (`output/reverie.bin`),
/// vagy `None`, ha nincs bejegyzés / nem olvasható a ledger.
/// Álomtartalom, nem tény.
fn latest_reverie_meaning(output_dir: &Path) -> Option<String> {
    crate::reverie::load_entries(output_dir)
        .last()
        .map(|e| e.meaning.clone())
        .filter(|m| !m.trim().is_empty())
}

/// (CONFIDENCE, FOCUS, COHERENCE) a top-k találatok erősségéből.
///
/// `strengths` [0, 1]-re normált, nagyobb = jobb, legjobb elöl.
/// Üres listánál `None` (nincs miből számolni). Egy találatnál a
/// FOCUS és a COHERENCE is 1.0: a teljes súly egy helyen van, és
/// nincs szórás.
fn strength_stats(strengths: &[f32]) -> Option<(f32, f32, f32)> {
    let first = *strengths.first()?;
    let clamped: Vec<f32> = strengths.iter().map(|s| s.clamp(0.0, 1.0)).collect();
    let confidence = first.clamp(0.0, 1.0);
    let sum: f32 = clamped.iter().sum();
    let focus = if sum > 0.0 { confidence / sum } else { 1.0 };
    let mean = sum / clamped.len() as f32;
    let var: f32 = clamped
        .iter()
        .map(|s| {
            let d = *s - mean;
            d * d
        })
        .sum::<f32>()
        / clamped.len() as f32;
    let coherence = if mean > 0.0 {
        (1.0 - var.sqrt() / mean).clamp(0.0, 1.0)
    } else {
        1.0
    };
    Some((confidence, focus, coherence))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_is_8128_and_offsets_do_not_overlap() {
        assert_eq!(BUS_SIZE, 8128);
        assert_eq!(VERSION, 2);
        // A nevesített mezők sorrendben, átfedés nélkül:
        let spans: &[(usize, usize)] = &[
            (MAGIC_OFFSET, 8),
            (VERSION_OFFSET, 4),
            (TICK_OFFSET, 8),
            (TIMESTAMP_OFFSET, 8),
            (TENSION_OFFSET, 4),
            (FOCUS_OFFSET, 4),
            (FRUSTRATION_OFFSET, 4),
            (CONFIDENCE_OFFSET, 4),
            (PSI_FREQUENCY_OFFSET, 4),
            (PSI_PHASE_OFFSET, 4),
            (PSI_AMPLITUDE_OFFSET, 4),
            (PSI_PHI_OFFSET, 4),
            (AWARENESS_OFFSET, 4),
            (ACTIVE_LAYER_OFFSET, 4),
            (VALENCE_OFFSET, 4),
            (AROUSAL_OFFSET, 4),
            (EMOTION_ID_OFFSET, 4),
            (COHERENCE_OFFSET, 4),
            (IDENTITY_STABILITY_OFFSET, 4),
            (MEM_BLOCK_INDEX_OFFSET, 4),
            (MEM_LAYER_OFFSET, 4),
            (MEM_DEPTH_OFFSET, 4),
            (MEM_TIMESTAMP_OFFSET, 8),
            (MEM_SCORE_OFFSET, 4),
            (MEM_TOTAL_OFFSET, 4),
            (DREAM_CONFIDENCE_OFFSET, 4),
            (DREAM_ACTIVE_OFFSET, 4),
            (DREAM_TEXT_OFFSET, DREAM_TEXT_LEN),
            (DREAM_LAST_MS_OFFSET, 8),
            (HEBBIAN_ENERGY_OFFSET, 8),
            (HEBBIAN_BLOCKS_OFFSET, 4),
            (COLONY_ACTIVE_OFFSET, 4),
            (COLONY_PULSES_OFFSET, 4),
            (MEM_RECALLS_OFFSET, 4),
            (MEM_STORES_OFFSET, 4),
            (MEM_HITS_OFFSET, 4),
            (MEM_MISSES_OFFSET, 4),
            (MEM_ACTIVE_OFFSET, 4),
            (DREAM_CYCLES_OFFSET, 4),
        ];
        for w in spans.windows(2) {
            assert!(
                w[0].0 + w[0].1 <= w[1].0,
                "overlap: {:?} vs {:?}",
                w[0],
                w[1]
            );
        }
        assert_eq!(
            GENOME_START + GENOME_SLOT_COUNT * GENOME_SLOT_SIZE,
            BUS_SIZE
        );
        assert_eq!(GENOME_SLOT_COUNT, 123);
    }

    #[test]
    fn v1_capsule_migrates_losslessly_to_v2() {
        // Kézzel épített v1 kapszula ismert értékekkel (a v1
        // elrendezés szerint: MEM_TOTAL 92, MEM_ACTIVE 96,
        // MEM_RECALLS 100, MEM_STORES 104, MEM_HITS 108,
        // MEM_MISSES 112, MEM_DEPTH 116, DREAM_CYCLES 124,
        // DREAM_ACTIVE 128, DREAM_LAST_MS 132).
        let mut v1 = [0u8; BUS_SIZE];
        v1[MAGIC_OFFSET..MAGIC_OFFSET + 8].copy_from_slice(&MAGIC.to_le_bytes());
        v1[VERSION_OFFSET..VERSION_OFFSET + 4].copy_from_slice(&1u32.to_le_bytes());
        v1[TICK_OFFSET..TICK_OFFSET + 8].copy_from_slice(&316u64.to_le_bytes());
        v1[TIMESTAMP_OFFSET..TIMESTAMP_OFFSET + 8]
            .copy_from_slice(&1_796_939_249_147u64.to_le_bytes());
        v1[TENSION_OFFSET..TENSION_OFFSET + 4].copy_from_slice(&0.4f32.to_le_bytes());
        v1[92..96].copy_from_slice(&3728u32.to_le_bytes()); // MEM_TOTAL
        v1[96..100].copy_from_slice(&7u32.to_le_bytes()); // MEM_ACTIVE
        v1[100..104].copy_from_slice(&37u32.to_le_bytes()); // MEM_RECALLS
        v1[104..108].copy_from_slice(&2u32.to_le_bytes()); // MEM_STORES
        v1[108..112].copy_from_slice(&10u32.to_le_bytes()); // MEM_HITS
        v1[112..116].copy_from_slice(&3u32.to_le_bytes()); // MEM_MISSES
        v1[116..120].copy_from_slice(&4u32.to_le_bytes()); // MEM_DEPTH
        v1[124..128].copy_from_slice(&9u32.to_le_bytes()); // DREAM_CYCLES
        v1[128..132].copy_from_slice(&1u32.to_le_bytes()); // DREAM_ACTIVE
        v1[132..140].copy_from_slice(&1_796_939_235_127u64.to_le_bytes()); // DREAM_LAST_MS
        v1[HEBBIAN_ENERGY_OFFSET..HEBBIAN_ENERGY_OFFSET + 8]
            .copy_from_slice(&52.0f64.to_le_bytes());
        v1[GENOME_ETHICS_OFFSET..GENOME_ETHICS_OFFSET + 4].copy_from_slice(&0.825f32.to_le_bytes());

        assert!(SpineBus::is_v1_bytes(&v1));
        let bus = SpineBus::from_bytes(&v1).expect("v1 must migrate");
        assert!(bus.is_valid());
        assert_eq!(bus.read_u32(VERSION_OFFSET), 2);
        assert_eq!(bus.tick_count(), 316);
        assert_eq!(bus.timestamp_ms(), 1_796_939_249_147);
        assert_eq!(bus.tension(), 0.4);
        assert_eq!(bus.mem_total(), 3728);
        assert_eq!(bus.mem_active(), 7);
        assert_eq!(bus.mem_recalls(), 37);
        assert_eq!(bus.mem_stores(), 2);
        assert_eq!(bus.mem_hits(), 10);
        assert_eq!(bus.mem_misses(), 3);
        assert_eq!(bus.mem_depth(), 4);
        assert_eq!(bus.dream_cycles(), 9);
        assert_eq!(bus.dream_active(), 1);
        assert_eq!(bus.dream_last_ms(), 1_796_939_235_127);
        assert_eq!(bus.hebbian_energy(), 52.0);
        assert_eq!(bus.genome_ethics(), 0.825);
        // Az új v2 mezők 0 / üresek a migráció után:
        assert_eq!(bus.mem_block_index(), 0);
        assert_eq!(bus.mem_layer(), 0);
        assert_eq!(bus.mem_timestamp(), 0);
        assert_eq!(bus.mem_score(), 0.0);
        assert_eq!(bus.dream_confidence(), 0.0);
        assert_eq!(bus.dream_text(), "");
        // A migrált busz freeze/thaw-körön át v2 marad:
        let dir = std::env::temp_dir().join("microscope-spine-bus-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("migrated.bin");
        bus.freeze(&path).unwrap();
        let back = SpineBus::thaw(&path).unwrap();
        assert_eq!(back, bus);
        assert_eq!(back.mem_recalls(), 37);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn thaw_rejects_bad_capsule_but_accepts_v1() {
        let dir = std::env::temp_dir().join("microscope-spine-bus-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("bad2.bin");
        std::fs::write(&path, b"too short").unwrap();
        assert!(SpineBus::thaw(&path).is_err());
        let mut good = SpineBus::new().to_vec();
        good[0] = b'X'; // sérült MAGIC
        std::fs::write(&path, &good).unwrap();
        assert!(SpineBus::thaw(&path).is_err());
        assert!(SpineBus::from_bytes(&good).is_none());
        // Ismeretlen verzió (3) sem fogadható el:
        let mut v3 = SpineBus::new().to_vec();
        v3[VERSION_OFFSET..VERSION_OFFSET + 4].copy_from_slice(&3u32.to_le_bytes());
        std::fs::write(&path, &v3).unwrap();
        assert!(SpineBus::thaw(&path).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn dream_text_is_truncated_at_utf8_boundary_and_nul_padded() {
        let mut b = SpineBus::new();
        b.set_dream_text("árvíztűrő tükörfúrógép — álom");
        let back = b.dream_text();
        assert!(back.as_bytes().len() <= DREAM_TEXT_LEN - 1);
        assert!(back.starts_with("árvíztűrő"));
        // Hosszú szöveg 47 bájtra vágódik, érvényes UTF-8 marad:
        b.set_dream_text(&"á".repeat(100));
        assert_eq!(b.dream_text().chars().count(), 23); // 23 × 2 bájt = 46
        b.set_dream_text("");
        assert_eq!(b.dream_text(), "");
    }

    #[test]
    fn dream_confidence_ratio_is_measured_not_invented() {
        assert_eq!(SpineBus::dream_confidence_from_cycle(123, 0), Some(1.0));
        assert_eq!(SpineBus::dream_confidence_from_cycle(0, 5), Some(0.0));
        assert_eq!(SpineBus::dream_confidence_from_cycle(3, 1), Some(0.75));
        assert_eq!(SpineBus::dream_confidence_from_cycle(0, 0), None);
    }

    #[test]
    fn defaults_match_the_spec() {
        let b = SpineBus::new();
        assert!(b.is_valid());
        assert_eq!(b.tick_count(), 0);
        assert_eq!(b.confidence(), 0.5);
        assert_eq!(b.coherence(), 1.0);
        assert_eq!(b.identity_stability(), 1.0);
        assert_eq!(b.genome_ethics(), 1.0);
        assert_eq!(b.read_u64(MAGIC_OFFSET), MAGIC);
        assert_eq!(&b.as_bytes()[0..8], b"RONGYASS");
    }

    #[test]
    fn tick_increments_and_refreshes_timestamp() {
        let mut b = SpineBus::new();
        let t0 = b.timestamp_ms();
        b.tick();
        b.tick();
        assert_eq!(b.tick_count(), 2);
        assert!(b.timestamp_ms() >= t0);
        // A tick semmi mást nem változtat:
        assert_eq!(b.confidence(), 0.5);
        assert_eq!(b.coherence(), 1.0);
    }

    #[test]
    fn raw_f32_roundtrip_and_out_of_bounds_is_safe() {
        let mut b = SpineBus::new();
        b.write_f32(PSI_PHI_OFFSET, 3.25);
        assert_eq!(b.read_f32(PSI_PHI_OFFSET), 3.25);
        b.write_f32(BUS_SIZE, 1.0); // határon kívül: nem ír, nem pánikol
        assert_eq!(b.read_f32(BUS_SIZE), 0.0);
        b.write_f32(FOCUS_OFFSET, -0.5);
        assert_eq!(b.focus(), -0.5);
    }

    #[test]
    fn genome_slots_are_independent() {
        let mut b = SpineBus::new();
        b.set_genome_f32(0, 4, 0.25);
        b.set_genome_f32(122, 60, 9.5);
        b.set_genome_f32(123, 0, 1.0); // érvénytelen slot: nem ír
        assert_eq!(b.genome_f32(0, 4), 0.25);
        assert_eq!(b.genome_f32(122, 60), 9.5);
        assert_eq!(b.genome_f32(123, 0), 0.0);
        assert_eq!(b.genome_ethics(), 1.0); // slot 0 +0 érintetlen
    }

    #[test]
    fn freeze_thaw_preserves_everything() {
        let dir = std::env::temp_dir().join("microscope-spine-bus-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("state_bus.bin");
        let mut b = SpineBus::new();
        b.tick();
        b.tick();
        b.tick();
        b.set_tension(0.7);
        b.set_focus(0.9);
        b.set_genome_f32(5, 8, 2.5);
        b.note_recall();
        b.note_store();
        b.freeze(&path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 8128);
        let back = SpineBus::thaw(&path).unwrap();
        assert_eq!(back, b);
        assert_eq!(back.tick_count(), 3);
        assert_eq!(back.mem_recalls(), 1);
        assert_eq!(back.mem_stores(), 1);
        // "Újraindítás": a felolvasztott busz onnan tickel tovább.
        let mut back = back;
        back.tick();
        assert_eq!(back.tick_count(), 4);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn record_recall_writes_counters_and_measured_fields() {
        let dir = std::env::temp_dir().join("microscope-spine-bus-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("record_recall.bin");
        let _ = std::fs::remove_file(&path);
        // Távolságok (kisebb = jobb) → erősség 1/(1+d): [0.9, 0.5, ~0.33].
        let top = TopHit::new(1234, 2, 5, 0.9);
        let outcome = RecallOutcome {
            hits: 3,
            strengths: vec![0.9, 0.5, 1.0 / 3.0],
            top: Some(top),
            total_blocks: 42,
            hebbian_energy: Some(52.0),
            hebbian_blocks: Some(52),
            colony_active: Some(1),
            colony_pulses: Some(4),
            ..Default::default()
        };
        SpineBus::record_recall(&path, &outcome).unwrap();
        let bus = SpineBus::thaw(&path).unwrap();
        assert_eq!(bus.tick_count(), 1);
        assert_eq!(bus.mem_recalls(), 1);
        assert_eq!(bus.mem_hits(), 3);
        assert_eq!(bus.mem_misses(), 0);
        assert_eq!(bus.mem_total(), 42);
        assert_eq!(bus.mem_block_index(), 1234);
        assert_eq!(bus.mem_layer(), 2);
        assert_eq!(bus.mem_depth(), 5);
        assert!((bus.mem_score() - 0.9).abs() < 1e-6);
        assert!(bus.mem_timestamp() > 0);
        assert_eq!(bus.hebbian_energy(), 52.0);
        assert_eq!(bus.hebbian_blocks(), 52);
        assert_eq!(bus.colony_active(), 1);
        assert_eq!(bus.colony_pulses(), 4);
        assert!((bus.confidence() - 0.9).abs() < 1e-6);
        // FOCUS = 0.9 / (0.9 + 0.5 + 1/3) ≈ 0.519; COHERENCE ∈ (0, 1).
        let focus = 0.9 / (0.9 + 0.5 + 1.0 / 3.0);
        assert!((bus.focus() - focus).abs() < 1e-6);
        assert!(bus.coherence() > 0.0 && bus.coherence() < 1.0);
        // Második recall: a számlálók nőnek, a mezők a legutóbbi recallt tükrözik.
        let miss = RecallOutcome {
            hits: 0,
            strengths: vec![],
            top: None,
            total_blocks: 42,
            ..Default::default()
        };
        SpineBus::record_recall(&path, &miss).unwrap();
        let bus = SpineBus::thaw(&path).unwrap();
        assert_eq!(bus.tick_count(), 2);
        assert_eq!(bus.mem_recalls(), 2);
        assert_eq!(bus.mem_hits(), 3);
        assert_eq!(bus.mem_misses(), 1);
        assert_eq!(bus.confidence(), 0.0);
        assert_eq!(bus.mem_score(), 0.0);
        // Találat nélkülnél a FOCUS / COHERENCE és a top-1 mezők változatlanok.
        assert!((bus.focus() - focus).abs() < 1e-6);
        assert_eq!(bus.mem_block_index(), 1234);
        assert_eq!(bus.mem_depth(), 5);
        // HEBBIAN / COLONY `None` esetén változatlan marad:
        assert_eq!(bus.hebbian_energy(), 52.0);
        assert_eq!(bus.colony_pulses(), 4);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn record_store_writes_layer_and_depth() {
        let dir = std::env::temp_dir().join("microscope-spine-bus-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("record_store.bin");
        let _ = std::fs::remove_file(&path);
        SpineBus::record_store(
            &path,
            &StoreOutcome {
                count: 2,
                layer_id: Some(1),
                depth: Some(4),
            },
        )
        .unwrap();
        let bus = SpineBus::thaw(&path).unwrap();
        assert_eq!(bus.tick_count(), 1);
        assert_eq!(bus.mem_stores(), 2);
        assert_eq!(bus.active_layer(), 1);
        assert_eq!(bus.mem_depth(), 4);
        // Réteg / mélység nélkül csak a számláló mozog.
        SpineBus::record_store(
            &path,
            &StoreOutcome {
                count: 1,
                layer_id: None,
                depth: None,
            },
        )
        .unwrap();
        let bus = SpineBus::thaw(&path).unwrap();
        assert_eq!(bus.mem_stores(), 3);
        assert_eq!(bus.active_layer(), 1);
        assert_eq!(bus.mem_depth(), 4);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn record_dream_cycle_matches_cli_dream_branch() {
        let dir = std::env::temp_dir().join("microscope-spine-bus-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("record_dream.bin");
        let _ = std::fs::remove_file(&path);
        SpineBus::record_dream_cycle(&path).unwrap();
        let bus = SpineBus::thaw(&path).unwrap();
        assert_eq!(bus.dream_cycles(), 1);
        assert_eq!(bus.dream_active(), 1);
        assert_eq!(bus.tick_count(), 1);
        assert!(bus.dream_last_ms() > 0);
        assert_eq!(bus.dream_confidence(), 0.0); // ciklus-mérőszám nélkül nem íródik
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 8128);
        // Mérőszámmal: a confidence a strengthened/(strengthened+pruned).
        SpineBus::record_dream_cycle_with(
            &path,
            &DreamOutcome {
                confidence: SpineBus::dream_confidence_from_cycle(123, 0),
            },
        )
        .unwrap();
        let bus = SpineBus::thaw(&path).unwrap();
        assert_eq!(bus.dream_cycles(), 2);
        assert_eq!(bus.dream_confidence(), 1.0);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn strength_stats_is_empty_none_and_single_hit_is_one() {
        assert_eq!(strength_stats(&[]), None);
        assert_eq!(strength_stats(&[0.7]), Some((0.7, 1.0, 1.0)));
        // Egyforma erősség: FOCUS = 1/k, COHERENCE = 1.0.
        let (c, f, coh) = strength_stats(&[0.5, 0.5]).unwrap();
        assert_eq!((c, f, coh), (0.5, 0.5, 1.0));
    }
}
