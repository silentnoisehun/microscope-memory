//! Atomikus fájlcsere egyedi ideiglenes névvel.
//!
//! A közös `"<fájl>.tmp"` név párhuzamos folyamatoknál hibaforrás: az
//! egyik folyamat rename-je elviheti a másik tmp-jét (rename ENOENT,
//! 2026-12-16 14:19, wave_store), az írások pedig össze is
//! keveredhetnek, így a végső fájl nem feltétlenül egy mentés teljes
//! állapota. Itt minden mentés saját tmp-nevet kap (pid + atomi
//! sorszám), ezért az utolsó rename nyer, és a kapszula mindig egy
//! mentésé. Ez nem zárja ki, hogy egy régebbi állapot írja felül az
//! újabbat — a sorrend továbbra is a hívók dolga —, csak a
//! fájlszintű keveredést és a tmp-ellopást szünteti meg.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

/// `bytes` írása `path`-ra tmp + rename-nel, egyedi tmp-névvel.
/// Hiba esetén a saját tmp takarítva van.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "state".to_string());
    let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!("{file_name}.tmp.{}-{seq}", std::process::id()));
    let result = fs::write(&tmp, bytes)
        .map_err(|e| format!("write {file_name}: {e}"))
        .and_then(|()| {
            fs::rename(&tmp, path).map_err(|e| format!("rename {file_name}: {e}"))
        });
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_writes_do_not_steal_each_others_tmp() {
        let dir = std::env::temp_dir().join(format!(
            "microscope-atomic-write-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.bin");

        // 8 szál × 20 írás ugyanarra a célra, eltérő tartalommal:
        // minden írásnak sikerülnie kell, a végső fájl egy írás
        // teljes tartalma, tmp-szemét nem maradhat.
        let mut handles = Vec::new();
        for t in 0..8u8 {
            let path = path.clone();
            handles.push(std::thread::spawn(move || {
                for _ in 0..20 {
                    write_atomic(&path, &vec![t; 4096]).unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        let data = fs::read(&path).unwrap();
        assert_eq!(data.len(), 4096);
        assert!(data.iter().all(|&b| b == data[0]), "kevert tartalom");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "tmp-maradvány: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
