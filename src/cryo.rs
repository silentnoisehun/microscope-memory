//! CRYO kapszula — a papír formátum olvasója / konvertálója.
//!
//! # Két formátum, ne keverd
//!
//! A papír (`CRYO_THAW_WHITEPAPER.md`, a repóban nem található meg — a
//! feladatleírásból rekonstruált specifikáció) egy **2176 bájtos kapszulát**
//! ír le: 128 B fejléc + 2048 B Spine, `CRYO` magic, version,
//! session_id, timestamp, `spine_size = 2048`, CRC32 (IEEE 802.3),
//! 64 bájtos note; 1,3 ms freeze / 6,3 ms thaw.
//!
//! A valós kódban ilyen kapszula **nincs**: a
//! [`crate::spine_bus::SpineBus`] nyers **8128 bájt**, fejléc nélkül,
//! `RONGYASS` magic, nincs version/session_id/timestamp/note mező a
//! papír értelmében, és CRC32 sehol. A `freeze`/`thaw` csak a hosszt
//! (8128) és a MAGIC/VERSION párt ellenőrzi. A papír 2048 B / 48 slot
//! Spine-ja és a kód 8128 B busza **nem ugyanaz a formátum** — a kódot
//! nem írtuk át a papírra.
//!
//! Ez a modul a hidat adja meg a kettő között, dokumentált,
//! **veszteséges** irányban. Részletek: `docs/SPINE_FORMATS.md`.
//!
//! # A papír-kapszula fejléc — ennek a modulnak az olvasata
//!
//! A papír a mezőket megnevezi, az offszeteket nem. Az alábbi elrendezés
//! ennek a modulnak a rögzített olvasata (little-endian, ahol szám van):
//!
//! ```text
//!   0..4    magic        b"CRYO" (0x4352594F big-endian olvasatban)
//!   4..8    version      u32 = 1
//!   8..16   session_id   u64
//!  16..24   timestamp_ms u64, ms since epoch
//!  24..28   spine_size   u32 = 2048
//!  28..32   crc32        u32, CRC32/IEEE 802.3 a 2048 B payloadon
//!  32..96   note         [u8; 64], UTF-8, NUL-párnázott
//!  96..128  reserved     0
//! 128..2176 payload      2048 B „papír-Spine"
//! ```
//!
//! # Konverzió (dokumentált, veszteséges)
//!
//! * **Busz → kapszula** (`from_bus`): a payload a busz **első 2048
//!   bájtja** (a nevesített mezők + a genome slotok 0..27). A busz
//!   2048..8128 tartománya (genome slotok 28..122) **nem fér bele** a
//!   kapszulába, elvész. A CRC32 a payloadon van.
//! * **Kapszula → busz** (`to_bus`): friss alap-buszon a payload
//!   visszakerül az első 2048 bájtba. Csak akkor sikerül, ha a payload
//!   egy valós busz eleje: `RONGYASS` magic + VERSION 1 vagy 2 — máskülönben
//!   hibát ad, nem találgat. A 2048..8128 tartomány az alapértékeket
//!   kapja (genome_ethics = 1.0 stb.), nem a régit.
//!
//! A papír 1,3 ms / 6,3 ms számai a papíréi; a valós freeze/thaw idejét
//! a tesztek mérik (`cryo_roundtrip_measures_freeze_thaw`).

use crate::spine_bus::{
    SpineBus, BUS_SIZE, MAGIC, MAGIC_OFFSET, VERSION, VERSION_OFFSET, VERSION_V1,
};
use std::fmt;
use std::path::Path;

/// A papír-kapszula teljes mérete bájtban (128 B fejléc + 2048 B Spine).
pub const CRYO_CAPSULE_SIZE: usize = 2176;
/// A fejléc mérete bájtban.
pub const CRYO_HEADER_SIZE: usize = 128;
/// A Spine-payload mérete bájtban a papír szerint.
pub const CRYO_SPINE_SIZE: usize = 2048;
/// A papír magic-je bájtokban (`b"CRYO"`).
pub const CRYO_MAGIC: [u8; 4] = *b"CRYO";
/// Ugyanez u32-ként, big-endian olvasatban — ahogy a papír írja (0x4352594F).
pub const CRYO_MAGIC_U32: u32 = 0x4352_594F;
/// A papír-kapszula verziója.
pub const CRYO_VERSION: u32 = 1;

// Fejléc-offszetek (ennek a modulnak a rögzített olvasata).
pub const CRYO_MAGIC_OFFSET: usize = 0;
pub const CRYO_VERSION_OFFSET: usize = 4;
pub const CRYO_SESSION_ID_OFFSET: usize = 8;
pub const CRYO_TIMESTAMP_OFFSET: usize = 16;
pub const CRYO_SPINE_SIZE_OFFSET: usize = 24;
pub const CRYO_CRC32_OFFSET: usize = 28;
pub const CRYO_NOTE_OFFSET: usize = 32;
pub const CRYO_NOTE_LEN: usize = 64;

/// CRYO-olvasási / konverziós hiba. Minden hibás kapszula hibát ad —
/// a modul soha nem javít csendben, nem találgat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CryoError {
    /// Nem 2176 bájt a bemenet.
    BadLength { expected: usize, got: usize },
    /// Nem `CRYO` a magic.
    BadMagic { got: [u8; 4] },
    /// Nem támogatott verzió.
    UnsupportedVersion { got: u32 },
    /// `spine_size` nem 2048.
    BadSpineSize { got: u32 },
    /// CRC32-eltérés: a payload sérült (vagy nem a payloadon számolták).
    CrcMismatch { expected: u32, actual: u32 },
    /// A payload nem egy valós busz eleje (nincs `RONGYASS` / VERSION 1 vagy 2).
    NotABusPayload,
    /// A note nem fér bele 64 bájtba.
    NoteTooLong { len: usize },
    /// Fájlműveleti hiba.
    Io(String),
}

impl fmt::Display for CryoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadLength { expected, got } => {
                write!(f, "CRYO capsule bad length: expected {} bytes, got {}", expected, got)
            }
            Self::BadMagic { got } => {
                write!(f, "CRYO capsule bad magic: expected b\"CRYO\", got {:?}", got)
            }
            Self::UnsupportedVersion { got } => {
                write!(f, "CRYO capsule unsupported version: {} (expected {})", got, CRYO_VERSION)
            }
            Self::BadSpineSize { got } => {
                write!(f, "CRYO capsule bad spine_size: {} (expected {})", got, CRYO_SPINE_SIZE)
            }
            Self::CrcMismatch { expected, actual } => {
                write!(
                    f,
                    "CRYO capsule CRC32 mismatch: header says {:#010x}, payload computes {:#010x}",
                    expected, actual
                )
            }
            Self::NotABusPayload => write!(
                f,
                "CRYO payload is not a real SpineBus image (expected RONGYASS magic, VERSION 1 or 2 in the first 12 payload bytes)"
            ),
            Self::NoteTooLong { len } => {
                write!(f, "CRYO note too long: {} bytes (max {})", len, CRYO_NOTE_LEN)
            }
            Self::Io(msg) => write!(f, "CRYO io error: {}", msg),
        }
    }
}

impl std::error::Error for CryoError {}

impl From<std::io::Error> for CryoError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

/// Egy papír szerinti CRYO-kapszula (2176 B): fejléc-mezők + 2048 B payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CryoCapsule {
    pub version: u32,
    pub session_id: u64,
    pub timestamp_ms: u64,
    pub note: String,
    pub payload: [u8; CRYO_SPINE_SIZE],
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// CRC32 (IEEE 802.3, a papír szerint) a 2048 B payloadon.
pub fn payload_crc32(payload: &[u8; CRYO_SPINE_SIZE]) -> u32 {
    crc32fast::hash(payload)
}

impl CryoCapsule {
    /// Kapszula egy valós buszból. A payload a busz első 2048 bájtja;
    /// a busz 2048..8128 tartománya (genome slotok 28..122) elvész —
    /// lásd a modul-dokumentációt. A `note` legfeljebb 64 bájt UTF-8.
    pub fn from_bus(bus: &SpineBus, session_id: u64, note: &str) -> Result<Self, CryoError> {
        if note.len() > CRYO_NOTE_LEN {
            return Err(CryoError::NoteTooLong { len: note.len() });
        }
        let mut payload = [0u8; CRYO_SPINE_SIZE];
        payload.copy_from_slice(&bus.as_bytes()[..CRYO_SPINE_SIZE]);
        Ok(Self {
            version: CRYO_VERSION,
            session_id,
            timestamp_ms: now_ms(),
            note: note.to_string(),
            payload,
        })
    }

    /// Kapszula → valós busz. Csak akkor sikerül, ha a payload egy valós
    /// busz eleje (`RONGYASS` + VERSION 1 vagy 2); máskülönben hiba. A v1
    /// payloadot a `SpineBus::from_bytes` migrációja v2-re képezi le. A busz
    /// 2048..8128 tartománya alapértékeket kap.
    pub fn to_bus(&self) -> Result<SpineBus, CryoError> {
        let payload_version = u32::from_le_bytes(
            self.payload[VERSION_OFFSET..VERSION_OFFSET + 4]
                .try_into()
                .unwrap(),
        );
        if self.payload[MAGIC_OFFSET..MAGIC_OFFSET + 8] != MAGIC.to_le_bytes()
            || (payload_version != VERSION && payload_version != VERSION_V1)
        {
            return Err(CryoError::NotABusPayload);
        }
        let mut bytes = [0u8; BUS_SIZE];
        // Friss alap-busz, hogy a 2048..8128 tartomány az alapértékeket
        // kapja (confidence 0.5, coherence 1.0, genome_ethics 1.0, ...),
        // majd a payload visszakerül az első 2048 bájtba.
        bytes.copy_from_slice(SpineBus::new().as_bytes());
        bytes[..CRYO_SPINE_SIZE].copy_from_slice(&self.payload);
        SpineBus::from_bytes(&bytes).ok_or(CryoError::NotABusPayload)
    }

    /// 2176 bájtos szerializáció (fejléc + payload).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![0u8; CRYO_CAPSULE_SIZE];
        out[CRYO_MAGIC_OFFSET..CRYO_MAGIC_OFFSET + 4].copy_from_slice(&CRYO_MAGIC);
        out[CRYO_VERSION_OFFSET..CRYO_VERSION_OFFSET + 4]
            .copy_from_slice(&self.version.to_le_bytes());
        out[CRYO_SESSION_ID_OFFSET..CRYO_SESSION_ID_OFFSET + 8]
            .copy_from_slice(&self.session_id.to_le_bytes());
        out[CRYO_TIMESTAMP_OFFSET..CRYO_TIMESTAMP_OFFSET + 8]
            .copy_from_slice(&self.timestamp_ms.to_le_bytes());
        out[CRYO_SPINE_SIZE_OFFSET..CRYO_SPINE_SIZE_OFFSET + 4]
            .copy_from_slice(&(CRYO_SPINE_SIZE as u32).to_le_bytes());
        out[CRYO_CRC32_OFFSET..CRYO_CRC32_OFFSET + 4]
            .copy_from_slice(&payload_crc32(&self.payload).to_le_bytes());
        let note_bytes = self.note.as_bytes();
        out[CRYO_NOTE_OFFSET..CRYO_NOTE_OFFSET + note_bytes.len()].copy_from_slice(note_bytes);
        // 96..128 reserved: 0 marad.
        out[CRYO_HEADER_SIZE..].copy_from_slice(&self.payload);
        out
    }

    /// 2176 bájt beolvasása ellenőrzéssel: hossz, magic, verzió,
    /// spine_size, CRC32. Bármelyik hibára `Err` — nincs csendes javítás.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, CryoError> {
        if bytes.len() != CRYO_CAPSULE_SIZE {
            return Err(CryoError::BadLength {
                expected: CRYO_CAPSULE_SIZE,
                got: bytes.len(),
            });
        }
        let mut magic = [0u8; 4];
        magic.copy_from_slice(&bytes[CRYO_MAGIC_OFFSET..CRYO_MAGIC_OFFSET + 4]);
        if magic != CRYO_MAGIC {
            return Err(CryoError::BadMagic { got: magic });
        }
        let version = u32::from_le_bytes(
            bytes[CRYO_VERSION_OFFSET..CRYO_VERSION_OFFSET + 4]
                .try_into()
                .unwrap(),
        );
        if version != CRYO_VERSION {
            return Err(CryoError::UnsupportedVersion { got: version });
        }
        let spine_size = u32::from_le_bytes(
            bytes[CRYO_SPINE_SIZE_OFFSET..CRYO_SPINE_SIZE_OFFSET + 4]
                .try_into()
                .unwrap(),
        );
        if spine_size as usize != CRYO_SPINE_SIZE {
            return Err(CryoError::BadSpineSize { got: spine_size });
        }
        let expected_crc = u32::from_le_bytes(
            bytes[CRYO_CRC32_OFFSET..CRYO_CRC32_OFFSET + 4]
                .try_into()
                .unwrap(),
        );
        let mut payload = [0u8; CRYO_SPINE_SIZE];
        payload.copy_from_slice(&bytes[CRYO_HEADER_SIZE..]);
        let actual_crc = payload_crc32(&payload);
        if expected_crc != actual_crc {
            return Err(CryoError::CrcMismatch {
                expected: expected_crc,
                actual: actual_crc,
            });
        }
        let note_raw = &bytes[CRYO_NOTE_OFFSET..CRYO_NOTE_OFFSET + CRYO_NOTE_LEN];
        let end = note_raw
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(CRYO_NOTE_LEN);
        let note = String::from_utf8_lossy(&note_raw[..end]).into_owned();
        Ok(Self {
            version,
            session_id: u64::from_le_bytes(
                bytes[CRYO_SESSION_ID_OFFSET..CRYO_SESSION_ID_OFFSET + 8]
                    .try_into()
                    .unwrap(),
            ),
            timestamp_ms: u64::from_le_bytes(
                bytes[CRYO_TIMESTAMP_OFFSET..CRYO_TIMESTAMP_OFFSET + 8]
                    .try_into()
                    .unwrap(),
            ),
            note,
            payload,
        })
    }

    /// Kapszula kiírása fájlba (2176 B).
    pub fn write_to(&self, path: &Path) -> Result<(), CryoError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(path, self.to_bytes())?;
        Ok(())
    }

    /// Kapszula beolvasása fájlból, teljes ellenőrzéssel.
    pub fn read_from(path: &Path) -> Result<Self, CryoError> {
        let bytes = std::fs::read(path)?;
        Self::from_bytes(&bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spine_bus::{GENOME_ETHICS_OFFSET, GENOME_START};

    fn bus_with_marks() -> SpineBus {
        let mut b = SpineBus::new();
        b.tick();
        b.tick();
        b.tick();
        b.set_tension(0.7);
        b.set_focus(0.9);
        b.set_genome_f32(5, 8, 2.5);
        b.set_genome_f32(100, 0, 9.5); // a 2048 B-on kívül: elveszik
        b.note_recall();
        b
    }

    #[test]
    fn crc32_matches_the_ieee_test_vector() {
        // CRC-32/ISO-HDLC ("123456789" -> 0xCBF43926).
        let mut payload = [0u8; CRYO_SPINE_SIZE];
        payload[..9].copy_from_slice(b"123456789");
        // A teszt-vektor csak a 9 bájtra vonatkozik: közvetlenül a hasheren.
        let mut h = crc32fast::Hasher::new();
        h.update(b"123456789");
        assert_eq!(h.finalize(), 0xCBF4_3926);
        // A payload-CRC ugyanaz a függvény, csak a teljes 2048 B-on.
        assert_eq!(payload_crc32(&payload), crc32fast::hash(&payload));
    }

    #[test]
    fn capsule_layout_is_2176_with_128_header() {
        assert_eq!(CRYO_CAPSULE_SIZE, 2176);
        assert_eq!(CRYO_HEADER_SIZE + CRYO_SPINE_SIZE, CRYO_CAPSULE_SIZE);
        assert_eq!(CRYO_MAGIC_U32, u32::from_be_bytes(CRYO_MAGIC));
        let cap = CryoCapsule::from_bus(&SpineBus::new(), 42, "teszt").unwrap();
        let bytes = cap.to_bytes();
        assert_eq!(bytes.len(), 2176);
        assert_eq!(&bytes[0..4], b"CRYO");
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 1);
        assert_eq!(u64::from_le_bytes(bytes[8..16].try_into().unwrap()), 42);
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 2048);
        assert_eq!(&bytes[32..37], b"teszt");
        assert!(bytes[96..128].iter().all(|&b| b == 0)); // reserved = 0
    }

    #[test]
    fn bus_capsule_bus_roundtrip_preserves_first_2048_bytes() {
        let bus = bus_with_marks();
        let cap = CryoCapsule::from_bus(&bus, 7, "roundtrip").unwrap();
        assert_eq!(cap.session_id, 7);
        assert_eq!(cap.note, "roundtrip");
        let back = CryoCapsule::from_bytes(&cap.to_bytes()).unwrap();
        assert_eq!(back, cap);
        let bus2 = back.to_bus().unwrap();
        assert_eq!(bus2.tick_count(), 3);
        assert_eq!(bus2.mem_recalls(), 1);
        assert_eq!(bus2.tension(), 0.7);
        assert_eq!(bus2.focus(), 0.9);
        assert_eq!(bus2.genome_f32(5, 8), 2.5);
        assert_eq!(&bus2.as_bytes()[..2048], &bus.as_bytes()[..2048]);
        // A dokumentált veszteség: a 2048 B-on túli genome slot nem jön vissza.
        assert_eq!(bus2.genome_f32(100, 0), 0.0);
        assert_eq!(bus.genome_f32(100, 0), 9.5);
        // ...de a slot 0 (etika) a 2048 B-on belül van, megmarad.
        assert_eq!(bus2.genome_ethics(), 1.0);
        assert_eq!(bus2.read_f32(GENOME_ETHICS_OFFSET), 1.0);
        assert_eq!(GENOME_START, 256);
    }

    #[test]
    fn tampered_payload_fails_crc() {
        let cap = CryoCapsule::from_bus(&bus_with_marks(), 1, "").unwrap();
        let mut bytes = cap.to_bytes();
        bytes[CRYO_HEADER_SIZE + 100] ^= 0xFF; // payload-sérülés
        match CryoCapsule::from_bytes(&bytes) {
            Err(CryoError::CrcMismatch { .. }) => {}
            other => panic!("expected CrcMismatch, got {:?}", other),
        }
        // Fejlécben a CRC átírása is elbukik (a payload CRC-je más).
        let mut bytes = cap.to_bytes();
        bytes[CRYO_CRC32_OFFSET] ^= 0xFF;
        assert!(matches!(
            CryoCapsule::from_bytes(&bytes),
            Err(CryoError::CrcMismatch { .. })
        ));
    }

    #[test]
    fn bad_magic_version_size_and_length_are_rejected() {
        let cap = CryoCapsule::from_bus(&SpineBus::new(), 1, "").unwrap();
        let mut bytes = cap.to_bytes();
        bytes[0] = b'X';
        assert!(matches!(
            CryoCapsule::from_bytes(&bytes),
            Err(CryoError::BadMagic { .. })
        ));
        let mut bytes = cap.to_bytes();
        bytes[CRYO_VERSION_OFFSET] = 99;
        assert!(matches!(
            CryoCapsule::from_bytes(&bytes),
            Err(CryoError::UnsupportedVersion { .. })
        ));
        let mut bytes = cap.to_bytes();
        bytes[CRYO_SPINE_SIZE_OFFSET] = 0x08; // 2048 -> 2056
        assert!(matches!(
            CryoCapsule::from_bytes(&bytes),
            Err(CryoError::BadSpineSize { .. })
        ));
        assert!(matches!(
            CryoCapsule::from_bytes(&cap.to_bytes()[..1000]),
            Err(CryoError::BadLength { .. })
        ));
        assert!(matches!(
            CryoCapsule::from_bytes(&[]),
            Err(CryoError::BadLength { .. })
        ));
    }

    #[test]
    fn foreign_paper_spine_cannot_become_a_bus() {
        // Egy „papír-Spine", ami nem RONGYASS-szal kezdődik: a konverzió
        // hibát ad, nem gyárt hamis buszt.
        let mut cap = CryoCapsule::from_bus(&SpineBus::new(), 1, "").unwrap();
        cap.payload[0..8].copy_from_slice(b"PAPERSPN");
        assert_eq!(cap.to_bus(), Err(CryoError::NotABusPayload));
    }

    #[test]
    fn note_too_long_is_rejected() {
        let long = "x".repeat(65);
        assert_eq!(
            CryoCapsule::from_bus(&SpineBus::new(), 1, &long),
            Err(CryoError::NoteTooLong { len: 65 })
        );
    }

    #[test]
    fn file_roundtrip_and_live_timing() {
        let dir = std::env::temp_dir().join("microscope-cryo-test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("capsule.cryo");
        let bus = bus_with_marks();
        let cap = CryoCapsule::from_bus(&bus, 99, "file").unwrap();
        let t0 = std::time::Instant::now();
        cap.write_to(&path).unwrap();
        let freeze_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 2176);
        let t0 = std::time::Instant::now();
        let back = CryoCapsule::read_from(&path).unwrap();
        let thaw_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(back, cap);
        assert_eq!(back.to_bus().unwrap().tick_count(), 3);
        // Élő mérés: a 2176 B kapszula írása/olvasása + CRC messze a
        // papír 1,3 / 6,3 ms-e alatt van ezen a gépen (a számok a
        // jelentésben szerepelnek; itt csak a nagyságrend őrződik).
        assert!(freeze_ms < 100.0, "freeze {} ms", freeze_ms);
        assert!(thaw_ms < 100.0, "thaw {} ms", thaw_ms);
        println!(
            "cryo live: freeze={:.3} ms thaw={:.3} ms",
            freeze_ms, thaw_ms
        );
        let _ = std::fs::remove_file(&path);
    }
}
