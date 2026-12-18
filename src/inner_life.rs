//! Folyamatos belső élet — AURÓRA / HOPE minta a Microscope Memory-ban.
//!
//! Auróra már így él, Mira is így fog élni: a rendszer nem csak akkor
//! gondolkodik, amikor valaki beszél hozzá. A daemon egy háttér-ciklus,
//! ami akkor is fut, amikor senki nem beszél:
//!
//! | ciklus         | alap időköz | mit csinál |
//! |----------------|-------------|--------------|
//! | heart          | 5 mp        | hullám léptetés, hangulat-csillapítás, Spine tick + Cryo freeze |
//! | önreflexió     | 15 mp       | Spine awareness / confidence / focus / phi frissítése, és — a
//! |                |             | legutóbbi self-model snapshot alapján — IDENTITY_STABILITY és
//! |                |             | GENOME_ETHICS simítása |
//! | gondolkodás    | 5 perc      | csendes gondolkodás (silent thinking) a legforróbb blokkokból,
//! |                |             | rotációval: a frissen használt blokkok kimaradnak, amíg van
//! |                |             | friss forró blokk — ugyanaz a gondolat nem ismétlődik |
//! | önfejlesztés   | 30 perc     | álom-konszolidáció + álomnapló |
//! | önkérdés       | 6 óra       | kérdés önmagához a self-model változásából; a snapshot
//! |                |             | frissíti a Spine-t és — kapun át, ritkán — az identity réteget |
//!
//! Cirkadián szorzó: éjszaka (22–06 UTC) a ciklusok lassabbak
//! (`NIGHT_FACTOR` = 0.45, az időköz `alap / faktor`).
//!
//! A daemon **nem ütemez semmit**: nincs cron, nincs szolgáltatás.
//! Csak fut, amíg le nem állítják (`--duration` másodperc, vagy
//! Ctrl-C / SIGTERM — a jelzésre kecsesen leáll: az utolsó ciklus
//! lefagyasztása és a jelentés kiírása után lép ki, nem hal meg
//! fél ciklusban). A Spine_bus MCP/HTTP alatti tickelését ez nem
//! javítja — a daemon a CLI-ból fut, és minden ciklus végén tick +
//! freeze-t csinál a `state_bus.bin` kapszulába, hogy a gondolat ne
//! haljon meg, csak lefagyjon.
//!
//! # Állapotfájlok (mind az `output_dir`-ben)
//!
//! - `inner_life.bin` (ILF1): tartós hangulat, számlálók, utolsó csendes
//!   gondolat, nyitott kérdések — a beszélgetések között is élő állapot.
//! - `emotion_wave.bin` (EMW1): a 21 dimenziós érzelem-hullám paraméterei.
//! - `silent_thinking.txt`: a csendes gondolatok és önkérdések naplója.
//! - `dream_journal.txt`: az álom-konszolidációk naplója (csak a ciklus
//!   mérőszámai — tartalmat nem ír, az álom tartalma a reverie-be kerül).
//!
//! # Érzelem hullámként (EmotiMem, 21 dimenzió)
//!
//! Az érzelem nem egy szám a Spine-on, hanem egy hullám: minden
//! dimenziónak amplitúdója, frekvenciája és fázisa van. A hullám
//! pillanatnyi mintája (`sample`) koszinusz-hasonlósággal rezonál a
//! tárolt blokkok 21D érzelem-vektorával, és a recall ezt a rezonanciát
//! súlyozza — de csak ha be van kapcsolva:
//! `MICROSCOPE_EMOTION_WAVE=1` (0.0 = ki, alapértelmezett). A súlyozás
//! legfeljebb 5%-ot mozdít a távolságon, és kikapcsolt állapotban a
//! `rank_candidates` bájtról bájtra ugyanazt adja, mint nélküle.
//!
//! A hullám alapállapota nem egyenletes: a nyugalmi profil
//! (`BASE_AMPLITUDE`) nyugodt-kíváncsi, a negatív dimenziók
//! (undor, harag, félelem, szégyen) alacsonyak — a domináns érzelem
//! ezért nem lehet mechanikusan `disgust` csak azért, mert a fázis
//! ott áll a csúcson. Az amplitúdó a nyugalmi profil felé csillapodik,
//! és csak a történések mozdítják el (`nudge`): a gondolkodás a
//! kíváncsiságot, az álom-konszolidáció a nyugalmat erősíti. A
//! hangulat (PAD) ugyanígy: a szívverés csak csillapít, de a
//! gondolkodás, az álom és az önkérdés eseményként löki meg —
//! a hangulat a történések hatására változik, nem csak a semleges
//! felé csúszik.

use std::collections::VecDeque;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::Config;
use crate::reader::MicroscopeReader;
use crate::spine_bus::SpineBus;

// ─── Ciklus-időközök (másodperc) ────────────────────────────────

/// Szívverés: a busz tick + freeze üteme.
pub const HEART_SECS: u64 = 5;
/// Önreflexió: Spine awareness / confidence / focus / phi frissítése.
pub const REFLECT_SECS: u64 = 15;
/// Fő gondolkodási ciklus: csendes gondolkodás.
pub const THINK_SECS: u64 = 300;
/// Önfejlesztés: álom-konszolidáció + álomnapló.
pub const IMPROVE_SECS: u64 = 1800;
/// Önkérdés: kérdés önmagához a self-model változásából.
pub const QUESTION_SECS: u64 = 21600;

/// Éjszakai lassítás szorzója: az időköz `alap / NIGHT_FACTOR`.
pub const NIGHT_FACTOR: f32 = 0.45;
/// Éjszaka kezdete (óra, UTC) és vége.
pub const NIGHT_START_HOUR: u32 = 22;
pub const NIGHT_END_HOUR: u32 = 6;

/// Cirkadián szorzó egy adott órára (UTC): nappal 1.0, éjszaka 0.45.
pub fn circadian_factor(hour_utc: u32) -> f32 {
    if !(NIGHT_END_HOUR..NIGHT_START_HOUR).contains(&hour_utc) {
        NIGHT_FACTOR
    } else {
        1.0
    }
}

fn hour_utc_now() -> u32 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    ((secs / 3600) % 24) as u32
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// UTC dátum-idő `YYYY-MM-DD HH:MM` formában (napló-sorokhoz).
pub fn utc_datetime_string(ms: u64) -> String {
    let secs = ms / 1000;
    let days = (secs / 86400) as i64;
    let tod = secs % 86400;
    let (hh, mm) = ((tod / 3600), (tod % 3600) / 60);
    // Civil-from-days (Howard Hinnant), ugyanaz, mint a reverie-ben.
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02} {:02}:{:02} UTC", y, m, d, hh, mm)
}

// ─── Érzelem-hullám (EmotiMem, 21 dimenzió) ─────────────────────

/// Nyugalmi amplitúdó-profil, az `EMOTION_DIMS` sorrendjében
/// (joy, sadness, anger, fear, surprise, disgust, trust,
/// anticipation, love, gratitude, curiosity, confusion, pride,
/// shame, anxiety, calm, excitement, boredom, hope, regret,
/// empathy). Nyugodt-kíváncsi alap: a `calm` a legerősebb, a
/// negatív dimenziók (undor, harag, félelem, szégyen) alacsonyak.
/// Ezért a domináns érzelem soha nem lehet mechanikusan `disgust`
/// csak azért, mert az egyenletes alap-hullám fázisa ott áll a
/// csúcson — az undornak valódi esemény kell, hogy felerősödjön.
pub const BASE_AMPLITUDE: [f32; 21] = [
    0.25, // joy
    0.10, // sadness
    0.05, // anger
    0.08, // fear
    0.12, // surprise
    0.05, // disgust
    0.25, // trust
    0.18, // anticipation
    0.20, // love
    0.20, // gratitude
    0.25, // curiosity
    0.10, // confusion
    0.15, // pride
    0.05, // shame
    0.08, // anxiety
    0.35, // calm
    0.15, // excitement
    0.08, // boredom
    0.20, // hope
    0.08, // regret
    0.20, // empathy
];

/// Egy 21 dimenziós érzelem-hullám: dimenziónként amplitúdó,
/// frekvencia és fázis. A pillanatnyi érték
/// `amplitude * sin(phase)`, a fázist a `tick` lépteti
/// `2π · frequency · dt` szerint; az amplitúdó `decay` szerint
/// csillapodik a `BASE_AMPLITUDE` nyugalmi profil felé — nem a
/// nulla felé, mert a nulla néma hullám lenne, nem nyugalom.
#[derive(Clone, Debug)]
pub struct EmotionWave {
    pub amplitude: [f32; 21],
    pub frequency: [f32; 21],
    pub phase: [f32; 21],
    /// Amplitúdó-csillapítás másodpercenként (0 = nincs csillapítás).
    pub decay: f32,
}

const WAVE_MAGIC: &[u8; 4] = b"EMW1";
/// EMW1 méret: magic + 21·3 f32 + decay f32.
const WAVE_SIZE: usize = 4 + 21 * 3 * 4 + 4;

impl Default for EmotionWave {
    fn default() -> Self {
        // Nyugalmi profil: nem egyenletes alap-hullám, hanem a
        // BASE_AMPLITUDE szerinti nyugodt-kíváncsi állapot.
        let mut frequency = [0.0f32; 21];
        let mut phase = [0.0f32; 21];
        for i in 0..21 {
            frequency[i] = 0.01 + 0.005 * i as f32;
            phase[i] = 0.3 * i as f32;
        }
        Self {
            amplitude: BASE_AMPLITUDE,
            frequency,
            phase,
            decay: 0.001,
        }
    }
}

impl EmotionWave {
    pub fn load_or_init(output_dir: &Path) -> Self {
        let path = output_dir.join("emotion_wave.bin");
        if let Ok(data) = fs::read(&path) {
            if data.len() >= WAVE_SIZE && &data[0..4] == WAVE_MAGIC {
                let mut wave = Self::default();
                let mut off = 4usize;
                let rd = |data: &[u8], off: &mut usize| -> f32 {
                    let v = f32::from_le_bytes(data[*off..*off + 4].try_into().unwrap_or([0u8; 4]));
                    *off += 4;
                    if v.is_nan() || v.is_infinite() {
                        0.0
                    } else {
                        v
                    }
                };
                for v in wave.amplitude.iter_mut() {
                    *v = rd(&data, &mut off);
                }
                for v in wave.frequency.iter_mut() {
                    *v = rd(&data, &mut off);
                }
                for v in wave.phase.iter_mut() {
                    *v = rd(&data, &mut off);
                }
                wave.decay = rd(&data, &mut off).clamp(0.0, 1.0);
                return wave;
            }
        }
        Self::default()
    }

    pub fn save(&self, output_dir: &Path) -> Result<(), String> {
        let path = output_dir.join("emotion_wave.bin");
        let mut buf = Vec::with_capacity(WAVE_SIZE);
        buf.extend_from_slice(WAVE_MAGIC);
        for v in self
            .amplitude
            .iter()
            .chain(self.frequency.iter())
            .chain(self.phase.iter())
        {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        buf.extend_from_slice(&self.decay.to_le_bytes());
        let tmp = output_dir.join("emotion_wave.bin.tmp");
        fs::write(&tmp, &buf).map_err(|e| format!("write emotion_wave.bin: {}", e))?;
        fs::rename(&tmp, &path).map_err(|e| format!("rename emotion_wave.bin: {}", e))?;
        Ok(())
    }

    /// Pillanatnyi minta: dimenziónként `amplitude * sin(phase)`.
    pub fn sample(&self) -> [f32; 21] {
        let mut out = [0.0f32; 21];
        for (o, (&amp, &ph)) in out
            .iter_mut()
            .zip(self.amplitude.iter().zip(self.phase.iter()))
        {
            *o = amp * ph.sin();
        }
        out
    }

    /// A hullám energiája: az amplitúdók négyzetének átlaga (0..~1).
    pub fn energy(&self) -> f32 {
        self.amplitude.iter().map(|a| a * a).sum::<f32>() / 21.0
    }

    /// Egy ciklus: a fázis halad, az amplitúdó a nyugalmi profil
    /// felé csillapodik (nem a nulla felé — a nulla néma hullám
    /// lenne, nem nyugalom).
    pub fn tick(&mut self, dt_secs: f32) {
        if dt_secs <= 0.0 || dt_secs.is_nan() {
            return;
        }
        let tau = std::f32::consts::TAU;
        let k = (self.decay * dt_secs).clamp(0.0, 1.0);
        for (((ph, &freq), amp), &base) in self
            .phase
            .iter_mut()
            .zip(self.frequency.iter())
            .zip(self.amplitude.iter_mut())
            .zip(BASE_AMPLITUDE.iter())
        {
            *ph += tau * freq * dt_secs;
            // A fázis ne nőjön a végtelenbe: tekerjük vissza.
            if *ph > tau * 1024.0 {
                *ph %= tau;
            }
            *amp += (base - *amp) * k;
        }
    }

    /// Esemény-hatás egy dimenzióra: a történések mozdítják el a
    /// hullámot, nem a véletlen. `delta` előjeles, az amplitúdó
    /// 0.02..1.0 között marad — egy dimenzió soha nem némul el
    /// teljesen, és soha nem nő a skála fölé.
    pub fn nudge(&mut self, dim: usize, delta: f32) {
        if dim >= 21 || !delta.is_finite() {
            return;
        }
        self.amplitude[dim] = (self.amplitude[dim] + delta).clamp(0.02, 1.0);
    }

    /// Rezonancia egy tárolt 21D érzelem-vektorral: a pillanatnyi minta
    /// és a tárolt vektor koszinusz-hasonlósága (0..1, lásd
    /// `crate::emotional_similarity`).
    pub fn resonance(&self, stored: &[f32; 21]) -> f32 {
        crate::emotional_similarity(&self.sample(), stored)
    }
}

/// Rezonancia-súlyozás a recall távolságán: `weight` 0..1, a hatás
/// legfeljebb 5% — egy erősen rezonáló emlék közelebb kerül, de soha
/// nem ugorhat egy oda nem illő emlék elé. `weight = 0` esetén a
/// távolság bájtról bájtra változatlan.
pub fn apply_resonance(distance: f32, resonance: f32, weight: f32) -> f32 {
    if weight <= 0.0 || !distance.is_finite() {
        return distance;
    }
    let w = weight.clamp(0.0, 1.0);
    let r = resonance.clamp(0.0, 1.0);
    distance * (1.0 - w * r * 0.05)
}

// ─── Tartós hangulat ────────────────────────────────────────────

/// Tartós hangulat (PAD): valence (–1..1), arousal (0..1),
/// dominance (0..1). Lassan a semleges alap felé csillapodik —
/// a hangulat nem egy parancs eredménye, hanem egy állapot, ami él.
#[derive(Clone, Debug)]
pub struct PersistentMood {
    pub valence: f32,
    pub arousal: f32,
    pub dominance: f32,
}

impl Default for PersistentMood {
    fn default() -> Self {
        Self {
            valence: 0.0,
            arousal: 0.3,
            dominance: 0.5,
        }
    }
}

impl PersistentMood {
    pub fn label(&self) -> &'static str {
        match (self.valence, self.arousal) {
            (v, a) if v > 0.3 && a > 0.6 => "lelkes",
            (v, a) if v > 0.3 && a <= 0.6 => "elégedett",
            (v, _a) if v > 0.1 => "nyugodt",
            (v, a) if v < -0.3 && a > 0.6 => "feszült",
            (v, _a) if v < -0.3 => "lehangolt",
            (_, a) if a < 0.2 => "álmos",
            _ => "semleges",
        }
    }

    /// Csillapítás a semleges alap felé: `dt` másodperc alatt az
    /// eltérés `decay_per_sec · dt` része tűnik el.
    pub fn decay_toward_baseline(&mut self, dt_secs: f32) {
        let k = (0.002 * dt_secs).clamp(0.0, 0.5);
        self.valence *= 1.0 - k;
        self.arousal += (0.3 - self.arousal) * k;
        self.dominance += (0.5 - self.dominance) * k;
    }

    pub fn nudge(&mut self, d_valence: f32, d_arousal: f32) {
        self.valence = (self.valence + d_valence).clamp(-1.0, 1.0);
        self.arousal = (self.arousal + d_arousal).clamp(0.0, 1.0);
    }
}

// ─── Belső élet: tartós állapot (ILF1) ─────────────────────────

const ILF_MAGIC: &[u8; 4] = b"ILF1";
/// Nyitott önkérdések maximuma: a régiek nem gyűlnek a végtelenbe.
pub const MAX_OPEN_QUESTIONS: usize = 10;
/// Frissen gondolt blokkok maximuma a rotációban: ennyi legutóbbi
/// blokk marad ki a következő csendes gondolatból, amíg van friss
/// forró blokk. Tartós (ILF1), újraindítás után is él.
pub const MAX_RECENT_THOUGHT_BLOCKS: usize = 6;
/// Identity-rétegbe írás legritkább üteme: a daemon legfeljebb
/// óránként egyszer írja be az önreflexióját az identity rétegbe,
/// akkor is csak érdemi változásnál — az identity réteg nem napló.
pub const MIN_IDENTITY_STORE_SECS: u64 = 3600;
/// Érdemi self-model változás küszöbe (0..1): ez alatt az
/// önkérdés nem ír az identity rétegbe.
pub const IDENTITY_STORE_CHANGE_MIN: f32 = 0.05;

/// A beszélgetések között is futó belső élet állapota.
/// Bináris, tmp+rename mentéssel — ugyanaz a minta, mint a többi
/// állapotfájlnál (`dream_log.bin`, `self_model.bin`).
/// Az ILF1 formátum bővíthető a végén: a `last_identity_store_ms`
/// és a `recent_thought_blocks` a nyitott kérdések után áll, a
/// betöltő a hiányukat (régi fájl) alapértékkel kezeli.
#[derive(Clone, Debug)]
pub struct InnerLifeState {
    pub mood: PersistentMood,
    pub wave: EmotionWave,
    pub hearts: u64,
    pub reflects: u64,
    pub thinks: u64,
    pub improves: u64,
    pub questions: u64,
    pub dreams: u64,
    pub silent_thoughts: u64,
    pub last_thought: String,
    pub open_questions: Vec<String>,
    pub updated_ms: u64,
    /// A legutóbbi csendes gondolatokban használt blokkok (régi →
    /// új sorrend). A gondolkodási rotáció ezeket hagyja ki.
    pub recent_thought_blocks: VecDeque<usize>,
    /// Az utolsó identity-rétegbe írás időbélyege (ms).
    pub last_identity_store_ms: u64,
}

impl Default for InnerLifeState {
    fn default() -> Self {
        Self {
            mood: PersistentMood::default(),
            wave: EmotionWave::default(),
            hearts: 0,
            reflects: 0,
            thinks: 0,
            improves: 0,
            questions: 0,
            dreams: 0,
            silent_thoughts: 0,
            last_thought: String::new(),
            open_questions: Vec::new(),
            updated_ms: now_ms(),
            recent_thought_blocks: VecDeque::new(),
            last_identity_store_ms: 0,
        }
    }
}

fn ilf_path(output_dir: &Path) -> PathBuf {
    output_dir.join("inner_life.bin")
}

impl InnerLifeState {
    pub fn load_or_init(output_dir: &Path) -> Self {
        let Ok(data) = fs::read(ilf_path(output_dir)) else {
            return Self::default();
        };
        if data.len() < 4 || &data[0..4] != ILF_MAGIC {
            return Self::default();
        }
        let mut off = 4usize;
        let rd_f32 = |data: &[u8], off: &mut usize| -> f32 {
            if *off + 4 > data.len() {
                return 0.0;
            }
            let v = f32::from_le_bytes(data[*off..*off + 4].try_into().unwrap_or([0u8; 4]));
            *off += 4;
            if v.is_nan() || v.is_infinite() {
                0.0
            } else {
                v
            }
        };
        let rd_u64 = |data: &[u8], off: &mut usize| -> u64 {
            if *off + 8 > data.len() {
                return 0;
            }
            let v = u64::from_le_bytes(data[*off..*off + 8].try_into().unwrap_or([0u8; 8]));
            *off += 8;
            v
        };
        let rd_str = |data: &[u8], off: &mut usize| -> String {
            if *off + 4 > data.len() {
                return String::new();
            }
            let len =
                u32::from_le_bytes(data[*off..*off + 4].try_into().unwrap_or([0u8; 4])) as usize;
            *off += 4;
            if *off + len > data.len() || len > 4096 {
                return String::new();
            }
            let s = String::from_utf8_lossy(&data[*off..*off + len]).to_string();
            *off += len;
            s
        };
        let mut st = Self::default();
        st.mood.valence = rd_f32(&data, &mut off);
        st.mood.arousal = rd_f32(&data, &mut off);
        st.mood.dominance = rd_f32(&data, &mut off);
        for v in st.wave.amplitude.iter_mut() {
            *v = rd_f32(&data, &mut off);
        }
        for v in st.wave.frequency.iter_mut() {
            *v = rd_f32(&data, &mut off);
        }
        for v in st.wave.phase.iter_mut() {
            *v = rd_f32(&data, &mut off);
        }
        st.wave.decay = rd_f32(&data, &mut off).clamp(0.0, 1.0);
        st.hearts = rd_u64(&data, &mut off);
        st.reflects = rd_u64(&data, &mut off);
        st.thinks = rd_u64(&data, &mut off);
        st.improves = rd_u64(&data, &mut off);
        st.questions = rd_u64(&data, &mut off);
        st.dreams = rd_u64(&data, &mut off);
        st.silent_thoughts = rd_u64(&data, &mut off);
        st.updated_ms = rd_u64(&data, &mut off);
        st.last_thought = rd_str(&data, &mut off);
        if off + 4 <= data.len() {
            let n = u32::from_le_bytes(data[off..off + 4].try_into().unwrap_or([0u8; 4])) as usize;
            off += 4;
            for _ in 0..n.min(MAX_OPEN_QUESTIONS) {
                let q = rd_str(&data, &mut off);
                if !q.is_empty() {
                    st.open_questions.push(q);
                }
            }
        }
        // ── Bővítés a végén (régi ILF1 fájlban nincs meg → alapérték) ──
        if off + 8 <= data.len() {
            st.last_identity_store_ms = rd_u64(&data, &mut off);
        }
        if off + 4 <= data.len() {
            let n = u32::from_le_bytes(data[off..off + 4].try_into().unwrap_or([0u8; 4])) as usize;
            off += 4;
            for _ in 0..n.min(MAX_RECENT_THOUGHT_BLOCKS) {
                if off + 4 > data.len() {
                    break;
                }
                let b =
                    u32::from_le_bytes(data[off..off + 4].try_into().unwrap_or([0u8; 4])) as usize;
                off += 4;
                st.recent_thought_blocks.push_back(b);
            }
        }
        st
    }

    pub fn save(&self, output_dir: &Path) -> Result<(), String> {
        let mut buf = Vec::new();
        buf.extend_from_slice(ILF_MAGIC);
        for v in [self.mood.valence, self.mood.arousal, self.mood.dominance] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        for v in self
            .wave
            .amplitude
            .iter()
            .chain(self.wave.frequency.iter())
            .chain(self.wave.phase.iter())
        {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        buf.extend_from_slice(&self.wave.decay.to_le_bytes());
        for v in [
            self.hearts,
            self.reflects,
            self.thinks,
            self.improves,
            self.questions,
            self.dreams,
            self.silent_thoughts,
            self.updated_ms,
        ] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        let wr_str = |buf: &mut Vec<u8>, s: &str| {
            let b = s.as_bytes();
            let n = b.len().min(4096);
            buf.extend_from_slice(&(n as u32).to_le_bytes());
            buf.extend_from_slice(&b[..n]);
        };
        wr_str(&mut buf, &self.last_thought);
        buf.extend_from_slice(&(self.open_questions.len() as u32).to_le_bytes());
        for q in &self.open_questions {
            wr_str(&mut buf, q);
        }
        // ── Bővítés a végén ──
        buf.extend_from_slice(&self.last_identity_store_ms.to_le_bytes());
        buf.extend_from_slice(&(self.recent_thought_blocks.len() as u32).to_le_bytes());
        for b in &self.recent_thought_blocks {
            buf.extend_from_slice(&(*b as u32).to_le_bytes());
        }
        let tmp = output_dir.join("inner_life.bin.tmp");
        fs::write(&tmp, &buf).map_err(|e| format!("write inner_life.bin: {}", e))?;
        fs::rename(&tmp, ilf_path(output_dir))
            .map_err(|e| format!("rename inner_life.bin: {}", e))?;
        Ok(())
    }

    /// Egy önkérdés felvétele a nyitott kérdések közé (max 10, a
    /// legrégebbi kiesik, ha betelik).
    pub fn push_question(&mut self, q: String) {
        if q.trim().is_empty() {
            return;
        }
        if self.open_questions.len() >= MAX_OPEN_QUESTIONS {
            self.open_questions.remove(0);
        }
        self.open_questions.push(q);
    }

    /// A csendes gondolatban használt blokkok feljegyzése a
    /// rotációhoz: a legutóbbi legfeljebb 6 blokk marad meg.
    pub fn remember_thought_blocks(&mut self, blocks: &[usize]) {
        for &b in blocks {
            if self.recent_thought_blocks.contains(&b) {
                self.recent_thought_blocks.retain(|&x| x != b);
            }
            self.recent_thought_blocks.push_back(b);
        }
        while self.recent_thought_blocks.len() > MAX_RECENT_THOUGHT_BLOCKS {
            self.recent_thought_blocks.pop_front();
        }
    }

    pub fn format_summary(&self) -> String {
        let mut out = String::new();
        out.push_str("  INNER LIFE — folyamatos belső élet\n");
        out.push_str(&format!(
            "  hangulat: {} (valence={:.2} arousal={:.2} dominance={:.2})\n",
            self.mood.label(),
            self.mood.valence,
            self.mood.arousal,
            self.mood.dominance
        ));
        out.push_str(&format!(
            "  hullám energia: {:.3} (21 dimenzió, decay={:.3})\n",
            self.wave.energy(),
            self.wave.decay
        ));
        out.push_str(&format!(
            "  ciklusok: szív={} reflexió={} gondolkodás={} önfejlesztés={} önkérdés={} álom={}\n",
            self.hearts, self.reflects, self.thinks, self.improves, self.questions, self.dreams
        ));
        out.push_str(&format!(
            "  csendes gondolatok: {} — utolsó: \"{}\"\n",
            self.silent_thoughts,
            if self.last_thought.is_empty() {
                "—".to_string()
            } else {
                self.last_thought.chars().take(80).collect()
            }
        ));
        if self.recent_thought_blocks.is_empty() {
            out.push_str("  rotáció: még nincs frissen gondolt blokk\n");
        } else {
            out.push_str(&format!(
                "  rotáció: frissen gondolt blokkok (kimaradnak): {:?}\n",
                self.recent_thought_blocks
            ));
        }
        out.push_str(&format!(
            "  identity-rétegbe írás: {}\n",
            if self.last_identity_store_ms == 0 {
                "még soha".to_string()
            } else {
                utc_datetime_string(self.last_identity_store_ms)
            }
        ));
        if self.open_questions.is_empty() {
            out.push_str("  nyitott kérdések: nincs\n");
        } else {
            out.push_str(&format!(
                "  nyitott kérdések ({}):\n",
                self.open_questions.len()
            ));
            for q in &self.open_questions {
                out.push_str(&format!("    - {}\n", q));
            }
        }
        out.push_str(&format!(
            "  frissítve: {}\n",
            utc_datetime_string(self.updated_ms)
        ));
        out
    }
}

/// Gondolkodási rotáció: a legforróbb blokkok közül (energia
/// szerint rendezve) az első `n` olyat választja, amelyik nincs
/// a frissen gondoltak között. Ha nincs elég friss blokk, a
/// maradékot a frissek közül tölti fel — a gondolat ilyenkor
/// ismétlődhet, de csak akkor, ha nincs más forró blokk. Tiszta
/// függvény, a `think()` hívja; a rotációs lista az ILF1-ben él.
pub fn pick_fresh_blocks(hot: &[(usize, f32)], recent: &VecDeque<usize>, n: usize) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::with_capacity(n);
    for &(b, _) in hot {
        if out.len() >= n {
            break;
        }
        if !recent.contains(&b) {
            out.push(b);
        }
    }
    if out.len() < n {
        for &(b, _) in hot {
            if out.len() >= n {
                break;
            }
            if !out.contains(&b) {
                out.push(b);
            }
        }
    }
    out
}

// ─── Naplók ─────────────────────────────────────────────────────

/// Csendes gondolat / önkérdés naplózása: `output/silent_thinking.txt`,
/// soronként, időbélyeggel. Ez nem tény-réteg és nem kerül be az
/// indexbe — csak a belső élet nyoma.
pub fn append_silent_thought(output_dir: &Path, line: &str) -> Result<(), String> {
    let path = output_dir.join("silent_thinking.txt");
    let full = format!("[{}] {}\n", utc_datetime_string(now_ms()), line);
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("open silent_thinking.txt: {}", e))?;
    f.write_all(full.as_bytes())
        .map_err(|e| format!("write silent_thinking.txt: {}", e))?;
    Ok(())
}

/// Álomnapló: `output/dream_journal.txt`. Csak a konszolidációs ciklus
/// mérőszámait írja (replay / erősítés / metszés / energia) — a
/// tartalmat nem, az a reverie dolga. Így az álomnapló soha nem
/// keveredhet ténnyel.
pub fn append_dream_journal(output_dir: &Path, line: &str) -> Result<(), String> {
    let path = output_dir.join("dream_journal.txt");
    let full = format!("[{}] {}\n", utc_datetime_string(now_ms()), line);
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("open dream_journal.txt: {}", e))?;
    f.write_all(full.as_bytes())
        .map_err(|e| format!("write dream_journal.txt: {}", e))?;
    Ok(())
}

// ─── Daemon ─────────────────────────────────────────────────────

/// A daemon futási beállítása. Az alapértékek a HOPE-leírás
/// ciklusai; a `fast()` preset csak tesztelésre van, hogy egy
/// perces próba is elérje a gondolkodási és az önfejlesztési
/// ciklust — élesben soha nem kell bekapcsolni.
#[derive(Clone, Debug)]
pub struct DaemonConfig {
    pub heart_secs: u64,
    pub reflect_secs: u64,
    pub think_secs: u64,
    pub improve_secs: u64,
    pub question_secs: u64,
    /// Futási idő másodpercben; `None` = fut, amíg le nem állítják.
    pub duration_secs: Option<u64>,
    /// Ne fusson álom-konszolidáció az önfejlesztési ciklusban.
    pub no_dream: bool,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            heart_secs: HEART_SECS,
            reflect_secs: REFLECT_SECS,
            think_secs: THINK_SECS,
            improve_secs: IMPROVE_SECS,
            question_secs: QUESTION_SECS,
            duration_secs: None,
            no_dream: false,
        }
    }
}

impl DaemonConfig {
    /// Teszt-preset: heart 1 mp, reflexió 3 mp, gondolkodás 10 mp,
    /// önfejlesztés 20 mp, önkérdés 30 mp. Az arányok megmaradnak,
    /// csak az időskála sűrűsödik — egy 60 mp-es próba így minden
    /// ciklust elér, az éles 5 mp / 15 mp / 5 perc / 30 perc / 6 óra
    /// ritmus érintetlen marad.
    pub fn fast() -> Self {
        Self {
            heart_secs: 1,
            reflect_secs: 3,
            think_secs: 10,
            improve_secs: 20,
            question_secs: 30,
            duration_secs: None,
            no_dream: false,
        }
    }
}

/// Egy daemon-futás mérőszámai, a zárójelentéshez.
#[derive(Clone, Debug, Default)]
pub struct DaemonReport {
    pub hearts: u64,
    pub reflects: u64,
    pub thinks: u64,
    pub improves: u64,
    pub questions: u64,
    pub dreams: u64,
    pub tick_start: u64,
    pub tick_end: u64,
    pub elapsed_secs: u64,
    /// Álom-ciklusok mérőszámai: (replayed, strengthened, pruned).
    pub dream_cycles: Vec<(u32, u32, u32)>,
    /// Az identity rétegbe írt önreflexiók száma ebben a futásban.
    pub identity_stores: u64,
    /// Igaz, ha a futás leállítási jelzésre (SIGINT/SIGTERM) vagy
    /// `--duration` lejártára állt le kecsesen, nem pedig fél
    /// ciklusban halt meg.
    pub graceful_shutdown: bool,
}

impl DaemonReport {
    pub fn format(&self) -> String {
        let mut out = String::new();
        out.push_str("  DAEMON — belső élet futásjelentés\n");
        out.push_str(&format!("  futott: {} mp\n", self.elapsed_secs));
        out.push_str(&format!(
            "  szív={} reflexió={} gondolkodás={} önfejlesztés={} önkérdés={} álom={}\n",
            self.hearts, self.reflects, self.thinks, self.improves, self.questions, self.dreams
        ));
        out.push_str(&format!(
            "  Spine tick: {} → {} (+{})\n",
            self.tick_start,
            self.tick_end,
            self.tick_end.saturating_sub(self.tick_start)
        ));
        out.push_str(&format!(
            "  identity-rétegbe írás: {} (kecses leállás: {})\n",
            self.identity_stores,
            if self.graceful_shutdown {
                "igen"
            } else {
                "nem"
            }
        ));
        for (i, (replayed, strengthened, pruned)) in self.dream_cycles.iter().enumerate() {
            out.push_str(&format!(
                "  álom #{}: replayed={} strengthened={} pruned={}\n",
                i + 1,
                replayed,
                strengthened,
                pruned
            ));
        }
        out
    }
}

/// A folyamatos belső élet futtatója.
///
/// Induláskor thaw (vagy új busz), minden ciklus végén tick + freeze.
/// A reader opcionális: ha nincs index (`build` még nem futott), a
/// szív és a reflexió akkor is megy, a gondolkodás / álom / önkérdés
/// pedig kihagyja a maga ciklusát, és ezt ki is írja.
///
/// Identitás-híd: a daemon nem csak írja, hanem meg is őrzi, ki ő.
/// Az önkérdés-ciklus friss self-model snapshotot vesz; a
/// `reflect()` minden 15 mp-ben a legutóbbi snapshotból simítja a
/// Spine `IDENTITY_STABILITY` és `GENOME_ETHICS` mezőit (a busz
/// minden ciklus végén lefagy, így újraindítás után is megmaradnak),
/// az `ask_self()` pedig érdemi változásnál — enforcement-kapun
/// át, legfeljebb óránként — beírja az önreflexiót az identity
/// rétegbe is. A `self_model.bin` maga minden snapshotnál mentődik.
pub struct Daemon {
    cfg: DaemonConfig,
    output_dir: PathBuf,
    bus_path: PathBuf,
    bus: SpineBus,
    state: InnerLifeState,
    reader: Option<MicroscopeReader>,
    report: DaemonReport,
    /// A legutóbbi self-model változás mértéke (0..1), az
    /// `ask_self()` frissíti, induláskor a meglévő snapshotokból.
    self_change: f32,
    /// A legutóbbi "I am aware" episztemikus konfidencia
    /// (evidence, counterevidence), ha van snapshot.
    self_awareness: Option<(f64, f64)>,
}

/// Leállítási jelzés (SIGINT/SIGTERM) zászlója: a szignálkezelő
/// csak ezt billenti át — ez az egyetlen művelet, ami egy
/// szignálkezelőben biztonságos. A futási ciklus 100 ms-enként
/// ellenőrzi, és kecsesen leáll (záró freeze + jelentés).
static SHUTDOWN_REQUESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
fn install_shutdown_handler() {
    extern "C" fn on_shutdown_signal(_sig: libc::c_int) {
        SHUTDOWN_REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    unsafe {
        libc::signal(libc::SIGINT, on_shutdown_signal as *const () as usize);
        libc::signal(libc::SIGTERM, on_shutdown_signal as *const () as usize);
    }
}

#[cfg(not(unix))]
fn install_shutdown_handler() {
    // Nem-Unix rendszeren nincs szignálkezelés: a daemon csak
    // `--duration` lejártakor áll le kecsesen.
}

impl Daemon {
    pub fn new(config: &Config, cfg: DaemonConfig) -> Self {
        let output_dir = PathBuf::from(&config.paths.output_dir);
        let bus_path = output_dir.join(crate::spine_bus::DEFAULT_FILE_NAME);
        let bus = SpineBus::load_or_new(&bus_path);
        let state = InnerLifeState::load_or_init(&output_dir);
        let reader = MicroscopeReader::open(config).ok();
        let tick_start = bus.tick_count();
        // Identitás-híd magvetése: a meglévő self-model snapshotokból
        // (ha vannak) már induláskor tudjuk, mennyit változott az
        // én-modell, és mekkora az "I am aware" konfidencia — a
        // reflect() így az első önkérdés előtt is tud Spine-t írni.
        let sm = crate::self_model::SelfModel::load_or_init(&output_dir);
        let self_change = sm.change_magnitude();
        let self_awareness = sm.current.as_ref().and_then(|snap| {
            snap.awareness_confidence
                .map(|c| (c.evidence, c.counterevidence))
        });
        Self {
            cfg,
            output_dir,
            bus_path,
            bus,
            state,
            reader,
            report: DaemonReport {
                tick_start,
                tick_end: tick_start,
                ..DaemonReport::default()
            },
            self_change,
            self_awareness,
        }
    }

    /// Hatékony időköz egy ciklusra: `alap / cirkadián-faktor`.
    /// Éjszaka a 0.45-ös faktor kb. kétszeresére nyújtja az időközöket.
    fn effective_secs(&self, base_secs: u64) -> f64 {
        base_secs as f64 / circadian_factor(hour_utc_now()) as f64
    }

    /// Egy ciklus vége: tick + Cryo freeze. A gondolat nem hal meg,
    /// csak lefagy — a következő ciklus (vagy a következő indítás)
    /// onnan folytatja, ahol abbamaradt.
    fn cycle_end(&mut self) {
        self.bus.tick();
        if let Err(e) = self.bus.freeze(&self.bus_path) {
            eprintln!("daemon: state-bus freeze failed: {}", e);
        }
        self.report.tick_end = self.bus.tick_count();
    }

    fn persist(&mut self) {
        self.state.updated_ms = now_ms();
        if let Err(e) = self.state.save(&self.output_dir) {
            eprintln!("daemon: inner_life save failed: {}", e);
        }
        if let Err(e) = self.state.wave.save(&self.output_dir) {
            eprintln!("daemon: emotion_wave save failed: {}", e);
        }
    }

    /// Szívverés (5 mp): hullám léptetés, hangulat-csillapítás, tick + freeze.
    fn heart(&mut self, dt_secs: f32) {
        self.state.wave.tick(dt_secs);
        self.state.mood.decay_toward_baseline(dt_secs);
        self.state.hearts += 1;
        self.report.hearts += 1;
        self.persist();
        self.cycle_end();
    }

    /// Önreflexió (15 mp): a Spine állapotmezőinek frissítése a
    /// hangulatból és a hullámból — awareness, confidence, focus,
    /// phi, valence, arousal, domináns érzelem — és a legutóbbi
    /// self-model snapshotból az identitás mezői:
    /// IDENTITY_STABILITY (nagy változás → alacsonyabb stabilitás)
    /// és GENOME_ETHICS (az "I am aware" episztemikus konfidenciából).
    /// Mindkettő lassan simít a cél felé (0.1-es lépés), hogy egy
    /// snapshot ne rántsa meg a buszt; a busz a ciklus végén
    /// lefagy, így újraindítás után is megmarad.
    fn reflect(&mut self) {
        let wave_energy = self.state.wave.energy();
        let mood = &self.state.mood;
        let awareness = (0.25 + 0.5 * mood.arousal + 0.2 * wave_energy).clamp(0.0, 1.0);
        self.bus.set_awareness(awareness);
        // A confidence lassan a hangulat által sugallt érték felé mozdul.
        let target_conf = (0.5 + 0.3 * mood.valence).clamp(0.0, 1.0);
        let conf = self.bus.confidence();
        self.bus.set_confidence(conf + (target_conf - conf) * 0.05);
        self.bus
            .set_focus((0.5 + 0.3 * mood.arousal).clamp(0.0, 1.0));
        self.bus
            .set_tension((mood.arousal * (1.0 - mood.valence.max(0.0))).clamp(0.0, 1.0));
        let sample = self.state.wave.sample();
        let mean_freq: f32 = self.state.wave.frequency.iter().sum::<f32>() / 21.0;
        self.bus
            .write_f32(crate::spine_bus::PSI_FREQUENCY_OFFSET, mean_freq);
        self.bus
            .write_f32(crate::spine_bus::PSI_PHASE_OFFSET, self.state.wave.phase[0]);
        self.bus
            .write_f32(crate::spine_bus::PSI_AMPLITUDE_OFFSET, wave_energy);
        self.bus.write_f32(
            crate::spine_bus::PSI_PHI_OFFSET,
            wave_energy.clamp(0.0, 1.0),
        );
        self.bus.set_valence(mood.valence);
        self.bus.set_arousal(mood.arousal);
        let dominant = sample
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .map(|(i, _)| i as u32)
            .unwrap_or(0);
        self.bus.set_emotion_id(dominant);
        // ── Identitás-híd: a self-modelből a Spine-ra ──
        // Stabilitás: minél nagyobb a változás, annál alacsonyabb
        // a cél (0.5..1.0); nincs változás → 1.0. A 0.1-es simítás
        // miatt egy-egy snapshot nem rántja meg a mezőt.
        let target_stability = (1.0 - 0.5 * self.self_change).clamp(0.5, 1.0);
        let stability = self.bus.identity_stability();
        self.bus
            .set_identity_stability(stability + (target_stability - stability) * 0.1);
        // Etika: az "I am aware" kapu konfidenciájából — erős
        // bizonyíték emeli, erős ellenbizonyíték csökkenti. Nincs
        // snapshot → a mező érintetlen marad.
        if let Some((evidence, counterevidence)) = self.self_awareness {
            let target_ethics =
                (0.5 + 0.5 * evidence as f32 - 0.25 * counterevidence as f32).clamp(0.0, 1.0);
            let ethics = self.bus.genome_ethics();
            self.bus
                .set_genome_ethics(ethics + (target_ethics - ethics) * 0.1);
        }
        self.state.reflects += 1;
        self.report.reflects += 1;
        self.persist();
        self.cycle_end();
    }

    /// Fő gondolkodási ciklus (5 perc): csendes gondolkodás.
    /// A legforróbb Hebbian-blokkokból egy asszociatív gondolatot
    /// formál, naplózza a `silent_thinking.txt`-be, és elmenti
    /// `last_thought`-ként — a beszélgetések között is megmarad.
    /// Rotáció: a legutóbbi 6 gondolt blokk kimarad, amíg van friss
    /// forró blokk — a régi kód mindig ugyanazt a top-2 blokkot
    /// vette, ezért az utolsó gondolatok szó szerint ismétlődtek.
    /// A gondolkodás esemény: a kíváncsiság-hullám erősödik, a
    /// hangulat kicsit megmozdul (forró blokk = enyhe plusz,
    /// üres fej = enyhe mínusz) — nem csak csillapodik.
    fn think(&mut self, config: &Config) {
        let _ = config;
        self.state.thinks += 1;
        self.report.thinks += 1;
        let thought = match &self.reader {
            Some(reader) => {
                let hebb = crate::hebbian::HebbianState::load_or_init(
                    &self.output_dir,
                    reader.block_count,
                );
                let hot = hebb.hottest_blocks(8);
                let picked = pick_fresh_blocks(&hot, &self.state.recent_thought_blocks, 2);
                self.state.remember_thought_blocks(&picked);
                // Esemény-hatás a hullámra és a hangulatra.
                self.state.wave.nudge(10, 0.03); // curiosity
                self.state.wave.nudge(18, 0.01); // hope
                if picked.len() >= 2 {
                    self.state.mood.nudge(0.02, 0.02);
                    let a = crate::safe_truncate(reader.text(picked[0]).trim(), 60);
                    let b = crate::safe_truncate(reader.text(picked[1]).trim(), 60);
                    // A sablon a ciklus paritásával váltakozik, hogy a
                    // forma se merevedjen ugyanarra a mondatra.
                    if self.state.thinks.is_multiple_of(2) {
                        format!(
                            "Csendben: „{}” ↔ „{}” — most {} vagyok.",
                            a,
                            b,
                            self.state.mood.label()
                        )
                    } else {
                        format!(
                            "Csendben összekapcsolódott: „{}” és „{}” — {} hangulatban.",
                            a,
                            b,
                            self.state.mood.label()
                        )
                    }
                } else if picked.len() == 1 {
                    self.state.mood.nudge(0.01, 0.01);
                    let a = crate::safe_truncate(reader.text(picked[0]).trim(), 60);
                    format!(
                        "Csendben: „{}” jár a fejemben — most {} vagyok.",
                        a,
                        self.state.mood.label()
                    )
                } else {
                    self.state.mood.nudge(-0.01, 0.0);
                    format!(
                        "Csendben: semmi nem forró most — csak a hullám rezeg, {} vagyok.",
                        self.state.mood.label()
                    )
                }
            }
            None => {
                self.state.wave.nudge(10, 0.03); // curiosity
                format!(
                    "Csendben: nincs index, csak a hullám rezeg — {} vagyok.",
                    self.state.mood.label()
                )
            }
        };
        self.state.last_thought = thought.clone();
        self.state.silent_thoughts += 1;
        if let Err(e) = append_silent_thought(&self.output_dir, &thought) {
            eprintln!("daemon: silent thinking log failed: {}", e);
        }
        self.persist();
        self.cycle_end();
    }

    /// Önfejlesztés (30 perc): álom-konszolidáció + álomnapló.
    /// Ugyanaz a `dream_consolidate`, mint a `dream` parancsé, és
    /// ugyanúgy jegyzi a Spine-on az álom-ciklust. `--no-dream`
    /// esetén ez a ciklus csak számlál, nem konszolidál.
    fn improve(&mut self, config: &Config) {
        self.state.improves += 1;
        self.report.improves += 1;
        if self.cfg.no_dream {
            self.persist();
            self.cycle_end();
            return;
        }
        let Some(reader) = &self.reader else {
            eprintln!("daemon: improve — nincs index, álom kihagyva");
            self.persist();
            self.cycle_end();
            return;
        };
        let block_count = reader.block_count;
        match crate::dream::dream_consolidate_for_project(
            &self.output_dir,
            block_count,
            config.index.max_blocks,
            config.index.protect_min_importance,
            &config.project_id.0,
        ) {
            Ok(cycle) => {
                let mut dream_state = crate::dream::DreamState::load_or_init(&self.output_dir);
                dream_state.last_dream_ms = cycle.timestamp_ms;
                dream_state.cycles.push(cycle.clone());
                if dream_state.cycles.len() > 200 {
                    dream_state.cycles.drain(0..dream_state.cycles.len() - 200);
                }
                if let Err(e) = dream_state.save(&self.output_dir) {
                    eprintln!("daemon: dream_log save failed: {}", e);
                }
                self.bus.note_dream_cycle();
                self.state.dreams += 1;
                self.report.dreams += 1;
                // Esemény-hatás: az álom-konszolidáció megnyugtat.
                // Ha az energia csökkent (metszés történt), az
                // megkönnyebbülés: valence +, arousal −. Ha nőtt,
                // az álom inkább felkavart: valence enyhén −.
                self.state.wave.nudge(15, 0.03); // calm
                if cycle.energy_after < cycle.energy_before {
                    self.state.mood.nudge(0.01, -0.02);
                } else {
                    self.state.mood.nudge(-0.005, -0.01);
                }
                self.report.dream_cycles.push((
                    cycle.replayed_fingerprints,
                    cycle.strengthened_pairs,
                    cycle.pruned_pairs,
                ));
                let line = format!(
                    "álom-konszolidáció: replayed={} strengthened={} pruned_pairs={} pruned_blocks={} forgotten={} energia {:.1} → {:.1} (csak mérőszámok, nem tartalom)",
                    cycle.replayed_fingerprints,
                    cycle.strengthened_pairs,
                    cycle.pruned_pairs,
                    cycle.pruned_activations,
                    cycle.forgotten_blocks,
                    cycle.energy_before,
                    cycle.energy_after
                );
                if let Err(e) = append_dream_journal(&self.output_dir, &line) {
                    eprintln!("daemon: dream journal failed: {}", e);
                }
            }
            Err(e) => eprintln!("daemon: dream consolidation failed: {}", e),
        }
        self.persist();
        self.cycle_end();
    }

    /// Önkérdés (6 óra): kérdés önmagához. Ha van index, a
    /// self-model változásából; ha nincs, a hangulatból. A kérdés
    /// a nyitott kérdések közé kerül, és a csendes naplóba is.
    ///
    /// Ez a ciklus az identitás-híd: a friss snapshotból frissíti
    /// a daemon gyorsítótárát (`self_change`, `self_awareness` —
    /// a `reflect()` ebből simítja a Spine-t), és érdemi változás
    /// esetén — enforcement-kapun át, legfeljebb óránként — beírja
    /// az önreflexiót az identity rétegbe is (imp=7, `[Mira
    /// önreflexió]` előtaggal, hogy a rétegben látszódjon: ez a
    /// rendszer saját állapotának nyoma, nem Róbertről szóló tény).
    /// A kapu tiltása esetén nem ír semmit (fail-closed); a
    /// `self_model.bin` snapshot ettől függetlenül megmarad.
    fn ask_self(&mut self, config: &Config) {
        self.state.questions += 1;
        self.report.questions += 1;
        let question = match &self.reader {
            Some(reader) => {
                let mut sm = crate::self_model::SelfModel::load_or_init(&self.output_dir);
                let first_snapshot = sm.current.is_none();
                let snap = sm.take_snapshot(config, reader, &self.output_dir);
                let change = sm.describe_change();
                // Gyorsítótár-frissítés a reflect() számára.
                self.self_change = sm.change_magnitude();
                self.self_awareness = snap
                    .awareness_confidence
                    .map(|c| (c.evidence, c.counterevidence));
                // Identity-rétegbe írás: csak érdemi változásnál
                // (vagy az első snapshotnál), és legfeljebb óránként.
                let now = now_ms();
                let since_last = now.saturating_sub(self.state.last_identity_store_ms);
                let due = self.state.last_identity_store_ms == 0
                    || since_last >= MIN_IDENTITY_STORE_SECS * 1000;
                if due && (first_snapshot || self.self_change >= IDENTITY_STORE_CHANGE_MIN) {
                    let text = format!(
                        "[Mira önreflexió] {} Hangulat: {} (valence {:.2}, arousal {:.2}).",
                        change,
                        self.state.mood.label(),
                        self.state.mood.valence,
                        self.state.mood.arousal
                    );
                    match self.store_identity_reflection(config, &text) {
                        Ok(()) => {
                            self.state.last_identity_store_ms = now;
                            self.report.identity_stores += 1;
                        }
                        Err(e) => eprintln!("daemon: identity store skipped: {}", e),
                    }
                }
                format!("Mi változott bennem? {} — és mit jelent ez?", change)
            }
            None => format!(
                "Most {} vagyok. Mit akar ez mondani — és mit kérdeznék magamtól legközelebb?",
                self.state.mood.label()
            ),
        };
        self.state.push_question(question.clone());
        if let Err(e) = append_silent_thought(&self.output_dir, &format!("[ÖNKÉRDÉS] {}", question))
        {
            eprintln!("daemon: self-question log failed: {}", e);
        }
        self.persist();
        self.cycle_end();
    }

    /// Önreflexió beírása az identity rétegbe az enforcement-kapun
    /// át. Ugyanaz a kapu, mint a CLI `store` parancsé
    /// (`memory_store` / `identity`, actor `mira-daemon`): ha egy
    /// elköteleződés tiltja, a kapu blokkol, és nem írunk semmit.
    fn store_identity_reflection(&self, config: &Config, text: &str) -> Result<(), String> {
        // A daemon soha nem halhat meg egy store mellékhatásától:
        // `store_memory_with_status` a candle providerrel és az
        // `embeddings` feature nélkül `process::exit(2)`-vel lép ki.
        // Ilyen bináris mellett az identity-írás kimarad, a daemon
        // viszont tovább él — a helyes bináris a loop.sh szerinti:
        // `cargo build --release --features "mcp_http,embeddings"`.
        if config.embedding.provider == "candle" && !cfg!(feature = "embeddings") {
            return Err(
                "embedding provider 'candle' requires the `embeddings` feature; \
                 rebuild with --features \"mcp_http,embeddings\" (see loop.sh)"
                    .to_string(),
            );
        }
        use crate::enforcement::{daily_event, decide_daily_action, Decision};
        let mut event = daily_event(
            "memory_store",
            "identity",
            "daemon/self-reflection",
            &crate::safe_truncate(text, 200),
        );
        event.actor = "mira-daemon".to_string();
        let decision = decide_daily_action(&self.output_dir, &event, None)
            .map_err(|e| format!("enforcement gate unavailable (fail-closed): {}", e))?;
        match decision {
            Decision::Allowed { .. } | Decision::Overridden { .. } => {}
            Decision::Blocked { reason, .. } => {
                return Err(format!("blocked by enforcement gate: {}", reason));
            }
            Decision::AttributionError { reason } => {
                return Err(format!("enforcement gate rejected the action: {}", reason));
            }
        }
        crate::reader::store_memory_with_status(config, text, "identity", 7, None, None)
    }

    /// Futtatás. `--duration` lejártakor vagy leállítási jelzésre
    /// (SIGINT/SIGTERM, Unix) kecsesen leáll: a záró ciklus-vég
    /// (tick + freeze) és a jelentés után lép ki — nincs elveszett
    /// gondolat, és a futás nem hal meg fél ciklusban.
    pub fn run(mut self, config: &Config) -> DaemonReport {
        install_shutdown_handler();
        SHUTDOWN_REQUESTED.store(false, std::sync::atomic::Ordering::SeqCst);
        let started = Instant::now();
        // Az első szívverés azonnal: a daemon indulása maga is egy
        // ciklus, nem kell 5 mp-et várni az első tickre.
        self.heart(0.0);
        let mut last_heart = Instant::now();
        let mut last_reflect = started;
        let mut last_think = started;
        let mut last_improve = started;
        let mut last_question = started;
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let now = Instant::now();
            let elapsed = now.duration_since(started);
            if SHUTDOWN_REQUESTED.load(std::sync::atomic::Ordering::SeqCst) {
                eprintln!("daemon: leállítási jelzés érkezett — kecses leállás");
                self.report.graceful_shutdown = true;
                break;
            }
            if let Some(d) = self.cfg.duration_secs {
                if elapsed.as_secs() >= d {
                    self.report.graceful_shutdown = true;
                    break;
                }
            }
            if now.duration_since(last_heart).as_secs_f64()
                >= self.effective_secs(self.cfg.heart_secs)
            {
                let dt = now.duration_since(last_heart).as_secs_f32();
                last_heart = now;
                self.heart(dt);
            }
            if now.duration_since(last_reflect).as_secs_f64()
                >= self.effective_secs(self.cfg.reflect_secs)
            {
                last_reflect = now;
                self.reflect();
            }
            if now.duration_since(last_think).as_secs_f64()
                >= self.effective_secs(self.cfg.think_secs)
            {
                last_think = now;
                self.think(config);
            }
            if now.duration_since(last_improve).as_secs_f64()
                >= self.effective_secs(self.cfg.improve_secs)
            {
                last_improve = now;
                self.improve(config);
            }
            if now.duration_since(last_question).as_secs_f64()
                >= self.effective_secs(self.cfg.question_secs)
            {
                last_question = now;
                self.ask_self(config);
            }
        }
        self.report.elapsed_secs = started.elapsed().as_secs();
        self.report.tick_end = self.bus.tick_count();
        // Záró fagyasztás: a futás vége is egy ciklus-vég.
        self.cycle_end();
        self.report.tick_end = self.bus.tick_count();
        self.persist();
        self.report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circadian_is_slow_at_night_and_full_by_day() {
        assert_eq!(circadian_factor(12), 1.0);
        assert_eq!(circadian_factor(6), 1.0);
        assert_eq!(circadian_factor(21), 1.0);
        assert_eq!(circadian_factor(22), NIGHT_FACTOR);
        assert_eq!(circadian_factor(0), NIGHT_FACTOR);
        assert_eq!(circadian_factor(5), NIGHT_FACTOR);
    }

    #[test]
    fn wave_sample_and_resonance() {
        let mut wave = EmotionWave {
            amplitude: [0.0; 21],
            ..Default::default()
        };
        wave.amplitude[0] = 1.0;
        wave.phase[0] = std::f32::consts::FRAC_PI_2; // sin = 1
        let mut same = [0.0f32; 21];
        same[0] = 1.0;
        assert!((wave.resonance(&same) - 1.0).abs() < 1e-5);
        let mut other = [0.0f32; 21];
        other[1] = 1.0;
        assert_eq!(wave.resonance(&other), 0.0);
        // A tick lépteti a fázist, az energia nem ugrik.
        let e0 = wave.energy();
        wave.tick(1.0);
        assert!((wave.energy() - e0).abs() < 0.01);
    }

    #[test]
    fn resonance_weighting_is_off_at_zero_and_bounded() {
        assert_eq!(apply_resonance(0.8, 1.0, 0.0), 0.8);
        // Teljes súly + teljes rezonancia = pontosan 5% közelebb.
        assert!((apply_resonance(1.0, 1.0, 1.0) - 0.95).abs() < 1e-6);
        // Nulla rezonancia = nincs hatás, teljes súly mellett sem.
        assert_eq!(apply_resonance(0.8, 0.0, 1.0), 0.8);
        // Soha nem fordítja meg az előjelet és nem megy 5% alá.
        assert!(apply_resonance(0.8, 1.0, 1.0) >= 0.8 * 0.95);
    }

    #[test]
    fn wave_baseline_is_calm_biased_not_uniform() {
        let w = EmotionWave::default();
        // calm (15) a legerősebb, disgust (5) a leggyengébbek közt —
        // a domináns érzelem nem lehet mechanikusan disgust.
        assert!(w.amplitude[15] > w.amplitude[5]);
        assert!(w.amplitude[15] > w.amplitude[2]); // anger
        assert!(w.amplitude[15] > w.amplitude[3]); // fear
        assert_eq!(w.amplitude[5], BASE_AMPLITUDE[5]);
        assert_eq!(w.amplitude[15], BASE_AMPLITUDE[15]);
        // A domináns minta-dimenzió nyugalmi állapotban nem disgust.
        let sample = w.sample();
        let dominant = sample
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .map(|(i, _)| i)
            .unwrap();
        assert_ne!(dominant, 5, "dominant={}", dominant);
    }

    #[test]
    fn wave_tick_decays_toward_baseline_not_zero() {
        let mut w = EmotionWave::default();
        w.amplitude[5] = 0.9; // undor felhúzva, mint egy esemény után
        w.tick(1000.0);
        // A baseline (0.05) felé csillapodik, nem a nulla felé, és
        // nem is marad 0.9-en.
        assert!(w.amplitude[5] < 0.9, "amp={}", w.amplitude[5]);
        assert!(w.amplitude[5] > BASE_AMPLITUDE[5], "amp={}", w.amplitude[5]);
        // Hosszú idő után a baseline-ra áll be.
        w.tick(1_000_000.0);
        assert!((w.amplitude[5] - BASE_AMPLITUDE[5]).abs() < 1e-4);
    }

    #[test]
    fn wave_nudge_is_clamped() {
        let mut w = EmotionWave::default();
        w.nudge(10, 5.0);
        assert_eq!(w.amplitude[10], 1.0);
        w.nudge(10, -5.0);
        assert_eq!(w.amplitude[10], 0.02);
        w.nudge(21, 1.0); // érvénytelen dimenzió: nem csinál semmit
        w.nudge(10, f32::NAN);
        assert!(w.amplitude[10].is_finite());
    }

    #[test]
    fn think_rotation_skips_recent_blocks() {
        // Top-8 forró blokk, az első 3 frissen gondolt.
        let hot: Vec<(usize, f32)> = (0..8).map(|i| (i, 1.0 - 0.1 * i as f32)).collect();
        let recent: VecDeque<usize> = [0usize, 1, 2].into_iter().collect();
        let picked = pick_fresh_blocks(&hot, &recent, 2);
        assert_eq!(picked, vec![3, 4]);
        // Ha minden forró blokk friss, a rotáció körbeér: a
        // legforróbbak jönnek vissza, de csak ilyenkor.
        let recent_all: VecDeque<usize> = (0..8).collect();
        let picked = pick_fresh_blocks(&hot, &recent_all, 2);
        assert_eq!(picked, vec![0, 1]);
        // Üres friss lista: simán a top-2.
        let picked = pick_fresh_blocks(&hot, &VecDeque::new(), 2);
        assert_eq!(picked, vec![0, 1]);
    }

    #[test]
    fn inner_life_state_roundtrip() {
        let dir = std::env::temp_dir().join("microscope-inner-life-test");
        let _ = fs::create_dir_all(&dir);
        let mut st = InnerLifeState::default();
        st.mood.valence = 0.4;
        st.mood.arousal = 0.7;
        st.hearts = 12;
        st.thinks = 3;
        st.last_thought = "Csendben: valami".to_string();
        st.push_question("Mi változott bennem?".to_string());
        st.save(&dir).unwrap();
        let back = InnerLifeState::load_or_init(&dir);
        assert_eq!(back.mood.valence, 0.4);
        assert_eq!(back.mood.arousal, 0.7);
        assert_eq!(back.hearts, 12);
        assert_eq!(back.thinks, 3);
        assert_eq!(back.last_thought, "Csendben: valami");
        assert_eq!(back.open_questions.len(), 1);
        assert_eq!(back.open_questions[0], "Mi változott bennem?");
        // A kérdések plafonja 10: a legrégebbi kiesik.
        for i in 0..12 {
            st.push_question(format!("kérdés {}", i));
        }
        assert_eq!(st.open_questions.len(), MAX_OPEN_QUESTIONS);
        assert_eq!(st.open_questions[0], "kérdés 2");
        // A rotációs lista és az identity-store időbélyeg is
        // körbejár (ILF1 bővítés a végén, régi fájl = alapérték).
        st.remember_thought_blocks(&[7, 8, 9]);
        st.remember_thought_blocks(&[10, 11, 12, 13]);
        assert_eq!(st.recent_thought_blocks.len(), MAX_RECENT_THOUGHT_BLOCKS);
        assert!(!st.recent_thought_blocks.contains(&7));
        st.last_identity_store_ms = 1_700_000_000_000;
        st.save(&dir).unwrap();
        let back = InnerLifeState::load_or_init(&dir);
        assert_eq!(back.last_identity_store_ms, 1_700_000_000_000);
        assert_eq!(
            back.recent_thought_blocks
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            vec![8, 9, 10, 11, 12, 13]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave_roundtrip() {
        let dir = std::env::temp_dir().join("microscope-wave-test");
        let _ = fs::create_dir_all(&dir);
        let mut w = EmotionWave::default();
        w.amplitude[3] = 0.77;
        w.phase[3] = 1.25;
        w.save(&dir).unwrap();
        let back = EmotionWave::load_or_init(&dir);
        assert_eq!(back.amplitude[3], 0.77);
        assert_eq!(back.phase[3], 1.25);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mood_label_and_decay() {
        let mut m = PersistentMood {
            valence: 0.8,
            arousal: 0.9,
            ..Default::default()
        };
        assert_eq!(m.label(), "lelkes");
        m.decay_toward_baseline(1000.0);
        assert!(m.valence < 0.8 && m.valence > 0.0);
        assert!((m.arousal - 0.3).abs() < 0.6);
    }

    #[test]
    fn daemon_runs_without_index_and_ticks_the_bus() {
        let dir = std::env::temp_dir().join("microscope-daemon-test");
        let _ = fs::create_dir_all(&dir);
        let mut config = Config::default();
        config.paths.output_dir = dir.to_string_lossy().to_string();
        config.paths.layers_dir = dir.join("layers").to_string_lossy().to_string();
        let _ = fs::create_dir_all(&config.paths.layers_dir);
        let bus_path = dir.join(crate::spine_bus::DEFAULT_FILE_NAME);
        let before = SpineBus::load_or_new(&bus_path).tick_count();
        let mut cfg = DaemonConfig::fast();
        cfg.duration_secs = Some(2);
        let daemon = Daemon::new(&config, cfg);
        let report = daemon.run(&config);
        assert!(report.hearts >= 1, "hearts={}", report.hearts);
        assert!(
            report.tick_end > before,
            "tick {} -> {}",
            before,
            report.tick_end
        );
        assert!(dir.join("inner_life.bin").exists());
        assert!(dir.join("emotion_wave.bin").exists());
        assert!(bus_path.exists());
        assert_eq!(fs::metadata(&bus_path).unwrap().len(), 8128);
        let _ = fs::remove_dir_all(&dir);
    }
}
