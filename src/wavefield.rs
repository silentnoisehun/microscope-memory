//! WaveField — a mező, ami rezeg, és a rezgés dönti el, mi történik.
//!
//! A 11 frekvencia-csatorna mezője. Az 5 megnevezett csatorna
//! (DREAM 0,5 Hz, EMOTION 80 Hz, LOGIC 45 Hz, SECURITY 60 Hz,
//! VOICE 200 Hz) mind működik: tickeli a mező, fázist és amplitúdót
//! visz. A 6. csatorna a COMPANION (12 Hz, Mira által kiosztott —
//! nem a papíré): a társak aktivitását hordozza, cél-amplitúdója az
//! aktív társak száma / 8 a Spine Bus genome slot 1-ből (lásd
//! `crate::companions`). Az 5 további csatorna fenntartott hely: a
//! registry tudja, hogy van helyük, de frekvenciájuk és viselkedésük
//! nincs megadva (a whitepaper-fájl nincs a repóban, ezért kitalált
//! név és frekvencia helyett üres hely marad).
//!
//! # Tick-kör (1 s-es)
//!
//! ```text
//!   sync_from_spine → field.tick(dt) → sync_to_spine
//! ```
//!
//! `sync_from_spine` a spine-busz `arousal` mezőjéből állítja az
//! EMOTION amplitúdó-célját; `tick` lépteti a fázisokat
//! (`2π · f · dt`), az amplitúdókat a céljuk felé húzza, alkalmazza a
//! 6 emergens szabályt, majd fertőtleníti az állapotot;
//! `sync_to_spine` a mező `tension` / `coherence` értékét írja vissza
//! a buszra. A recall / rank logikát a mező nem érinti.
//!
//! A `state-bus tick` parancs (loop.sh: minden sikeres recall /
//! store / context ciklus végén) a busz tickje mellett a mezőt is
//! lépteti egy `tick_cycle`-lel, és menti a `wave_store.bin`-t —
//! ezért a mező a daemonnal együtt él, LLM / embedding nélkül.
//!
//! # A 6 emergens szabály
//!
//! 1. Kaotikus érzelem → LOGIC-csillapítás: EMOTION > 0,7 fölött a
//!    LOGIC amplitúdója tickenként `(emotion − 0,7) / 0,3 · 0,3`-mal
//!    csökken (folytonos csatolás, nem kapcsoló).
//! 2. Fenyegetettség → egészség-csökkenés: SECURITY > 0,6 esetén a
//!    `system_health` tickenként 0,5-tel csökken (0-ig); SECURITY
//!    ≤ 0,6 esetén tickenként 0,05-tel regenerálódik (1,0-ig).
//! 3. Kaotikus mutáció → FREEZE: MUTATION > 0,7 esetén a mező
//!    megfagy (`frozen`): a fázisok és amplitúdók nem mozdulnak, csak
//!    a tick-számláló nő; MUTATION ≤ 0,7-re magától kiolvad.
//! 4. 5 perc csend → életjel-pulzus: 300 aktivitás nélküli tick
//!    után (és minden további 300-nál) a DREAM amplitúdója +0,3
//!    pulzust kap, és a `heartbeat_pulses` számláló nő. Aktivitás:
//!    `note_activity()` hívás, vagy `tick_cycle`-ben 0,05 fölötti
//!    arousal a buszon.
//! 5. Fenyegetettség → hang elnémul: SECURITY > 0,6 esetén a VOICE
//!    amplitúdója tickenként legfeljebb 0,2-vel csökken.
//! 6. Erős logika → érzelem hűl: LOGIC > 0,8 esetén az EMOTION
//!    amplitúdója tickenként legfeljebb 0,1-gyel csökken.
//!
//! # Determinizmus és NaN/Inf-mentesség
//!
//! Nincs falióra, nincs véletlen: ugyanaz a `dt`-sorozat ugyanazt az
//! állapotot adja. Minden tick végén `sanitize` fut: nem-véges érték
//! → 0, amplitúdó [0, 1]-re vágva, fázis [0, 2π)-be tekerve.
//!
//! # Perzisztencia
//!
//! `wave_store.bin` (`WVS1`, 2. verzió): magic + verzió +
//! tick-számláló + system_health + frozen + csend- /
//! szívverés-számlálók + mutation_level + csatornánként (fázis,
//! amplitúdó, amplitúdó-cél). Mentés tmp + rename-nel, mint az
//! `EmotionWave` (`emotion_wave.bin`, EMW1). Hibás kapszula vagy
//! 1-es verziójú kapszula esetén `load_or_init` alapállapotot ad —
//! nem találgat, nem javít csendben.
//!
//! # Bio-bináris döntés
//!
//! Lásd [`decide_by_resonance`]: a következő lépést / modult nem egy
//! `if`-lánc választja, hanem a csatornák rezonancia-erőssége — a
//! legnagyobb rezonancia nyer. A tér dönt, nem az elágazás.

use std::cmp::Ordering;
use std::fs;
use std::path::Path;

use crate::spine_bus::SpineBus;

// ─── Csatorna-registry ─────────────────────────────────────────

/// DREAM 0,5 Hz.
pub const DREAM_FREQ_HZ: f32 = 0.5;
/// EMOTION 80 Hz — az egyetlen teljesen megépített csatorna.
pub const EMOTION_FREQ_HZ: f32 = 80.0;
/// LOGIC 45 Hz — az EMOTION kaotikus szabálya csillapítja.
pub const LOGIC_FREQ_HZ: f32 = 45.0;
/// SECURITY 60 Hz — váz.
pub const SECURITY_FREQ_HZ: f32 = 60.0;
/// VOICE 200 Hz — váz.
pub const VOICE_FREQ_HZ: f32 = 200.0;
/// COMPANION 12 Hz — a társak (háttérben dolgozó subagentek)
/// csatornája. **Nem a papíré**: a papír a 6 további csatornát meg
/// sem nevezi; ezt a frekvenciát Mira osztotta ki (lásd
/// `crate::companions`). A csatorna amplitúdó-célja az aktív társak
/// száma / 8 (`sync_from_spine` a busz genome slot 1-ből olvassa).
pub const COMPANION_FREQ_HZ: f32 = 12.0;

/// A 11 csatorna száma a papír szerint.
pub const CHANNEL_COUNT: usize = 11;
/// Kaotikus érzelem küszöbe: e fölött az EMOTION kaotikusnak számít.
pub const CHAOS_THRESHOLD: f32 = 0.7;
/// A LOGIC maximális csillapítása kaotikus érzelemnél (0,3).
pub const LOGIC_DAMP_MAX: f32 = 0.3;
/// SECURITY küszöb: e fölött csökken a system_health, és elnémul a VOICE.
pub const SECURITY_HEALTH_CUT: f32 = 0.6;
/// A system_health csökkenése tickenként (dt = 1 s), SECURITY > 0,6 esetén.
pub const SYSTEM_HEALTH_DROP_PER_TICK: f32 = 0.5;
/// A system_health regenerálódása tickenként, SECURITY ≤ 0,6 esetén.
pub const SYSTEM_HEALTH_RECOVERY_PER_TICK: f32 = 0.05;
/// Kaotikus mutáció küszöbe: e fölött a mező megfagy (FREEZE).
pub const MUTATION_FREEZE_THRESHOLD: f32 = 0.7;
/// A VOICE maximális csillapítása fenyegetettségnél (0,2 / tick).
pub const VOICE_DAMP_MAX: f32 = 0.2;
/// Erős logika küszöbe: e fölött hűl az EMOTION.
pub const LOGIC_COOL_THRESHOLD: f32 = 0.8;
/// Az EMOTION maximális hűlése erős logikánál (0,1 / tick).
pub const EMOTION_COOL_MAX: f32 = 0.1;
/// Csend hossza tickben (1 s-es tickekkel 300 = 5 perc), ami után
/// életjel-pulzus jön.
pub const SILENCE_HEARTBEAT_TICKS: u64 = 300;
/// Az életjel-pulzus nagysága a DREAM amplitúdóján.
pub const HEARTBEAT_PULSE: f32 = 0.3;
/// Arousal-szint, ami fölött a `tick_cycle` aktivitásnak számít
/// (visszaállítja a csend-számlálót).
pub const ACTIVITY_AROUSAL: f32 = 0.05;
/// A rezonancia sávszélessége Hz-ben (Gauss-görbe szórása).
pub const RESONANCE_BANDWIDTH_HZ: f32 = 10.0;

/// Egy csatorna azonosítója. A papírban meg nem nevezett további 5
/// csatorna `Reserved(n)` helyként szerepel: a registry tudja, hogy
/// van helyük, de frekvenciájuk és viselkedésük még nincs megadva —
/// kitalált név és frekvencia helyett üres hely. A 6. fenntartott
/// helyet a COMPANION-csatorna foglalja el (lásd `COMPANION_FREQ_HZ`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChannelId {
    Dream,
    Emotion,
    Logic,
    Security,
    Voice,
    Companion,
    Reserved(u8),
}

impl ChannelId {
    /// A csatorna indexe a 11 elemű tömbben.
    pub fn index(self) -> usize {
        match self {
            ChannelId::Dream => 0,
            ChannelId::Emotion => 1,
            ChannelId::Logic => 2,
            ChannelId::Security => 3,
            ChannelId::Voice => 4,
            ChannelId::Companion => 5,
            ChannelId::Reserved(n) => 6 + (n as usize),
        }
    }
}

/// Egy csatorna leírása a registryben.
#[derive(Clone, Copy, Debug)]
pub struct ChannelSpec {
    pub id: ChannelId,
    pub name: &'static str,
    pub frequency_hz: Option<f32>,
    /// Igaz, ha a csatorna meg van építve (tickeli a mező).
    pub implemented: bool,
}

/// A 11 csatorna registryje: az 5 megnevezett + COMPANION + 5 fenntartott hely.
pub const CHANNEL_SPECS: [ChannelSpec; CHANNEL_COUNT] = [
    ChannelSpec {
        id: ChannelId::Dream,
        name: "DREAM",
        frequency_hz: Some(DREAM_FREQ_HZ),
        implemented: true,
    },
    ChannelSpec {
        id: ChannelId::Emotion,
        name: "EMOTION",
        frequency_hz: Some(EMOTION_FREQ_HZ),
        implemented: true,
    },
    ChannelSpec {
        id: ChannelId::Logic,
        name: "LOGIC",
        frequency_hz: Some(LOGIC_FREQ_HZ),
        implemented: true,
    },
    ChannelSpec {
        id: ChannelId::Security,
        name: "SECURITY",
        frequency_hz: Some(SECURITY_FREQ_HZ),
        implemented: true,
    },
    ChannelSpec {
        id: ChannelId::Voice,
        name: "VOICE",
        frequency_hz: Some(VOICE_FREQ_HZ),
        implemented: true,
    },
    ChannelSpec {
        id: ChannelId::Companion,
        name: "COMPANION",
        frequency_hz: Some(COMPANION_FREQ_HZ),
        implemented: true,
    },
    ChannelSpec {
        id: ChannelId::Reserved(0),
        name: "RESERVED_07",
        frequency_hz: None,
        implemented: false,
    },
    ChannelSpec {
        id: ChannelId::Reserved(1),
        name: "RESERVED_08",
        frequency_hz: None,
        implemented: false,
    },
    ChannelSpec {
        id: ChannelId::Reserved(2),
        name: "RESERVED_09",
        frequency_hz: None,
        implemented: false,
    },
    ChannelSpec {
        id: ChannelId::Reserved(3),
        name: "RESERVED_10",
        frequency_hz: None,
        implemented: false,
    },
    ChannelSpec {
        id: ChannelId::Reserved(4),
        name: "RESERVED_11",
        frequency_hz: None,
        implemented: false,
    },
];

// ─── Egy csatorna állapota ─────────────────────────────────────

/// Egy csatorna pillanatnyi állapota: fázis, amplitúdó, cél-amplitúdó.
#[derive(Clone, Copy, Debug)]
pub struct WaveChannel {
    pub spec: ChannelSpec,
    /// Fázis radiánban, [0, 2π).
    pub phase: f32,
    /// Amplitúdó, [0, 1].
    pub amplitude: f32,
    /// Amplitúdó-cél: a tick e felé húzza az amplitúdót.
    pub amplitude_target: f32,
    /// Simított energia: az amplitúdó négyzetének mozgóátlaga.
    pub energy: f32,
}

impl WaveChannel {
    fn new(spec: ChannelSpec) -> Self {
        Self {
            spec,
            phase: 0.0,
            amplitude: 0.2,
            amplitude_target: 0.2,
            energy: 0.04,
        }
    }

    /// Pillanatnyi minta: `amplitúdó · sin(fázis)` — ugyanaz a képlet,
    /// mint az `EmotionWave::sample`-ben.
    pub fn sample(&self) -> f32 {
        self.amplitude * self.phase.sin()
    }

    fn sanitize(&mut self) {
        self.phase = sanitize_f32(self.phase).rem_euclid(std::f32::consts::TAU);
        self.amplitude = sanitize_f32(self.amplitude).clamp(0.0, 1.0);
        self.amplitude_target = sanitize_f32(self.amplitude_target).clamp(0.0, 1.0);
        self.energy = sanitize_f32(self.energy).clamp(0.0, 1.0);
    }
}

fn sanitize_f32(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

// ─── Perzisztencia ────────────────────────────────────────────

/// `wave_store.bin` magic.
pub const WAVE_STORE_MAGIC: &[u8; 4] = b"WVS1";
/// `wave_store.bin` formátumverzió. A 2-es verzió a csatornákon túl
/// a system_health / frozen / csend- és szívverés-számlálók /
/// mutation_level mezőket is tárolja; 1-es verziójú kapszulát a
/// `from_bytes` elutasít (az `load_or_init` ilyenkor alapállapotot ad).
pub const WAVE_STORE_VERSION: u32 = 2;
/// A kapszula alapértelmezett fájlneve a config `output_dir`-jében.
pub const WAVE_STORE_FILE_NAME: &str = "wave_store.bin";
/// Kapszula méret: magic + verzió + tick + system_health (4) +
/// frozen (1) + fenntartott (3) + silence_ticks (8) +
/// heartbeat_pulses (8) + mutation_level (4) + 11 × (fázis,
/// amplitúdó, cél).
const WAVE_STORE_SIZE: usize = 4 + 4 + 8 + 4 + 1 + 3 + 8 + 8 + 4 + CHANNEL_COUNT * 3 * 4;

// ─── WaveField ────────────────────────────────────────────────

/// A 11 csatornás mező. Az 5 megnevezett csatorna (DREAM, EMOTION,
/// LOGIC, SECURITY, VOICE) és a COMPANION mind tickel; az 5 fenntartott hely váz: a
/// registryben van, de nem tickel.
#[derive(Clone, Debug)]
pub struct WaveField {
    pub channels: [WaveChannel; CHANNEL_COUNT],
    pub tick_count: u64,
    /// Az aktuális LOGIC-csillapítás (0..0,3): az 1. emergens szabály
    /// kimenete, a `coherence()` bemenete.
    pub logic_damping: f32,
    /// A rendszer egészsége (0..1, indul 1,0-ról): a 2. emergens
    /// szabály (SECURITY > 0,6) csökkenti, nyugalomban regenerálódik.
    pub system_health: f32,
    /// Igaz, amíg a mező fagyott állapotban van (3. szabály:
    /// MUTATION > 0,7). Fagyottan a fázisok és amplitúdók nem
    /// mozdulnak, csak a tick-számláló nő.
    pub frozen: bool,
    /// A mutációs szint bemenete (0..1): a hívó állítja
    /// (`set_mutation_level`); 0,7 fölött a mező megfagy.
    pub mutation_level: f32,
    /// Egymást követő tickek aktivitás nélkül. `note_activity()`
    /// vagy 0,05 fölötti arousal a `tick_cycle`-ben nullázza.
    pub silence_ticks: u64,
    /// Életjel-pulzusok száma (4. szabály): minden 300 csendes tick
    /// után egy.
    pub heartbeat_pulses: u64,
    /// Belső jelző: a következő `tick()` elején aktivitásnak számít.
    activity_pending: bool,
}

impl Default for WaveField {
    fn default() -> Self {
        Self::new()
    }
}

impl WaveField {
    pub fn new() -> Self {
        Self {
            channels: CHANNEL_SPECS.map(WaveChannel::new),
            tick_count: 0,
            logic_damping: 0.0,
            system_health: 1.0,
            frozen: false,
            mutation_level: 0.0,
            silence_ticks: 0,
            heartbeat_pulses: 0,
            activity_pending: false,
        }
    }

    pub fn channel(&self, id: ChannelId) -> &WaveChannel {
        &self.channels[id.index()]
    }

    pub fn channel_mut(&mut self, id: ChannelId) -> &mut WaveChannel {
        &mut self.channels[id.index()]
    }

    /// A rendszer egészsége (0..1).
    pub fn system_health(&self) -> f32 {
        self.system_health
    }

    /// Fagyott-e a mező (MUTATION > 0,7).
    pub fn is_frozen(&self) -> bool {
        self.frozen
    }

    /// Életjel-pulzusok száma eddig.
    pub fn heartbeat_pulses(&self) -> u64 {
        self.heartbeat_pulses
    }

    /// Csendes tickek száma az utolsó aktivitás óta.
    pub fn silence_ticks(&self) -> u64 {
        self.silence_ticks
    }

    /// A SECURITY csatorna amplitúdó-célja (0..1, nem-véges → 0).
    /// A SECURITY-nek nincs spine-busz forrása: a hívó (pl. egy
    /// őrző / enforcement modul) állítja; alapértelmezett 0,2.
    pub fn set_security_target(&mut self, target: f32) {
        self.channel_mut(ChannelId::Security).amplitude_target =
            sanitize_f32(target).clamp(0.0, 1.0);
    }

    /// A VOICE csatorna amplitúdó-célja (0..1, nem-véges → 0).
    /// Alapértelmezett 0,2.
    pub fn set_voice_target(&mut self, target: f32) {
        self.channel_mut(ChannelId::Voice).amplitude_target = sanitize_f32(target).clamp(0.0, 1.0);
    }

    /// A mutációs szint bemenete (0..1, nem-véges → 0). 0,7 fölött a
    /// következő `tick()` megfagyasztja a mezőt; 0,7-re vagy alá
    /// állítva a mező a következő tickkel kiolvad.
    pub fn set_mutation_level(&mut self, level: f32) {
        self.mutation_level = sanitize_f32(level).clamp(0.0, 1.0);
    }

    /// Aktivitás jelzése: a következő `tick()` nullázza a
    /// csend-számlálót. A `state-bus tick` (loop.sh) minden sikeres
    /// recall / store ciklus után hívja, így a csend csak valódi
    /// tétlenségnél nő.
    pub fn note_activity(&mut self) {
        self.activity_pending = true;
    }

    /// Egy tick: a fázisok haladnak (`2π · f · dt`), az amplitúdók a
    /// céljuk felé húzódnak, a 6 emergens szabály lefut, majd az
    /// állapot fertőtlenítve lesz (NaN/Inf-mentes). `dt <= 0` esetén
    /// nem történik semmi. Fagyott állapotban (MUTATION > 0,7) a
    /// fázisok és amplitúdók nem mozdulnak: csak a tick-számláló nő,
    /// és a mező minden tickben újraértékeli, kiolvadt-e már.
    pub fn tick(&mut self, dt_secs: f32) {
        if !dt_secs.is_finite() || dt_secs <= 0.0 {
            return;
        }
        let dt = dt_secs.min(3600.0);
        self.mutation_level = sanitize_f32(self.mutation_level).clamp(0.0, 1.0);
        // 3. szabály: kaotikus mutáció → FREEZE. A fagyás nem
        // kapcsoló, amit kézzel kell oldani: minden tickben a
        // pillanatnyi mutation_level dönt.
        self.frozen = self.mutation_level > MUTATION_FREEZE_THRESHOLD;
        if self.frozen {
            for ch in self.channels.iter_mut() {
                ch.sanitize();
            }
            self.tick_count = self.tick_count.wrapping_add(1);
            return;
        }
        // Csend-számláló: aktivitás nullázza, különben nő.
        if self.activity_pending {
            self.silence_ticks = 0;
            self.activity_pending = false;
        } else {
            self.silence_ticks = self.silence_ticks.wrapping_add(1);
        }
        let tau = std::f32::consts::TAU;
        // Az amplitúdó-cél felé húzás sebessége: 0,5 / s.
        let relax = (dt * 0.5).clamp(0.0, 1.0);
        for ch in self.channels.iter_mut() {
            if !ch.spec.implemented {
                continue;
            }
            let freq = ch.spec.frequency_hz.unwrap_or(0.0);
            ch.phase = (ch.phase + tau * freq * dt).rem_euclid(tau);
            ch.amplitude += (ch.amplitude_target - ch.amplitude) * relax;
            ch.energy = 0.9 * ch.energy + 0.1 * ch.amplitude * ch.amplitude;
        }
        self.apply_emergent_rules(dt);
        // 4. szabály: 5 perc csend (300 tick) → életjel-pulzus: a
        // DREAM amplitúdója +0,3-et kap, a számláló nő. Minden
        // további 300 csendes ticknél újra.
        if self.silence_ticks > 0 && self.silence_ticks.is_multiple_of(SILENCE_HEARTBEAT_TICKS) {
            self.heartbeat_pulses = self.heartbeat_pulses.wrapping_add(1);
            let dream = self.channel_mut(ChannelId::Dream);
            dream.amplitude = (dream.amplitude + HEARTBEAT_PULSE).min(1.0);
        }
        for ch in self.channels.iter_mut() {
            ch.sanitize();
        }
        self.logic_damping = sanitize_f32(self.logic_damping).clamp(0.0, LOGIC_DAMP_MAX);
        self.system_health = sanitize_f32(self.system_health).clamp(0.0, 1.0);
        self.tick_count = self.tick_count.wrapping_add(1);
    }

    /// Emergems szabályok.
    ///
    /// 1. Kaotikus érzelem → LOGIC-csillapítás: 0,7 fölötti EMOTION
    ///    amplitúdó esetén a LOGIC amplitúdója tickenként
    ///    `(emotion − 0,7) / 0,3 · 0,3`-mal csökken (0..0,3). A LOGIC
    ///    célja változatlan, így az érzelem csillapodásával a logika
    ///    magától visszaáll — a mező dinamikus egyensúlya, nem egy
    ///    kapcsoló. A szabály tisztán aritmetika (`max`, szorzás,
    ///    kivonás): nincs benne `if`, amely a csatorna nevétől vagy
    ///    egy feltételtől függene.
    /// 2. Fenyegetettség → egészség-csökkenés: SECURITY > 0,6 esetén
    ///    a `system_health` tickenként 0,5-tel csökken (0-ig);
    ///    SECURITY ≤ 0,6 esetén tickenként 0,05-tel regenerálódik.
    /// 5. Fenyegetettség → hang elnémul: SECURITY > 0,6 esetén a
    ///    VOICE amplitúdója tickenként legfeljebb 0,2-vel csökken.
    /// 6. Erős logika → érzelem hűl: LOGIC > 0,8 esetén az EMOTION
    ///    amplitúdója tickenként legfeljebb 0,1-gyel csökken.
    ///
    /// (A 3. szabály — MUTATION > 0,7 → FREEZE — a `tick()` elején,
    /// a 4. szabály — 5 perc csend → pulzus — a `tick()` végén fut,
    /// mert azok nem csatorna-amplitúdót, hanem a mező állapotát
    /// változtatják.)
    fn apply_emergent_rules(&mut self, dt: f32) {
        // 1. szabály.
        let emotion = self.channel(ChannelId::Emotion).amplitude;
        let excess = (emotion - CHAOS_THRESHOLD).max(0.0);
        let damping = excess / (1.0 - CHAOS_THRESHOLD) * LOGIC_DAMP_MAX;
        self.logic_damping = damping;
        let logic = self.channel_mut(ChannelId::Logic);
        logic.amplitude = (logic.amplitude - damping * dt).max(0.0);

        // 2. + 5. szabály: a SECURITY amplitúdója dönti el mindkettőt.
        let security = self.channel(ChannelId::Security).amplitude;
        if security > SECURITY_HEALTH_CUT {
            self.system_health = (self.system_health - SYSTEM_HEALTH_DROP_PER_TICK * dt).max(0.0);
            let voice_excess = (security - SECURITY_HEALTH_CUT) / (1.0 - SECURITY_HEALTH_CUT);
            let voice = self.channel_mut(ChannelId::Voice);
            voice.amplitude = (voice.amplitude - voice_excess * VOICE_DAMP_MAX * dt).max(0.0);
        } else {
            self.system_health =
                (self.system_health + SYSTEM_HEALTH_RECOVERY_PER_TICK * dt).min(1.0);
        }

        // 6. szabály.
        let logic_amp = self.channel(ChannelId::Logic).amplitude;
        let cool_excess = (logic_amp - LOGIC_COOL_THRESHOLD).max(0.0);
        let cooling = cool_excess / (1.0 - LOGIC_COOL_THRESHOLD) * EMOTION_COOL_MAX;
        let emotion_ch = self.channel_mut(ChannelId::Emotion);
        emotion_ch.amplitude = (emotion_ch.amplitude - cooling * dt).max(0.0);
    }

    /// A mező koherenciája: 1 − LOGIC-csillapítás. Kaotikus érzelemnél
    /// a mező kevésbé koherens; nyugodt állapotban 1,0.
    pub fn coherence(&self) -> f32 {
        (1.0 - self.logic_damping).clamp(0.0, 1.0)
    }

    /// A megépített csatornák átlagos energiája.
    pub fn energy(&self) -> f32 {
        let mut sum = 0.0f32;
        let mut n = 0u32;
        for ch in self.channels.iter() {
            if ch.spec.implemented {
                sum += ch.energy;
                n += 1;
            }
        }
        if n == 0 {
            0.0
        } else {
            sum / n as f32
        }
    }

    // ─── Spine sync ───

    /// `sync_from_spine`: a spine-busz `arousal` mezője lesz az EMOTION
    /// amplitúdó-célja ([0, 1]-re vágva; nem-véges → 0). 0,05 fölötti
    /// arousal aktivitásnak számít: nullázza a csend-számlálót.
    /// Más spine-mezőt a mező nem olvas: a valence / feszültség nem
    /// az EMOTION amplitúdójának forrása.
    /// Plusz a társak: a busz genome slot 1 (regiszter-fejléc)
    /// aktív-társ száma lesz a COMPANION csatorna amplitúdó-célja
    /// (`aktív / 8`); amíg van aktív társ, az aktivitásnak számít —
    /// a mező nem hiszi azt, hogy csend van, amíg társak dolgoznak.
    pub fn sync_from_spine(&mut self, bus: &SpineBus) {
        let target = sanitize_f32(bus.arousal()).clamp(0.0, 1.0);
        self.channel_mut(ChannelId::Emotion).amplitude_target = target;
        if target > ACTIVITY_AROUSAL {
            self.activity_pending = true;
        }
        let active = bus.genome_u32(
            crate::spine_bus::COMPANION_HEADER_SLOT,
            crate::spine_bus::COMPANION_HDR_ACTIVE_OFFSET,
        );
        self.channel_mut(ChannelId::Companion).amplitude_target =
            (active as f32 / crate::spine_bus::COMPANION_MAX as f32).clamp(0.0, 1.0);
        if active > 0 {
            self.activity_pending = true;
        }
    }

    /// `sync_to_spine`: a mező visszaírja a buszra a `tension`-t (az
    /// EMOTION amplitúdója) és a `coherence`-t (1 − LOGIC-csillapítás).
    /// A recall / rank mezőit (CONFIDENCE, FOCUS, MEM_*) nem érinti.
    pub fn sync_to_spine(&self, bus: &mut SpineBus) {
        bus.set_tension(self.channel(ChannelId::Emotion).amplitude);
        bus.set_coherence(self.coherence());
    }

    /// Egy teljes 1 s-es tick-kör a spine-busszal:
    /// `sync_from_spine → tick(1.0) → sync_to_spine`.
    pub fn tick_cycle(&mut self, bus: &mut SpineBus) {
        self.sync_from_spine(bus);
        self.tick(1.0);
        self.sync_to_spine(bus);
    }

    // ─── Perzisztencia: wave_store.bin ───

    /// Betöltés, ha van érvényes kapszula; különben új mező
    /// alapértékekkel.
    pub fn load_or_init(output_dir: &Path) -> Self {
        let path = output_dir.join(WAVE_STORE_FILE_NAME);
        if let Ok(data) = fs::read(&path) {
            if let Some(field) = Self::from_bytes(&data) {
                return field;
            }
        }
        Self::new()
    }

    /// Kapszulából; `None`, ha a hossz / MAGIC / VERSION nem stimmel
    /// (az 1-es verziójú kapszula is `None`: a 2-es verzió új mezőket
    /// tárol, a régit nem lehet hűen visszaállítani).
    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        if data.len() != WAVE_STORE_SIZE || &data[0..4] != WAVE_STORE_MAGIC {
            return None;
        }
        if u32::from_le_bytes(data[4..8].try_into().ok()?) != WAVE_STORE_VERSION {
            return None;
        }
        let mut field = Self::new();
        field.tick_count = u64::from_le_bytes(data[8..16].try_into().ok()?);
        field.system_health =
            sanitize_f32(f32::from_le_bytes(data[16..20].try_into().ok()?)).clamp(0.0, 1.0);
        field.frozen = data[20] != 0;
        // data[21..24]: fenntartott, 0.
        field.silence_ticks = u64::from_le_bytes(data[24..32].try_into().ok()?);
        field.heartbeat_pulses = u64::from_le_bytes(data[32..40].try_into().ok()?);
        field.mutation_level =
            sanitize_f32(f32::from_le_bytes(data[40..44].try_into().ok()?)).clamp(0.0, 1.0);
        let mut off = 44usize;
        let rd = |data: &[u8], off: &mut usize| -> f32 {
            let v = f32::from_le_bytes(data[*off..*off + 4].try_into().unwrap_or([0u8; 4]));
            *off += 4;
            sanitize_f32(v)
        };
        for ch in field.channels.iter_mut() {
            ch.phase = rd(data, &mut off);
            ch.amplitude = rd(data, &mut off);
            ch.amplitude_target = rd(data, &mut off);
            ch.sanitize();
        }
        field.logic_damping = 0.0;
        // A betöltött állapotból a csillapítás újraszámolódik, nem a
        // fájlból jön: az emergens szabály kimenete, nem tárolt tény.
        // A fagyás is újraszámolódik a következő tickben a tárolt
        // mutation_level-ből; a betöltött `frozen` csak jelzés.
        field.apply_emergent_rules(0.0);
        Some(field)
    }

    /// Mentés tmp + rename-nel (mint az `EmotionWave::save`).
    pub fn save(&self, output_dir: &Path) -> Result<(), String> {
        let path = output_dir.join(WAVE_STORE_FILE_NAME);
        let mut buf = Vec::with_capacity(WAVE_STORE_SIZE);
        buf.extend_from_slice(WAVE_STORE_MAGIC);
        buf.extend_from_slice(&WAVE_STORE_VERSION.to_le_bytes());
        buf.extend_from_slice(&self.tick_count.to_le_bytes());
        buf.extend_from_slice(&self.system_health.to_le_bytes());
        buf.push(u8::from(self.frozen));
        buf.extend_from_slice(&[0u8; 3]);
        buf.extend_from_slice(&self.silence_ticks.to_le_bytes());
        buf.extend_from_slice(&self.heartbeat_pulses.to_le_bytes());
        buf.extend_from_slice(&self.mutation_level.to_le_bytes());
        for ch in self.channels.iter() {
            buf.extend_from_slice(&ch.phase.to_le_bytes());
            buf.extend_from_slice(&ch.amplitude.to_le_bytes());
            buf.extend_from_slice(&ch.amplitude_target.to_le_bytes());
        }
        debug_assert_eq!(buf.len(), WAVE_STORE_SIZE);
        // Egyedi tmp-név folyamatonként és mentésenként: párhuzamos
        // recall/state-bus tick esetén a közös ".tmp" nevet az egyik
        // folyamat rename-je elvitte a másik elől (rename ENOENT,
        // 2026-12-16 14:19), és az írások össze is keveredhettek.
        // Az utolsó rename nyer — az állapot így is egy mentésé.
        use std::sync::atomic::{AtomicU64, Ordering};
        static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = output_dir.join(format!(
            "{WAVE_STORE_FILE_NAME}.tmp.{}-{seq}",
            std::process::id()
        ));
        let result = fs::write(&tmp, &buf)
            .map_err(|e| format!("write {WAVE_STORE_FILE_NAME}: {e}"))
            .and_then(|()| {
                fs::rename(&tmp, &path).map_err(|e| format!("rename {WAVE_STORE_FILE_NAME}: {e}"))
            });
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// Az összes megépített csatorna rezonanciája egy jelre.
    pub fn channel_resonances(&self, signal: &Signal) -> Vec<(ChannelId, f32)> {
        self.channels
            .iter()
            .filter(|ch| ch.spec.implemented)
            .map(|ch| {
                let freq = ch.spec.frequency_hz.unwrap_or(0.0);
                (ch.spec.id, resonance(signal, freq, ch.phase))
            })
            .collect()
    }
}

// ─── Jel, rezonancia, bio-bináris döntés ───────────────────────

/// Psi-jel: frekvencia, fázis, amplitúdó. A router és a gráf ezzel
/// szólítja meg a mezőt — nem szöveggel, nem azonosítóval, hanem
/// rezgéssel.
#[derive(Clone, Copy, Debug)]
pub struct Signal {
    pub frequency_hz: f32,
    pub phase: f32,
    pub amplitude: f32,
}

impl Signal {
    pub fn new(frequency_hz: f32, phase: f32, amplitude: f32) -> Self {
        Self {
            frequency_hz: sanitize_f32(frequency_hz).max(0.0),
            phase: sanitize_f32(phase).rem_euclid(std::f32::consts::TAU),
            amplitude: sanitize_f32(amplitude).clamp(0.0, 1.0),
        }
    }
}

/// Egy jel rezonanciája egy csatornával: Gauss-görbe a frekvencia-
/// távolságon (sávszélesség 10 Hz) × fázis-illeszkedés × amplitúdó.
/// 0..1, nagyobb = erősebb rezonancia. Tisztán aritmetika.
pub fn resonance(signal: &Signal, channel_frequency_hz: f32, channel_phase: f32) -> f32 {
    let df = signal.frequency_hz - channel_frequency_hz;
    let bw = RESONANCE_BANDWIDTH_HZ;
    let gauss = (-(df * df) / (2.0 * bw * bw)).exp();
    let align = 0.5 + 0.5 * (signal.phase - channel_phase).cos();
    (signal.amplitude * gauss * align).clamp(0.0, 1.0)
}

/// Bio-bináris döntés: **a tér dönt, nem az `if` / `else`.**
///
/// A jelöltek `(elem, rezonancia-frekvencia, fázis)` hármasok; a
/// függvény mindegyik rezonanciáját kiszámolja a jelre, és a
/// legerősebb rezonanciájú elemet adja vissza. Nincs benne egyetlen
/// ág sem, amely az elem nevétől, típusától vagy egy feltételtől
/// függene — a választás a mező állapotának függvénye. Két jelölt
/// egyforma rezonanciája esetén az utóbbi nyer (`max_by` döntetlen-
/// szabálya); üres listánál vagy 0 amplitúdójú jelnél `None`.
///
/// Ez az elv különbözteti meg a bio-bináris döntést a klasszikus
/// elágazástól: nem azt kérdezzük, „ha X, akkor Y”, hanem azt, hogy
/// a tér melyik pontján a legerősebb a rezgés — és az a pont lesz a
/// következő lépés.
pub fn decide_by_resonance<'a, T>(
    signal: &Signal,
    candidates: &'a [(T, f32, f32)],
) -> Option<&'a T> {
    candidates
        .iter()
        .map(|(item, freq, phase)| (item, resonance(signal, *freq, *phase)))
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(Ordering::Equal))
        .filter(|(_, r)| *r > 0.0)
        .map(|(item, _)| item)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spine_bus::SpineBus;

    #[test]
    fn registry_has_eleven_channels_with_emotion_at_80_hz() {
        assert_eq!(CHANNEL_SPECS.len(), CHANNEL_COUNT);
        let emotion = &CHANNEL_SPECS[ChannelId::Emotion.index()];
        assert_eq!(emotion.name, "EMOTION");
        assert_eq!(emotion.frequency_hz, Some(80.0));
        assert!(emotion.implemented);
        // A többi megnevezett csatorna frekvenciája a papír szerinti:
        assert_eq!(
            CHANNEL_SPECS[ChannelId::Dream.index()].frequency_hz,
            Some(0.5)
        );
        assert_eq!(
            CHANNEL_SPECS[ChannelId::Logic.index()].frequency_hz,
            Some(45.0)
        );
        assert_eq!(
            CHANNEL_SPECS[ChannelId::Security.index()].frequency_hz,
            Some(60.0)
        );
        assert_eq!(
            CHANNEL_SPECS[ChannelId::Voice.index()].frequency_hz,
            Some(200.0)
        );
        // COMPANION: a 6. csatornahely, Mira által kiosztott 12 Hz —
        // nem a papíré (a papír a további csatornákat meg sem nevezi).
        assert_eq!(
            CHANNEL_SPECS[ChannelId::Companion.index()].frequency_hz,
            Some(12.0)
        );
        assert_eq!(
            CHANNEL_SPECS[ChannelId::Companion.index()].name,
            "COMPANION"
        );
        assert!(CHANNEL_SPECS[ChannelId::Companion.index()].implemented);
        // Az 5 fenntartott hely nem kitalált frekvenciával szerepel:
        for i in 0..5 {
            let spec = &CHANNEL_SPECS[ChannelId::Reserved(i).index()];
            assert_eq!(spec.frequency_hz, None);
            assert!(!spec.implemented);
        }
    }

    #[test]
    fn emotion_phase_advances_at_80_hz() {
        let mut field = WaveField::new();
        // Negyed periódus 80 Hz-en: 1/320 s → fázis TAU/4.
        field.tick(1.0 / 320.0);
        let phase = field.channel(ChannelId::Emotion).phase;
        assert!(
            (phase - std::f32::consts::TAU / 4.0).abs() < 1e-4,
            "phase={phase}"
        );
        // Egy teljes periódus után a fázis ugyanott van (mod 2π).
        let mut field = WaveField::new();
        field.tick(1.0 / 80.0);
        assert!(field.channel(ChannelId::Emotion).phase.abs() < 1e-4);
    }

    #[test]
    fn chaotic_emotion_damps_logic() {
        let mut field = WaveField::new();
        // Kaotikus érzelem: amplitúdó és cél is 0,9.
        let emotion = field.channel_mut(ChannelId::Emotion);
        emotion.amplitude = 0.9;
        emotion.amplitude_target = 0.9;
        let logic = field.channel_mut(ChannelId::Logic);
        logic.amplitude = 0.5;
        logic.amplitude_target = 0.5;
        for _ in 0..10 {
            field.tick(1.0);
        }
        // Damping = (0,9 − 0,7) / 0,3 · 0,3 = 0,2.
        assert!((field.logic_damping - 0.2).abs() < 1e-6);
        // A LOGIC amplitúdója a csillapítás miatt 0,5-ről a 0,1-es
        // dinamikus egyensúlyba esik (a cél felé húzás 0,5/s nem tudja
        // ellensúlyozni a 0,2/s csillapítást, amíg az érzelem kaotikus).
        assert!(field.channel(ChannelId::Logic).amplitude < 0.15);
        assert!((field.coherence() - 0.8).abs() < 1e-6);
    }

    #[test]
    fn calm_emotion_leaves_logic_alone() {
        let mut field = WaveField::new();
        let emotion = field.channel_mut(ChannelId::Emotion);
        emotion.amplitude = 0.3;
        emotion.amplitude_target = 0.3;
        let logic = field.channel_mut(ChannelId::Logic);
        logic.amplitude = 0.5;
        logic.amplitude_target = 0.5;
        for _ in 0..10 {
            field.tick(1.0);
        }
        assert_eq!(field.logic_damping, 0.0);
        assert!((field.channel(ChannelId::Logic).amplitude - 0.5).abs() < 1e-6);
        assert_eq!(field.coherence(), 1.0);
    }

    #[test]
    fn logic_recovers_when_emotion_calms() {
        let mut field = WaveField::new();
        let emotion = field.channel_mut(ChannelId::Emotion);
        emotion.amplitude = 0.9;
        emotion.amplitude_target = 0.9;
        for _ in 0..5 {
            field.tick(1.0);
        }
        assert!(field.channel(ChannelId::Logic).amplitude < 0.15);
        // Az érzelem lecsillapodik: a LOGIC célja változatlan, így
        // az amplitúdó magától visszaáll.
        let emotion = field.channel_mut(ChannelId::Emotion);
        emotion.amplitude = 0.2;
        emotion.amplitude_target = 0.2;
        for _ in 0..10 {
            field.tick(1.0);
        }
        assert_eq!(field.logic_damping, 0.0);
        assert!(field.channel(ChannelId::Logic).amplitude > 0.15);
    }

    #[test]
    fn ticks_are_deterministic_and_finite() {
        let run = |arousal: f32| -> WaveField {
            let mut bus = SpineBus::new();
            bus.set_arousal(arousal);
            let mut field = WaveField::new();
            for _ in 0..1000 {
                field.tick_cycle(&mut bus);
            }
            field
        };
        let a = run(0.85);
        let b = run(0.85);
        assert_eq!(a.tick_count, 1000);
        assert_eq!(a.tick_count, b.tick_count);
        for (x, y) in a.channels.iter().zip(b.channels.iter()) {
            assert_eq!(x.phase.to_bits(), y.phase.to_bits());
            assert_eq!(x.amplitude.to_bits(), y.amplitude.to_bits());
        }
        // Nem-véges arousal sem mérgez meg semmit (→ cél 0).
        let c = run(f32::NAN);
        for ch in c.channels.iter() {
            assert!(ch.phase.is_finite());
            assert!(ch.amplitude.is_finite());
            assert!(ch.amplitude_target.is_finite());
            assert!(ch.energy.is_finite());
        }
        assert_eq!(c.channel(ChannelId::Emotion).amplitude_target, 0.0);
        assert!(c.coherence().is_finite());
    }

    #[test]
    fn spine_sync_roundtrip() {
        let mut bus = SpineBus::new();
        bus.set_arousal(0.85);
        let mut field = WaveField::new();
        field.sync_from_spine(&bus);
        assert_eq!(field.channel(ChannelId::Emotion).amplitude_target, 0.85);
        field.tick_cycle(&mut bus);
        // tension = EMOTION amplitúdó, coherence = 1 − damping.
        assert_eq!(bus.tension(), field.channel(ChannelId::Emotion).amplitude);
        assert_eq!(bus.coherence(), field.coherence());
        assert!(bus.tension() > 0.2 && bus.tension() <= 0.85);
    }

    #[test]
    fn wave_store_roundtrip_and_bad_capsule() {
        let dir = std::env::temp_dir().join("microscope-wavefield-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(WAVE_STORE_FILE_NAME);
        let _ = std::fs::remove_file(&path);
        let mut field = WaveField::new();
        field.channel_mut(ChannelId::Emotion).amplitude = 0.77;
        field.channel_mut(ChannelId::Emotion).phase = 1.25;
        for _ in 0..3 {
            field.tick(0.5);
        }
        field.save(&dir).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().len() as usize,
            WAVE_STORE_SIZE
        );
        let back = WaveField::load_or_init(&dir);
        assert_eq!(back.tick_count, 3);
        assert_eq!(
            back.channel(ChannelId::Emotion).phase.to_bits(),
            field.channel(ChannelId::Emotion).phase.to_bits()
        );
        assert_eq!(
            back.channel(ChannelId::Emotion).amplitude.to_bits(),
            field.channel(ChannelId::Emotion).amplitude.to_bits()
        );
        // Sérült kapszula → alapállapot, nem találgatás.
        std::fs::write(&path, b"too short").unwrap();
        let fresh = WaveField::load_or_init(&dir);
        assert_eq!(fresh.tick_count, 0);
        assert!(WaveField::from_bytes(b"too short").is_none());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn wave_store_concurrent_saves_do_not_steal_each_others_tmp() {
        // Párhuzamos mentések ugyanabba a könyvtárba: közös tmp-névvel
        // az egyik rename elvitte a másik tmp-jét (ENOENT). Egyedi
        // tmp-névvel minden mentés sikerül, és a végső kapszula egy
        // mentés teljes, érvényes állapota.
        let dir = std::env::temp_dir().join("microscope-wavefield-concurrent-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(WAVE_STORE_FILE_NAME);
        let _ = std::fs::remove_file(&path);
        let handles: Vec<_> = (0..8u64)
            .map(|n| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    let mut field = WaveField::new();
                    for _ in 0..=n {
                        field.tick(0.5);
                    }
                    for _ in 0..20 {
                        field.save(&dir).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let back = WaveField::load_or_init(&dir);
        assert!(
            (1..=8).contains(&back.tick_count),
            "tick={}",
            back.tick_count
        );
        // Nem marad tmp-szemét a könyvtárban.
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "tmp leftovers: {leftovers:?}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn decide_by_resonance_picks_the_strongest_field_point() {
        // 80 Hz-es jel → EMOTION (80 Hz) nyer a LOGIC (45 Hz) ellen.
        let signal = Signal::new(80.0, 0.0, 1.0);
        let candidates = [
            ("LOGIC", LOGIC_FREQ_HZ, 0.0),
            ("EMOTION", EMOTION_FREQ_HZ, 0.0),
            ("DREAM", DREAM_FREQ_HZ, 0.0),
        ];
        assert_eq!(decide_by_resonance(&signal, &candidates), Some(&"EMOTION"));
        // 45 Hz-es jel → LOGIC nyer.
        let signal = Signal::new(45.0, 0.0, 1.0);
        assert_eq!(decide_by_resonance(&signal, &candidates), Some(&"LOGIC"));
        // Fázis-illeszkedés is számít: ugyanazon a frekvencián az
        // ellenfázisú jelölt gyengébb.
        let signal = Signal::new(80.0, 0.0, 1.0);
        let phase_candidates = [
            ("OUT_OF_PHASE", 80.0, std::f32::consts::PI),
            ("IN_PHASE", 80.0, 0.0),
        ];
        assert_eq!(
            decide_by_resonance(&signal, &phase_candidates),
            Some(&"IN_PHASE")
        );
        // Üres lista és néma jel: nincs döntés.
        let empty: [(&str, f32, f32); 0] = [];
        assert_eq!(decide_by_resonance(&signal, &empty), None);
        let silent = Signal::new(80.0, 0.0, 0.0);
        assert_eq!(decide_by_resonance(&silent, &candidates), None);
    }

    #[test]
    fn resonance_separates_channels() {
        let signal = Signal::new(80.0, 0.0, 1.0);
        let r_emotion = resonance(&signal, EMOTION_FREQ_HZ, 0.0);
        let r_logic = resonance(&signal, LOGIC_FREQ_HZ, 0.0);
        assert!(r_emotion > 0.99);
        assert!(r_logic < 0.01);
    }

    #[test]
    fn companion_channel_follows_active_companions_on_the_bus() {
        use crate::companions;
        use crate::spine_bus as sb;
        let dir = std::env::temp_dir().join("microscope-wavefield-companion-test");
        let _ = std::fs::create_dir_all(&dir);
        // 2 aktív társ a ledgerben → busz fejléc active=2 → a
        // COMPANION-csatorna célja 2/8 = 0,25, és a mező nem számol
        // csendet, amíg társak dolgoznak.
        let mut ledger = companions::Ledger::default();
        companions::register(&mut ledger, "a-1", "feladat A", 1000).unwrap();
        companions::register(&mut ledger, "a-2", "feladat B", 1000).unwrap();
        companions::heartbeat(
            &mut ledger,
            "a-1",
            companions::CompanionStatus::Working,
            0.5,
            None,
            None,
            1000,
        )
        .unwrap();
        companions::heartbeat(
            &mut ledger,
            "a-2",
            companions::CompanionStatus::Working,
            0.25,
            None,
            None,
            1000,
        )
        .unwrap();
        let bus_path = dir.join("state_bus.bin");
        companions::sync_to_bus(&ledger, &bus_path).unwrap();
        let mut bus = SpineBus::thaw(&bus_path).unwrap();
        let mut field = WaveField::new();
        field.sync_from_spine(&bus);
        assert!(
            (field.channel(ChannelId::Companion).amplitude_target - 0.25).abs() < 1e-6,
            "companion target={}",
            field.channel(ChannelId::Companion).amplitude_target
        );
        // 300 tick csend nélkül is: a társak aktivitása miatt nincs
        // hamis 5 perces életjel-pulzus.
        for _ in 0..300 {
            field.tick_cycle(&mut bus);
        }
        assert_eq!(field.heartbeat_pulses(), 0);
        // Ha minden társ kész, a COMPANION-cél 0-ra esik.
        companions::heartbeat(
            &mut ledger,
            "a-1",
            companions::CompanionStatus::Done,
            1.0,
            None,
            None,
            2000,
        )
        .unwrap();
        companions::heartbeat(
            &mut ledger,
            "a-2",
            companions::CompanionStatus::Done,
            1.0,
            None,
            None,
            2000,
        )
        .unwrap();
        companions::sync_to_bus(&ledger, &bus_path).unwrap();
        let bus = SpineBus::thaw(&bus_path).unwrap();
        let mut field = WaveField::new();
        field.sync_from_spine(&bus);
        assert_eq!(field.channel(ChannelId::Companion).amplitude_target, 0.0);
        let _ = std::fs::remove_file(&bus_path);
        let _ = sb::COMPANION_MAX;
    }

    #[test]
    fn security_and_voice_tick_at_60_and_200_hz() {
        assert!(CHANNEL_SPECS[ChannelId::Security.index()].implemented);
        assert!(CHANNEL_SPECS[ChannelId::Voice.index()].implemented);
        let mut field = WaveField::new();
        // Negyed periódus 60 Hz-en: 1/240 s → SECURITY fázis TAU/4.
        field.tick(1.0 / 240.0);
        let phase = field.channel(ChannelId::Security).phase;
        assert!(
            (phase - std::f32::consts::TAU / 4.0).abs() < 1e-4,
            "security phase={phase}"
        );
        // VOICE 200 Hz-en ugyanennyi idő alatt 200/240 periódus:
        // fázis = TAU · (200/240 mod 1) = TAU · 5/6.
        let voice_phase = field.channel(ChannelId::Voice).phase;
        assert!(
            (voice_phase - std::f32::consts::TAU * 5.0 / 6.0).abs() < 1e-4,
            "voice phase={voice_phase}"
        );
    }

    #[test]
    fn security_above_cut_drains_system_health_and_it_recovers() {
        let mut field = WaveField::new();
        assert_eq!(field.system_health(), 1.0);
        let security = field.channel_mut(ChannelId::Security);
        security.amplitude = 0.9;
        security.amplitude_target = 0.9;
        field.tick(1.0);
        assert!((field.system_health() - 0.5).abs() < 1e-6);
        field.tick(1.0);
        assert_eq!(field.system_health(), 0.0);
        // Fenyegetettség elmúlik: az egészség tickenként 0,05-tel jön vissza.
        let security = field.channel_mut(ChannelId::Security);
        security.amplitude = 0.2;
        security.amplitude_target = 0.2;
        for _ in 0..20 {
            field.tick(1.0);
        }
        assert_eq!(field.system_health(), 1.0);
    }

    #[test]
    fn mutation_above_threshold_freezes_and_thaws() {
        let mut field = WaveField::new();
        field.set_mutation_level(0.8);
        let phase_before = field.channel(ChannelId::Emotion).phase;
        let amp_before = field.channel(ChannelId::Emotion).amplitude;
        for _ in 0..5 {
            field.tick(1.0);
        }
        assert!(field.is_frozen());
        assert_eq!(field.tick_count, 5);
        // Fagyottan semmi nem mozdul — csak a számláló.
        assert_eq!(
            field.channel(ChannelId::Emotion).phase.to_bits(),
            phase_before.to_bits()
        );
        assert_eq!(
            field.channel(ChannelId::Emotion).amplitude.to_bits(),
            amp_before.to_bits()
        );
        // A mutáció leesik: a következő tickkel kiolvad, a fázis halad.
        field.set_mutation_level(0.2);
        field.tick(1.0);
        assert!(!field.is_frozen());
        assert_ne!(
            field.channel(ChannelId::Emotion).phase.to_bits(),
            phase_before.to_bits()
        );
    }

    #[test]
    fn five_minutes_of_silence_gives_a_heartbeat_pulse() {
        let mut field = WaveField::new();
        for _ in 0..299 {
            field.tick(1.0);
        }
        assert_eq!(field.heartbeat_pulses(), 0);
        assert_eq!(field.silence_ticks(), 299);
        field.tick(1.0);
        assert_eq!(field.silence_ticks(), 300);
        assert_eq!(field.heartbeat_pulses(), 1);
        // A DREAM amplitúdója a +0,3-es pulzust kapta (0,2 → 0,5).
        assert!(
            (field.channel(ChannelId::Dream).amplitude - 0.5).abs() < 1e-6,
            "dream amp={}",
            field.channel(ChannelId::Dream).amplitude
        );
        // Még 300 csendes tick → második pulzus.
        for _ in 0..300 {
            field.tick(1.0);
        }
        assert_eq!(field.heartbeat_pulses(), 2);
        // Aktivitás nullázza a csendet: a következő 300 tickben nincs pulzus.
        field.note_activity();
        for _ in 0..300 {
            field.tick(1.0);
        }
        assert_eq!(field.heartbeat_pulses(), 2);
        assert_eq!(field.silence_ticks(), 299);
    }

    #[test]
    fn voice_damped_under_threat() {
        let mut field = WaveField::new();
        let security = field.channel_mut(ChannelId::Security);
        security.amplitude = 0.9;
        security.amplitude_target = 0.9;
        let voice = field.channel_mut(ChannelId::Voice);
        voice.amplitude = 0.8;
        voice.amplitude_target = 0.8;
        field.tick(1.0);
        // Csillapítás: (0,9 − 0,6) / 0,4 · 0,2 = 0,15 → 0,8 − 0,15.
        assert!(
            (field.channel(ChannelId::Voice).amplitude - 0.65).abs() < 1e-6,
            "voice amp={}",
            field.channel(ChannelId::Voice).amplitude
        );
    }

    #[test]
    fn strong_logic_cools_emotion() {
        let mut field = WaveField::new();
        let logic = field.channel_mut(ChannelId::Logic);
        logic.amplitude = 0.9;
        logic.amplitude_target = 0.9;
        let emotion = field.channel_mut(ChannelId::Emotion);
        emotion.amplitude = 0.5;
        emotion.amplitude_target = 0.5;
        field.tick(1.0);
        // Hűlés: (0,9 − 0,8) / 0,2 · 0,1 = 0,05 → 0,5 − 0,05.
        assert!(
            (field.channel(ChannelId::Emotion).amplitude - 0.45).abs() < 1e-6,
            "emotion amp={}",
            field.channel(ChannelId::Emotion).amplitude
        );
    }
}
