//! Reverie — merengő réteg, az álom külön tárolója.
//!
//! Az álmodó Mira: az álom Mira álma, nem Róberté. Róbert a
//! felhasználó, az álmodó rendszer Mira — ezért minden reverie-bejegyzés
//! jelentése "Mira álma: ..." előtaggal kezdődik (lásd
//! `daydream::to_reverie`), és a CLI / MCP kimenetek is így nevezik.
//!
//! A generatív álom / merengés NEM tény. Ezért nem kerülhet a 12
//! memóriaréteg közé, és nem kerülhet be a bináris indexbe sem:
//! külön sidecarban él, a `meta_cognitive.txt` mintájára, ami szintén
//! nincs a `LAYER_NAMES`-ben, ezért soha nem hívható vissza tényként.
//!
//! - Embernek olvasható: `layers/reverie.txt`, soronként
//!   `[ÁLOM] [dátum] <jelentés, nem tény> — kép: <elérési út>`
//! - Géppel olvasható ledger: `output/reverie.bin`, RVR1 formátum:
//!   magic "RVR1" (4 bájt) + u32 darabszám, majd rekordonként
//!   u32 hossz + JSON bájtok. A JSON-ban soha nincs `fact` mező,
//!   csak `meaning` (jelentés) — a kettő soha nem keveredhet.
//! - Álom-bejegyzés fontossága legfeljebb 5 (`MAX_IMPORTANCE`), soha
//!   nem 7–8: így soha nem kerülhet be az auto-context core-emlékei
//!   közé (küszöb imp>=7).
//! - A normál `recall` soha nem ad vissza álmot: a `rank_candidates`
//!   mindkét ágában, a `find`/`radial` ágakban, az MCP spreading
//!   activationben és az auto-context timeline/open-loops listában is
//!   kiszűrjük az `[ÁLOM]` jelölésű szöveget. A store-út elutasítja az
//!   álomként jelölt szöveget (`reader::store_memory_*`), és a build
//!   (`build::extract_texts_from_file`, append-merge) sem engedi be az
//!   indexbe — ami be sem kerül, azt nem is kell kiszűrni. A reverie
//!   soha nem kerül be a fő indexbe / append logba.
//!   Visszaolvasni csak a külön `reverie` / `dream-image` parancsokkal
//!   lehet — szándékosan nincs `--include-dreams` kapcsoló a recall-on.
//!   Provenance (2026-12-10): a jelöletlen álomszöveg megkülönböztetésére
//!   a blokkfejléc `flags` bájtjának 7. bitje (`FLAG_REVERIE`,
//!   `BlockHeader::is_reverie`) és az append log APv4 formátuma szolgál:
//!   az explicit reverie-store (`store --reverie`, `store_memory_reverie`)
//!   a bitet állítja, a `migrate-reverie` a már indexben lévő
//!   marker-jelölt blokkokat bélyegzi meg utólag. Minden olvasási ág a
//!   bitet ellenőrzi, a marker-szűrés csak kompatibilitási második vonal.
//! - A kép pixelei soha nem kerülnek a Microscope-ba: csak a fájl
//!   elérési útja, SHA-256-ja és phash-szerű tartalmi ujjlenyomata
//!   (itt: a SHA-256 első 16 hex karaktere) szerepel a ledgerben.
//!   A képfájl az `output/dream-images/` mappában él, 30 napig.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Az álmodó: az álom Mira álma, nem Róberté. Róbert a felhasználó,
/// az álmodó rendszer Mira — a reverie-bejegyzés jelentése ezért
/// mindig "Mira álma: ..." előtaggal kezdődik (lásd daydream::to_reverie).
pub const DREAMER: &str = "Mira";

/// Az álom jelölése minden reverie szövegben. Ez a default-deny
/// elválasztás első vonala: ami ezt tartalmazza, az tényként nem
/// hívható vissza.
pub const REVERIE_MARKER: &str = "[ÁLOM]";
/// Álom-bejegyzés maximális fontossága: soha nem érheti el a
/// core-emlék küszöböt (imp>=7).
pub const MAX_IMPORTANCE: u8 = 5;
/// Álomkép megőrzési ideje napokban.
pub const IMAGE_RETENTION_DAYS: u32 = 30;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReverieEntry {
    /// Dátum, YYYY-MM-DD.
    pub date: String,
    /// Jelentés — nem tény, igazságértéke nincs.
    pub meaning: String,
    /// A kép promptja (szöveg- és számmentesre tisztítva).
    pub prompt: String,
    /// Képfájl relatív elérési útja, pl. `output/dream-images/2026-12-11-dream-ab12.png`.
    pub image_path: Option<String>,
    /// A képfájl SHA-256 hex kódja.
    pub image_sha256: Option<String>,
    /// Tartalmi ujjlenyomat: a SHA-256 első 16 hex karaktere.
    pub image_phash: Option<String>,
    /// Forrás blokk-idk, amelyek a merengés seedjei voltak.
    pub source_blocks: Vec<u32>,
    /// Generátor, pl. `pollinations/flux`.
    pub generator: String,
}

impl ReverieEntry {
    pub fn new(date: String, meaning: String, prompt: String) -> Self {
        ReverieEntry {
            date,
            meaning,
            prompt: sanitize_prompt(&prompt),
            image_path: None,
            image_sha256: None,
            image_phash: None,
            source_blocks: Vec::new(),
            generator: String::new(),
        }
    }
}

/// Igaz, ha a szöveg álomként van jelölve.
pub fn is_reverie_text(text: &str) -> bool {
    text.contains(REVERIE_MARKER) || text.contains("[ALOM]")
}

/// Igaz, ha a blokk provenance-bitje álmot jelöl (`BlockHeader::flags`
/// 7. bit). Ez az elsődleges szűrés minden olvasási ágban: a jelöletlen
/// álomszövegnek nincs markere, csak ez a bitje.
pub fn is_reverie_block(header: &crate::types::BlockHeader) -> bool {
    header.is_reverie()
}

/// Igaz, ha egy index-blokk álom — akár a provenance-bit, akár a
/// kompatibilitási marker alapján. A marker-vonal azért marad meg, mert a
/// migráció előtti régi indexek blokkjain még nincs bit.
pub fn is_reverie_block_text(header: &crate::types::BlockHeader, text: &str) -> bool {
    header.is_reverie() || is_reverie_text(text)
}

/// Igaz, ha egy append-log bejegyzés álom — akár az APv4-ben tárolt bit,
/// akár a marker alapján.
pub fn is_reverie_entry(entry: &crate::types::AppendEntry) -> bool {
    entry.is_reverie || is_reverie_text(&entry.text)
}

/// A prompt tisztítása: számjegyek és OEM-számnak látszó tokenek
/// eltávolítása, és explicit tiltás a képen megjelenő szövegre /
/// számokra. Egy álomkép soha nem tartalmazhat olvasható szöveget
/// vagy számot, mert azt valaki később tényként olvashatja ki.
pub fn sanitize_prompt(prompt: &str) -> String {
    let mut cleaned = String::new();
    for ch in prompt.chars() {
        if ch.is_ascii_digit() {
            continue;
        }
        cleaned.push(ch);
    }
    // Dupla szóközök rendezése.
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    format!(
        "{}, abstract dreamlike illustration, no text, no letters, no numbers, no words, no readable symbols",
        cleaned
    )
}

/// Jelentés-központú prompt építése a daydream lépéseiből.
/// Nem tény-központú: a forrásblokkok szövegéből csak a jelentést
/// hordozó szavakat vesszük, számokat és kódokat soha.
pub fn prompt_from_daydream(meaning: &str, source_texts: &[String]) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !meaning.trim().is_empty() {
        parts.push(meaning.trim().to_string());
    }
    for text in source_texts.iter().take(2) {
        let words: Vec<&str> = text
            .split_whitespace()
            .filter(|w| !w.chars().any(|c| c.is_ascii_digit()))
            .filter(|w| w.len() > 2)
            .take(8)
            .collect();
        if !words.is_empty() {
            parts.push(words.join(" "));
        }
    }
    // A tisztítást a ReverieEntry::new végzi el egyszer (sanitize_prompt);
    // itt nem hívjuk meg újra, különben duplán kerülne bele a tiltás.
    parts.join(", ")
}

fn ledger_path(output_dir: &Path) -> PathBuf {
    output_dir.join("reverie.bin")
}

fn txt_path(layers_dir: &Path) -> PathBuf {
    layers_dir.join("reverie.txt")
}

/// Ledger betöltése. Hiányzó / sérült fájl esetén üres lista.
pub fn load_entries(output_dir: &Path) -> Vec<ReverieEntry> {
    let data = match fs::read(ledger_path(output_dir)) {
        Ok(d) => d,
        Err(_) => return Vec::new(),
    };
    if data.len() < 8 || &data[0..4] != b"RVR1" {
        return Vec::new();
    }
    let count = u32::from_le_bytes(data[4..8].try_into().unwrap_or([0; 4])) as usize;
    let mut out = Vec::new();
    let mut off = 8usize;
    for _ in 0..count {
        if off + 4 > data.len() {
            break;
        }
        let len = u32::from_le_bytes(data[off..off + 4].try_into().unwrap_or([0; 4])) as usize;
        off += 4;
        if off + len > data.len() {
            break;
        }
        if let Ok(entry) = serde_json::from_slice::<ReverieEntry>(&data[off..off + len]) {
            out.push(entry);
        }
        off += len;
    }
    out
}

fn save_entries(output_dir: &Path, entries: &[ReverieEntry]) -> Result<(), String> {
    let mut buf: Vec<u8> = Vec::new();
    buf.extend_from_slice(b"RVR1");
    buf.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for entry in entries {
        let json = serde_json::to_vec(entry).map_err(|e| format!("reverie serialize: {}", e))?;
        buf.extend_from_slice(&(json.len() as u32).to_le_bytes());
        buf.extend_from_slice(&json);
    }
    let tmp = output_dir.join("reverie.bin.tmp");
    fs::write(&tmp, &buf).map_err(|e| format!("write reverie.bin: {}", e))?;
    fs::rename(&tmp, ledger_path(output_dir)).map_err(|e| format!("rename reverie.bin: {}", e))?;
    Ok(())
}

/// Egy álom-bejegyzés hozzáadása a ledgerhez és a reverie.txt-hez.
/// Az imp-szabályt itt kényszerítjük: álom-bejegyzés soha nem kap
/// 5-nél nagyobb fontosságot (a paramétert szándékosan nem is
/// fogadjuk el — a reverie-nek nincs imp-je a tény-rétegek értelmében).
pub fn append_entry(
    output_dir: &Path,
    layers_dir: &Path,
    entry: &ReverieEntry,
) -> Result<(), String> {
    let _ = fs::create_dir_all(output_dir);
    let _ = fs::create_dir_all(layers_dir);
    let mut entries = load_entries(output_dir);
    entries.push(entry.clone());
    save_entries(output_dir, &entries)?;
    let line = format!(
        "{} [{}] {} — kép: {}\n",
        REVERIE_MARKER,
        entry.date,
        entry.meaning,
        entry.image_path.clone().unwrap_or_else(|| "-".to_string())
    );
    let path = txt_path(layers_dir);
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = file.write_all(line.as_bytes());
    }
    Ok(())
}

/// Kép regisztrálása: a már legenerált fájlt hash-eljük, bemásoljuk
/// az `output/dream-images/` mappába, és a ledgerben regisztráljuk.
/// A generálás külön lépés (pl. Pollinations), ez a parancs csak
/// regisztrál — a Microscope soha nem generál képet magában.
#[allow(clippy::too_many_arguments)]
pub fn register_image(
    output_dir: &Path,
    layers_dir: &Path,
    image_file: &Path,
    date: &str,
    prompt: &str,
    meaning: &str,
    source_blocks: &[u32],
    generator: &str,
) -> Result<ReverieEntry, String> {
    let bytes = fs::read(image_file).map_err(|e| format!("read image: {}", e))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let hash = format!("{:x}", hasher.finalize());
    let images_dir = output_dir.join("dream-images");
    fs::create_dir_all(&images_dir).map_err(|e| format!("create dream-images: {}", e))?;
    let short = &hash[..12];
    let file_name = format!("{}-dream-{}.png", date, short);
    let dest = images_dir.join(&file_name);
    fs::write(&dest, &bytes).map_err(|e| format!("write dream image: {}", e))?;
    // Ha az adott nap legutóbbi bejegyzése ugyanaz a merengés és még
    // nincs képe, akkor azt frissítjük helyben, nem duplikálunk:
    // a reggeli pipeline-ban a daydream már létrehozta a bejegyzést,
    // a register csak a képet csatolja hozzá.
    let mut entries = load_entries(output_dir);
    let existing_idx = entries
        .iter()
        .rposition(|e| e.date == date && e.image_path.is_none());
    if let Some(idx) = existing_idx {
        entries[idx].image_path = Some(format!("output/dream-images/{}", file_name));
        entries[idx].image_sha256 = Some(hash.clone());
        entries[idx].image_phash = Some(hash[..16].to_string());
        entries[idx].generator = generator.to_string();
        let mut updated = entries[idx].clone();
        updated.prompt = sanitize_prompt(prompt);
        save_entries(output_dir, &entries)?;
        // A reverie.txt-ben is jelezzük, hogy ehhez az álomhoz kép tartozik.
        let line = format!(
            "{} [{}] kép csatolva: output/dream-images/{}\n",
            REVERIE_MARKER, date, file_name
        );
        if let Ok(mut file) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(txt_path(layers_dir))
        {
            let _ = file.write_all(line.as_bytes());
        }
        return Ok(updated);
    }
    let mut entry = ReverieEntry::new(date.to_string(), meaning.to_string(), prompt.to_string());
    entry.image_path = Some(format!("output/dream-images/{}", file_name));
    entry.image_sha256 = Some(hash.clone());
    entry.image_phash = Some(hash[..16].to_string());
    entry.source_blocks = source_blocks.to_vec();
    entry.generator = generator.to_string();
    append_entry(output_dir, layers_dir, &entry)?;
    Ok(entry)
}

/// 30 napnál régebbi képek törlése a ledger megőrzésével:
/// a rekord megmarad, a képfájl nem (az audit nyoma megmarad).
pub fn prune_old_images(output_dir: &Path, keep_days: u32) -> usize {
    let entries = load_entries(output_dir);
    let today = chrono_date_today();
    let mut removed = 0usize;
    for entry in &entries {
        if let Some(path) = &entry.image_path {
            if days_between(&entry.date, &today) > keep_days as i64 {
                let full = output_dir.join(path.strip_prefix("output/").unwrap_or(path.as_str()));
                if fs::remove_file(&full).is_ok() {
                    removed += 1;
                }
            }
        }
    }
    removed
}

/// Mai dátum, YYYY-MM-DD, UTC.
pub fn today_date() -> String {
    chrono_date_today()
}

fn chrono_date_today() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (secs / 86400) as i64;
    // Civil-from-days (Howard Hinnant algorithm), UTC.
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
    format!("{:04}-{:02}-{:02}", y, m, d)
}

fn days_between(from: &str, to: &str) -> i64 {
    let parse = |s: &str| -> Option<i64> {
        let p: Vec<i64> = s.split('-').filter_map(|x| x.parse().ok()).collect();
        if p.len() != 3 {
            return None;
        }
        let (y, m, d) = (p[0], p[1], p[2]);
        let y_adj = if m <= 2 { y - 1 } else { y };
        let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
        let yoe = y_adj - era * 400;
        let mp = if m > 2 { m - 3 } else { m + 9 };
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Some(era * 146097 + doe - 719468)
    };
    match (parse(from), parse(to)) {
        (Some(a), Some(b)) => b - a,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_reverie_text() {
        assert!(is_reverie_text("[ÁLOM] valami"));
        assert!(!is_reverie_text("Réka Pécsen dolgozik"));
    }

    #[test]
    fn test_sanitize_prompt_strips_digits_and_bans_text() {
        let p = sanitize_prompt("olajszűrő 03L115562 autóalkatrész");
        assert!(!p.chars().any(|c| c.is_ascii_digit()));
        assert!(p.contains("no text"));
        assert!(p.contains("no numbers"));
    }

    #[test]
    fn test_ledger_roundtrip() {
        let dir = std::env::temp_dir().join("reverie-test-ledger");
        let _ = fs::create_dir_all(&dir);
        let layers = dir.join("layers");
        let _ = fs::create_dir_all(&layers);
        let entry = ReverieEntry::new(
            "2026-12-11".to_string(),
            "két emlék találkozása".to_string(),
            "álomkép".to_string(),
        );
        append_entry(&dir, &layers, &entry).unwrap();
        let loaded = load_entries(&dir);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].meaning, "két emlék találkozása");
        assert!(loaded[0].prompt.contains("no text"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_max_importance_is_five() {
        assert_eq!(MAX_IMPORTANCE, 5);
        const { assert!(MAX_IMPORTANCE < 7) };
    }
}
