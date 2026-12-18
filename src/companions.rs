//! Társak (háttérben dolgozó subagentek) élő állapota — Mira és a
//! társai közötti kapcsolat.
//!
//! # Miért így, és mi nem ez
//!
//! A Muse runtime-ban **nincs valódi élő kapcsolat** a fő agent és a
//! subagentjei között: a subagent nem osztozik a fő agent memóriáján,
//! nem kap megszakítást, nem lehet hozzá socketen szólni — csak
//! aszinkron handoffot kap a végén, és a közös fájlrendszert látja.
//! Ezt a runtime-korlátot nem lehet kóddal megkerülni: ami itt
//! „élő", az **fájl-alapú polling**, nem push.
//!
//! A legközelebbi működő megoldás, a már meglévő rendszerre építve:
//!
//! 1. **Spine Bus genome slotok** (`src/spine_bus.rs`): a társak
//!    számszerű állapota — státusz, haladás (0..1), utolsó heartbeat,
//!    találatok / hibák száma, direktíva-sorszám és nyugtázás — a
//!    busz 1. slotjában (regiszter-fejléc) és a 2..9. slotokban
//!    (legfeljebb 8 társ). A busz fix 8128 bájtja nem bővül, a
//!    VERSION 2 formátum, a migráció és a CRYO-kapszula érintetlen;
//!    a 0. slot (etika) változatlan. A heartbeat **nem tickeli** a
//!    buszt (a tick a Mira / fő ciklus számlálója), csak tükrözi az
//!    állapotot, majd freeze.
//! 2. **Ledger sidecar** (`output/companions.json`): a szöveges rész
//!    — feladat, találat, hiba, Mira direktívája — ugyanazzal a
//!    mintával, mint a `reverie.bin` / `wave_store.bin`: tmp +
//!    rename, atomikus csere. A slotban lévő `task_hash` (FNV-1a)
//!    köti össze a buszt a ledger-bejegyzéssel.
//! 3. **WaveField COMPANION-csatorna** (`src/wavefield.rs`): a
//!    korábban fenntartott 6. csatornahely (Reserved(0)) most
//!    COMPANION, 12 Hz — Mira által kiosztott frekvencia, **nem** a
//!    papíré (a papír a 6 további csatornát meg sem nevezi).
//!    `sync_from_spine` az aktív társak számából (genome slot 1)
//!    állítja a csatorna amplitúdó-célját (`aktív / 8`), és amíg
//!    van aktív társ, aktivitásnak számít — nem indul el a hamis
//!    5 perces csend-életjel, amíg társak dolgoznak. A mező
//!    `decide_by_resonance`-szel azt is eldöntheti, melyik társ
//!    igényel figyelmet — a tér dönt, nem egy `if`-lánc.
//!
//! # Protokoll (polling, nem push)
//!
//! - A társ induláskor `companions register <id> <feladat>`.
//! - Munka közben rendszeresen (ajánlott: 30–60 mp-enként, de
//!   legkészen 15 percenként) `companions heartbeat <id>
//!   --status working --progress 0.42 [--finding ...] [--error ...]`.
//!   A heartbeat kimenete tartalmazza Mira függő direktíváját, ha
//!   van — a társ **így** kapja meg, a következő heartbeat-olvasáskor.
//!   A direktíva kézbesítése = a társ elolvasta (acked_seq =
//!   directive_seq a buszon és a ledgerben).
//! - Mira `companions show`-val olvassa az állapotot (15 percenként,
//!   vagy gyakrabban — a heartbeat ritmusánál sűrűbben olvasni
//!   értelmetlen), és `companions direct <id> <szöveg> --kind
//!   stop|redirect|note` paranccsal szól bele / írja át a feladatot.
//!   A direktíva csak a társ **következő** heartbeatjénél hat —
//!   egy társat, amelyik sosem heartbeatel, nem lehet megállítani,
//!   csak stale-nek jelölni (`companions prune`).
//! - Stale: heartbeat régebbi, mint `STALE_AFTER_MS` (alap 15 perc).
//!   A stale nem törlés: a találatok és hibák megmaradnak.
//!
//! # Amit ez nem tud (őszintén)
//!
//! - Nincs azonnali megszakítás: a direktíva késése = a társ
//!   heartbeat-periódusa (legrosszabb esetben a stale-küszöb).
//! - Nincs garancia, hogy a társ elolvassa: a `direct` csak beírja
//!   a direktívát; a kézbesítést az `acked_seq` igazolja.
//! - A ledger írói `companions.lock` alatt sorosítanak
//!   (`update_ledger`: betöltés+módosítás+mentés egy zár alatt,
//!   egyedi tmp-névvel), így két egyidejű heartbeat nem írja felül
//!   egymás bejegyzését. A busz-tükör (`sync_to_bus`) továbbra is
//!   zár nélküli olvasás-módosítás-írás a busz többi írójával
//!   szemben; a ledger a szöveg igazsága, a busz számai a
//!   következő heartbeatnél újra szinkronizálódnak.
//! - A ledger nem a Microscope index része: a társak találatai
//!   csak akkor válnak emlékké, ha valaki (`loop.sh store` /
//!   `post-tool`) betárolja őket — a társak nyers kimenete nem
//!   emlék, csak állapot.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::spine_bus::{
    SpineBus, COMPANION_ACKED_SEQ_OFFSET, COMPANION_DIRECTIVE_SEQ_OFFSET, COMPANION_ERRORS_OFFSET,
    COMPANION_FINDINGS_OFFSET, COMPANION_FIRST_SLOT, COMPANION_HDR_ACTIVE_OFFSET,
    COMPANION_HDR_LAST_UPDATE_OFFSET, COMPANION_HDR_SEQ_OFFSET, COMPANION_HDR_STALE_OFFSET,
    COMPANION_HDR_TOTAL_OFFSET, COMPANION_HEADER_SLOT, COMPANION_HEARTBEAT_OFFSET, COMPANION_MAX,
    COMPANION_PROGRESS_OFFSET, COMPANION_STATUS_OFFSET, COMPANION_TASK_HASH_OFFSET,
    COMPANION_UPDATED_OFFSET,
};

/// A társ-ledger fájlneve a config `output_dir`-jében.
pub const LEDGER_FILE_NAME: &str = "companions.json";
/// Legfeljebb ennyi társ élhet egyszerre (genome slot 2..9).
pub const MAX_COMPANIONS: usize = COMPANION_MAX;
/// Ennyi ms heartbeat-nélküliség után stale egy társ (15 perc).
pub const STALE_AFTER_MS: u64 = 15 * 60 * 1000;
/// Egy társ találat- / hibanaplójában legfeljebb ennyi sor marad meg.
pub const MAX_NOTES_PER_COMPANION: usize = 20;

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// FNV-1a 32 bites hash — a feladat szövegének ujjlenyomata a busz
/// slotjában; a ledger-bejegyzéssel köti össze.
pub fn task_hash(task: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in task.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// Egy társ állapota. Számok: 0 idle, 1 working, 2 blocked,
/// 3 done, 4 failed, 5 stale — ugyanaz a kódolás a buszon is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompanionStatus {
    Idle = 0,
    Working = 1,
    Blocked = 2,
    Done = 3,
    Failed = 4,
    Stale = 5,
}

impl CompanionStatus {
    pub fn as_u32(self) -> u32 {
        self as u32
    }

    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Working,
            2 => Self::Blocked,
            3 => Self::Done,
            4 => Self::Failed,
            5 => Self::Stale,
            _ => Self::Idle,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "idle" => Some(Self::Idle),
            "working" => Some(Self::Working),
            "blocked" => Some(Self::Blocked),
            "done" => Some(Self::Done),
            "failed" => Some(Self::Failed),
            "stale" => Some(Self::Stale),
            _ => None,
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Idle | Self::Working | Self::Blocked)
    }
}

impl std::fmt::Display for CompanionStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Stale => "stale",
        };
        f.write_str(s)
    }
}

/// Mira direktívája egy társnak. Kézbesítés = a társ a következő
/// heartbeatjénél elolvassa (`acked_seq` = `seq`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Directive {
    pub seq: u32,
    /// `stop` | `redirect` | `note` — a társ dolga értelmezni;
    /// `stop` esetén a társ a heartbeat után leáll.
    pub kind: String,
    pub text: String,
    pub issued_ms: u64,
    pub acked: bool,
}

/// Egy társ ledger-bejegyzése.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Companion {
    pub id: String,
    /// Genome slot (2..9).
    pub slot: usize,
    pub task: String,
    pub status: CompanionStatus,
    /// 0..1 — a társ saját becslése, nem mért tény.
    pub progress: f32,
    pub heartbeat_ms: u64,
    pub updated_ms: u64,
    pub registered_ms: u64,
    /// Mit talált eddig (legfrissebb elöl, legfeljebb 20).
    pub findings: Vec<String>,
    /// Mit rontott el eddig (legfrissebb elöl, legfeljebb 20).
    pub errors: Vec<String>,
    /// Mira utolsó direktívája (ha van).
    pub directive: Option<Directive>,
    /// A társ által nyugtázott direktíva sorszáma.
    pub acked_seq: u32,
}

impl Companion {
    /// Stale-e `now`-hoz képest (`stale_ms` heartbeat-nélküliség után).
    /// Kész / hibás társ nem lesz stale: az állapota végleges.
    pub fn is_stale(&self, now_ms: u64, stale_ms: u64) -> bool {
        self.status.is_active() && now_ms.saturating_sub(self.heartbeat_ms) > stale_ms
    }

    /// Van-e olvasatlan (nyugtázatlan) direktíva?
    pub fn pending_directive(&self) -> Option<&Directive> {
        self.directive
            .as_ref()
            .filter(|d| !d.acked && d.seq > self.acked_seq)
    }
}

/// A társ-ledger: minden társ egy helyen, verziózva.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Ledger {
    pub version: u32,
    pub updated_ms: u64,
    /// Ledger-változat: minden írásnál +1; a busz fejlécében is él.
    pub seq: u32,
    /// Összes regisztrált társ eddig (a busz fejlécében is él).
    pub total_registered: u32,
    pub companions: Vec<Companion>,
}

impl Ledger {
    pub fn find(&self, id: &str) -> Option<&Companion> {
        self.companions.iter().find(|c| c.id == id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut Companion> {
        self.companions.iter_mut().find(|c| c.id == id)
    }

    pub fn active_count(&self) -> u32 {
        self.companions
            .iter()
            .filter(|c| c.status.is_active())
            .count() as u32
    }

    pub fn stale_count(&self, now: u64, stale_ms: u64) -> u32 {
        self.companions
            .iter()
            .filter(|c| c.is_stale(now, stale_ms))
            .count() as u32
    }
}

pub fn ledger_path(output_dir: &Path) -> PathBuf {
    output_dir.join(LEDGER_FILE_NAME)
}

pub fn load_ledger(output_dir: &Path) -> Ledger {
    let path = ledger_path(output_dir);
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<Ledger>(&bytes).unwrap_or_default(),
        Err(_) => Ledger {
            version: 1,
            ..Default::default()
        },
    }
}

/// Atomikus mentés egyedi tmp-névvel (`atomic_write`), hogy két
/// egyidejű író ne lopja el egymás tmp-jét és ne keveredjen a
/// tartalom. Önmagában ez még utolsó-író-nyer: a betöltés+
/// módosítás+mentés sorosítása az `update_ledger` dolga.
pub fn save_ledger(output_dir: &Path, ledger: &mut Ledger) -> io::Result<()> {
    ledger.version = 1;
    ledger.updated_ms = now_ms();
    ledger.seq = ledger.seq.wrapping_add(1);
    let path = ledger_path(output_dir);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let json = serde_json::to_string_pretty(ledger)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    crate::atomic_write::write_atomic(&path, json.as_bytes())
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))
}

/// Miért nem sikerült egy zárolt ledger-módosítás: a módosítás
/// utasította el (`Rejected`, a hívó hibája) vagy a zár/mentés
/// bukott (`Io`, környezeti hiba).
#[derive(Debug)]
pub enum LedgerUpdateError {
    Rejected(String),
    Io(io::Error),
}

impl std::fmt::Display for LedgerUpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LedgerUpdateError::Rejected(e) => write!(f, "{e}"),
            LedgerUpdateError::Io(e) => write!(f, "{e}"),
        }
    }
}

/// Zárolt olvasás-módosítás-írás a ledgeren: a `companions.lock`
/// (külön zár, nem a store/rebuild `microscope.lock`-ja) alatt
/// tölt be, módosít és — ha a closure második visszatérési értéke
/// igaz — ment. Így két társ egyidejű heartbeatje nem tölti be
/// ugyanazt a régi állapotot, hogy az egyik mentése eltüntesse a
/// másik bejegyzését. Elutasított módosításnál nem ment.
/// Visszaadja a closure értékét és a (esetleg mentett) ledgert,
/// hogy a hívó zár nélkül szinkronizálhassa a buszt.
pub fn update_ledger<T>(
    output_dir: &Path,
    mutate: impl FnOnce(&mut Ledger) -> Result<(T, bool), String>,
) -> Result<(T, Ledger), LedgerUpdateError> {
    fs::create_dir_all(output_dir).map_err(LedgerUpdateError::Io)?;
    let _lock = crate::reader::FileLock::acquire_named(output_dir, "companions.lock")
        .map_err(|e| LedgerUpdateError::Io(io::Error::new(io::ErrorKind::Other, e)))?;
    let mut ledger = load_ledger(output_dir);
    let (value, save) = mutate(&mut ledger).map_err(LedgerUpdateError::Rejected)?;
    if save {
        save_ledger(output_dir, &mut ledger).map_err(LedgerUpdateError::Io)?;
    }
    Ok((value, ledger))
}

/// Társ-azonosító érvényesítése: `[a-z0-9-]{1,32}`.
pub fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 32 {
        return Err(format!("companion id must be 1..32 chars: {id:?}"));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(format!(
            "companion id must be [a-z0-9-]: {id:?} (use lowercase, e.g. 'kutato-1')"
        ));
    }
    Ok(())
}

/// Regisztráció: új társnak az első szabad slot (2..9); meglévő
/// id-nél a feladat frissül, a slot és az előzmények megmaradnak.
pub fn register(ledger: &mut Ledger, id: &str, task: &str, now: u64) -> Result<usize, String> {
    validate_id(id)?;
    if task.trim().is_empty() {
        return Err("companion task must not be empty".to_string());
    }
    if let Some(c) = ledger.find_mut(id) {
        c.task = task.to_string();
        c.updated_ms = now;
        return Ok(c.slot);
    }
    if ledger.companions.len() >= MAX_COMPANIONS {
        return Err(format!(
            "companion registry full: {MAX_COMPANIONS} companions max (genome slots 2..9)"
        ));
    }
    let used: Vec<usize> = ledger.companions.iter().map(|c| c.slot).collect();
    let slot = (COMPANION_FIRST_SLOT..COMPANION_FIRST_SLOT + MAX_COMPANIONS)
        .find(|s| !used.contains(s))
        .expect("free slot exists when len < MAX");
    ledger.total_registered = ledger.total_registered.wrapping_add(1);
    ledger.companions.push(Companion {
        id: id.to_string(),
        slot,
        task: task.to_string(),
        status: CompanionStatus::Idle,
        progress: 0.0,
        heartbeat_ms: now,
        updated_ms: now,
        registered_ms: now,
        findings: Vec::new(),
        errors: Vec::new(),
        directive: None,
        acked_seq: 0,
    });
    Ok(slot)
}

/// Heartbeat: állapot + haladás frissítése, találat / hiba naplózása.
/// Visszaadja Mira függő direktíváját, ha van — és nyugtázza is:
/// a heartbeat kimenetét olvasó társ ezzel igazolja a kézbesítést.
pub fn heartbeat(
    ledger: &mut Ledger,
    id: &str,
    status: CompanionStatus,
    progress: f32,
    finding: Option<&str>,
    error: Option<&str>,
    now: u64,
) -> Result<Option<Directive>, String> {
    let c = ledger
        .find_mut(id)
        .ok_or_else(|| format!("unknown companion {id:?} — register first"))?;
    c.status = status;
    c.progress = progress.clamp(0.0, 1.0);
    c.heartbeat_ms = now;
    c.updated_ms = now;
    if let Some(f) = finding.filter(|s| !s.trim().is_empty()) {
        c.findings.insert(0, f.to_string());
        c.findings.truncate(MAX_NOTES_PER_COMPANION);
    }
    if let Some(e) = error.filter(|s| !s.trim().is_empty()) {
        c.errors.insert(0, e.to_string());
        c.errors.truncate(MAX_NOTES_PER_COMPANION);
    }
    // Direktíva-kézbesítés: a társ most olvassa el.
    if let Some(d) = c.pending_directive() {
        let d = d.clone();
        c.acked_seq = d.seq;
        if let Some(dir) = c.directive.as_mut() {
            dir.acked = true;
        }
        return Ok(Some(d));
    }
    Ok(None)
}

/// Mira direktívája egy társnak (`stop` | `redirect` | `note`).
/// A direktíva csak a társ következő heartbeatjénél hat — ez a
/// polling-korlát, nem hiba: lásd a modul-dokumentációt.
pub fn direct(
    ledger: &mut Ledger,
    id: &str,
    kind: &str,
    text: &str,
    now: u64,
) -> Result<u32, String> {
    let kind = kind.to_ascii_lowercase();
    if !matches!(kind.as_str(), "stop" | "redirect" | "note") {
        return Err(format!(
            "directive kind must be stop|redirect|note, got {kind:?}"
        ));
    }
    if text.trim().is_empty() {
        return Err("directive text must not be empty".to_string());
    }
    let c = ledger
        .find_mut(id)
        .ok_or_else(|| format!("unknown companion {id:?} — register first"))?;
    let seq = c
        .directive
        .as_ref()
        .map(|d| d.seq)
        .unwrap_or(0)
        .wrapping_add(1);
    c.directive = Some(Directive {
        seq,
        kind,
        text: text.to_string(),
        issued_ms: now,
        acked: false,
    });
    c.updated_ms = now;
    Ok(seq)
}

/// Stale-jelölés: heartbeat nélküli aktív társak `stale` státuszba.
/// Nem töröl: a találatok, hibák és a direktíva megmaradnak.
/// Visszaadja a stale-nek jelölt id-ket.
pub fn prune_stale(ledger: &mut Ledger, now: u64, stale_ms: u64) -> Vec<String> {
    let mut marked = Vec::new();
    for c in ledger.companions.iter_mut() {
        if c.is_stale(now, stale_ms) {
            c.status = CompanionStatus::Stale;
            c.updated_ms = now;
            marked.push(c.id.clone());
        }
    }
    marked
}

// ——— Spine Bus tükrözés ———
//
// Minden ledger-írás után: a számszerű állapot a busz genome
// slotjaiba, freeze — tick NÉLKÜL (a tick a Mira / fő ciklusé).
// A ledger a szöveg igazsága, a busz a számoké; a kettő a
// `task_hash`-en és a `seq`-n keresztül ellenőrizhető egymással.

/// A ledger számszerű állapotának tükrözése a buszra.
pub fn sync_to_bus(ledger: &Ledger, bus_path: &Path) -> io::Result<()> {
    let mut bus = SpineBus::load_or_new(bus_path);
    let now = now_ms();
    bus.set_genome_u32(
        COMPANION_HEADER_SLOT,
        COMPANION_HDR_ACTIVE_OFFSET,
        ledger.active_count(),
    );
    bus.set_genome_u32(
        COMPANION_HEADER_SLOT,
        COMPANION_HDR_TOTAL_OFFSET,
        ledger.total_registered,
    );
    bus.set_genome_u32(COMPANION_HEADER_SLOT, COMPANION_HDR_SEQ_OFFSET, ledger.seq);
    bus.set_genome_u32(
        COMPANION_HEADER_SLOT,
        COMPANION_HDR_STALE_OFFSET,
        ledger.stale_count(now, STALE_AFTER_MS),
    );
    bus.set_genome_u64(
        COMPANION_HEADER_SLOT,
        COMPANION_HDR_LAST_UPDATE_OFFSET,
        ledger.updated_ms,
    );
    for c in &ledger.companions {
        bus.set_genome_u32(c.slot, COMPANION_STATUS_OFFSET, c.status.as_u32());
        bus.set_genome_f32(c.slot, COMPANION_PROGRESS_OFFSET, c.progress);
        bus.set_genome_u64(c.slot, COMPANION_HEARTBEAT_OFFSET, c.heartbeat_ms);
        bus.set_genome_u64(c.slot, COMPANION_UPDATED_OFFSET, c.updated_ms);
        bus.set_genome_u32(c.slot, COMPANION_FINDINGS_OFFSET, c.findings.len() as u32);
        bus.set_genome_u32(c.slot, COMPANION_ERRORS_OFFSET, c.errors.len() as u32);
        bus.set_genome_u32(
            c.slot,
            COMPANION_DIRECTIVE_SEQ_OFFSET,
            c.directive.as_ref().map(|d| d.seq).unwrap_or(0),
        );
        bus.set_genome_u32(c.slot, COMPANION_ACKED_SEQ_OFFSET, c.acked_seq);
        bus.set_genome_u32(c.slot, COMPANION_TASK_HASH_OFFSET, task_hash(&c.task));
    }
    bus.freeze(bus_path)
}

/// A busz társ-regiszterének olvasása (Mira busz-nézete, ledger nélkül
/// is működik): `(slot, status, progress, heartbeat_ms, findings,
/// errors, directive_seq, acked_seq, task_hash)` a foglalt slotokra.
pub fn read_bus_slots(bus: &SpineBus) -> Vec<(usize, u32, f32, u64, u32, u32, u32, u32, u32)> {
    (COMPANION_FIRST_SLOT..COMPANION_FIRST_SLOT + COMPANION_MAX)
        .filter_map(|slot| {
            let status = bus.genome_u32(slot, COMPANION_STATUS_OFFSET);
            let heartbeat = bus.genome_u64(slot, COMPANION_HEARTBEAT_OFFSET);
            // Üres slot: se státusz, se heartbeat, se task_hash.
            if status == 0
                && heartbeat == 0
                && bus.genome_u32(slot, COMPANION_TASK_HASH_OFFSET) == 0
            {
                return None;
            }
            Some((
                slot,
                status,
                bus.genome_f32(slot, COMPANION_PROGRESS_OFFSET),
                heartbeat,
                bus.genome_u32(slot, COMPANION_FINDINGS_OFFSET),
                bus.genome_u32(slot, COMPANION_ERRORS_OFFSET),
                bus.genome_u32(slot, COMPANION_DIRECTIVE_SEQ_OFFSET),
                bus.genome_u32(slot, COMPANION_ACKED_SEQ_OFFSET),
                bus.genome_u32(slot, COMPANION_TASK_HASH_OFFSET),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_ledger() -> Ledger {
        Ledger {
            version: 1,
            ..Default::default()
        }
    }

    #[test]
    fn register_assigns_slots_2_and_3_and_rejects_the_ninth() {
        let mut ledger = fresh_ledger();
        assert_eq!(
            register(&mut ledger, "kutato-1", "keress X-et", 1000).unwrap(),
            2
        );
        assert_eq!(
            register(&mut ledger, "kutato-2", "keress Y-t", 1001).unwrap(),
            3
        );
        // Újra-regisztrálás: ugyanaz a slot, feladat frissül.
        assert_eq!(
            register(&mut ledger, "kutato-1", "keress Z-t", 1002).unwrap(),
            2
        );
        assert_eq!(ledger.find("kutato-1").unwrap().task, "keress Z-t");
        assert_eq!(ledger.total_registered, 2);
        for i in 3..=8 {
            register(&mut ledger, &format!("t-{i}"), "feladat", 1000 + i as u64).unwrap();
        }
        assert_eq!(ledger.companions.len(), 8);
        assert!(register(&mut ledger, "t-9", "feladat", 2000).is_err());
        // Érvénytelen id-k:
        assert!(register(&mut ledger, "Nagy Betű", "x", 2000).is_err());
        assert!(register(&mut ledger, "", "x", 2000).is_err());
        assert!(register(&mut ledger, "ok-1", "   ", 2000).is_err());
    }

    #[test]
    fn heartbeat_updates_progress_and_logs_findings_and_errors() {
        let mut ledger = fresh_ledger();
        register(&mut ledger, "dolgozo", "építsd meg", 1000).unwrap();
        let d = heartbeat(
            &mut ledger,
            "dolgozo",
            CompanionStatus::Working,
            0.42,
            Some("találtam egy mintát"),
            Some("a 3. lépés elhasalt"),
            2000,
        )
        .unwrap();
        assert!(d.is_none());
        let c = ledger.find("dolgozo").unwrap();
        assert_eq!(c.status, CompanionStatus::Working);
        assert!((c.progress - 0.42).abs() < 1e-6);
        assert_eq!(c.findings, vec!["találtam egy mintát"]);
        assert_eq!(c.errors, vec!["a 3. lépés elhasalt"]);
        assert_eq!(c.heartbeat_ms, 2000);
        // Ismeretlen társ heartbeatje hibát ad — nem találunk ki társat.
        assert!(heartbeat(
            &mut ledger,
            "nincs-ilyen",
            CompanionStatus::Working,
            0.0,
            None,
            None,
            2000
        )
        .is_err());
        // Progress 0..1-re vágódik, nem hazudik 150%-ot.
        heartbeat(
            &mut ledger,
            "dolgozo",
            CompanionStatus::Working,
            9.9,
            None,
            None,
            2001,
        )
        .unwrap();
        assert_eq!(ledger.find("dolgozo").unwrap().progress, 1.0);
    }

    #[test]
    fn directive_is_delivered_only_on_the_next_heartbeat_and_acked() {
        let mut ledger = fresh_ledger();
        register(&mut ledger, "dolgozo", "építsd meg", 1000).unwrap();
        // Direktíva előtt nincs függő.
        assert!(ledger
            .find("dolgozo")
            .unwrap()
            .pending_directive()
            .is_none());
        let seq = direct(
            &mut ledger,
            "dolgozo",
            "redirect",
            "inkább Y-t csináld",
            1500,
        )
        .unwrap();
        assert_eq!(seq, 1);
        assert!(ledger
            .find("dolgozo")
            .unwrap()
            .pending_directive()
            .is_some());
        // A direktíva a következő heartbeat kimenetében érkezik meg,
        // és a heartbeat nyugtázza.
        let delivered = heartbeat(
            &mut ledger,
            "dolgozo",
            CompanionStatus::Working,
            0.5,
            None,
            None,
            2000,
        )
        .unwrap()
        .expect("directive must be delivered on heartbeat");
        assert_eq!(delivered.seq, 1);
        assert_eq!(delivered.kind, "redirect");
        assert_eq!(delivered.text, "inkább Y-t csináld");
        let c = ledger.find("dolgozo").unwrap();
        assert_eq!(c.acked_seq, 1);
        assert!(c.directive.as_ref().unwrap().acked);
        assert!(c.pending_directive().is_none());
        // Második direktíva: seq nő, az első nem vész el a számolásból.
        assert_eq!(
            direct(&mut ledger, "dolgozo", "stop", "állj le", 2500).unwrap(),
            2
        );
        // Érvénytelen kind / üres szöveg / ismeretlen társ:
        assert!(direct(&mut ledger, "dolgozo", "ordít", "x", 2500).is_err());
        assert!(direct(&mut ledger, "dolgozo", "note", "   ", 2500).is_err());
        assert!(direct(&mut ledger, "nincs-ilyen", "note", "x", 2500).is_err());
    }

    #[test]
    fn stale_only_for_active_companions_and_prune_marks_them() {
        let mut ledger = fresh_ledger();
        register(&mut ledger, "lassu", "dolgozz", 1000).unwrap();
        register(&mut ledger, "kesz", "dolgozz", 1000).unwrap();
        heartbeat(
            &mut ledger,
            "lassu",
            CompanionStatus::Working,
            0.1,
            None,
            None,
            1000,
        )
        .unwrap();
        heartbeat(
            &mut ledger,
            "kesz",
            CompanionStatus::Done,
            1.0,
            None,
            None,
            1000,
        )
        .unwrap();
        // 15 perc + 1 ms heartbeat nélkül: a dolgozó stale, a kész nem.
        let now = 1000 + STALE_AFTER_MS + 1;
        assert!(ledger.find("lassu").unwrap().is_stale(now, STALE_AFTER_MS));
        assert!(!ledger.find("kesz").unwrap().is_stale(now, STALE_AFTER_MS));
        assert_eq!(ledger.stale_count(now, STALE_AFTER_MS), 1);
        let marked = prune_stale(&mut ledger, now, STALE_AFTER_MS);
        assert_eq!(marked, vec!["lassu".to_string()]);
        assert_eq!(ledger.find("lassu").unwrap().status, CompanionStatus::Stale);
        // Stale társ találatai megmaradnak.
        heartbeat(
            &mut ledger,
            "lassu",
            CompanionStatus::Working,
            0.2,
            Some("mégis élek"),
            None,
            now + 1000,
        )
        .unwrap();
        assert_eq!(
            ledger.find("lassu").unwrap().status,
            CompanionStatus::Working
        );
    }

    #[test]
    fn ledger_roundtrips_atomically_and_bus_mirrors_numbers() {
        let dir = std::env::temp_dir().join("microscope-companions-test");
        let _ = fs::create_dir_all(&dir);
        let mut ledger = fresh_ledger();
        register(&mut ledger, "dolgozo", "építsd meg a hidat", 1000).unwrap();
        heartbeat(
            &mut ledger,
            "dolgozo",
            CompanionStatus::Working,
            0.5,
            Some("a híd fele kész"),
            None,
            2000,
        )
        .unwrap();
        direct(&mut ledger, "dolgozo", "note", "a híd legyen fából", 2500).unwrap();
        save_ledger(&dir, &mut ledger).unwrap();
        let back = load_ledger(&dir);
        assert_eq!(back.companions.len(), 1);
        assert_eq!(back.find("dolgozo").unwrap().task, "építsd meg a hidat");
        assert_eq!(back.find("dolgozo").unwrap().findings.len(), 1);
        // Busz-tükör: tick nem nő (a heartbeat nem ciklus), a számok igen.
        let bus_path = dir.join("state_bus.bin");
        let tick_before = SpineBus::load_or_new(&bus_path).tick_count();
        sync_to_bus(&back, &bus_path).unwrap();
        let bus = SpineBus::thaw(&bus_path).unwrap();
        assert_eq!(bus.tick_count(), tick_before);
        assert_eq!(
            bus.genome_u32(COMPANION_HEADER_SLOT, COMPANION_HDR_ACTIVE_OFFSET),
            1
        );
        assert_eq!(
            bus.genome_u32(COMPANION_HEADER_SLOT, COMPANION_HDR_TOTAL_OFFSET),
            1
        );
        let slot = back.find("dolgozo").unwrap().slot;
        assert_eq!(bus.genome_u32(slot, COMPANION_STATUS_OFFSET), 1); // working
        assert!((bus.genome_f32(slot, COMPANION_PROGRESS_OFFSET) - 0.5).abs() < 1e-6);
        assert_eq!(bus.genome_u64(slot, COMPANION_HEARTBEAT_OFFSET), 2000);
        assert_eq!(bus.genome_u32(slot, COMPANION_FINDINGS_OFFSET), 1);
        assert_eq!(bus.genome_u32(slot, COMPANION_DIRECTIVE_SEQ_OFFSET), 1);
        assert_eq!(bus.genome_u32(slot, COMPANION_ACKED_SEQ_OFFSET), 0); // még nem olvasta
        assert_eq!(
            bus.genome_u32(slot, COMPANION_TASK_HASH_OFFSET),
            task_hash("építsd meg a hidat")
        );
        // A 0. slot (etika) érintetlen maradt.
        assert_eq!(bus.genome_ethics(), 1.0);
        let slots = read_bus_slots(&bus);
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].0, slot);
        let _ = fs::remove_file(ledger_path(&dir));
        let _ = fs::remove_file(&bus_path);
    }

    #[test]
    fn concurrent_updates_do_not_lose_each_others_entries() {
        // 8 szál egyszerre regisztrál, majd egyszerre heartbeatel
        // találattal: zár nélkül a betöltés-módosítás-mentés
        // utolsó-író-nyer alapon bejegyzéseket veszítene, a közös
        // tmp-név pedig rename-hibát is adhatna.
        let dir = std::env::temp_dir().join(format!(
            "microscope-companions-concurrent-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut handles = Vec::new();
        for t in 0..8 {
            let dir = dir.clone();
            handles.push(std::thread::spawn(move || {
                let id = format!("tars-{t}");
                update_ledger(&dir, |ledger| {
                    register(ledger, &id, "dolgozz", 1000).map(|slot| (slot, true))
                })
                .unwrap();
                update_ledger(&dir, |ledger| {
                    heartbeat(
                        ledger,
                        &id,
                        CompanionStatus::Working,
                        0.5,
                        Some("találat"),
                        None,
                        2000,
                    )
                    .map(|directive| (directive, true))
                })
                .unwrap();
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let ledger = load_ledger(&dir);
        assert_eq!(ledger.companions.len(), 8, "elveszett regisztráció");
        assert_eq!(ledger.seq, 16, "elveszett mentés");
        let mut slots: Vec<usize> = ledger.companions.iter().map(|c| c.slot).collect();
        slots.sort_unstable();
        slots.dedup();
        assert_eq!(slots.len(), 8, "duplikált slot");
        assert!(
            ledger.companions.iter().all(|c| c.findings.len() == 1),
            "elveszett heartbeat-találat"
        );
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.contains(".tmp") || name.ends_with(".lock")
            })
            .collect();
        assert!(leftovers.is_empty(), "tmp/zár maradvány: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_hash_is_stable_and_differs_per_task() {
        assert_eq!(task_hash("építsd meg"), task_hash("építsd meg"));
        assert_ne!(task_hash("építsd meg"), task_hash("bontsd le"));
    }
}
