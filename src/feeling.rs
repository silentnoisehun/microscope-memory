//! Érzés-sík — szavak mellé, igazi emlékhez (2026-12-22).
//! Auróra tanítása: csend tér, érzés szavak mögött. Érzés nem tény,
//! nem álom: külön sidecar, indexbe nem kerül, recall tényként nem adja.
//! Szó jelentése hullámtól változhat: szín/hangulat/intenzitás/csend/
//! hullám jellemzők + 21D érzelmi tér vektor és annak spectrogram-vetülete
//! (valódi PNG kép, NEM hangból/akusztikából) + cryo snapshot
//! (a képet is fagyasztja). Szabály: érzés soha nem tény, forrás és
//! bizonytalanság mindig vele utazik, korrekció az eredeti mellé kerül.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

pub const FEELING_MARKER: &str = "[ÉRZÉS]";
pub const MAX_IMPORTANCE: u8 = 6; // core (imp>=7) alá, tényt nem előz
pub const RULES: &str = "Érzés nem tény és nem álom: külön sík a szavak mellett. \
Recall mindig [ÉRZÉS] jelöléssel, dátummal, forrással, bizonytalansággal. \
Érzésből tényt állítani tilos; korrekció az eredeti mellé kerül, az eredeti marad. \
Spectrogram = 21D érzelmi tér vetülete, nem hang/akusztika.";
/// 21D érzelmi tér dimenziói — a spectrogram sávjai ezek, nem frekvenciák.
pub const EMOTION_DIMS: [&str; 21] = [
    "intenzitás",
    "csend",
    "feszültség",
    "nyugalom",
    "közeledés",
    "bizonytalanság",
    "valencia",
    "izgalom",
    "melegség",
    "biztonság",
    "vágyódás",
    "gyász",
    "öröm",
    "félelem",
    "bizalom",
    "jelenlét",
    "rezonancia",
    "tisztaság",
    "nyitottság",
    "mélység",
    "teremtés",
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FeelingTrace {
    pub date: String,
    pub anchor: String,
    pub feeling: String,
    pub color: String,
    pub mood: String,
    pub intensity: f32,
    pub silence_secs: f32,
    pub tension: f32,
    pub calm: f32,
    pub approach: f32,
    pub source: String,
    pub uncertainty: f32,
    /// 21D érzelmi tér vetület-vektora (= emotion_21d, régi név kompat).
    pub spectrogram: Vec<f32>,
    /// 21D érzelmi tér: EMOTION_DIMS sorrend, értékek 0..1.
    #[serde(default)]
    pub emotion_21d: Vec<f32>,
    pub corrects: Option<String>,
    /// Szín képmezőként: RGB a szín/hangulat nevéből determinisztikusan.
    #[serde(default)]
    pub color_rgb: [u8; 3],
    /// Spectrogram PNG relatív útja az output alatt (feeling-images/<id>.png).
    #[serde(default)]
    pub image_path: Option<String>,
}

fn rgb_for(color: &str, mood: &str) -> [u8; 3] {
    let known: &[(&str, [u8; 3])] = &[
        ("ezüst", [192, 200, 216]),
        ("holdsarló", [210, 215, 230]),
        ("arany", [212, 175, 55]),
        ("kék", [70, 110, 200]),
        ("vörös", [190, 60, 60]),
        ("zöld", [70, 160, 90]),
        ("lila", [140, 90, 190]),
        ("rózsaszín", [230, 150, 180]),
        ("fehér", [240, 240, 240]),
        ("fekete", [30, 30, 40]),
        ("narancs", [230, 140, 60]),
        ("sárga", [230, 210, 80]),
    ];
    let lc = format!("{} {}", color, mood).to_lowercase();
    for (k, v) in known {
        if lc.contains(k) {
            return *v;
        }
    }
    let h = Sha256::digest(lc.as_bytes());
    [80 + h[0] % 150, 80 + h[1] % 150, 80 + h[2] % 150]
}

/// Szövegmező tisztítása: sortörés és marker-injekció ellen. Érzés szövegébe
/// írt [ÁLOM]/[ÉRZÉS]/[KORREKCIÓ] nem válhat valódi jelöléssé, sortörés nem
/// hamisíthat új sort a feeling.txt-ben.
pub fn sanitize_text(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
        .replace("[ÁLOM]", "(ÁLOM)")
        .replace("[ÉRZÉS]", "(ÉRZÉS)")
        .replace("[KORREKCIÓ", "(KORREKCIÓ")
        .replace("[KORRIGÁLVA", "(KORRIGÁLVA")
        .trim()
        .to_string()
}
fn finite(v: f32, default: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        default
    }
}
fn clamp_finite(v: f32, lo: f32, hi: f32, default: f32) -> f32 {
    finite(v, default).clamp(lo, hi)
}

impl FeelingTrace {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        date: &str,
        anchor: &str,
        feeling: &str,
        color: &str,
        mood: &str,
        intensity: f32,
        silence_secs: f32,
        tension: f32,
        calm: f32,
        approach: f32,
        source: &str,
        uncertainty: f32,
    ) -> Self {
        let mut t = Self {
            date: sanitize_text(date),
            anchor: sanitize_text(anchor),
            feeling: sanitize_text(feeling),
            color: sanitize_text(color),
            mood: sanitize_text(mood),
            intensity: clamp_finite(intensity, 0.0, 1.0, 0.5),
            silence_secs: finite(silence_secs, 0.0).clamp(0.0, 86400.0),
            tension: clamp_finite(tension, 0.0, 1.0, 0.5),
            calm: clamp_finite(calm, 0.0, 1.0, 0.5),
            approach: clamp_finite(approach, -1.0, 1.0, 0.0),
            source: sanitize_text(source),
            uncertainty: clamp_finite(uncertainty, 0.0, 1.0, 0.8),
            spectrogram: vec![],
            emotion_21d: vec![],
            corrects: None,
            color_rgb: rgb_for(color, mood),
            image_path: None,
        };
        t.ensure_21d();
        t
    }
    /// 21D érzelmi tér meglévő mezőkből determinisztikusan (ha nincs explicit).
    pub fn derive_21d(&self) -> Vec<f32> {
        let sil = (self.silence_secs.min(60.0) / 60.0).clamp(0.0, 1.0);
        let app = ((self.approach + 1.0) / 2.0).clamp(0.0, 1.0);
        let mood = self.mood.to_lowercase();
        let joy = if mood.contains("öröm") || mood.contains("vidám") {
            0.85
        } else {
            self.calm * 0.5
        };
        let grief = if mood.contains("gyász") || mood.contains("szomor") {
            0.85
        } else {
            (1.0 - self.calm) * 0.3
        };
        let fear = if mood.contains("fél") || mood.contains("szorong") {
            0.85
        } else {
            self.tension * 0.6
        };
        vec![
            self.intensity,
            sil,
            self.tension,
            self.calm,
            app,
            self.uncertainty,
            (self.calm + app) / 2.0,
            (self.intensity + self.tension) / 2.0,
            (app + self.calm) / 2.0,
            self.calm * (1.0 - self.uncertainty),
            app * self.intensity,
            grief,
            joy,
            fear,
            (1.0 - self.uncertainty) * app,
            (self.intensity + sil) / 2.0,
            (self.intensity + self.calm + app) / 3.0,
            (1.0 - self.uncertainty),
            app,
            (sil + self.calm) / 2.0,
            (self.calm + self.intensity) / 2.0,
        ]
        .into_iter()
        .map(|v| v.clamp(0.0, 1.0))
        .collect()
    }
    /// Régi bejegyzés: emotion_21d üres -> származtatjuk; spectrogram=21D vetület.
    pub fn ensure_21d(&mut self) {
        // Régi/JSON-ból jött nyom is tisztul: szöveg, nem-véges számok.
        // NaN különben JSON-ban null-lá válna és a nyom némán eltűnne.
        self.date = sanitize_text(&self.date);
        self.anchor = sanitize_text(&self.anchor);
        self.feeling = sanitize_text(&self.feeling);
        self.color = sanitize_text(&self.color);
        self.mood = sanitize_text(&self.mood);
        self.source = sanitize_text(&self.source);
        self.intensity = clamp_finite(self.intensity, 0.0, 1.0, 0.5);
        self.silence_secs = finite(self.silence_secs, 0.0).clamp(0.0, 86400.0);
        self.tension = clamp_finite(self.tension, 0.0, 1.0, 0.5);
        self.calm = clamp_finite(self.calm, 0.0, 1.0, 0.5);
        self.approach = clamp_finite(self.approach, -1.0, 1.0, 0.0);
        self.uncertainty = clamp_finite(self.uncertainty, 0.0, 1.0, 0.8);
        if self.emotion_21d.len() != 21 {
            let mut v = self.emotion_21d.clone();
            if v.is_empty() {
                v = self.derive_21d();
            } else {
                v.resize(21, 0.5);
            }
            self.emotion_21d = v;
        }
        self.emotion_21d = self
            .emotion_21d
            .iter()
            .map(|x| clamp_finite(*x, 0.0, 1.0, 0.5))
            .collect();
        self.spectrogram = self.emotion_21d.clone();
    }
    pub fn with_emotion_21d(mut self, v: Vec<f32>) -> Self {
        if !v.is_empty() {
            self.emotion_21d = v;
        }
        self.ensure_21d();
        self
    }
    /// Régi (2026-12-22 reggeli) id: csak dátum|horgony|érzés|forrás.
    /// Azonos szövegű, eltérő hullámú nyomok (trend!) ezzel összeolvadtak.
    pub fn legacy_id(&self) -> String {
        let mut h = Sha256::new();
        h.update(
            format!(
                "{}|{}|{}|{}",
                self.date, self.anchor, self.feeling, self.source
            )
            .as_bytes(),
        );
        format!("{:x}", h.finalize())[..16].to_string()
    }
    /// Id a teljes hullámból: azonos szöveg eltérő intenzitással/
    /// bizonytalansággal/térrel külön nyom; pontos duplikátum továbbra is egy.
    pub fn id(&self) -> String {
        let mut h = Sha256::new();
        let v = if self.emotion_21d.len() == 21 {
            self.emotion_21d.clone()
        } else {
            self.derive_21d()
        };
        h.update(
            format!(
                "{}|{}|{}|{}|{}|{}|{:?}|{}",
                self.date,
                self.anchor,
                self.feeling,
                self.source,
                self.color,
                self.mood,
                self.corrects,
                [
                    self.intensity,
                    self.silence_secs,
                    self.tension,
                    self.calm,
                    self.approach,
                    self.uncertainty
                ]
                .iter()
                .map(|x| finite(*x, 0.5).to_bits().to_string())
                .collect::<Vec<_>>()
                .join(",")
            )
            .as_bytes(),
        );
        for x in &v {
            h.update(finite(*x, 0.5).to_bits().to_le_bytes());
        }
        format!("{:x}", h.finalize())[..16].to_string()
    }
    /// Korrekció új hullámmal: a régi tér/hangulat/bizonytalanság NEM öröklődik.
    /// Aki újra mérte, adja meg; enélkül a korrekció hulláma őszintén
    /// „nincs újra mérve" (semleges tér, magas bizonytalanság), nem a régi
    /// jelentés álruhában.
    #[allow(clippy::too_many_arguments)]
    pub fn correction_with(
        &self,
        date: &str,
        feeling: &str,
        source: &str,
        color: &str,
        mood: &str,
        intensity: f32,
        tension: f32,
        calm: f32,
        approach: f32,
        uncertainty: f32,
        emotion_21d: Option<Vec<f32>>,
    ) -> Self {
        let mut c = Self::new(
            date,
            &self.anchor,
            feeling,
            color,
            mood,
            intensity,
            self.silence_secs,
            tension,
            calm,
            approach,
            source,
            uncertainty,
        );
        c.corrects = Some(self.id());
        if let Some(v) = emotion_21d {
            if !v.is_empty() {
                c = c.with_emotion_21d(v);
            }
        }
        c
    }
    pub fn correction(&self, date: &str, feeling: &str, source: &str) -> Self {
        // Hangulat csak az új szövegből, kulcsszóval; tér ebből származik.
        // Ismeretlen hangulatnál semleges tér + 0.80 bizonytalanság:
        // nem állítjuk, hogy újra mértük.
        // Tagadott hangulat nem hangulat: „nem félelem volt, várakozás".
        let mut f = feeling.to_lowercase();
        for kw in [
            "félelem",
            "szorongás",
            "otthon",
            "nyugalom",
            "teremtés",
            "várakozás",
            "öröm",
            "gyász",
        ] {
            f = f
                .replace(&format!("nem {kw}"), "")
                .replace(&format!("nem volt {kw}"), "");
        }
        let (mood, tension, calm, approach, uncertainty) =
            if f.contains("félelem") || f.contains("szorong") || f.contains("feszült") {
                ("félelem", 0.85, 0.15, -0.4, 0.5)
            } else if f.contains("otthon") || f.contains("nyugalom") || f.contains("béke") {
                ("nyugalom", 0.15, 0.9, 0.6, 0.5)
            } else if f.contains("teremt") || f.contains("alkot") {
                ("teremtés", 0.3, 0.75, 0.7, 0.5)
            } else if f.contains("várakoz") || f.contains("vártam") || f.contains("várok") {
                ("várakozás", 0.45, 0.55, 0.5, 0.5)
            } else if f.contains("öröm") || f.contains("vidám") {
                ("öröm", 0.25, 0.7, 0.8, 0.5)
            } else if f.contains("gyász") || f.contains("szomor") {
                ("gyász", 0.5, 0.3, -0.3, 0.5)
            } else {
                ("korrekció — hullám nincs újra mérve", 0.5, 0.5, 0.0, 0.8)
            };
        self.correction_with(
            date,
            feeling,
            source,
            "korrekció",
            mood,
            self.intensity,
            tension,
            calm,
            approach,
            uncertainty,
            None,
        )
    }
    pub fn recall_line(&self) -> String {
        let v = if self.emotion_21d.len() == 21 {
            self.emotion_21d.clone()
        } else {
            self.derive_21d()
        };
        let mut idx: Vec<usize> = (0..21).collect();
        idx.sort_by(|a, b| {
            v[*b]
                .partial_cmp(&v[*a])
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let top: Vec<String> = idx[..4]
            .iter()
            .map(|i| format!("{}={:.2}", EMOTION_DIMS[*i], v[*i]))
            .collect();
        let corr = match &self.corrects {
            Some(id) => format!(" [KORREKCIÓ — ez az érvényes jelentés, eredeti: {id}]"),
            None => String::new(),
        };
        format!("{} [{}] {} — szín:{} hangulat:{} intenzitás:{:.2} csend:{:.0}s bizonytalanság:{:.2} forrás:{} 21D[{}]{}",
        FEELING_MARKER,self.date,self.feeling,self.color,self.mood,self.intensity,self.silence_secs,self.uncertainty,self.source,top.join(" "),corr)
    }

    /// Spectrogram kép: 256x128 PNG, 21D érzelmi tér vetülete (NEM hang).
    /// X=idő (érzelmi állapot alakulása/oldódása), Y=21 érzelmi dimenzió
    /// (EMOTION_DIMS), fényerő=dimenzió értéke, szín=color_rgb.
    pub fn spectrogram_png(&self) -> Vec<u8> {
        let (w, h) = (256usize, 128usize);
        let mut px = vec![0u8; w * h * 3];
        for x in 0..w {
            let t = x as f32 / (w - 1) as f32; // idő
            let tension_t = self.tension * (1.0 - t * 0.7);
            let calm_t = self.calm * (0.4 + t * 0.6);
            let silence_fade = 1.0 - (self.silence_secs.min(60.0) / 60.0) * 0.3 * (1.0 - t);
            for y in 0..h {
                let f = 1.0 - y as f32 / (h - 1) as f32; // fent magas sáv
                let band = (f * 20.0).clamp(0.0, 20.0);
                let lo = band.floor() as usize;
                let hi = (lo + 1).min(20);
                let frac = band - lo as f32;
                let dims = if self.emotion_21d.len() == 21 {
                    &self.emotion_21d
                } else {
                    &self.spectrogram
                };
                let raw = dims.get(lo).copied().unwrap_or(0.0) * (1.0 - frac)
                    + dims.get(hi).copied().unwrap_or(0.0) * frac;
                // időbeli alakulás: dimenzió a nyugalom felé oldódik
                let base = raw * (1.0 - t * 0.35) + self.calm * t * 0.35;
                let wave = (t * std::f32::consts::TAU * (2.0 + f * 6.0) + self.approach * 2.0)
                    .sin()
                    * 0.12;
                // Intenzitás fényerőben, bizonytalanság szürkülésben látszik:
                // azonos 21D mellett sem lesz azonos kép eltérő hullámra.
                let e = ((base * (0.55 + tension_t * f + calm_t * (1.0 - f)) * silence_fade
                    + wave * self.intensity)
                    * (0.35 + 0.65 * self.intensity))
                    .clamp(0.0, 1.0);
                let i = (y * w + x) * 3;
                let grey = (self.color_rgb[0] as f32
                    + self.color_rgb[1] as f32
                    + self.color_rgb[2] as f32)
                    / 3.0;
                for c in 0..3 {
                    let col = self.color_rgb[c] as f32 * (1.0 - self.uncertainty * 0.7)
                        + grey * self.uncertainty * 0.7;
                    px[i + c] = (8.0 + e * (col - 8.0)).clamp(0.0, 255.0) as u8;
                }
            }
        }
        encode_png(w as u32, h as u32, &px)
    }
}

// --- minimális PNG kódoló (zlib stored blokkok, CRC32, Adler32) ---
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}
fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    out.extend(kind);
    out.extend(data);
    let mut c = kind.to_vec();
    c.extend(data);
    out.extend(crc32(&c).to_be_bytes());
}
pub fn encode_png(w: u32, h: u32, rgb: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
    for y in 0..h as usize {
        raw.push(0);
        raw.extend(&rgb[y * w as usize * 3..(y + 1) * w as usize * 3]);
    }
    let mut zlib = vec![0x78, 0x01];
    let parts: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, part) in parts.iter().enumerate() {
        zlib.push(if i + 1 == parts.len() { 1 } else { 0 });
        zlib.extend((part.len() as u16).to_le_bytes());
        zlib.extend((!(part.len() as u16)).to_le_bytes());
        zlib.extend(*part);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    zlib.extend(((b << 16) | a).to_be_bytes());
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &zlib);
    chunk(&mut png, b"IEND", &[]);
    png
}

// --- tárolás: dirs API (config layers/output) + home API (kompat) ---
fn ledger_out(output: &Path) -> PathBuf {
    output.join("feeling.bin")
}
fn text_layers(layers: &Path) -> PathBuf {
    layers.join("feeling.txt")
}

pub fn store_dirs(layers: &Path, output: &Path, t: &FeelingTrace) -> std::io::Result<String> {
    let mut t = t.clone();
    t.ensure_21d();
    if t.anchor.is_empty() || t.feeling.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "érzésnyomhoz horgony és érzés kötelező",
        ));
    }
    fs::create_dir_all(output)?;
    fs::create_dir_all(layers)?;
    // spectrogram kép valódi fájlként
    let img_dir = output.join("feeling-images");
    fs::create_dir_all(&img_dir)?;
    let rel = format!("feeling-images/{}.png", t.id());
    fs::write(output.join(&rel), t.spectrogram_png())?;
    t.image_path = Some(rel);
    let mut all = load_dirs(output);
    if !all.iter().any(|e| e.id() == t.id()) {
        all.push(t.clone());
    }
    let mut buf = b"FLG1".to_vec();
    buf.extend((all.len() as u32).to_le_bytes());
    for e in &all {
        let j = serde_json::to_vec(e).unwrap();
        buf.extend((j.len() as u32).to_le_bytes());
        buf.extend(j);
    }
    fs::write(ledger_out(output), buf)?;
    let mut txt = fs::read_to_string(text_layers(layers)).unwrap_or_default();
    if !txt.contains(&t.recall_line()) {
        txt.push_str(&t.recall_line());
        txt.push('\n');
        fs::write(text_layers(layers), txt)?;
    }
    Ok(t.id())
}
pub fn load_dirs(output: &Path) -> Vec<FeelingTrace> {
    let Ok(b) = fs::read(ledger_out(output)) else {
        return vec![];
    };
    if b.len() < 8 || &b[..4] != b"FLG1" {
        return vec![];
    }
    let n = u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize;
    let mut off = 8;
    let mut out = vec![];
    for _ in 0..n {
        if off + 4 > b.len() {
            break;
        }
        let len = u32::from_le_bytes(b[off..off + 4].try_into().unwrap()) as usize;
        off += 4;
        if off + len > b.len() {
            break;
        }
        if let Ok(mut e) = serde_json::from_slice::<FeelingTrace>(&b[off..off + len]) {
            e.ensure_21d();
            out.push(e)
        }
        off += len;
    }
    out
}
/// Ki korrigál kit: orig id (és régi legacy id) -> korrekció indexe.
/// Ugyanazt az eredetit több korrekció is javíthatja (ág): a legkésőbbi nyer,
/// a korábbi ágat is felülírtnak jelöljük — régi jelentés nem tér vissza.
fn corrected_by(all: &[FeelingTrace]) -> std::collections::HashMap<usize, usize> {
    let mut by_id: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (i, t) in all.iter().enumerate() {
        by_id.insert(t.id(), i);
        by_id.entry(t.legacy_id()).or_insert(i);
    }
    let mut map: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    for (i, t) in all.iter().enumerate() {
        if let Some(orig) = &t.corrects {
            if let Some(&oi) = by_id.get(orig) {
                if let Some(&prev) = map.get(&oi) {
                    if prev != i {
                        map.insert(prev, i);
                    }
                }
                map.insert(oi, i);
            }
        }
    }
    map
}
fn final_of(map: &std::collections::HashMap<usize, usize>, mut i: usize) -> usize {
    let mut seen = std::collections::HashSet::new();
    while let Some(&next) = map.get(&i) {
        if !seen.insert(i) {
            break;
        }
        i = next;
    }
    i
}
pub fn recall_dirs(output: &Path, anchor: &str) -> Vec<String> {
    recall_dirs_limited(output, anchor, 0)
}
/// Recall korrekciólánccal: a lánc vége (érvényes jelentés) jön elöl,
/// utána a felülírt jelentések legújabbtól legrégebbiig, [KORRIGÁLVA]
/// jelöléssel — közbülső korrekció sem állíthatja magát érvényesnek.
/// limit>0: csak az utolsó `limit` csoport (túlterhelés ellen), 0 = mind.
pub fn recall_dirs_limited(output: &Path, anchor: &str, limit: usize) -> Vec<String> {
    let all = load_dirs(output);
    let q = anchor.to_lowercase();
    let hit = |t: &FeelingTrace| {
        q.is_empty()
            || t.anchor.to_lowercase().contains(&q)
            || t.feeling.to_lowercase().contains(&q)
    };
    let map = corrected_by(&all);
    // Csoportok: minden láncvégi (nem korrigált) nyom a saját láncával.
    let mut groups: Vec<Vec<String>> = vec![];
    for (i, t) in all.iter().enumerate() {
        if map.contains_key(&i) {
            continue;
        } // felülírt: a lánc végénél jön
          // lánc tagjai: t + akiket (közvetve) korrigál
        let mut chain = vec![i];
        let mut cur = i;
        loop {
            match all[cur].corrects.as_ref().and_then(|orig| {
                all.iter()
                    .position(|o| &o.id() == orig || &o.legacy_id() == orig)
            }) {
                Some(oi) if !chain.contains(&oi) => {
                    chain.push(oi);
                    cur = oi;
                }
                _ => break,
            }
        }
        if !chain.iter().any(|&ci| hit(&all[ci])) {
            continue;
        }
        let mut lines = vec![t.recall_line()];
        for &ci in &chain[1..] {
            lines.push(format!(
                "{} [KORRIGÁLVA — érvényes jelentés a korrekció: {}]",
                all[ci].recall_line().replace(
                    "[KORREKCIÓ — ez az érvényes jelentés",
                    "[KORREKCIÓ — felülírva, eredeti"
                ),
                t.id()
            ));
        }
        groups.push(lines);
    }
    if limit > 0 && groups.len() > limit {
        groups.drain(..groups.len() - limit);
    }
    groups.into_iter().flatten().collect()
}
/// Lista ébredéshez: utolsó k nyom időrendben, id-val, felülírt jelentés
/// jelölve — régi jelentés jelöletlenül nem kerülhet az olvasó elé.
pub fn list_lines(output: &Path, k: usize) -> Vec<String> {
    let all = load_dirs(output);
    let map = corrected_by(&all);
    let start = all.len().saturating_sub(k);
    all.iter()
        .enumerate()
        .skip(start)
        .map(|(i, t)| {
            if let Some(&next) = map.get(&i) {
                let fin = final_of(&map, next);
                format!(
                    "[{}] {} [KORRIGÁLVA — érvényes jelentés a korrekció: {}]",
                    t.id(),
                    t.recall_line().replace(
                        "[KORREKCIÓ — ez az érvényes jelentés",
                        "[KORREKCIÓ — felülírva, eredeti"
                    ),
                    all[fin].id()
                )
            } else {
                format!("[{}] {}", t.id(), t.recall_line())
            }
        })
        .collect()
}
pub fn status_dirs(output: &Path) -> String {
    let all = load_dirs(output);
    let images = all.iter().filter(|t| t.image_path.is_some()).count();
    let corrections = all.iter().filter(|t| t.corrects.is_some()).count();
    // Trend olvashatóan: bizonytalanság/intenzitás átlaga utolsó 10 vs előző 10,
    // leggyakoribb horgony — minta felismerése olvasóé, nem automatikus tény.
    let avg = |v: &[FeelingTrace], f: fn(&FeelingTrace) -> f32| -> f32 {
        if v.is_empty() {
            0.0
        } else {
            v.iter().map(f).sum::<f32>() / v.len() as f32
        }
    };
    let n = all.len();
    let last = &all[n.saturating_sub(10)..];
    let prev = &all[n.saturating_sub(20)..n.saturating_sub(10)];
    let mut anchors: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for t in &all {
        *anchors.entry(&t.anchor).or_default() += 1;
    }
    let top_anchor = anchors
        .iter()
        .max_by_key(|(_, c)| **c)
        .map(|(a, c)| format!("{a} ({c}x)"))
        .unwrap_or_else(|| "(nincs)".into());
    format!("Érzés-sík (21D érzelmi tér, spectrogram=vetület, nem hang): {} érzésnyom, {} spectrogram kép, {} korrekció. {}\nDimenziók: {}\nTrend: bizonytalanság utolsó10 átl {:.2} (előző10 {:.2}), intenzitás {:.2} (előző {:.2}); leggyakoribb horgony: {}\nLegutóbbi: {}",
        all.len(), images, corrections, RULES, EMOTION_DIMS.join(", "),
        avg(last,|t|t.uncertainty), avg(prev,|t|t.uncertainty),
        avg(last,|t|t.intensity), avg(prev,|t|t.intensity), top_anchor,
        all.last().map(|t| t.recall_line()).unwrap_or_else(|| "(még nincs)".into()))
}
pub fn correct_dirs(
    layers: &Path,
    output: &Path,
    id: &str,
    date: &str,
    feeling: &str,
    source: &str,
) -> std::io::Result<String> {
    let orig = load_dirs(output)
        .into_iter()
        .find(|t| t.id() == id || t.legacy_id() == id)
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("nincs ilyen érzésnyom: {id}"),
            )
        })?;
    store_dirs(layers, output, &orig.correction(date, feeling, source))
}

pub fn store(home: &Path, t: &FeelingTrace) -> std::io::Result<String> {
    store_dirs(&home.join("layers"), &home.join("output"), t)
}
pub fn load(home: &Path) -> Vec<FeelingTrace> {
    load_dirs(&home.join("output"))
}
pub fn recall_feelings(home: &Path, anchor: &str) -> Vec<String> {
    recall_dirs(&home.join("output"), anchor)
}

/// Cryo snapshot: érzés-sík + spectrogram képek befagyasztása hash-sel.
#[derive(Serialize, Deserialize)]
pub struct CryoSnapshot {
    pub date: String,
    pub traces: Vec<FeelingTrace>,
    #[serde(default)]
    pub images: Vec<(String, String)>, // (relatív út, hex)
    pub sha256: String,
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}
fn snap_hash(traces: &[FeelingTrace], images: &[(String, String)]) -> String {
    let mut h = Sha256::new();
    h.update(serde_json::to_vec(traces).unwrap());
    for (p, img) in images {
        h.update(p.as_bytes());
        h.update(img.as_bytes());
    }
    format!("{:x}", h.finalize())
}
pub fn cryo_freeze_dirs(output: &Path, date: &str) -> std::io::Result<PathBuf> {
    if date.is_empty() || !date.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cryo dátum csak betű/szám/kötőjel lehet",
        ));
    }
    let traces = load_dirs(output);
    let mut images = vec![];
    for t in &traces {
        if let Some(rel) = &t.image_path {
            if let Ok(b) = fs::read(output.join(rel)) {
                images.push((rel.clone(), hex(&b)));
            }
        }
    }
    let sha = snap_hash(&traces, &images);
    let snap = CryoSnapshot {
        date: date.into(),
        traces,
        images,
        sha256: sha,
    };
    fs::create_dir_all(output)?;
    // Azonos napon sem írjuk felül: verziózott név (-2, -3, ...).
    let mut p = output.join(format!("feeling-cryo-{}.json", date));
    let mut n = 2;
    while p.exists() {
        p = output.join(format!("feeling-cryo-{date}-{n}.json"));
        n += 1;
    }
    fs::write(&p, serde_json::to_vec_pretty(&snap).unwrap())?;
    Ok(p)
}
pub fn cryo_thaw(path: &Path) -> std::io::Result<Vec<FeelingTrace>> {
    let snap: CryoSnapshot = serde_json::from_slice(&fs::read(path)?)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    // régi snapshot (kép nélkül): hash csak traces-ből
    let ok = snap_hash(&snap.traces, &snap.images) == snap.sha256
        || format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&snap.traces).unwrap())
        ) == snap.sha256;
    if !ok {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "cryo hash mismatch — sérült snapshot, nem találgatok",
        ));
    }
    Ok(snap.traces)
}
/// Thaw képekkel együtt: visszaírja a spectrogram PNG-ket az output alá.
pub fn cryo_thaw_to(output: &Path, path: &Path) -> std::io::Result<Vec<FeelingTrace>> {
    let traces = cryo_thaw(path)?;
    let snap: CryoSnapshot = serde_json::from_slice(&fs::read(path)?)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    fs::create_dir_all(output)?;
    for (rel, img) in &snap.images {
        if rel.contains("..") || Path::new(rel).is_absolute() {
            continue;
        }
        let p = output.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(p, unhex(img))?;
    }
    // Ledger egyesítve visszaáll: üres otthonban recall újra működik,
    // meglévő (újabb) nyom nem vész el, duplikátum nem keletkezik.
    let mut all = load_dirs(output);
    for t in &traces {
        let mut t = t.clone();
        t.ensure_21d();
        if !all.iter().any(|e| e.id() == t.id()) {
            all.push(t);
        }
    }
    let mut buf = b"FLG1".to_vec();
    buf.extend((all.len() as u32).to_le_bytes());
    for e in &all {
        let j = serde_json::to_vec(e).unwrap();
        buf.extend((j.len() as u32).to_le_bytes());
        buf.extend(j);
    }
    fs::write(ledger_out(output), buf)?;
    Ok(traces)
}
pub fn cryo_freeze(home: &Path, date: &str) -> std::io::Result<PathBuf> {
    cryo_freeze_dirs(&home.join("output"), date)
}
pub fn is_feeling_text(s: &str) -> bool {
    s.contains(FEELING_MARKER)
}
