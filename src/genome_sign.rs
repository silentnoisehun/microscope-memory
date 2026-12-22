//! Hope Genome — Ed25519 aláírás a MemoryChain / audit-láncra.
//!
//! # Mit csinál (és mit nem)
//!
//! A [`crate::enforcement::AuditChunk`] lánc eddig csak SHA-256
//! hash-láncolt volt: a hamisítás *észlelhető*, de nincs hozzá kötve
//! senki — bárki újraszámolhatná a láncot. Ez a modul Ed25519
//! aláírást tesz a láncra (`ed25519-dalek` 3.0):
//!
//! * minden rekord `hash` mezőjét (ami a rekord összes mezőjét és az
//!   előző hash-t lefedi) a genome aláírókulcsa írja alá — pontosabban
//!   az aláírás a mezőkből **újraszámolt** hash-re vonatkozik
//!   (`recompute_chunk_hash`), így a tartalom meghamisítása az
//!   aláírás-ellenőrzést is elbuktatja, nem csak a lánc-ellenőrzést;
//! * az aláírások külön sidecar-fájlban élnek
//!   (`enforcement-audit.sig`, magic `EAS1`, index-illesztve a
//!   rekordokhoz), az `enforcement-audit.bin` (`EAU1`) formátuma
//!   **változatlan** — régi audit-fájl továbbra is olvasható;
//! * a kulcspár a `output_dir`-ben él: `genome-signing.key` (32 B seed,
//!   0600 unix-permiszióval) és `genome-signing.pub` (32 B nyilvános kulcs).
//!
//! # Mi nincs itt
//!
//! Dilithium / Kyber (poszt-kvantum), SGX/SEV, FHE — később, külön
//! feladat. Ez a modul csak az Ed25519 aláírást adja, semmi mást nem
//! állít. A `genome --verify` (`microscope-mem genome verify`) a
//! hash-láncot **és** az aláírásokat is ellenőrzi, és hibát ad
//! (nem-nulla kilépés), ha bármelyik sérült, hiányzik, vagy az
//! aláírás nem a tárolt nyilvános kulcshoz tartozik.
//!
//! # Aláírás-keletkezés
//!
//! Az aláírás explicit: `genome sign` írja alá a perzisztált láncot
//! (kulcsot is generál, ha nincs). Ha már van kulcs, az `enforce`
//! parancsok a `save_audit` után csendben újraaláírják a láncot
//! (`maybe_resign_audit`) — új kulcs soha nem generálódik magától,
//! és az aláírás hibája soha nem rontja el az audit mentését.

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use std::path::{Path, PathBuf};

/// Az aláírókulcs (seed) fájlneve az `output_dir`-ben.
pub const SIGNING_KEY_FILE: &str = "genome-signing.key";
/// A nyilvános kulcs fájlneve az `output_dir`-ben.
pub const VERIFYING_KEY_FILE: &str = "genome-signing.pub";
/// Az aláírás-sidecar fájlneve az `output_dir`-ben.
pub const SIGNATURES_FILE: &str = "enforcement-audit.sig";
/// Az aláírás-sidecar magic-je.
pub const SIGNATURES_MAGIC: &[u8; 4] = b"EAS1";

pub fn signing_key_path(output_dir: &Path) -> PathBuf {
    output_dir.join(SIGNING_KEY_FILE)
}

pub fn verifying_key_path(output_dir: &Path) -> PathBuf {
    output_dir.join(VERIFYING_KEY_FILE)
}

pub fn signatures_path(output_dir: &Path) -> PathBuf {
    output_dir.join(SIGNATURES_FILE)
}

/// Véletlen seed generálása a rendszer RNG-jéből (`getrandom`).
fn random_seed() -> Result<[u8; 32], String> {
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).map_err(|e| format!("getrandom: {}", e))?;
    Ok(seed)
}

/// Kulcspár betöltése, vagy generálása ha nincs. A seed-fájl 0600
/// permisztióval íródik (unix). A nyilvános kulcs mindig újraíródik
/// a seedből, így a kettő nem tud elcsúszni egymástól.
pub fn load_or_generate_key(output_dir: &Path) -> Result<SigningKey, String> {
    let key_path = signing_key_path(output_dir);
    if key_path.exists() {
        let bytes =
            std::fs::read(&key_path).map_err(|e| format!("read {}: {}", SIGNING_KEY_FILE, e))?;
        if bytes.len() != 32 {
            return Err(format!(
                "{} is {} bytes, expected 32 (seed)",
                SIGNING_KEY_FILE,
                bytes.len()
            ));
        }
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&bytes);
        let key = SigningKey::from_bytes(&seed);
        if verifying_key_path(output_dir).exists() {
            let stored = load_verifying_key(output_dir)?;
            if stored.to_bytes() != key.verifying_key().to_bytes() {
                return Err("signing key does not match stored verifying key".into());
            }
        } else {
            write_verifying_key(output_dir, &key.verifying_key())?;
        }
        return Ok(key);
    }
    let seed = random_seed()?;
    let key = SigningKey::from_bytes(&seed);
    std::fs::create_dir_all(output_dir).map_err(|e| format!("create output dir: {}", e))?;
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&key_path)
            .map_err(|e| format!("create {}: {}", SIGNING_KEY_FILE, e))?;
        f.write_all(&seed)
            .map_err(|e| format!("write {}: {}", SIGNING_KEY_FILE, e))?;
    }
    write_verifying_key(output_dir, &key.verifying_key())?;
    Ok(key)
}

fn write_verifying_key(output_dir: &Path, vk: &VerifyingKey) -> Result<(), String> {
    std::fs::create_dir_all(output_dir).map_err(|e| format!("create output dir: {}", e))?;
    std::fs::write(verifying_key_path(output_dir), vk.to_bytes())
        .map_err(|e| format!("write {}: {}", VERIFYING_KEY_FILE, e))
}

/// A tárolt nyilvános kulcs betöltése. Nincs kulcs → hiba (nem szabad
/// csendben „mindent rendben" mondani aláírás nélkül).
pub fn load_verifying_key(output_dir: &Path) -> Result<VerifyingKey, String> {
    let path = verifying_key_path(output_dir);
    let bytes = std::fs::read(&path).map_err(|e| format!("read {}: {}", VERIFYING_KEY_FILE, e))?;
    if bytes.len() != 32 {
        return Err(format!(
            "{} is {} bytes, expected 32",
            VERIFYING_KEY_FILE,
            bytes.len()
        ));
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&bytes);
    VerifyingKey::from_bytes(&arr).map_err(|e| format!("invalid verifying key: {}", e))
}

/// Egy audit-lánc aláírása: minden rekord mezőkből újraszámolt
/// hash-ét írjuk alá (a hash a rekord összes mezőjét + az előző
/// hash-t lefedi, így a hash aláírása a rekord tartalmának aláírása).
pub fn sign_audit(chunks: &[crate::enforcement::AuditChunk], key: &SigningKey) -> Vec<[u8; 64]> {
    chunks
        .iter()
        .map(|c| {
            key.sign(&crate::enforcement::recompute_chunk_hash(c))
                .to_bytes()
        })
        .collect()
}

/// Aláírások mentése sidecar-fájlba (magic `EAS1` + u32 darabszám +
/// darabonként 64 nyers bájt, index-illesztve a rekordokhoz).
/// Nem bincode: a serde `[u8; 64]`-re nem ad Serialize impl-t.
pub fn save_signatures(output_dir: &Path, sigs: &[[u8; 64]]) -> Result<(), String> {
    let mut out = Vec::with_capacity(8 + sigs.len() * 64);
    out.extend_from_slice(SIGNATURES_MAGIC);
    out.extend_from_slice(&(sigs.len() as u32).to_le_bytes());
    for s in sigs {
        out.extend_from_slice(s);
    }
    std::fs::create_dir_all(output_dir).map_err(|e| format!("create output dir: {}", e))?;
    std::fs::write(signatures_path(output_dir), out)
        .map_err(|e| format!("save {}: {}", SIGNATURES_FILE, e))
}

/// Aláírások betöltése. Hiányzó fájl → hiba (aláíratlan lánc).
pub fn load_signatures(output_dir: &Path) -> Result<Vec<[u8; 64]>, String> {
    let path = signatures_path(output_dir);
    if !path.exists() {
        return Err(format!(
            "{} not found — the audit chain is unsigned (run `genome sign`)",
            SIGNATURES_FILE
        ));
    }
    let data = std::fs::read(&path).map_err(|e| format!("read {}: {}", SIGNATURES_FILE, e))?;
    if data.len() < 8 || &data[0..4] != SIGNATURES_MAGIC {
        return Err(format!("{} is not a valid EAS1 file", SIGNATURES_FILE));
    }
    let count = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    if data.len() != 8 + count * 64 {
        return Err(format!(
            "{} truncated: header says {} signatures, file holds {} bytes",
            SIGNATURES_FILE,
            count,
            data.len()
        ));
    }
    let mut sigs = Vec::with_capacity(count);
    for i in 0..count {
        let mut raw = [0u8; 64];
        raw.copy_from_slice(&data[8 + i * 64..8 + (i + 1) * 64]);
        sigs.push(raw);
    }
    Ok(sigs)
}

/// Egy lánc + aláírás-ellenőrzés eredménye.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    /// Rekordok száma a láncban.
    pub chunks: usize,
    /// Aláírások száma a sidecarban.
    pub signatures: usize,
    /// A SHA-256 hash-lánc belsőleg konzisztens-e.
    pub chain_ok: bool,
    /// Azon rekord-indexek, ahol az aláírás nem ellenőrizhető
    /// (rossz aláírás, vagy hiányzó aláírás az indexen).
    pub bad_signature_indexes: Vec<usize>,
    /// Igaz, ha egyáltalán nincs aláírás-fájl.
    pub unsigned: bool,
}

impl VerifyReport {
    /// Csak akkor igaz, ha a lánc ép, és MINDEN rekord aláírása
    /// érvényes a megadott nyilvános kulccsal.
    pub fn is_ok(&self) -> bool {
        !self.unsigned
            && self.chain_ok
            && self.chunks == self.signatures
            && self.bad_signature_indexes.is_empty()
    }

    /// Emberi összefoglaló, egy sor.
    pub fn summary(&self) -> String {
        if self.unsigned {
            return format!(
                "UNSIGNED: {} chunk(s), no signatures (run `genome sign`)",
                self.chunks
            );
        }
        if !self.chain_ok {
            return format!(
                "FAIL: hash chain broken ({} chunks, {} signatures)",
                self.chunks, self.signatures
            );
        }
        if self.chunks != self.signatures {
            return format!(
                "FAIL: signature count mismatch: {} chunks vs {} signatures",
                self.chunks, self.signatures
            );
        }
        if !self.bad_signature_indexes.is_empty() {
            return format!(
                "FAIL: {} bad signature(s) at indexes {:?}",
                self.bad_signature_indexes.len(),
                self.bad_signature_indexes
            );
        }
        format!(
            "OK: {} chunk(s), hash chain valid, all signatures valid",
            self.chunks
        )
    }
}

/// Lánc + aláírások ellenőrzése egy nyilvános kulccsal. Soha nem pánikol
/// sérült bemeneten: a hibát a jelentésben adja vissza.
pub fn verify_audit(
    chunks: &[crate::enforcement::AuditChunk],
    sigs: &[[u8; 64]],
    vk: &VerifyingKey,
) -> VerifyReport {
    let mut probe = crate::enforcement::EnforcementEngine::new();
    probe.restore_audit(chunks.to_vec());
    let chain_ok = probe.chain_valid();
    let mut bad = Vec::new();
    for (i, c) in chunks.iter().enumerate() {
        let ok = match sigs.get(i) {
            // ed25519-dalek 3.0: from_bytes infallible — bármely 64 bájt
            // érvényes aláírás-kódolás, a verify dönt.
            Some(raw) => {
                let sig = Signature::from_bytes(raw);
                let msg = crate::enforcement::recompute_chunk_hash(c);
                vk.verify(&msg, &sig).is_ok()
            }
            None => false,
        };
        if !ok {
            bad.push(i);
        }
    }
    VerifyReport {
        chunks: chunks.len(),
        signatures: sigs.len(),
        chain_ok,
        bad_signature_indexes: bad,
        unsigned: false,
    }
}

/// Ha van aláírókulcs az `output_dir`-ben, a lánc újraaláírása és a
/// sidecar mentése. Nincs kulcs → `Ok(false)`, semmi nem történik
/// (új kulcs soha nem generálódik magától). Az `enforce` parancsok
/// hívják a `save_audit` után; a hiba itt nem rontja el a mentést.
pub fn verify_persisted_audit(
    output_dir: &Path,
    chunks: &[crate::enforcement::AuditChunk],
) -> Result<(), String> {
    let has_sig = signatures_path(output_dir).exists();
    let has_pub = verifying_key_path(output_dir).exists();
    let has_key = signing_key_path(output_dir).exists();
    if !has_sig && !has_pub && !has_key {
        return Ok(()); // unsigned legacy
    }
    if chunks.is_empty() {
        return Ok(());
    }
    if !has_sig || !has_pub {
        return Err("signed audit incomplete: signature/verifying key missing".into());
    }
    let sigs = load_signatures(output_dir)?;
    if sigs.len() > chunks.len() {
        return Err("audit chain truncated below signed length".into());
    }
    let vk = load_verifying_key(output_dir)?;
    let report = verify_audit(&chunks[..sigs.len()], &sigs, &vk);
    if !report.is_ok() {
        return Err(format!(
            "persisted audit signature check failed: {}",
            report.summary()
        ));
    }
    Ok(())
}

pub fn maybe_resign_audit(
    output_dir: &Path,
    chunks: &[crate::enforcement::AuditChunk],
) -> Result<bool, String> {
    maybe_resign_audit_append(output_dir, chunks, chunks.len())
}

/// Resign after appending: `old_len` chunks existed (and were verified
/// at load) before this append. Bootstrap signing is allowed only when
/// the chain itself is new (`old_len == 0`); a missing sidecar over an
/// existing chain fails closed instead of laundering it.
pub fn maybe_resign_audit_append(
    output_dir: &Path,
    chunks: &[crate::enforcement::AuditChunk],
    old_len: usize,
) -> Result<bool, String> {
    if !signing_key_path(output_dir).exists() {
        // Still fail closed if a signed chain was tampered with.
        verify_persisted_audit(output_dir, chunks)?;
        return Ok(false);
    }
    // Never launder: existing signatures must verify over the prefix,
    // and only the unsigned suffix gets new signatures.
    if old_len > 0 {
        verify_persisted_audit(output_dir, &chunks[..old_len.min(chunks.len())])?;
    }
    let existing = if signatures_path(output_dir).exists() {
        load_signatures(output_dir)?
    } else {
        Vec::new()
    };
    let key = load_or_generate_key(output_dir)?;
    let mut sigs = existing;
    sigs.extend(sign_audit(&chunks[sigs.len()..], &key));
    save_signatures(output_dir, &sigs)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enforcement::{ActionEvent, EnforcementEngine};

    fn event(actor: &str, action: &str, scope: &str, ts: u64) -> ActionEvent {
        ActionEvent {
            actor: actor.to_string(),
            action: action.to_string(),
            content: "test".to_string(),
            ts_ms: ts,
            scope: scope.to_string(),
            provenance: "test".to_string(),
        }
    }

    fn engine_with_3_decisions() -> EnforcementEngine {
        let mut eng = EnforcementEngine::new();
        eng.add_commitment("*", "erase", "*", "never erase", None);
        let t = 1_800_000_000_000;
        eng.decide(&event("lea", "append", "prod", t), None);
        eng.decide(&event("lea", "erase", "prod", t + 1), None);
        eng.decide(
            &event("guardian", "erase", "prod", t + 2),
            Some("documented override"),
        );
        eng
    }

    #[test]
    fn sign_verify_roundtrip_ok() {
        let dir = tempfile::tempdir().unwrap();
        let key = load_or_generate_key(dir.path()).unwrap();
        let eng = engine_with_3_decisions();
        assert!(eng.chain_valid());
        let sigs = sign_audit(eng.audit(), &key);
        assert_eq!(sigs.len(), 3);
        save_signatures(dir.path(), &sigs).unwrap();
        let loaded = load_signatures(dir.path()).unwrap();
        assert_eq!(loaded, sigs);
        let vk = load_verifying_key(dir.path()).unwrap();
        assert_eq!(vk, key.verifying_key());
        let report = verify_audit(eng.audit(), &loaded, &vk);
        assert!(report.is_ok(), "{}", report.summary());
        assert_eq!(report.chunks, 3);
        // A kulcs újratöltése ugyanazt a nyilvános kulcsot adja.
        let key2 = load_or_generate_key(dir.path()).unwrap();
        assert_eq!(key2.verifying_key(), key.verifying_key());
    }

    #[test]
    fn resign_does_not_launder_forged_chain() {
        let dir = tempfile::tempdir().unwrap();
        let key = load_or_generate_key(dir.path()).unwrap();
        let eng = engine_with_3_decisions();
        save_signatures(dir.path(), &sign_audit(eng.audit(), &key)).unwrap();
        // Forged self-consistent chain, old signatures untouched.
        let mut forged = EnforcementEngine::new();
        forged.decide(&event("mallory", "erase", "prod", 9), Some("forged"));
        assert!(maybe_resign_audit(dir.path(), forged.audit()).is_err());
        assert!(verify_persisted_audit(dir.path(), forged.audit()).is_err());
        // Legit append still resigns suffix only.
        let mut eng2 = engine_with_3_decisions();
        eng2.decide(&event("mate", "store", "s", 10), None);
        assert!(maybe_resign_audit(dir.path(), eng2.audit()).unwrap());
        assert!(verify_persisted_audit(dir.path(), eng2.audit()).is_ok());
    }

    #[test]
    fn tampered_record_fails_chain_and_signature() {
        let dir = tempfile::tempdir().unwrap();
        let key = load_or_generate_key(dir.path()).unwrap();
        let eng = engine_with_3_decisions();
        let sigs = sign_audit(eng.audit(), &key);
        let vk = key.verifying_key();
        // Rekord meghamisítása: az actor átírása.
        let mut chunks = eng.audit().to_vec();
        chunks[1].actor = "mallory".to_string();
        let report = verify_audit(&chunks, &sigs, &vk);
        assert!(!report.is_ok());
        assert!(!report.chain_ok, "hash chain must break on tamper");
        assert!(report.bad_signature_indexes.contains(&1));
    }

    #[test]
    fn tampered_signature_fails_only_that_index() {
        let dir = tempfile::tempdir().unwrap();
        let key = load_or_generate_key(dir.path()).unwrap();
        let eng = engine_with_3_decisions();
        let mut sigs = sign_audit(eng.audit(), &key);
        sigs[0][0] ^= 0xFF;
        let report = verify_audit(eng.audit(), &sigs, &key.verifying_key());
        assert!(!report.is_ok());
        assert!(report.chain_ok, "chain itself is intact");
        assert_eq!(report.bad_signature_indexes, vec![0]);
    }

    #[test]
    fn wrong_key_fails_all_signatures() {
        let dir = tempfile::tempdir().unwrap();
        let key = load_or_generate_key(dir.path()).unwrap();
        let eng = engine_with_3_decisions();
        let sigs = sign_audit(eng.audit(), &key);
        let other = SigningKey::from_bytes(&random_seed().unwrap());
        let report = verify_audit(eng.audit(), &sigs, &other.verifying_key());
        assert!(!report.is_ok());
        assert_eq!(report.bad_signature_indexes, vec![0, 1, 2]);
    }

    #[test]
    fn missing_signature_file_is_unsigned_not_ok() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_signatures(dir.path()).is_err());
        // maybe_resign kulcs nélkül: nem csinál semmit, nem hibázik.
        let eng = engine_with_3_decisions();
        assert!(!maybe_resign_audit(dir.path(), eng.audit()).unwrap());
        // Kulcs után sem mos: hiányzó sidecar = fail-closed, bootstrap
        // csak explicit genome sign úton.
        let key = load_or_generate_key(dir.path()).unwrap();
        assert!(maybe_resign_audit(dir.path(), eng.audit()).is_err());
        save_signatures(dir.path(), &sign_audit(eng.audit(), &key)).unwrap();
        let vk = load_verifying_key(dir.path()).unwrap();
        let sigs = load_signatures(dir.path()).unwrap();
        assert!(verify_audit(eng.audit(), &sigs, &vk).is_ok());
    }

    #[test]
    fn corrupt_key_file_is_an_error_not_a_new_key() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(SIGNING_KEY_FILE), b"too short").unwrap();
        assert!(load_or_generate_key(dir.path()).is_err());
    }
}
