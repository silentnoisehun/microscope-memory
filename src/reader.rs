//! MicroscopeReader — high-performance memory-mapped reader for the binary index.

use crate::parallel::*;
use colored::Colorize;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::types::{AppendEntry, BlockHeader, MemoryQueryOptions, ProjectId};
use crate::{
    auto_depth, layer_to_id, safe_truncate, BLOCK_DATA_SIZE, DEPTH_ENTRY_SIZE, HEADER_SIZE,
    LAYER_NAMES, LEGACY_HEADER_SIZE, META_HEADER_SIZE,
};

#[cfg(windows)]
use windows_sys::Win32::System::Memory::{
    VirtualQuery, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS,
};

/// Allocation-free, case-insensitive substring test.
///
/// `needle` MUST already be lowercased (via `str::to_lowercase`).
///
/// **Measured, and rejected for the text-search hot path** — see
/// `tests/contains_ci.rs::ab_contains_ci_vs_tolowercase`. On a 23,000-block
/// corpus this costs ~4.9 µs per block against ~0.9 µs for the idiomatic
/// `hay.to_lowercase().contains(q)`. The standard search is a SIMD two-way
/// scan and beats a hand-rolled byte loop by roughly 5×, so the per-block
/// temporary it saves costs far more than the temporary itself. The text
/// search therefore still uses `to_lowercase()` + `contains()`; this function
/// is kept as a tested utility for callers that genuinely cannot allocate
/// (a `no_std` target, or a caller already holding a lowercased needle that
/// must avoid a second temporary).
///
/// Correctness is that of `haystack.to_lowercase().contains(needle)`, checked
/// exhaustively over every substring of a Hungarian fixture by the test suite.
#[inline]
pub fn contains_ci(needle: &str, haystack: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    // ASCII fast path. Valid UTF-8 never carries an ASCII byte inside a
    // multi-byte sequence (continuation bytes are 0x80..=0xBF), so an ASCII
    // byte match can only ever begin on a char boundary. That makes a plain
    // byte-wise comparison exact — no decoding, no allocation.
    if needle.is_ascii() {
        let n = needle.as_bytes();
        let h = haystack.as_bytes();
        if n.len() > h.len() {
            return false;
        }
        let first = n[0];
        let first_upper = first.to_ascii_uppercase();
        let mut i = 0usize;
        while i + n.len() <= h.len() {
            let b = h[i];
            if (b == first || b == first_upper)
                && h[i..i + n.len()]
                    .iter()
                    .zip(n)
                    .all(|(&hb, &nb)| hb.to_ascii_lowercase() == nb)
            {
                return true;
            }
            i += 1;
        }
        return false;
    }

    // Non-ASCII needle: char-wise, still allocation-free.
    let bytes = haystack.as_bytes();
    let mut start = 0usize;
    while start < bytes.len() {
        if haystack.is_char_boundary(start) && ci_matches_at(needle, haystack, start) {
            return true;
        }
        start += 1;
    }
    false
}

/// (byte length, modified time) of the append log, used by the reader's cache
/// validation. `None` when the file does not exist or cannot be stat'd.
fn append_stamp(path: &Path) -> Option<(u64, std::time::SystemTime)> {
    let md = fs::metadata(path).ok()?;
    Some((md.len(), md.modified().ok()?))
}

/// Does `needle` match `haystack` starting exactly at byte offset `start`?
/// Both sides are compared with `char::to_lowercase()` semantics.
#[inline]
fn ci_matches_at(needle: &str, haystack: &str, start: usize) -> bool {
    let mut ni = needle.chars();
    let mut hi = haystack[start..].chars();
    loop {
        match (ni.next(), hi.next()) {
            (None, _) => return true,
            (Some(nc), Some(hc)) => {
                if nc == hc {
                    continue;
                }
                // `ToLowercase` is an iterator; `.eq()` compares them element-wise
                // without allocating a String.
                if !nc.to_lowercase().eq(hc.to_lowercase()) {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

pub fn layer_color(id: u8) -> &'static str {
    match id {
        0 => "white",
        1 => "blue",
        2 => "cyan",
        3 => "green",
        4 => "red",
        5 => "yellow",
        6 => "magenta",
        7 => "orange",
        8 => "lime",
        9 => "purple",
        _ => "white",
    }
}

#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

#[inline(always)]
fn l2_dist_sq_simd(h: &BlockHeader, x: f32, y: f32, z: f32, qz: f32, zw: f32) -> f32 {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        let h_vals = _mm_loadu_ps(h as *const BlockHeader as *const f32);
        let q_vals = _mm_set_ps(qz, z, y, x);
        let diff = _mm_sub_ps(h_vals, q_vals);
        let weights = _mm_set_ps(zw, 1.0, 1.0, 1.0);
        let weighted_diff = _mm_mul_ps(diff, weights);
        let sq = _mm_mul_ps(weighted_diff, weighted_diff);
        let res = _mm_hadd_ps(sq, sq);
        let res2 = _mm_hadd_ps(res, res);
        let mut dist = 0.0f32;
        _mm_store_ss(&mut dist, res2);
        dist
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let dx = h.x - x;
        let dy = h.y - y;
        let dz = h.z - z;
        let dw = (h.zoom - qz) * zw;
        dx * dx + dy * dy + dz * dz + dw * dw
    }
}

/// Backing store for block data — either memory-mapped or decompressed in-memory.
pub enum DataStore {
    /// Normal mmap path (uncompressed data.bin)
    Mmap(memmap2::Mmap),
    /// Decompressed data held in memory (from data.bin.zst)
    #[cfg(feature = "compression")]
    InMemory(Vec<u8>),
}

impl std::ops::Deref for DataStore {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            DataStore::Mmap(m) => m,
            #[cfg(feature = "compression")]
            DataStore::InMemory(v) => v,
        }
    }
}

/// High-performance memory-mapped reader for the Microscope index.
pub struct MicroscopeReader {
    pub headers: memmap2::Mmap,
    pub data: DataStore,
    pub block_count: usize,
    pub header_stride: usize,
    pub depth_ranges: [(u32, u32); 9],
    pub text_index: Option<crate::text_index::TextIndex>,
    /// Hot append log, loaded at open. Cached because the combined ranked
    /// search reads it on every query and it only changes on append.
    ///
    /// `append_log_stamp` is the (len, mtime) of the file the cache was built
    /// from. The ranked search re-validates it against the file before use:
    /// one `metadata()` call (~1 µs) instead of a full re-read (~230 µs), so a
    /// reader held across stores still sees new appends. See
    /// `find_text_all_ranked`.
    pub append_log: Vec<AppendEntry>,
    append_log_stamp: Option<(u64, std::time::SystemTime)>,
}

impl MicroscopeReader {
    pub fn open(config: &Config) -> Result<Self, String> {
        Self::open_from_path(&config.paths.output_dir)
    }

    pub(crate) fn open_from_path(output_dir: &str) -> Result<Self, String> {
        let output_dir = Path::new(output_dir);
        let meta_path = output_dir.join("meta.bin");
        let hdr_path = output_dir.join("microscope.bin");
        let dat_path = output_dir.join("data.bin");

        let meta = fs::read(&meta_path)
            .map_err(|e| format!("open meta.bin — run 'build' first: {}", e))?;
        // A truncated meta.bin cannot be parsed at all, and the depth table
        // needs its nine entries plus the Merkle root and the layers hash.
        // 12 + 9*8 + 64 = 148 is the shortest file that carries a full table
        // (the 12-byte header variant); the canonical 16-byte header needs
        // 152. Anything shorter is refused here rather than read past the
        // end of the buffer.
        if meta.len() < 12 {
            return Err("meta.bin too small".to_string());
        }
        let magic = &meta[0..4];
        let header_stride = if magic == b"MSC4" {
            HEADER_SIZE
        } else {
            LEGACY_HEADER_SIZE
        };
        if magic != b"MSCM" && magic != b"MSC2" && magic != b"MSC3" && magic != b"MSC4" {
            return Err("invalid magic: expected MSCM, MSC2, MSC3 or MSC4".to_string());
        }
        let block_count = u32::from_le_bytes(
            meta[8..12]
                .try_into()
                .map_err(|_| "meta.bin: bad block_count bytes")?,
        ) as usize;
        let mut depth_ranges = [(0u32, 0u32); 9];
        for (d, range) in depth_ranges.iter_mut().enumerate() {
            let off = META_HEADER_SIZE + d * DEPTH_ENTRY_SIZE;
            if off + 8 > meta.len() {
                return Err(format!("meta.bin truncated at depth {}", d));
            }
            let start = u32::from_le_bytes(
                meta[off..off + 4]
                    .try_into()
                    .map_err(|_| "meta.bin: bad depth range bytes")?,
            );
            let count = u32::from_le_bytes(
                meta[off + 4..off + 8]
                    .try_into()
                    .map_err(|_| "meta.bin: bad depth range bytes")?,
            );
            // A depth entry that points outside the index is corruption, not
            // a range. `look()` sizes its result vector from `count`, so a
            // bogus count is not merely wrong output: it is a request for
            // gigabytes of memory that aborts the process instead of
            // returning an error. A meta.bin written with a 12-byte header
            // lands here exactly: the reader reads four bytes into the
            // depth table, and the last entry picks up the Merkle root --
            // 3,595,294,311 blocks, 57 GB.
            let end = (start as u64) + (count as u64);
            if end > block_count as u64 {
                return Err(format!(
                    "meta.bin depth {} claims blocks {}..{} but the index only has {} \
                     blocks — the index metadata is corrupt, rebuild it",
                    d, start, end, block_count
                ));
            }
            *range = (start, count);
        }

        let hdr_file =
            fs::File::open(&hdr_path).map_err(|e| format!("open microscope.bin: {}", e))?;
        // Safety: microscope.bin is read-only and will remain valid for the lifetime of MicroscopeReader
        let headers =
            unsafe { memmap2::Mmap::map(&hdr_file).map_err(|e| format!("mmap headers: {}", e))? };

        // meta.bin states how many headers there should be; the mapping is how
        // many there actually are. Nothing else connects the two, and the
        // precondition on `header_unchecked` is only checked against the claimed
        // count, so a header file truncated after the build would be read past
        // the end of the mapping. Refuse here, where the error can name the
        // cause, rather than there, where it is undefined behaviour.
        let needed = block_count.checked_mul(header_stride).ok_or_else(|| {
            format!(
                "meta.bin claims {} blocks, which overflows the {} byte header",
                block_count, header_stride
            )
        })?;
        if headers.len() < needed {
            return Err(format!(
                "microscope.bin is {} bytes but meta.bin claims {} blocks of {} \
                 bytes each, which needs {}",
                headers.len(),
                block_count,
                header_stride,
                needed
            ));
        }

        // Red Audit: Stability check for headers mmap
        #[cfg(windows)]
        if let Err(e) = Self::verify_mmap_protection(headers.as_ptr(), headers.len()) {
            return Err(format!("Stability check failed (headers): {}", e));
        }

        #[cfg(feature = "compression")]
        let data = {
            let zst_path = output_dir.join("data.bin.zst");
            if zst_path.exists()
                && (!dat_path.exists()
                    || fs::metadata(&zst_path)
                        .and_then(|zm| {
                            fs::metadata(&dat_path).map(|dm| {
                                zm.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH)
                                    > dm.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH)
                            })
                        })
                        .unwrap_or(false))
            {
                let compressed =
                    fs::read(&zst_path).map_err(|e| format!("read data.bin.zst: {}", e))?;
                let decompressed = zstd::decode_all(std::io::Cursor::new(&compressed))
                    .map_err(|e| format!("zstd decompress: {}", e))?;
                DataStore::InMemory(decompressed)
            } else {
                let dat_file =
                    fs::File::open(&dat_path).map_err(|e| format!("open data.bin: {}", e))?;
                // Safety: data.bin is read-only and will remain valid for the lifetime of MicroscopeReader
                DataStore::Mmap(unsafe {
                    memmap2::Mmap::map(&dat_file).map_err(|e| format!("mmap data.bin: {}", e))?
                })
            }
        };

        #[cfg(not(feature = "compression"))]
        let data = {
            let dat_file =
                fs::File::open(&dat_path).map_err(|e| format!("open data.bin: {}", e))?;
            // Safety: data.bin is read-only and will remain valid for the lifetime of MicroscopeReader
            DataStore::Mmap(unsafe {
                memmap2::Mmap::map(&dat_file).map_err(|e| format!("mmap data.bin: {}", e))?
            })
        };

        let text_index = crate::text_index::TextIndex::open(&output_dir.join("text_index.bin"));

        // The hot append log, read once here instead of once per query.
        // `find_text_all_ranked` used to `fs::read` this file on every call,
        // which made the combined search pay a full file read (and parse) per
        // query even though it changes only when a block is appended.
        let append_path = output_dir.join("append.bin");
        let append_log = read_append_log(&append_path);
        let append_log_stamp = append_stamp(&append_path);

        Ok(MicroscopeReader {
            headers,
            data,
            block_count,
            header_stride,
            depth_ranges,
            text_index,
            append_log,
            append_log_stamp,
        })
    }

    /// Verifies that the mmap'ed memory is indeed readable and not guarded.
    #[cfg(windows)]
    fn verify_mmap_protection(ptr: *const u8, _len: usize) -> Result<(), String> {
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let mut _return_len: usize = 0;

        let res = unsafe {
            VirtualQuery(
                ptr as *const _,
                &mut info as *mut _ as *mut _,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if res == 0 {
            return Err("VirtualQuery failed".to_string());
        }

        if info.Protect == PAGE_NOACCESS || (info.Protect & PAGE_GUARD) != 0 {
            return Err("Memory protection violation: Page is NOACCESS or GUARD".to_string());
        }

        Ok(())
    }

    #[inline(always)]
    pub fn header(&self, i: usize) -> BlockHeader {
        assert!(
            i < self.block_count,
            "block header index {i} out of bounds (block_count={})",
            self.block_count
        );
        unsafe { self.header_unchecked(i) }
    }

    /// Read the header for block `i` without a bounds check.
    ///
    /// # Safety
    /// `i` must be strictly less than `self.block_count`. Violating this reads
    /// outside the mmap region, which is undefined behavior.
    #[inline(always)]
    pub unsafe fn header_unchecked(&self, i: usize) -> BlockHeader {
        let off = i * self.header_stride;
        let ptr = unsafe { self.headers.as_ptr().add(off) };
        if self.header_stride == HEADER_SIZE {
            unsafe { std::ptr::read_unaligned(ptr as *const BlockHeader) }
        } else {
            // Legacy MSC3 header: 32 bytes, no project/importance/flags fields.
            let mut bytes = [0u8; LEGACY_HEADER_SIZE];
            unsafe {
                std::ptr::copy_nonoverlapping(ptr, bytes.as_mut_ptr(), LEGACY_HEADER_SIZE);
            }
            let x = f32::from_le_bytes(bytes[0..4].try_into().unwrap());
            let y = f32::from_le_bytes(bytes[4..8].try_into().unwrap());
            let z = f32::from_le_bytes(bytes[8..12].try_into().unwrap());
            let zoom = f32::from_le_bytes(bytes[12..16].try_into().unwrap());
            let depth = bytes[16];
            let layer_id = bytes[17];
            let data_offset = u32::from_le_bytes(bytes[18..22].try_into().unwrap());
            let data_len = u16::from_le_bytes(bytes[22..24].try_into().unwrap());
            let parent_idx = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
            let child_count = u16::from_le_bytes(bytes[28..30].try_into().unwrap());
            let crc16 = [bytes[30], bytes[31]];
            BlockHeader {
                x,
                y,
                z,
                zoom,
                depth,
                layer_id,
                data_offset,
                data_len,
                parent_idx,
                child_count,
                crc16,
                project_id: ProjectId::GLOBAL,
                importance: 0,
                flags: 0,
            }
        }
    }

    #[inline(always)]
    pub fn text(&self, i: usize) -> &str {
        let h = self.header(i);
        let start = h.data_offset as usize;
        let end = start + h.data_len as usize;

        // Red Audit: Basic bounds and null-check sanitization
        if end > self.data.len() || start >= end {
            return "[out of bounds]";
        }

        let raw = &self.data[start..end];

        // Anti-Analysis: Ensure no suspicious control characters
        std::str::from_utf8(raw).unwrap_or("<bin>")
    }

    /// The MICROSCOPE: exact depth + spatial L2 search.
    pub fn look(
        &self,
        config: &Config,
        x: f32,
        y: f32,
        z: f32,
        zoom: u8,
        k: usize,
    ) -> Vec<(f32, usize, bool)> {
        let (start, count) = self.depth_ranges[zoom as usize];
        let (start, count) = (start as usize, count as usize);

        let mut results: Vec<(f32, usize, bool)> = Vec::with_capacity(count + 10);
        if count > 0 {
            for i in start..(start + count) {
                let h = self.header(i);
                // Reverie-kizárás bit alapján is: álom-blokk soha nem
                // lehet térbeli találat.
                if h.is_reverie() {
                    continue;
                }
                let dx = h.x - x;
                let dy = h.y - y;
                let dz = h.z - z;
                results.push((dx * dx + dy * dy + dz * dz, i, true));
            }
        }

        let append_path = Path::new(&config.paths.output_dir).join("append.bin");
        let appended = read_append_log(&append_path);
        for (ai, entry) in appended.iter().enumerate() {
            if entry.depth != zoom {
                continue;
            }
            if crate::reverie::is_reverie_entry(entry) {
                continue;
            }
            let dx = entry.x - x;
            let dy = entry.y - y;
            let dz = entry.z - z;
            results.push((dx * dx + dy * dy + dz * dz, ai + 1_000_000, false));
        }

        let k = k.min(results.len());
        if k == 0 {
            return vec![];
        }
        results.select_nth_unstable_by(k - 1, |a, b| a.0.total_cmp(&b.0));
        results.truncate(k);
        results.sort_by(|a, b| a.0.total_cmp(&b.0));
        results
    }

    /// 4D soft zoom search with SIMD.
    #[allow(clippy::too_many_arguments)]
    pub fn look_soft(
        &self,
        config: &Config,
        x: f32,
        y: f32,
        z: f32,
        zoom: u8,
        k: usize,
        zw: f32,
    ) -> Vec<(f32, usize, bool)> {
        let qz = zoom as f32 / 8.0;
        let mut results: Vec<(f32, usize, bool)> = (0..self.block_count)
            .into_par_iter()
            .filter_map(|i| {
                let h = unsafe { self.header_unchecked(i) };
                if h.is_reverie() {
                    return None;
                }
                Some((l2_dist_sq_simd(&h, x, y, z, qz, zw), i, true))
            })
            .collect();

        let append_path = Path::new(&config.paths.output_dir).join("append.bin");
        let appended = read_append_log(&append_path);
        for (ai, entry) in appended.iter().enumerate() {
            if crate::reverie::is_reverie_entry(entry) {
                continue;
            }
            let dx = entry.x - x;
            let dy = entry.y - y;
            let dz = entry.z - z;
            let entry_zoom = entry.depth as f32 / 8.0;
            let dw = (entry_zoom - qz) * zw;
            results.push((dx * dx + dy * dy + dz * dz + dw * dw, ai + 1_000_000, false));
        }

        let k = k.min(results.len());
        if k == 0 {
            return vec![];
        }
        results.select_nth_unstable_by(k - 1, |a, b| a.0.total_cmp(&b.0));
        results.truncate(k);
        results.sort_by(|a, b| a.0.total_cmp(&b.0));
        results
    }

    /// Radial search: find all blocks within `radius` of (x, y, z) at a specific depth.
    /// Returns a ResultSet with the closest match as primary and neighbors distance-weighted.
    #[allow(clippy::too_many_arguments)]
    pub fn radial_search(
        &self,
        config: &Config,
        x: f32,
        y: f32,
        z: f32,
        depth: u8,
        radius: f32,
        k: usize,
    ) -> ResultSet {
        let radius_sq = radius * radius;
        let (start, count) = self.depth_ranges[depth as usize];
        let (start, count) = (start as usize, count as usize);

        // SIMD-accelerated radial scan within depth band
        let mut candidates: Vec<(f32, usize, bool)> = if count > 0 {
            (start..(start + count))
                .into_par_iter()
                .filter_map(|i| {
                    // Reverie-kizárás: álom-blokk soha nem lehet radial találat.
                    // Bit az elsődleges (jelöletlen álom), marker a második vonal.
                    let h = self.header(i);
                    if crate::reverie::is_reverie_block_text(&h, self.text(i)) {
                        return None;
                    }
                    let qz = depth as f32 / 8.0;
                    let dist_sq = l2_dist_sq_simd(&h, x, y, z, qz, 0.0); // no zoom weight for radial
                    if dist_sq <= radius_sq {
                        Some((dist_sq, i, true))
                    } else {
                        None
                    }
                })
                .collect()
        } else {
            Vec::new()
        };

        // Include append log entries at the same depth
        let append_path = Path::new(&config.paths.output_dir).join("append.bin");
        let appended = read_append_log(&append_path);
        for (ai, entry) in appended.iter().enumerate() {
            if entry.depth != depth {
                continue;
            }
            // Reverie-kizárás az append-log ágban is (bit + marker).
            if crate::reverie::is_reverie_entry(entry) {
                continue;
            }
            let dx = entry.x - x;
            let dy = entry.y - y;
            let dz = entry.z - z;
            let dist_sq = dx * dx + dy * dy + dz * dz;
            if dist_sq <= radius_sq {
                candidates.push((dist_sq, ai + 1_000_000, false));
            }
        }

        candidates.sort_by(|a, b| a.0.total_cmp(&b.0));

        // Build ResultSet
        let primary = candidates
            .first()
            .map(|&(dist, idx, is_main)| RadialResult {
                block_idx: idx,
                dist_sq: dist,
                weight: 1.0,
                is_main,
            });

        let neighbors: Vec<RadialResult> = candidates
            .iter()
            .skip(1)
            .take(k.saturating_sub(1))
            .map(|&(dist_sq, idx, is_main)| {
                // Weight: inverse distance, normalized so closest neighbor = 1.0
                let weight = if dist_sq > 0.0001 {
                    (radius_sq - dist_sq) / radius_sq
                } else {
                    1.0
                };
                RadialResult {
                    block_idx: idx,
                    dist_sq,
                    weight,
                    is_main,
                }
            })
            .collect();

        let total_within_radius = candidates.len();

        ResultSet {
            primary,
            neighbors,
            center: (x, y, z),
            depth,
            radius,
            total_within_radius,
        }
    }

    /// Blocks to examine for `query_lower`, in ascending index order.
    ///
    /// When the inverted text index is present and was built over the same
    /// block count, only its candidate blocks are scanned; otherwise every
    /// block is.
    ///
    /// The index is a *prefilter*: it returns a superset of the blocks whose
    /// text contains `query_lower`, so the caller still runs the exact
    /// `to_lowercase().contains()` predicate. That keeps the result set
    /// identical to a full scan — this is what makes the shortcut safe rather
    /// than approximate.
    ///
    /// Ascending order is deliberate: `find_text` sorts its hits by depth with
    /// a *stable* sort, so equal-depth ties break on scan order. Scanning the
    /// candidates in ascending index order reproduces the exact ordering the
    /// full scan produced.
    fn candidate_blocks(&self, query_lower: &str) -> Vec<usize> {
        if let Some(idx) = &self.text_index {
            // A stale index (built over a different block count) must not be
            // used, or it would silently drop blocks added since.
            if idx.block_count() == self.block_count {
                if let Some(cands) = idx.candidates_substring(query_lower) {
                    let mut out: Vec<usize> = cands.into_iter().map(|i| i as usize).collect();
                    out.sort_unstable();
                    return out;
                }
            }
        }
        (0..self.block_count).collect()
    }

    /// Candidate blocks for a PARTIAL (token-level) match.
    ///
    /// The phrase index intersects every token, so it returns nothing for a
    /// natural-language question. The lexical index unions the tokens instead,
    /// which is the right prefilter for "contains at least one term" -- but an
    /// unbounded union over a large corpus is unusable (a five-character token
    /// expands to a whole dictionary prefix group). The `min_matches` variant
    /// keeps only blocks that matched at least two distinct terms, which is
    /// both fast and specific.
    ///
    /// Returns `None` when no lexical prefilter is available or the query has
    /// no usable tokens; the caller then falls back to a full scan.
    fn candidate_blocks_partial(&self, query_lower: &str, min_matches: u32) -> Option<Vec<usize>> {
        let idx = self.text_index.as_ref()?;
        if idx.block_count() != self.block_count {
            return None;
        }
        let tokens: Vec<String> = query_lower
            .split_whitespace()
            .filter(|t| t.len() > 1)
            .map(|t| t.to_string())
            .collect();
        if tokens.is_empty() {
            return None;
        }
        let cands = idx.candidates_lexical_min_matches(&tokens, min_matches)?;
        let mut out: Vec<usize> = cands.into_iter().map(|i| i as usize).collect();
        out.sort_unstable();
        Some(out)
    }

    /// Text search
    ///
    /// The idiom here is `to_lowercase()` + `contains()` on purpose. The
    /// allocation-free `contains_ci` alternative was implemented and measured
    /// at ~5× slower (see its doc comment and `tests/contains_ci.rs`); the
    /// standard search is SIMD two-way and the per-block temporary is not the
    /// bottleneck it looks like. The win for this function comes from the
    /// inverted index (see `candidate_blocks`), not from the predicate.
    pub fn find_text(&self, query: &str, k: usize) -> Vec<(u8, usize)> {
        let q = query.to_lowercase();
        let candidates = self.candidate_blocks(&q);
        let mut results: Vec<(u8, usize)> = candidates
            .into_par_iter()
            .filter_map(|i| {
                // Reverie (álom) soha nem tény: a find-ág sem adhatja vissza,
                // akkor sem, ha a jelölt blokk valahogy bekerült az indexbe.
                // Bit az elsődleges (jelöletlen álom), marker a második vonal.
                if crate::reverie::is_reverie_block_text(
                    &unsafe { self.header_unchecked(i) },
                    self.text(i),
                ) {
                    return None;
                }
                if self.text(i).to_lowercase().contains(&q) {
                    Some((unsafe { self.header_unchecked(i) }.depth, i))
                } else {
                    None
                }
            })
            .collect();

        results.sort_by_key(|&(d, _)| d);
        results.truncate(k);
        results
    }

    /// Text search ranked by relevance rather than by depth.
    ///
    /// The previous behaviour sorted by `depth` and truncated, so a shallow
    /// noise fragment always outranked the exact fact the user asked for. This
    /// scores each match on (a) how precisely it matches the query, (b) the
    /// block's recorded importance, and (c) specificity (a short block that is
    /// mostly the query is a stronger hit than a long block that merely
    /// contains it), then drops near-tied noise via a relative score floor.
    ///
    /// The candidate filter accepts a block on a FULL phrase hit OR on a
    /// partial term hit. The earlier `contains(&q)`-only filter made the
    /// command useless for the way the agent hooks actually call it: they pass
    /// a whole natural-language prompt, and a block almost never contains that
    /// whole sentence verbatim -- so `find` returned `(none)` for every
    /// real question. A term hit now reaches the scorer, which already knows
    /// how to weigh a partial match (`relevance_score`), and the ranking
    /// keeps the full-phrase hits on top.
    pub fn find_text_ranked(&self, query: &str, k: usize) -> Vec<(u8, usize, f32)> {
        let q = query.to_lowercase();
        let q_terms: Vec<&str> = q.split_whitespace().filter(|t| t.len() > 1).collect();
        // A single-term query has no partial form: "find 42" must stay an
        // exact-literal search, otherwise every block containing "4" matches.
        let allow_partial = q_terms.len() > 1;

        // Two passes. The phrase pass uses the inverted index (exact token
        // intersection). If it yields nothing and the query has several terms,
        // a partial pass runs over the lexical prefilter (blocks matching at
        // least two distinct terms) so a natural-language question still finds
        // the block that carries the answer.
        let mut scored: Vec<(u8, usize, f32)> = self
            .candidate_blocks(&q)
            .into_par_iter()
            .filter_map(|i| {
                let h = unsafe { self.header_unchecked(i) };
                let text = self.text(i);
                // Reverie-kizárás a ranked ágban is (phrase pass, bit + marker).
                if crate::reverie::is_reverie_block_text(&h, text) {
                    return None;
                }
                let low = text.to_lowercase();
                if !low.contains(&q) {
                    return None;
                }
                Some((
                    h.depth,
                    i,
                    relevance_score(&q, &q_terms, &low, h.importance),
                ))
            })
            .collect();

        if scored.is_empty() && allow_partial {
            // The lexical prefilter needs at least two matching terms to be
            // specific; with one term it degenerates to a corpus scan.
            let partial = self
                .candidate_blocks_partial(&q, 2)
                .unwrap_or_else(|| (0..self.block_count).collect());
            scored = partial
                .into_par_iter()
                .filter_map(|i| {
                    let h = unsafe { self.header_unchecked(i) };
                    let text = self.text(i);
                    // Reverie-kizárás a ranked ág partial pass-ében is (bit + marker).
                    if crate::reverie::is_reverie_block_text(&h, text) {
                        return None;
                    }
                    let low = text.to_lowercase();
                    if !low.contains(&q) && !q_terms.iter().any(|t| low.contains(*t)) {
                        return None;
                    }
                    Some((
                        h.depth,
                        i,
                        relevance_score(&q, &q_terms, &low, h.importance),
                    ))
                })
                .collect();
        }

        if scored.is_empty() {
            return Vec::new();
        }
        // Rank by score, then apply the k limit. There is deliberately NO
        // relative score floor here: an earlier version dropped everything
        // below 45% of the best hit, which also removed legitimate partial
        // matches -- the exact situation a relevance ranking is meant to fix.
        // Recall must not shrink; only the order may change.
        scored.sort_by(|a, b| {
            b.2.partial_cmp(&a.2)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        scored.truncate(k);
        scored
    }

    /// Re-read the hot append log from disk.
    ///
    /// The log is cached at open because the ranked search reads it on every
    /// query. Explicit refresh is available for callers that store and search
    /// through the same reader and cannot tolerate the automatic validation
    /// heuristic below (see `find_text_all_ranked`).
    pub fn refresh_append_log(&mut self, config: &Config) {
        let path = Path::new(&config.paths.output_dir).join("append.bin");
        self.append_log = read_append_log(&path);
        self.append_log_stamp = append_stamp(&path);
    }

    /// Cheap staleness check for the cached append log: `metadata()` is one
    /// syscall, a re-read plus parse is ~230 µs. Both the byte length and the
    /// modification time are compared, so a rewritten (not merely extended)
    /// file is caught too.
    fn append_log_is_stale(&self, output_dir: &Path) -> bool {
        let path = output_dir.join("append.bin");
        match (append_stamp(&path), self.append_log_stamp) {
            (Some(now), Some(cached)) => {
                now.0 != cached.0
                    || now
                        .1
                        .duration_since(cached.1)
                        .map(|d| !d.is_zero())
                        .unwrap_or(true)
            }
            // File appeared or vanished since the cache was built.
            (Some(_), None) | (None, Some(_)) => true,
            (None, None) => false,
        }
    }

    /// Ranked text search across the main index and the hot append log.
    ///
    /// The append log is cached on the reader rather than re-read per query.
    /// The cache validates itself against `append.bin`'s (len, mtime) on every
    /// call — one `metadata()` syscall instead of a ~230 µs re-read — so a
    /// reader held across stores still sees entries appended since it was
    /// opened, and the result is always the same as a fresh reader's.
    pub fn find_text_all_ranked(
        &mut self,
        _config: &Config,
        query: &str,
        k: usize,
    ) -> Vec<(u8, usize, bool, f32)> {
        // `config` is part of the public signature (call sites pass the live
        // config); the append path comes from it, so keep the argument even
        // though the cache now owns the read.
        let q = query.to_lowercase();
        let q_terms: Vec<&str> = q.split_whitespace().filter(|t| t.len() > 1).collect();

        // Refresh only when the file moved. A reader opened before the first
        // store pays exactly one extra read for its whole life.
        if self.append_log_is_stale(Path::new(&_config.paths.output_dir)) {
            let path = Path::new(&_config.paths.output_dir).join("append.bin");
            self.append_log = read_append_log(&path);
            self.append_log_stamp = append_stamp(&path);
        }

        let mut main: Vec<(u8, usize, f32)> = self.find_text_ranked(query, k).into_iter().collect();

        for (idx, entry) in self.append_log.iter().enumerate() {
            // Reverie-kizárás az append-log ágban is (bit + marker).
            if crate::reverie::is_reverie_entry(entry) {
                continue;
            }
            let low = entry.text.to_lowercase();
            // Same partial-match rule as `find_text_ranked`: the hot append log
            // must not lose a hit that the main index would have kept.
            let hit =
                low.contains(&q) || (q_terms.len() > 1 && q_terms.iter().any(|t| low.contains(*t)));
            if hit {
                let s = relevance_score(&q, &q_terms, &low, entry.importance);
                main.push((entry.depth, idx + 1_000_000, s));
            }
        }

        if main.is_empty() {
            return Vec::new();
        }
        // Sort only. No relative score floor: dropping low-scoring matches
        // shrinks recall, which is the opposite of what ranking should do.
        main.sort_by(|a, b| {
            b.2.partial_cmp(&a.2)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        main.truncate(k);
        main.into_iter()
            .map(|(d, i, s)| (d, i, i < 1_000_000, s))
            .collect()
    }

    /// Text search across both the immutable main index and the hot append log.
    /// Append entries use virtual indices starting at 1_000_000.
    pub fn find_text_all(&self, config: &Config, query: &str, k: usize) -> Vec<(u8, usize, bool)> {
        let q = query.to_lowercase();
        let mut results: Vec<(u8, usize, bool)> = self
            .find_text(query, k)
            .into_iter()
            .map(|(depth, idx)| (depth, idx, true))
            .collect();

        let append_path = Path::new(&config.paths.output_dir).join("append.bin");
        let appended = read_append_log(&append_path);
        results.extend(appended.iter().enumerate().filter_map(|(idx, entry)| {
            // Reverie-kizárás az append-log ágban is (bit + marker).
            if crate::reverie::is_reverie_entry(entry) {
                return None;
            }
            entry
                .text
                .to_lowercase()
                .contains(&q)
                .then_some((entry.depth, idx + 1_000_000, false))
        }));

        results.sort_by_key(|&(depth, _, is_main)| (depth, is_main));
        results.truncate(k);
        results
    }

    /// Print one result. The full block text is shown: a 256-byte block fits on
    /// one line, and truncating at 70 characters could hide the very fact the
    /// user searched for. `preview_limit` can still cap it for narrow terminals.
    pub fn print_result_with_limit(&self, i: usize, dist: f32, preview_limit: Option<usize>) {
        let h = self.header(i);
        let text = self.text(i);
        let layer = LAYER_NAMES.get(h.layer_id as usize).unwrap_or(&"?");
        let full: String = text.chars().filter(|&c| c != '\n').collect();
        let preview = match preview_limit {
            Some(n) if n > 0 && full.chars().count() > n => {
                format!("{}…", full.chars().take(n).collect::<String>())
            }
            _ => full,
        };
        println!(
            "  {} {} {} {}",
            format!("D{}", h.depth).cyan(),
            format!("L2={:.5}", dist).yellow(),
            format!("[{}/{}]", layer, layer_color(h.layer_id)).green(),
            preview
        );
    }

    pub fn print_result(&self, i: usize, dist: f32) {
        self.print_result_with_limit(i, dist, None)
    }
}

// ─── APPEND LOG ──────────────────────────────────────

#[inline(always)]
fn entry_visible(entry: &AppendEntry, active: ProjectId, include_global: bool) -> bool {
    entry.project_id == active || (include_global && entry.project_id.is_global())
}

impl MicroscopeReader {
    /// Project-scoped variant of `look`.
    #[allow(clippy::too_many_arguments)]
    pub fn look_with_options(
        &self,
        config: &Config,
        x: f32,
        y: f32,
        z: f32,
        zoom: u8,
        k: usize,
        opts: Option<&MemoryQueryOptions>,
    ) -> Vec<(f32, usize, bool)> {
        let opts = opts.cloned().unwrap_or_default();
        let (start, count) = self.depth_ranges[zoom as usize];
        let (start, count) = (start as usize, count as usize);

        let mut results: Vec<(f32, usize, bool)> = Vec::with_capacity(count + 10);
        if count > 0 {
            for i in start..(start + count) {
                let h = self.header(i);
                if h.is_reverie() {
                    continue;
                }
                if !h.is_visible_to(opts.active_project, opts.include_global)
                    || h.importance < opts.min_importance
                {
                    continue;
                }
                let dx = h.x - x;
                let dy = h.y - y;
                let dz = h.z - z;
                results.push((dx * dx + dy * dy + dz * dz, i, true));
            }
        }

        let append_path = Path::new(&config.paths.output_dir).join("append.bin");
        let appended = read_append_log(&append_path);
        for (ai, entry) in appended.iter().enumerate() {
            if entry.depth != zoom {
                continue;
            }
            if crate::reverie::is_reverie_entry(entry) {
                continue;
            }
            if !entry_visible(entry, opts.active_project, opts.include_global)
                || entry.importance < opts.min_importance
            {
                continue;
            }
            let dx = entry.x - x;
            let dy = entry.y - y;
            let dz = entry.z - z;
            results.push((dx * dx + dy * dy + dz * dz, ai + 1_000_000, false));
        }

        let k = k.min(results.len());
        if k == 0 {
            return vec![];
        }
        results.select_nth_unstable_by(k - 1, |a, b| a.0.total_cmp(&b.0));
        results.truncate(k);
        results.sort_by(|a, b| a.0.total_cmp(&b.0));
        results
    }

    /// Project-scoped variant of `look_soft`.
    #[allow(clippy::too_many_arguments)]
    pub fn look_soft_with_options(
        &self,
        config: &Config,
        x: f32,
        y: f32,
        z: f32,
        zoom: u8,
        k: usize,
        zw: f32,
        opts: Option<&MemoryQueryOptions>,
    ) -> Vec<(f32, usize, bool)> {
        let opts = opts.cloned().unwrap_or_default();
        let qz = zoom as f32 / 8.0;
        let mut results: Vec<(f32, usize, bool)> = (0..self.block_count)
            .into_par_iter()
            .filter_map(|i| {
                let h = unsafe { self.header_unchecked(i) };
                if h.is_reverie()
                    || !h.is_visible_to(opts.active_project, opts.include_global)
                    || h.importance < opts.min_importance
                {
                    return None;
                }
                Some((l2_dist_sq_simd(&h, x, y, z, qz, zw), i, true))
            })
            .collect();

        let append_path = Path::new(&config.paths.output_dir).join("append.bin");
        let appended = read_append_log(&append_path);
        for (ai, entry) in appended.iter().enumerate() {
            if crate::reverie::is_reverie_entry(entry) {
                continue;
            }
            if !entry_visible(entry, opts.active_project, opts.include_global)
                || entry.importance < opts.min_importance
            {
                continue;
            }
            let dx = entry.x - x;
            let dy = entry.y - y;
            let dz = entry.z - z;
            let entry_zoom = entry.depth as f32 / 8.0;
            let dw = (entry_zoom - qz) * zw;
            results.push((dx * dx + dy * dy + dz * dz + dw * dw, ai + 1_000_000, false));
        }

        let k = k.min(results.len());
        if k == 0 {
            return vec![];
        }
        results.select_nth_unstable_by(k - 1, |a, b| a.0.total_cmp(&b.0));
        results.truncate(k);
        results.sort_by(|a, b| a.0.total_cmp(&b.0));
        results
    }

    /// Project-scoped variant of `radial_search`.
    #[allow(clippy::too_many_arguments)]
    pub fn radial_search_with_options(
        &self,
        config: &Config,
        x: f32,
        y: f32,
        z: f32,
        depth: u8,
        radius: f32,
        k: usize,
        opts: Option<&MemoryQueryOptions>,
    ) -> ResultSet {
        let opts = opts.cloned().unwrap_or_default();
        let radius_sq = radius * radius;
        let (start, count) = self.depth_ranges[depth as usize];
        let (start, count) = (start as usize, count as usize);

        let mut candidates: Vec<(f32, usize, bool)> = if count > 0 {
            (start..(start + count))
                .into_par_iter()
                .filter_map(|i| {
                    // Reverie-kizárás: álom-blokk soha nem lehet radial találat.
                    // Bit az elsődleges (jelöletlen álom), marker a második vonal.
                    let h = self.header(i);
                    if crate::reverie::is_reverie_block_text(&h, self.text(i)) {
                        return None;
                    }
                    if !h.is_visible_to(opts.active_project, opts.include_global)
                        || h.importance < opts.min_importance
                    {
                        return None;
                    }
                    let qz = depth as f32 / 8.0;
                    let dist_sq = l2_dist_sq_simd(&h, x, y, z, qz, 0.0); // no zoom weight for radial
                    if dist_sq <= radius_sq {
                        Some((dist_sq, i, true))
                    } else {
                        None
                    }
                })
                .collect()
        } else {
            Vec::new()
        };

        let append_path = Path::new(&config.paths.output_dir).join("append.bin");
        let appended = read_append_log(&append_path);
        for (ai, entry) in appended.iter().enumerate() {
            if entry.depth != depth {
                continue;
            }
            if !entry_visible(entry, opts.active_project, opts.include_global)
                || entry.importance < opts.min_importance
            {
                continue;
            }
            // Reverie-kizárás az append-log ágban is (bit + marker).
            if crate::reverie::is_reverie_entry(entry) {
                continue;
            }
            let dx = entry.x - x;
            let dy = entry.y - y;
            let dz = entry.z - z;
            let dist_sq = dx * dx + dy * dy + dz * dz;
            if dist_sq <= radius_sq {
                candidates.push((dist_sq, ai + 1_000_000, false));
            }
        }

        candidates.sort_by(|a, b| a.0.total_cmp(&b.0));

        let primary = candidates
            .first()
            .map(|&(dist, idx, is_main)| RadialResult {
                block_idx: idx,
                dist_sq: dist,
                weight: 1.0,
                is_main,
            });

        let neighbors: Vec<RadialResult> = candidates
            .iter()
            .skip(1)
            .take(k.saturating_sub(1))
            .map(|&(dist_sq, idx, is_main)| {
                let weight = if dist_sq > 0.0001 {
                    (radius_sq - dist_sq) / radius_sq
                } else {
                    1.0
                };
                RadialResult {
                    block_idx: idx,
                    dist_sq,
                    weight,
                    is_main,
                }
            })
            .collect();

        let total_within_radius = candidates.len();

        ResultSet {
            primary,
            neighbors,
            center: (x, y, z),
            depth,
            radius,
            total_within_radius,
        }
    }

    /// Project-scoped variant of `find_text`.
    pub fn find_text_with_options(
        &self,
        query: &str,
        k: usize,
        opts: Option<&MemoryQueryOptions>,
    ) -> Vec<(u8, usize)> {
        let opts = opts.cloned().unwrap_or_default();
        let q = query.to_lowercase();
        let mut results: Vec<(u8, usize)> = (0..self.block_count)
            .into_par_iter()
            .filter_map(|i| {
                let h = unsafe { self.header_unchecked(i) };
                if !h.is_visible_to(opts.active_project, opts.include_global)
                    || h.importance < opts.min_importance
                {
                    return None;
                }
                // Reverie-kizárás a project-scoped find-ágban is (bit + marker).
                if crate::reverie::is_reverie_block_text(&h, self.text(i)) {
                    return None;
                }
                if self.text(i).to_lowercase().contains(&q) {
                    Some((h.depth, i))
                } else {
                    None
                }
            })
            .collect();

        results.sort_by_key(|&(d, _)| d);
        results.truncate(k);
        results
    }

    /// Project-scoped variant of `find_text_all`.
    pub fn find_text_all_with_options(
        &self,
        config: &Config,
        query: &str,
        k: usize,
        opts: Option<&MemoryQueryOptions>,
    ) -> Vec<(u8, usize, bool)> {
        let opts = opts.cloned().unwrap_or_default();
        let q = query.to_lowercase();
        let mut results: Vec<(u8, usize, bool)> = self
            .find_text_with_options(query, k, Some(&opts))
            .into_iter()
            .map(|(depth, idx)| (depth, idx, true))
            .collect();

        let append_path = Path::new(&config.paths.output_dir).join("append.bin");
        let appended = read_append_log(&append_path);
        results.extend(appended.iter().enumerate().filter_map(|(idx, entry)| {
            if !entry_visible(entry, opts.active_project, opts.include_global)
                || entry.importance < opts.min_importance
            {
                return None;
            }
            // Reverie-kizárás az append-log ágban is (bit + marker).
            if crate::reverie::is_reverie_entry(entry) {
                return None;
            }
            entry
                .text
                .to_lowercase()
                .contains(&q)
                .then_some((entry.depth, idx + 1_000_000, false))
        }));

        results.sort_by_key(|&(depth, _, is_main)| (depth, is_main));
        results.truncate(k);
        results
    }
}

#[allow(dead_code)]
pub fn read_append_log(path: &Path) -> Vec<AppendEntry> {
    let data = fs::read(path).unwrap_or_default();
    // The read-only query path retains its legacy best-effort behaviour.
    parse_append_log(&data, false).unwrap_or_default()
}

/// Read the complete log before modifying or consolidating it. Unlike the
/// best-effort query API, an unreadable or incomplete log is never accepted.
pub(crate) fn read_append_log_checked(path: &Path) -> Result<Vec<AppendEntry>, String> {
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("read append log: {e}")),
    };
    parse_append_log(&data, true)
}

fn parse_append_log(data: &[u8], strict: bool) -> Result<Vec<AppendEntry>, String> {
    if data.is_empty() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    let mut pos = 0;
    if strict
        && data.starts_with(b"APv")
        && !data.starts_with(b"APv2")
        && !data.starts_with(b"APv3")
        && !data.starts_with(b"APv4")
    {
        return Err("unknown append log version".into());
    }

    let (is_v2, is_v3, is_v4) = if data.len() >= 4 {
        (
            &data[0..4] == b"APv2",
            &data[0..4] == b"APv3",
            &data[0..4] == b"APv4",
        )
    } else {
        (false, false, false)
    };
    if is_v2 || is_v3 || is_v4 {
        pos = 4;
    }

    // v2: len(4)+lid(1)+imp(1)+depth(1)+coords(12) = 19
    // v3: len(4)+lid(1)+imp(1)+depth(1)+project_id(16)+coords(12) = 35
    // v4: v3 + flags(1) after the coords = 36; flags bit 7 = is_reverie
    //     (provenance bit, see types::FLAG_REVERIE). v2/v3 entries read as
    //     is_reverie=false and rely on the [ÁLOM] marker check instead.
    let header_size = if is_v4 {
        36
    } else if is_v3 {
        35
    } else if is_v2 {
        19
    } else {
        18
    };

    while pos + header_size <= data.len() {
        let len = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let lid = data[pos + 4];
        let imp = data[pos + 5];
        let depth = if is_v2 || is_v3 || is_v4 {
            data[pos + 6]
        } else {
            4u8
        };

        let project_id = if is_v3 || is_v4 {
            let mut pid = [0u8; 16];
            pid.copy_from_slice(&data[pos + 7..pos + 23]);
            ProjectId(pid)
        } else {
            ProjectId::GLOBAL
        };

        let coords_start = if is_v3 || is_v4 {
            pos + 23
        } else if is_v2 {
            pos + 7
        } else {
            pos + 6
        };

        let x = f32::from_le_bytes(data[coords_start..coords_start + 4].try_into().unwrap());
        let y = f32::from_le_bytes(data[coords_start + 4..coords_start + 8].try_into().unwrap());
        let z = f32::from_le_bytes(
            data[coords_start + 8..coords_start + 12]
                .try_into()
                .unwrap(),
        );
        // APv4 flags byte sits right after the coords.
        let is_reverie = is_v4 && data[coords_start + 12] & crate::types::FLAG_REVERIE != 0;
        pos += header_size;
        if len > data.len() - pos {
            if strict {
                return Err(format!("incomplete append record at byte {pos}"));
            }
            return Ok(entries);
        }
        let text = if strict {
            std::str::from_utf8(&data[pos..pos + len])
                .map_err(|e| format!("invalid append text at byte {pos}: {e}"))?
                .to_string()
        } else {
            String::from_utf8_lossy(&data[pos..pos + len]).to_string()
        };
        pos += len;
        entries.push(AppendEntry {
            text,
            layer_id: lid,
            importance: imp,
            depth,
            x,
            y,
            z,
            emotion: [0.0f32; 21],
            project_id,
            is_reverie,
        });
    }
    if strict && pos != data.len() {
        return Err(format!("incomplete append header at byte {pos}"));
    }
    Ok(entries)
}

/// Display a single append-log result entry.
pub fn print_append_result(appended: &[AppendEntry], idx: usize, dist: f32) {
    let ai = idx - 1_000_000;
    if ai < appended.len() {
        let e = &appended[ai];
        let layer = LAYER_NAMES.get(e.layer_id as usize).unwrap_or(&"?");
        println!(
            "  {} {} {} {}",
            format!("D{}", e.depth).cyan(),
            format!("L2={:.5}", dist).yellow(),
            format!("[{}/new]", layer).green(),
            safe_truncate(&e.text, 70)
        );
    }
}

// ─── RADIAL SEARCH TYPES ─────────────────────────────

/// A single result from radial search.
#[derive(Debug, Clone)]
pub struct RadialResult {
    pub block_idx: usize,
    pub dist_sq: f32,
    pub weight: f32, // 1.0 = primary, decays with distance for neighbors
    pub is_main: bool,
}

/// ResultSet from radial search: primary hit + distance-weighted neighbors.
#[derive(Debug)]
pub struct ResultSet {
    pub primary: Option<RadialResult>,
    pub neighbors: Vec<RadialResult>,
    pub center: (f32, f32, f32),
    pub depth: u8,
    pub radius: f32,
    pub total_within_radius: usize,
}

impl ResultSet {
    /// All results (primary + neighbors) as a flat list.
    pub fn all(&self) -> Vec<&RadialResult> {
        let mut v = Vec::with_capacity(1 + self.neighbors.len());
        if let Some(ref p) = self.primary {
            v.push(p);
        }
        v.extend(self.neighbors.iter());
        v
    }

    /// Block indices of all results (for Hebbian co-activation).
    pub fn block_indices(&self) -> Vec<(u32, f32)> {
        self.all()
            .iter()
            .map(|r| (r.block_idx as u32, r.weight))
            .collect()
    }
}

/// Total time we are willing to wait for a live lock before giving up.
const LOCK_ACQUIRE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

pub(crate) struct FileLock {
    path: PathBuf,
    token: String,
}

impl FileLock {
    pub(crate) fn acquire(config: &Config) -> Result<Self, String> {
        Self::acquire_dir(Path::new(&config.paths.output_dir))
    }

    /// Same lock, addressed by output dir directly — for the small
    /// read-modify-write side files (open-loop id allocation, store
    /// counter) that only know the directory, not the full config.
    pub(crate) fn acquire_dir(output_dir: &Path) -> Result<Self, String> {
        Self::acquire_named(output_dir, "microscope.lock")
    }

    /// Same lock mechanism under a caller-chosen file name — for
    /// side files (e.g. the companions ledger) whose writers must
    /// serialise against each other but must not wait behind a
    /// long store/rebuild holding `microscope.lock`.
    pub(crate) fn acquire_named(output_dir: &Path, file_name: &str) -> Result<Self, String> {
        let lock_path = output_dir.join(file_name);
        Self::acquire_inner(&lock_path, LOCK_ACQUIRE_TIMEOUT)
    }

    fn acquire_inner(lock_path: &Path, timeout: std::time::Duration) -> Result<Self, String> {
        let deadline = std::time::Instant::now() + timeout;
        let mut backoff_ms: u64 = 2;
        loop {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(lock_path)
            {
                Ok(mut file) => {
                    let token = lock_token();
                    if let Err(e) = file.write_all(token.as_bytes()).and_then(|()| file.flush()) {
                        // Never leave a partially-owned lock behind.
                        let _ = fs::remove_file(lock_path);
                        return Err(format!("lock acquire: write owner token: {}", e));
                    }
                    return Ok(FileLock {
                        path: lock_path.to_path_buf(),
                        token,
                    });
                }
                // On Windows, create_new on a delete-pending lock file returns PermissionDenied (os error 5).
                Err(e)
                    if e.kind() == io::ErrorKind::AlreadyExists
                        || (cfg!(windows) && e.kind() == io::ErrorKind::PermissionDenied) =>
                {
                    if std::time::Instant::now() >= deadline {
                        let mtime = fs::metadata(lock_path)
                            .and_then(|m| m.modified())
                            .map(|t| format!("{:?}", t))
                            .unwrap_or_else(|_| "unknown".to_string());
                        let content = fs::read_to_string(lock_path)
                            .unwrap_or_else(|_| "<unreadable>".to_string());
                        return Err(format!(
                            "store lock held by {} since {}; remove {} if stale",
                            content,
                            mtime,
                            lock_path.display()
                        ));
                    }
                    let jitter = u64::from(std::process::id() & 1);
                    std::thread::sleep(std::time::Duration::from_millis(backoff_ms + jitter));
                    backoff_ms = (backoff_ms * 2).min(25);
                }
                Err(e) => return Err(format!("lock acquire: {}", e)),
            }
        }
    }
}

/// Ownership token: "<pid>:<unix milliseconds>". pid:unix_ms is unique enough
/// for the lifetime of a lock file; no random suffix is needed.
fn lock_token() -> String {
    let unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{}:{}", std::process::id(), unix_ms)
}

// Never automatically break a lock based on age or PID: a rebuild may run
// for longer than any timeout, and removing a checked path races another
// process acquiring it. After a crash, an operator must verify that every
// writer has stopped before removing the lock file.

impl Drop for FileLock {
    fn drop(&mut self) {
        // Only delete the lock if it still carries OUR token. If another
        // process re-acquired the lock after we released it, removing the file
        // would break their mutual exclusion, so leave it alone.
        match fs::read_to_string(&self.path) {
            Ok(content) if content == self.token => {
                let _ = fs::remove_file(&self.path);
            }
            _ => {}
        }
    }
}

/// Parse a leading `(imp=N)` marker from a layer entry.
///
/// Layer entries carry their importance as a leading `(imp=N)` marker. Legacy
/// entries without the marker default to importance 5. Returns the entry text
/// without the marker and the parsed importance.
pub fn parse_imp_marker(entry: &str) -> (&str, u8) {
    let text = entry.trim_start();
    if let Some(rest) = text.strip_prefix("(imp=") {
        if let Some(end) = rest.find(')') {
            if let Ok(imp) = rest[..end].parse::<u8>() {
                return (rest[end + 1..].trim_start(), imp);
            }
        }
    }
    (entry, 5)
}

fn persist_to_layer_file(
    config: &Config,
    text: &str,
    layer: &str,
    importance: u8,
) -> Result<(), String> {
    // A réteg-tükör olvasás-módosítás-írás: zár nélkül két párhuzamos
    // store (fő agent + cron), vagy egy store és a rebuild tükrözése
    // (ami zár alatt fut) egymás bejegyzését írhatja felül — a rebuild
    // utána az append logot is törli, így a veszteség végleges lehet.
    // A hívó a store-zárat az embedding előtt már elengedte, ezért itt
    // újra kell fogni, csak erre a rövid szakaszra. Ha a zár foglalt
    // (pl. hosszú rebuild), a hiba a hívónál WARN: a bejegyzés az
    // append logban marad, és a következő rebuild tükrözi.
    let _lock = FileLock::acquire(config)?;
    let layers_dir = Path::new(&config.paths.layers_dir);
    let file_path = layers_dir.join(format!("{}.txt", layer));
    let mut content = String::new();
    if file_path.exists() {
        content = fs::read_to_string(&file_path).map_err(|e| format!("read layer file: {}", e))?;
    }
    let stamped: String;
    let entry_text: &str = if layer == "session" {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let datetime = chrono_stamp(ts);
        // Canonicalise the text so that trailing whitespace and internal
        // double-newlines (the layer-file entry separator) cannot corrupt
        // the mirror or cause a rebuild mismatch later.
        stamped = format!(
            "(imp={}) [{}] {}",
            importance,
            datetime,
            crate::build::canonicalize_entry_text(text)
        );
        &stamped
    } else {
        stamped = format!(
            "(imp={}) {}",
            importance,
            crate::build::canonicalize_entry_text(text)
        );
        &stamped
    };
    let mut entries: Vec<&str> = content
        .split("\n\n")
        .filter(|s| !s.trim().is_empty())
        .collect();
    entries.push(entry_text);
    let retention = config.index.layer_retention_entries;
    if retention > 0 && entries.len() > retention {
        let start = entries.len() - retention;
        entries.drain(..start);
    }
    let result = entries.join("\n\n");
    crate::atomic_write::write_atomic(&file_path, result.as_bytes())
        .map_err(|e| format!("write layer file: {}", e))?;
    Ok(())
}

fn chrono_stamp(epoch_secs: u64) -> String {
    let total_days = epoch_secs / 86400;
    let mut y = 1970u64;
    let mut remaining = total_days;
    loop {
        let diy = if is_leap(y) { 366 } else { 365 };
        if remaining < diy {
            break;
        }
        remaining -= diy;
        y += 1;
    }
    let leap = is_leap(y);
    let mdays = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut mo = 1u64;
    for &md in &mdays {
        if remaining < md as u64 {
            break;
        }
        remaining -= md as u64;
        mo += 1;
    }
    let day = remaining + 1;
    let secs_in_day = epoch_secs % 86400;
    let h = secs_in_day / 3600;
    let m = (secs_in_day % 3600) / 60;
    format!("{:04}-{:02}-{:02} {:02}:{:02}", y, mo, day, h, m)
}

fn is_leap(y: u64) -> bool {
    (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppendFormat {
    V2,
    V3,
    V4,
}

fn detect_append_format(path: &Path, project_id: ProjectId) -> Result<AppendFormat, String> {
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(AppendFormat::V3),
        Err(e) => return Err(format!("read append format: {e}")),
    };
    if data.is_empty() || data.starts_with(b"APv3") {
        Ok(AppendFormat::V3)
    } else if data.starts_with(b"APv4") {
        Ok(AppendFormat::V4)
    } else if data.starts_with(b"APv2") {
        if !project_id.is_global() {
            return Err(
                "cannot append project-scoped memory to a legacy APv2 log; consolidate it first"
                    .into(),
            );
        }
        Ok(AppendFormat::V2)
    } else {
        Err("cannot append to a legacy or unknown append log format; consolidate it first".into())
    }
}

/// Write the given entries as a fresh APv4 append log (atomic temp +
/// rename), stamping the reverie provenance bit on every entry that is
/// already reverie (by bit or by marker). Returns the stamped count.
pub(crate) fn write_append_log_v4(path: &Path, entries: &[AppendEntry]) -> Result<usize, String> {
    let mut buf: Vec<u8> = Vec::new();
    buf.extend_from_slice(b"APv4");
    let mut stamped = 0usize;
    for entry in entries {
        let is_reverie = crate::reverie::is_reverie_entry(entry);
        if is_reverie {
            stamped += 1;
        }
        let text_bytes = entry.text.as_bytes();
        buf.extend_from_slice(&(text_bytes.len() as u32).to_le_bytes());
        buf.push(entry.layer_id);
        buf.push(entry.importance);
        buf.push(entry.depth);
        buf.extend_from_slice(&entry.project_id.0);
        buf.extend_from_slice(&entry.x.to_le_bytes());
        buf.extend_from_slice(&entry.y.to_le_bytes());
        buf.extend_from_slice(&entry.z.to_le_bytes());
        buf.push(if is_reverie {
            crate::types::FLAG_REVERIE
        } else {
            0
        });
        buf.extend_from_slice(text_bytes);
    }
    let tmp = path.with_extension("bin.tmp");
    fs::write(&tmp, &buf).map_err(|e| format!("write migrated append log: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("rename migrated append log: {e}"))?;
    Ok(stamped)
}

/// Rewrite the whole append log in APv4, stamping the reverie provenance bit
/// on every entry that is already reverie (by bit or by marker). Used when
/// the first explicit reverie store lands in a V3 log, and by the
/// `migrate-reverie` migration. The caller holds the file lock; the rewrite
/// is atomic (temp file + rename) so a crash cannot leave a half-migrated log.
fn rewrite_append_log_v4(path: &Path) -> Result<usize, String> {
    let entries = read_append_log_checked(path)?;
    write_append_log_v4(path, &entries)
}

#[allow(clippy::too_many_arguments)]
fn write_append_entry(
    f: &mut fs::File,
    lid: u8,
    importance: u8,
    depth: u8,
    project_id: ProjectId,
    x: f32,
    y: f32,
    z: f32,
    text_bytes: &[u8],
    format: AppendFormat,
    is_reverie: bool,
) -> Result<(), String> {
    let write = |f: &mut fs::File, data: &[u8]| -> Result<(), String> {
        f.write_all(data)
            .map_err(|e| format!("write append log: {}", e))
    };
    write(f, &(text_bytes.len() as u32).to_le_bytes())?;
    write(f, &[lid])?;
    write(f, &[importance])?;
    write(f, &[depth])?;
    if matches!(format, AppendFormat::V3 | AppendFormat::V4) {
        write(f, &project_id.0)?;
    }
    write(f, &x.to_le_bytes())?;
    write(f, &y.to_le_bytes())?;
    write(f, &z.to_le_bytes())?;
    if matches!(format, AppendFormat::V4) {
        write(
            f,
            &[if is_reverie {
                crate::types::FLAG_REVERIE
            } else {
                0
            }],
        )?;
    }
    write(f, text_bytes)?;
    Ok(())
}

/// Store-út kapu: álomként jelölt szöveg soha nem kerülhet tényként a
/// tény-tárolóba (append log, rétegfájl, timeline, open loops).
/// Ez a tárolási szintű védelem: a marker-szövegre épülő olvasási szűrés
/// csak második vonal — ami itt elutasítódik, az be sem kerül az indexbe.
/// Az álom a reverie-tárolóba tartozik (`reverie::append_entry` /
/// `reverie` és `dream-image` parancsok), nem ide. A `reverie` rétegnév
/// ugyanígy tiltott: nincs ilyen tény-réteg, a `layer_to_id` csendben
/// identity-re (0) képezné le.
fn reject_reverie_store(text: &str, layer: &str) -> Result<(), String> {
    if crate::reverie::is_reverie_text(text) {
        return Err(
            "refusing to store reverie-marked text as fact: dream content belongs in the reverie store (reverie / dream-image commands), not in fact memory"
                .to_string(),
        );
    }
    if layer.trim().eq_ignore_ascii_case("reverie") {
        return Err(
            "refusing to store into layer 'reverie': there is no such fact layer; dream content belongs in the reverie store"
                .to_string(),
        );
    }
    Ok(())
}

pub fn store_memory(
    config: &Config,
    text: &str,
    layer: &str,
    importance: u8,
) -> Result<(), String> {
    store_memory_with_status(config, text, layer, importance, None, None)
}

/// Store a derived memory (internal consolidation summary) together
/// with its claim-level supporting parent texts.  The parents are
/// resolved to atoms (recorded first when missing) and `DerivedFrom`
/// supports are written, so revoking every parent later inactivates
/// the summary instead of leaving the revoked claim inside it.
/// Ledger failure is a warning, not a store failure: the summary is
/// already durably stored, and losing it would be the worse outcome.
pub fn store_derived_memory(
    config: &Config,
    text: &str,
    layer: &str,
    importance: u8,
    support_texts: &[String],
    source: &str,
) -> Result<(), String> {
    store_memory(config, text, layer, importance)?;
    if support_texts.is_empty() {
        return Ok(());
    }
    let output_dir = Path::new(&config.paths.output_dir);
    if let Err(e) = crate::memory_atom::record_derived_from_texts(
        output_dir,
        &config.project_id.0,
        text,
        crate::memory_atom::AtomKind::Episode,
        "",
        source,
        50,
        support_texts,
    ) {
        eprintln!("  WARN derived-memory support recording failed: {e}");
    }
    Ok(())
}

/// Variant with emotion vector.
pub fn store_memory_with_emotion(
    config: &Config,
    text: &str,
    layer: &str,
    importance: u8,
    emotion: Option<[f32; 21]>,
) -> Result<(), String> {
    store_memory_with_status(config, text, layer, importance, None, emotion)
}

/// Store memory to append log and timeline only (NOT to layer files).
/// Used for temporary/internal thoughts that should not persist through rebuilds.
pub fn store_memory_temporary(
    config: &Config,
    text: &str,
    layer: &str,
    importance: u8,
) -> Result<(), String> {
    reject_reverie_store(text, layer)?;
    if text.len() > BLOCK_DATA_SIZE {
        return Err(format!(
            "memory is {} bytes; maximum is {} bytes (split it before storing)",
            text.len(),
            BLOCK_DATA_SIZE
        ));
    }
    let _lock = FileLock::acquire(config)?;
    let (x, y, z) = crate::content_coords_blended_with_config(
        text,
        layer,
        config.search.semantic_weight,
        &config.embedding,
    );
    let lid = layer_to_id(layer);
    let depth = auto_depth(text);

    let append_path = Path::new(&config.paths.output_dir).join("append.bin");
    read_append_log_checked(&append_path)?;
    let needs_magic = !append_path.exists()
        || fs::metadata(&append_path)
            .map(|m| m.len() == 0)
            .unwrap_or(true);

    // Determine compatibility before opening for append. In particular, a
    // headerless v1 log must not be followed by v3 records.
    let format = detect_append_format(&append_path, config.project_id)?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&append_path)
        .map_err(|e| format!("open append log: {}", e))?;

    if needs_magic {
        let magic = match format {
            AppendFormat::V2 => b"APv2",
            AppendFormat::V3 => b"APv3",
            AppendFormat::V4 => b"APv4",
        };
        file.write_all(magic)
            .map_err(|e| format!("write append log: {}", e))?;
    }

    let text_bytes = text.as_bytes();
    let len = text_bytes.len();

    write_append_entry(
        &mut file,
        lid,
        importance,
        depth,
        config.project_id,
        x,
        y,
        z,
        &text_bytes[..len],
        format,
        false,
    )?;
    file.flush()
        .map_err(|e| format!("flush append log: {}", e))?;
    // Release before the timeline append, as the main store path does:
    // append_entry takes the lock itself when it must create the file,
    // so holding it here would wait on ourselves until the timeout.
    drop(file);
    drop(_lock);

    // Timeline log (always)
    let output_dir = Path::new(&config.paths.output_dir);
    let entry = crate::timeline::TimelineEntry {
        ts_ms: crate::timeline::now_epoch_ms(),
        layer_id: lid,
        importance,
        depth,
        status: crate::timeline::STATUS_NORMAL,
        text: text.to_string(),
    };
    if let Err(e) = crate::timeline::append_entry(&output_dir.join("timeline.bin"), &entry) {
        eprintln!("  {} append timeline: {}", "WARN".yellow(), e);
    }

    Ok(())
}

/// Variant of `store_memory` that also writes to the timeline log and,
/// optionally, marks the entry as an open loop (status="open").
/// Embed one freshly stored memory and record it in the append-embeddings
/// sidecar under its append index, so the semantic path can reach it before the
/// next rebuild. Best effort by design: the memory is already durably in the
/// append log, and a provider that will not load or a write failure must never
/// turn a successful store into an error.
///
/// Admission uses the same `quality_gate` as the index build, so a fresh memory
/// cannot slip in under a looser rule than the one that built the index -- that
/// is how the 17..23 character crowding would come straight back.
/// Embed the stored text and record it in the append-embeddings sidecar.
///
/// `precomputed` short-circuits the inference for a caller that already
/// embedded the text -- the MCP recall embeds its nine associative links up
/// front, in parallel. The gate below still decides admission, so a
/// precomputed vector can never smuggle a fragment past the same policy the
/// build applies.
fn embed_appended_entry_with(config: &Config, text: &str, precomputed: Option<Vec<f32>>) {
    use crate::embedding_index::{
        min_embed_chars, quality_gate, AppendEmbeddings, EmbedVerdict, APPEND_EMBEDDINGS_FILE,
    };

    // A real provider whose feature is not compiled in would fail on every
    // store.  Refuse loudly: silently skipping would leave the semantic path
    // without fresh vectors while the configuration claimed it was enabled.
    let feature_missing = match config.embedding.provider.as_str() {
        "candle" => !cfg!(feature = "embeddings"),
        _ => false,
    };
    if feature_missing {
        eprintln!(
            "  ERROR: embedding provider '{}' requires a feature not compiled into this binary",
            config.embedding.provider
        );
        std::process::exit(2);
    }

    let dim = config.embedding.dim;
    if dim == 0 || quality_gate(text, min_embed_chars()) != EmbedVerdict::Keep {
        return;
    }

    let output_dir = Path::new(&config.paths.output_dir);
    // The entry just written is the last one. The log is append-only and the
    // caller still holds the file lock, so this position is stable.
    let append_index = read_append_log(&output_dir.join("append.bin"))
        .len()
        .saturating_sub(1);

    // Cached provider: one MCP recall writes up to a dozen associative links
    // (the top-3 x top-5 keyword pairs in mcp.rs), and each write embedded its
    // text with a freshly constructed provider -- a MiniLM construction per
    // stored link, which is most of the 4.4 s an MCP call was taking. The
    // cache is keyed by (provider, model, dimension), so the behaviour is the
    // same and the model is built once per process.
    let embedded = match precomputed {
        Some(v) => Ok(v),
        None => crate::embeddings::with_cached_provider(&config.embedding, dim, |p| p.embed(text)),
    };
    match embedded {
        Ok(v) if v.len() == dim => {
            let path = output_dir.join(APPEND_EMBEDDINGS_FILE);
            let mut sidecar =
                AppendEmbeddings::open(&path, dim).unwrap_or_else(|| AppendEmbeddings::new(dim));
            sidecar.provider_fingerprint = Some(crate::embeddings::provider_fingerprint(
                &config.embedding.provider,
                &config.embedding.model,
            ));
            // One vector per append index: if a repaired log puts a different
            // memory at a position, the newer vector replaces the stale one.
            sidecar.entries.retain(|(i, _)| *i as usize != append_index);
            sidecar.push(append_index as u32, v);
            if let Err(e) = sidecar.save(&path) {
                eprintln!("  {} append embedding sidecar: {}", "WARN".yellow(), e);
            }
        }
        Ok(_) => eprintln!(
            "  {} append embedding width differs from dim {}; stored without a vector",
            "WARN".yellow(),
            dim
        ),
        Err(e) => eprintln!(
            "  {} append embedding: {}; stored without a vector",
            "WARN".yellow(),
            e
        ),
    }
}

pub fn store_memory_with_status(
    config: &Config,
    text: &str,
    layer: &str,
    importance: u8,
    status: Option<&str>,
    emotion: Option<[f32; 21]>,
) -> Result<(), String> {
    store_memory_with_status_inner(
        config, text, layer, importance, status, emotion, None, false,
    )
}

/// Store a dream/reverie entry with provenance.
///
/// The caller declares the text a dream (it may be unmarked — no `[ÁLOM]`
/// marker is required). The entry is written to the append log with the
/// `is_reverie` provenance bit (APv4), and it is deliberately NOT written to
/// the layer file, the timeline, open loops or the emotion log, and it gets
/// no embedding: a dream must never become a fact by any side channel. It
/// stays durable in the append log, invisible to every fact read path, and
/// is readable only through the reverie store (`reverie` / `dream-image`
/// commands). The `reverie` layer name stays refused: there is no such fact
/// layer, and the bit — not the layer — carries the provenance.
pub fn store_memory_reverie(
    config: &Config,
    text: &str,
    layer: &str,
    importance: u8,
) -> Result<(), String> {
    store_memory_with_status_inner(config, text, layer, importance, None, None, None, true)?;
    // The flagged append entry alone is invisible to the `reverie`
    // listing, which reads the reverie ledger (`output/reverie.bin`).
    // Until 2026-12-11 this function never wrote the ledger, so a dream
    // stored through `store --reverie` / MCP `is_reverie` was correctly
    // blind to fact recall but could not be listed back — the dream
    // separation worked, the dream read-back did not (found by the
    // memory-engine comparison probe, isolated copy). Write the ledger
    // entry too, deduplicated by (date, meaning) so a retry after a
    // partial failure does not duplicate the dream in the listing.
    let output_dir = Path::new(&config.paths.output_dir);
    let layers_dir = Path::new(&config.paths.layers_dir);
    // Strip MCP transport tag (`[sid-0042] `) — it is not part of the dream.
    let meaning = match text.strip_prefix("[sid-") {
        Some(rest) => rest.split_once("] ").map(|(_, tail)| tail).unwrap_or(text),
        None => text,
    };
    let date = crate::reverie::today_date();
    let already = crate::reverie::load_entries(output_dir)
        .iter()
        .any(|entry| entry.date == date && entry.meaning == meaning);
    if !already {
        let entry = crate::reverie::ReverieEntry::new(
            date,
            meaning.to_string(),
            crate::reverie::prompt_from_daydream(meaning, &[]),
        );
        crate::reverie::append_entry(output_dir, layers_dir, &entry)?;
    }
    Ok(())
}

/// Store a memory whose embedding the caller has already computed.
///
/// The vector must be the one this store would have produced; it is only a
/// shortcut for callers that embed several texts at once. Passing a vector for
/// text that the quality gate rejects stores the memory without one, exactly
/// as an inline inference would.
pub fn store_memory_with_embedding(
    config: &Config,
    text: &str,
    layer: &str,
    importance: u8,
    embedding: Option<Vec<f32>>,
) -> Result<(), String> {
    store_memory_with_status_inner(
        config, text, layer, importance, None, None, embedding, false,
    )
}

#[allow(clippy::too_many_arguments)]
fn store_memory_with_status_inner(
    config: &Config,
    text: &str,
    layer: &str,
    importance: u8,
    status: Option<&str>,
    emotion: Option<[f32; 21]>,
    precomputed: Option<Vec<f32>>,
    is_reverie: bool,
) -> Result<(), String> {
    if is_reverie {
        // Explicit dream store: the marker gate does not apply (the caller
        // already declared it a dream), but the `reverie` layer name is
        // still refused — provenance rides on the bit, not on a layer.
        if layer.trim().eq_ignore_ascii_case("reverie") {
            return Err(
                "refusing to store into layer 'reverie': there is no such fact layer; dream content belongs in the reverie store"
                    .to_string(),
            );
        }
    } else {
        reject_reverie_store(text, layer)?;
    }
    if text.len() > BLOCK_DATA_SIZE {
        return Err(format!(
            "memory is {} bytes; maximum is {} bytes (split it before storing)",
            text.len(),
            BLOCK_DATA_SIZE
        ));
    }
    let _lock = FileLock::acquire(config)?;
    let t0 = std::time::Instant::now();
    let (x, y, z) = crate::content_coords_blended_with_config(
        text,
        layer,
        config.search.semantic_weight,
        &config.embedding,
    );
    let lid = layer_to_id(layer);
    let depth = auto_depth(text);

    let append_path = Path::new(&config.paths.output_dir).join("append.bin");
    read_append_log_checked(&append_path)?;

    let needs_magic = !append_path.exists()
        || fs::metadata(&append_path)
            .map(|m| m.len() == 0)
            .unwrap_or(true);

    // Determine compatibility before opening for append. In particular, a
    // headerless v1 log must not be followed by v3 records.
    // A reverie entry needs APv4 (flags byte). A V2 log cannot carry it at
    // all; a V3 log is migrated in place (atomic rewrite) first.
    let mut format = detect_append_format(&append_path, config.project_id)?;
    if is_reverie {
        match format {
            AppendFormat::V2 => {
                return Err(
                    "cannot store reverie into a legacy APv2 append log; consolidate it first"
                        .into(),
                );
            }
            AppendFormat::V3 => {
                // An empty/missing log needs no migration: rewriting it
                // would write the APv4 magic, and the needs_magic branch
                // below would write it a second time, corrupting the log
                // ("incomplete append record" on the next store — found
                // 2026-12-11 in a fresh environment).
                if !needs_magic {
                    let _ = rewrite_append_log_v4(&append_path)?;
                }
                format = AppendFormat::V4;
            }
            AppendFormat::V4 => {}
        }
        if needs_magic {
            format = AppendFormat::V4;
        }
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&append_path)
        .map_err(|e| format!("open append log: {}", e))?;

    if needs_magic {
        let magic = match format {
            AppendFormat::V2 => b"APv2",
            AppendFormat::V3 => b"APv3",
            AppendFormat::V4 => b"APv4",
        };
        file.write_all(magic)
            .map_err(|e| format!("write append log: {}", e))?;
    }

    let text_bytes = text.as_bytes();
    let len = text_bytes.len();

    write_append_entry(
        &mut file,
        lid,
        importance,
        depth,
        config.project_id,
        x,
        y,
        z,
        &text_bytes[..len],
        format,
        is_reverie,
    )?;
    file.flush()
        .map_err(|e| format!("flush append log: {}", e))?;

    // The append entry is now flushed and durable. Release the writer and
    // the file lock *before* the embedding step: the embedding provider may
    // call std::process::exit(2) on model-load failure, which bypasses Drop
    // and would otherwise leave a stale microscope.lock behind. Releasing
    // here is safe because append.bin is already durable; subsequent readers
    // are serialised by the atomic log format, not by this lock.
    // The same early release also allows maybe_auto_rebuild (further below)
    // to re-acquire the lock without deadlocking.
    drop(file);
    drop(_lock);

    if is_reverie {
        // A dream stops here: no embedding, no layer-file mirror, no
        // timeline row, no open loop, no emotion log, no store counter, no
        // auto-rebuild. Every one of those is a side channel through which
        // a dream could resurface as fact.
        eprintln!(
            "  {} D{} [{}/{}] ({:.3},{:.3},{:.3}) {} [reverie, bit-set, fact paths blind]",
            "STORED".green().bold(),
            depth,
            layer,
            layer_color(lid),
            x,
            y,
            z,
            safe_truncate(text, 60)
        );
        eprintln!("  {} ns", t0.elapsed().as_nanos());
        return Ok(());
    }

    // Append-log vector: embed the stored text once so the semantic path can
    // reach it before the next rebuild (see `embed_appended_entry_with`). Done
    // before the layer-file write so a slow provider cannot delay persistence.
    embed_appended_entry_with(config, text, precomputed);

    if let Err(e) = persist_to_layer_file(config, text, layer, importance) {
        eprintln!("  {} persist to layer file: {}", "WARN".yellow(), e);
    }

    // ─── Timeline log (always) ────────────────────────────
    let output_dir = Path::new(&config.paths.output_dir);
    let timeline_status = match status.unwrap_or("normal") {
        "open" => crate::timeline::STATUS_OPEN,
        "resolved" => crate::timeline::STATUS_RESOLVED,
        "archived" => crate::timeline::STATUS_ARCHIVED,
        "superseded" => crate::timeline::STATUS_SUPERSEDED,
        _ => crate::timeline::STATUS_NORMAL,
    };
    let entry = crate::timeline::TimelineEntry {
        ts_ms: crate::timeline::now_epoch_ms(),
        layer_id: lid,
        importance,
        depth,
        status: timeline_status,
        text: text.to_string(),
    };
    if let Err(e) = crate::timeline::append_entry(&output_dir.join("timeline.bin"), &entry) {
        eprintln!("  {} append timeline: {}", "WARN".yellow(), e);
    }

    // Persistent store counter for autonomous daemon dream trigger (durable stores only)
    crate::autonomous::increment_store_counter(&output_dir.join("store_counter.bin"));

    // ─── Open loops (only when status=open) ────────────────
    if status == Some("open") {
        match crate::open_loops::append_open(output_dir, text, importance) {
            Ok(loop_id) => {
                eprintln!("  {} loop_id={}", "LOOP".cyan().bold(), loop_id);
            }
            Err(e) => {
                eprintln!("  {} open loop: {}", "WARN".yellow(), e);
            }
        }
    }

    // ─── Emotion log (when provided) ─────────────────────────
    // Previously the emotion vector was accepted but never written anywhere,
    // silently dropping all 21D emotion data. Now we persist it to emotion_log.bin
    // (rebuilt into emotions.bin during `build_emotions_from_log`).
    if let Some(emo) = emotion {
        if let Err(e) = append_emotion_log(output_dir, text, &emo) {
            eprintln!("  {} append emotion log: {}", "WARN".yellow(), e);
        }
    }

    match crate::build::maybe_auto_rebuild(config) {
        Ok(Some(count)) => eprintln!(
            "  {} {} append entries consolidated",
            "AUTO-REBUILD".cyan().bold(),
            count
        ),
        Ok(None) => {}
        Err(e) => eprintln!("  {} auto-rebuild: {}", "WARN".yellow(), e),
    }

    let elapsed = t0.elapsed();
    eprintln!(
        "  {} D{} [{}/{}] ({:.3},{:.3},{:.3}) {}",
        "STORED".green().bold(),
        depth,
        layer,
        layer_color(lid),
        x,
        y,
        z,
        safe_truncate(text, 60)
    );
    if timeline_status != crate::timeline::STATUS_NORMAL {
        let label = match timeline_status {
            crate::timeline::STATUS_OPEN => "open",
            crate::timeline::STATUS_RESOLVED => "resolved",
            crate::timeline::STATUS_ARCHIVED => "archived",
            _ => "?",
        };
        eprintln!("  {} status={}", "TIMELINE".cyan().bold(), label);
    }
    eprintln!("  {} ns", elapsed.as_nanos());
    Ok(())
}

// ¦¦¦ Emotion constants ¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦¦
pub const EMOTION_VECTOR_SIZE: usize = 21;

/// Emotion dimension labels for the 21D emotion vector.
pub const EMOTION_DIMS: &[&str] = &[
    "joy",
    "sadness",
    "anger",
    "fear",
    "surprise",
    "disgust",
    "trust",
    "anticipation",
    "love",
    "gratitude",
    "curiosity",
    "confusion",
    "pride",
    "shame",
    "anxiety",
    "calm",
    "excitement",
    "boredom",
    "hope",
    "regret",
    "empathy",
];

/// Cosine similarity between two 21D emotion vectors.
pub fn emotional_similarity(a: &[f32; 21], b: &[f32; 21]) -> f32 {
    let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if na < 1e-10 || nb < 1e-10 {
        return 0.0;
    }
    (dot / (na * nb)).clamp(0.0, 1.0)
}

type EmotionLookup = Box<dyn Fn(usize) -> Option<[f32; 21]>>;

/// Load emotions.bin and return a lookup closure.
/// emotions.bin format: flat array of [f32; 21] per block index.
pub fn load_emotion_lookup(output_dir: &Path) -> Option<EmotionLookup> {
    let path = output_dir.join("emotions.bin");
    if !path.exists() {
        return None;
    }
    let data = fs::read(&path).ok()?;
    let entry_size = 21 * 4; // 21 f32 values, 4 bytes each
    let count = data.len() / entry_size;
    Some(Box::new(move |idx: usize| {
        if idx >= count {
            return None;
        }
        let off = idx * entry_size;
        if off + entry_size > data.len() {
            return None;
        }
        let mut emo = [0.0f32; 21];
        for (i, e) in emo.iter_mut().enumerate() {
            let bytes: [u8; 4] = data[off + i * 4..off + i * 4 + 4].try_into().ok()?;
            *e = f32::from_le_bytes(bytes);
        }
        Some(emo)
    }))
}

/// Write many block emotions with a single read-modify-write.
///
/// `write_emotion` does the whole file per call: read 58.7 MB on the eval
/// index, patch 84 bytes, write 58.7 MB, rename. A recall that blends ten
/// blocks therefore moved about 1.2 GB, which measured as 4.2 s. The file is
/// read once, every update is applied in memory, and the result is written once
/// -- same bytes, same atomic temp+rename guarantee, a tenth of the I/O.
pub fn write_emotions_batch(path: &Path, updates: &[(usize, [f32; 21])]) -> Result<(), String> {
    if updates.is_empty() {
        return Ok(());
    }
    let entry_size = 21 * 4;
    let max_idx = updates.iter().map(|(i, _)| *i).max().unwrap_or(0);
    let needed = (max_idx + 1) * entry_size;
    let mut data = if path.exists() {
        fs::read(path).map_err(|e| format!("read emotions.bin: {}", e))?
    } else {
        Vec::new()
    };
    if data.len() < needed {
        data.resize(needed, 0u8);
    }
    for &(idx, emo) in updates {
        let off = idx * entry_size;
        if off + entry_size > data.len() {
            return Err(format!("emotion index {} out of range", idx));
        }
        for (i, v) in emo.iter().enumerate() {
            data[off + i * 4..off + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    let tmp_path = path.with_extension("bin.tmp");
    fs::write(&tmp_path, &data).map_err(|e| format!("write emotions.bin: {}", e))?;
    fs::rename(&tmp_path, path).map_err(|e| format!("rename emotions.bin: {}", e))
}

/// Write a single block's emotion vector to emotions.bin.
/// The file is grown to fit the block index if needed.
pub fn write_emotion(path: &Path, block_idx: usize, emotion: &[f32; 21]) -> Result<(), String> {
    let entry_size = 21 * 4;
    let needed = (block_idx + 1) * entry_size;
    let mut data = if path.exists() {
        fs::read(path).map_err(|e| format!("read emotions.bin: {}", e))?
    } else {
        Vec::new()
    };
    if data.len() < needed {
        data.resize(needed, 0u8);
    }
    let off = block_idx * entry_size;
    for i in 0..21 {
        data[off + i * 4..off + i * 4 + 4].copy_from_slice(&emotion[i].to_le_bytes());
    }
    // Atomic write: temp file + rename to prevent corruption on crash
    let tmp_path = path.with_extension("bin.tmp");
    fs::write(&tmp_path, &data).map_err(|e| format!("write emotions.bin: {}", e))?;
    fs::rename(&tmp_path, path).map_err(|e| format!("rename emotions.bin: {}", e))?;
    Ok(())
}

/// Append an emotion vector to the emotion log (emotion_log.bin).
/// Format: [u64 timestamp_ms] [f32; 21 emotion] [u32 text_len] [bytes text]
pub fn append_emotion_log(
    output_dir: &Path,
    text: &str,
    emotion: &[f32; 21],
) -> Result<(), String> {
    let path = output_dir.join("emotion_log.bin");
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("open emotion_log.bin: {}", e))?;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let text_bytes = text.as_bytes();
    let len = text_bytes.len().min(4096) as u32;
    // One buffer, one write_all: the store caller appends without the
    // FileLock (released before embedding), so a record split over 24
    // writes could interleave with a parallel store's record and
    // desync the parser. O_APPEND positions each single write
    // atomically at the end.
    let mut buf = Vec::with_capacity(8 + 21 * 4 + 4 + len as usize);
    buf.extend_from_slice(&ts.to_le_bytes());
    for &v in emotion {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(&text_bytes[..len as usize]);
    file.write_all(&buf)
        .map_err(|e| format!("write emotion_log entry: {}", e))?;
    Ok(())
}

/// Build emotions.bin from the emotion log and main index.
/// Reads emotion_log.bin and maps each entry to the closest main-index block.
pub fn build_emotions_from_log(output_dir: &Path, reader: &MicroscopeReader) -> Result<(), String> {
    let log_path = output_dir.join("emotion_log.bin");
    if !log_path.exists() {
        return Ok(());
    }
    let data = fs::read(&log_path).map_err(|e| format!("read emotion_log.bin: {}", e))?;
    let entry_size = 8 + 21 * 4 + 4; // ts + emotion + text_len
    let mut emotions = vec![[0.0f32; 21]; reader.block_count];
    let mut i = 0;
    while i + entry_size <= data.len() {
        let ts_bytes: [u8; 8] = data[i..i + 8].try_into().unwrap();
        let _ts = u64::from_le_bytes(ts_bytes);
        i += 8;
        let mut emo = [0.0f32; 21];
        for e in emo.iter_mut() {
            let bytes: [u8; 4] = data[i..i + 4].try_into().unwrap();
            *e = f32::from_le_bytes(bytes);
            i += 4;
        }
        let text_len = u32::from_le_bytes(data[i..i + 4].try_into().unwrap()) as usize;
        i += 4;
        let text_end = (i + text_len).min(data.len());
        let _text = String::from_utf8_lossy(&data[i..text_end]).to_string();
        i = text_end;

        // Find closest block by content coords.
        //
        // The log entry does not record which layer the text was stored
        // in, and `content_coords` adds a per-layer offset — so matching
        // only against the "emotional" offset missed the block itself
        // whenever the text lived in another layer (e.g. long_term: the
        // offset difference alone is 0.14 squared, over the 0.1 gate, so
        // the emotion landed on a random nearby block or nowhere). Try
        // every layer's offset and keep the closest block overall; the
        // true block (same text, its own layer) sits at distance ~0 and
        // always wins over an accidental neighbour.
        let targets: Vec<(f32, f32, f32)> = crate::LAYER_NAMES
            .iter()
            .map(|layer| crate::content_coords(&_text, layer))
            .collect();
        let mut best_dist = f32::MAX;
        let mut best_idx = 0;
        for bi in 0..reader.block_count {
            let h = reader.header(bi);
            for &(tx, ty, tz) in &targets {
                let dx = h.x - tx;
                let dy = h.y - ty;
                let dz = h.z - tz;
                let d = dx * dx + dy * dy + dz * dz;
                if d < best_dist {
                    best_dist = d;
                    best_idx = bi;
                }
            }
        }
        if best_dist < 0.1 {
            emotions[best_idx] = emo;
        }
    }
    // Write emotions.bin
    let emo_path = output_dir.join("emotions.bin");
    let mut out = Vec::with_capacity(emotions.len() * 21 * 4);
    for emo in &emotions {
        for &v in emo {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    let emo_tmp = output_dir.join("emotions.bin.tmp");
    fs::write(&emo_tmp, &out).map_err(|e| format!("write emotions.bin: {}", e))?;
    fs::rename(&emo_tmp, &emo_path).map_err(|e| format!("rename emotions.bin: {}", e))?;
    Ok(())
}

/// Format an emotion vector as a human-readable string.
pub fn format_emotion(emotion: &[f32; 21]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (i, label) in EMOTION_DIMS.iter().enumerate() {
        if i < emotion.len() && emotion[i] > 0.1 {
            parts.push(format!("{}={:.2}", label, emotion[i]));
        }
    }
    if parts.is_empty() {
        "neutral".to_string()
    } else {
        parts.join(", ")
    }
}

/// Outcome of [`migrate_reverie`].
#[derive(Debug, Clone, Copy, Default)]
pub struct MigrateReverieOutcome {
    /// Index blocks stamped with the reverie provenance bit.
    pub blocks_stamped: usize,
    /// Index blocks examined in total.
    pub blocks_total: usize,
    /// Blocks in a legacy 32-byte header index, which has no flags byte and
    /// therefore cannot be stamped (rebuild to MSC4 first).
    pub blocks_skipped_legacy: usize,
    /// Append-log entries stamped with the bit during the APv4 rewrite.
    pub append_stamped: usize,
    /// Append-log entries in total.
    pub append_total: usize,
}

/// Migration: stamp the reverie provenance bit on every block that is
/// already dream content, so the bit-based read filters apply to indexes
/// built before the bit existed.
///
/// - Main index (`microscope.bin`): for each MSC4 (50-byte) header whose
///   block text contains the `[ÁLOM]`/`[ALOM]` marker, set flags bit 7
///   in place. The patch touches only the flags byte; block data, coords,
///   depth ranges and the Merkle tree (built over block *data*, not
///   headers) are unchanged, so no rebuild and no re-embedding is needed.
///   A legacy MSC3 index (32-byte headers, no flags byte) is left alone
///   and reported in `blocks_skipped_legacy`.
/// - Append log (`append.bin`): rewritten to APv4 with the bit set on
///   marker-tagged entries (and on entries that already carry it).
///
/// The migration is idempotent: a second run stamps nothing new. It takes
/// the file lock, so no concurrent store can interleave.
pub fn migrate_reverie(config: &Config) -> Result<MigrateReverieOutcome, String> {
    let _lock = FileLock::acquire(config)?;
    let output_dir = Path::new(&config.paths.output_dir);
    let mut outcome = MigrateReverieOutcome::default();

    // ── Main index ──
    let meta_path = output_dir.join("meta.bin");
    let hdr_path = output_dir.join("microscope.bin");
    let dat_path = output_dir.join("data.bin");
    if meta_path.exists() && hdr_path.exists() && dat_path.exists() {
        let meta = fs::read(&meta_path).map_err(|e| format!("read meta.bin: {e}"))?;
        if meta.len() < 12 {
            return Err("meta.bin too small".to_string());
        }
        let magic = &meta[0..4];
        let header_stride = if magic == b"MSC4" {
            HEADER_SIZE
        } else if magic == b"MSCM" || magic == b"MSC2" || magic == b"MSC3" {
            LEGACY_HEADER_SIZE
        } else {
            return Err("invalid magic: expected MSCM, MSC2, MSC3 or MSC4".to_string());
        };
        let block_count = u32::from_le_bytes(
            meta[8..12]
                .try_into()
                .map_err(|_| "meta.bin: bad block_count bytes")?,
        ) as usize;
        outcome.blocks_total = block_count;
        if header_stride == LEGACY_HEADER_SIZE {
            outcome.blocks_skipped_legacy = block_count;
        } else {
            let mut hdr_bytes =
                fs::read(&hdr_path).map_err(|e| format!("read microscope.bin: {e}"))?;
            let dat_bytes = fs::read(&dat_path).map_err(|e| format!("read data.bin: {e}"))?;
            if hdr_bytes.len() < block_count * header_stride {
                return Err(format!(
                    "microscope.bin is {} bytes but meta.bin claims {} blocks",
                    hdr_bytes.len(),
                    block_count
                ));
            }
            for i in 0..block_count {
                let off = i * header_stride;
                // flags byte is the last byte of the 50-byte MSC4 header.
                if hdr_bytes[off + HEADER_SIZE - 1] & crate::types::FLAG_REVERIE != 0 {
                    continue; // already stamped
                }
                let data_offset =
                    u32::from_le_bytes(hdr_bytes[off + 18..off + 22].try_into().unwrap()) as usize;
                let data_len =
                    u16::from_le_bytes(hdr_bytes[off + 22..off + 24].try_into().unwrap()) as usize;
                let end = data_offset.saturating_add(data_len).min(dat_bytes.len());
                if data_offset > dat_bytes.len() {
                    continue;
                }
                let text = std::str::from_utf8(&dat_bytes[data_offset..end]).unwrap_or("");
                if crate::reverie::is_reverie_text(text) {
                    hdr_bytes[off + HEADER_SIZE - 1] |= crate::types::FLAG_REVERIE;
                    outcome.blocks_stamped += 1;
                }
            }
            if outcome.blocks_stamped > 0 {
                let tmp = hdr_path.with_extension("bin.tmp");
                fs::write(&tmp, &hdr_bytes)
                    .map_err(|e| format!("write migrated microscope.bin: {e}"))?;
                fs::rename(&tmp, &hdr_path)
                    .map_err(|e| format!("rename migrated microscope.bin: {e}"))?;
            }
        }
    }

    // ── Append log ──
    let append_path = output_dir.join("append.bin");
    if append_path.exists() {
        let data = fs::read(&append_path).map_err(|e| format!("read append log: {e}"))?;
        if !data.is_empty() {
            let entries = read_append_log_checked(&append_path)?;
            outcome.append_total = entries.len();
            if data.starts_with(b"APv4") {
                outcome.append_stamped = entries
                    .iter()
                    .filter(|e| crate::reverie::is_reverie_entry(e))
                    .count();
            } else {
                outcome.append_stamped = rewrite_append_log_v4(&append_path)?;
            }
        }
    }

    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn lock_token_contains_pid_and_timestamp() {
        let token = lock_token();
        let mut parts = token.splitn(2, ':');
        let pid = parts.next().unwrap().parse::<u32>().unwrap();
        assert_eq!(pid, std::process::id());
        let ms = parts.next().unwrap().parse::<u128>().unwrap();
        assert!(ms > 0);
    }

    #[test]
    fn acquire_releases_on_temp_dir() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("microscope.lock");
        {
            let lock = FileLock::acquire_inner(&path, Duration::from_secs(2)).unwrap();
            assert!(path.exists());
            assert_eq!(fs::read_to_string(&path).unwrap(), lock.token);
        }
        assert!(!path.exists(), "drop must remove our own lock");
    }

    #[test]
    fn live_lock_errors_in_bounded_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("microscope.lock");
        fs::write(&path, lock_token()).unwrap();
        let t0 = std::time::Instant::now();
        match FileLock::acquire_inner(&path, Duration::from_millis(300)) {
            Ok(_) => panic!("a fresh live lock must not be stolen"),
            Err(err) => {
                assert!(
                    t0.elapsed() < Duration::from_secs(5),
                    "acquire must give up within the timeout"
                );
                assert!(
                    err.contains("microscope.lock"),
                    "error should mention the lock path: {}",
                    err
                );
            }
        }
    }

    #[test]
    fn unknown_owner_lock_is_not_broken_automatically() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("microscope.lock");
        fs::write(&path, "4294967295:0").unwrap();
        assert!(FileLock::acquire_inner(&path, Duration::from_millis(100)).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "4294967295:0");
    }

    #[test]
    fn concurrent_layer_persists_keep_every_entry() {
        // Párhuzamos store-ok ugyanabba a rétegbe: zár nélkül az
        // olvasás-módosítás-írás egymás bejegyzését írná felül.
        let dir = tempfile::tempdir().unwrap();
        let layers = dir.path().join("layers");
        let output = dir.path().join("output");
        fs::create_dir_all(&layers).unwrap();
        fs::create_dir_all(&output).unwrap();
        let mut config = Config::default();
        config.paths.layers_dir = layers.to_string_lossy().to_string();
        config.paths.output_dir = output.to_string_lossy().to_string();
        config.index.layer_retention_entries = 0;

        let mut handles = Vec::new();
        for t in 0..8 {
            let config = config.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..10 {
                    persist_to_layer_file(&config, &format!("bejegyzes-{t}-{i}"), "long_term", 5)
                        .unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        let content = fs::read_to_string(layers.join("long_term.txt")).unwrap();
        for t in 0..8 {
            for i in 0..10 {
                assert!(
                    content.contains(&format!("bejegyzes-{t}-{i}")),
                    "elveszett bejegyzés: {t}-{i}"
                );
            }
        }
        let leftovers: Vec<_> = fs::read_dir(&layers)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "tmp-maradvány: {leftovers:?}");
    }

    #[test]
    fn parse_imp_marker_extracts_importance_and_strips_marker() {
        assert_eq!(
            parse_imp_marker("(imp=7) döntés rögzítve"),
            ("döntés rögzítve", 7)
        );
        assert_eq!(
            parse_imp_marker("(imp=8) [2026-08-02 10:00] identitás"),
            ("[2026-08-02 10:00] identitás", 8)
        );
        assert_eq!(
            parse_imp_marker("régi bejegyzés marker nélkül"),
            ("régi bejegyzés marker nélkül", 5)
        );
        assert_eq!(
            parse_imp_marker("(imp=12) túl magas érték"),
            ("túl magas érték", 12)
        );
    }

    #[test]
    fn header_reads_valid_index_and_panics_out_of_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let hdr_file = dir.path().join("microscope.bin");
        fs::write(&hdr_file, vec![0u8; HEADER_SIZE]).unwrap();
        let dat_file = dir.path().join("data.bin");
        fs::write(&dat_file, vec![0u8; 1]).unwrap();
        let map = unsafe { memmap2::Mmap::map(&std::fs::File::open(&hdr_file).unwrap()) }.unwrap();
        let dmap = unsafe { memmap2::Mmap::map(&std::fs::File::open(&dat_file).unwrap()) }.unwrap();
        let reader = MicroscopeReader {
            headers: map,
            data: DataStore::Mmap(dmap),
            block_count: 1,
            header_stride: HEADER_SIZE,
            depth_ranges: [(0, 0); 9],
            text_index: None,
            append_log: Vec::new(),
            append_log_stamp: None,
        };

        // Valid index reads the (dummy, zeroed) header without issue.
        let h = reader.header(0);
        assert_eq!(h.depth, 0);

        // Out-of-bounds index must panic even in release builds.
        let result = std::panic::catch_unwind(|| {
            let _ = reader.header(1);
        });
        assert!(result.is_err(), "out-of-bounds header read must panic");
    }
}

/// Score how well a block answers a text query.
///
/// The old ranking used depth alone, so a shallow fragment of noise always
/// came before the exact fact the user asked for. This combines three signals:
///
/// * **Phrase precision** — the whole query appearing verbatim is the strongest
///   signal; every query term appearing separately is weaker.
/// * **Importance** — the block's recorded importance (0-10), lightly weighted.
/// * **Specificity** — a short block that is mostly the query beats a long block
///   that merely mentions it somewhere.
pub fn relevance_score(query: &str, query_terms: &[&str], text_lower: &str, importance: u8) -> f32 {
    if text_lower.is_empty() {
        return 0.0;
    }

    let phrase = if text_lower.contains(query) {
        1.0
    } else if query_terms.is_empty() {
        0.5
    } else {
        let hits = query_terms
            .iter()
            .filter(|t| text_lower.contains(**t))
            .count();
        hits as f32 / query_terms.len() as f32 * 0.7
    };

    let imp = (importance.min(10) as f32) / 10.0 * 0.15;
    let len = text_lower.chars().count() as f32;
    let spec = (query.chars().count() as f32 / len.max(1.0)).min(1.0);

    phrase * 0.65 + imp + spec * 0.20
}

#[cfg(test)]
mod relevance_tests {
    use super::{read_append_log, relevance_score, rewrite_append_log_v4};

    fn score(query: &str, text: &str, importance: u8) -> f32 {
        let q = query.to_lowercase();
        let terms: Vec<&str> = q.split_whitespace().filter(|t| t.len() > 1).collect();
        relevance_score(&q, &terms, &text.to_lowercase(), importance)
    }

    #[test]
    fn exact_phrase_beats_incidental_mention() {
        let exact = score("di oallergia", "A felhasznalonak di oallergiaja van", 5);
        let noisy = score(
            "di oallergia",
            "Ez egy hosszu, teljesen mas tartalmu blokk, amelyik veletlenul szot emlit arról, hogy a felhasznalo tegnap elment egy orvoshoz, es kozben sok mas dolog is tortent.",
            5,
        );
        assert!(exact > noisy, "exact {exact} should beat noisy {noisy}");
    }

    #[test]
    fn importance_breaks_ties() {
        let important = score("allergy", "dioallergia", 9);
        let trivial = score("allergy", "dioallergia", 1);
        assert!(important > trivial);
    }

    #[test]
    fn short_block_outranks_long_block_with_same_term() {
        let short = score("allergy", "dioallergia", 5);
        let long = score(
            "allergy",
            "dioallergia, tovabba sok mas irrelevans informacio, ami hosszabbava teszi ezt a blokkot es elnyomja a relevanciat",
            5,
        );
        assert!(short > long, "short {short} should beat long {long}");
    }

    #[test]
    fn full_phrase_beats_partial_term_match() {
        let full = score("pine nut allergy", "The user has a pine nut allergy.", 5);
        let partial = score("pine nut allergy", "The user mentioned pine once.", 5);
        assert!(full > partial);
    }

    #[test]
    fn store_gate_rejects_reverie_marked_text() {
        assert!(
            crate::reader::reject_reverie_store("[ÁLOM] üvegváros a tengerparton", "session")
                .is_err()
        );
        assert!(
            crate::reader::reject_reverie_store("[ALOM] üvegváros a tengerparton", "session")
                .is_err()
        );
        assert!(crate::reader::reject_reverie_store("Réka Pécsen dolgozik", "long_term").is_ok());
    }

    #[test]
    fn store_gate_rejects_reverie_layer() {
        assert!(crate::reader::reject_reverie_store("valami álom", "reverie").is_err());
        assert!(crate::reader::reject_reverie_store("valami álom", "Reverie").is_err());
    }

    #[test]
    fn append_log_v4_roundtrip_preserves_reverie_bit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("append.bin");
        // Hand-built APv4 log: one fact, one unmarked dream (bit set).
        let mut buf: Vec<u8> = Vec::new();
        buf.extend_from_slice(b"APv4");
        for (text, is_reverie) in [
            ("Réka Pécsen dolgozik", false),
            ("Réka álmában repülő autóval közlekedett", true),
        ] {
            let tb = text.as_bytes();
            buf.extend_from_slice(&(tb.len() as u32).to_le_bytes());
            buf.push(3); // layer long_term
            buf.push(5); // importance
            buf.push(4); // depth
            buf.extend_from_slice(&[0u8; 16]); // project GLOBAL
            buf.extend_from_slice(&0.1f32.to_le_bytes());
            buf.extend_from_slice(&0.2f32.to_le_bytes());
            buf.extend_from_slice(&0.3f32.to_le_bytes());
            buf.push(if is_reverie {
                crate::types::FLAG_REVERIE
            } else {
                0
            });
            buf.extend_from_slice(tb);
        }
        std::fs::write(&path, &buf).unwrap();
        let entries = read_append_log(&path);
        assert_eq!(entries.len(), 2);
        assert!(!entries[0].is_reverie);
        assert!(entries[1].is_reverie);
        assert!(crate::reverie::is_reverie_entry(&entries[1]));
        assert!(!crate::reverie::is_reverie_entry(&entries[0]));
    }

    #[test]
    fn append_log_v3_still_reads_as_not_reverie() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("append.bin");
        let mut buf: Vec<u8> = Vec::new();
        buf.extend_from_slice(b"APv3");
        let text = "Réka Pécsen dolgozik";
        let tb = text.as_bytes();
        buf.extend_from_slice(&(tb.len() as u32).to_le_bytes());
        buf.push(3);
        buf.push(5);
        buf.push(4);
        buf.extend_from_slice(&[0u8; 16]);
        buf.extend_from_slice(&0.1f32.to_le_bytes());
        buf.extend_from_slice(&0.2f32.to_le_bytes());
        buf.extend_from_slice(&0.3f32.to_le_bytes());
        buf.extend_from_slice(tb);
        std::fs::write(&path, &buf).unwrap();
        let entries = read_append_log(&path);
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].is_reverie);
    }

    #[test]
    fn rewrite_append_log_v4_stamps_marker_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("append.bin");
        // V3 log with a marker-tagged dream and a fact.
        let mut buf: Vec<u8> = Vec::new();
        buf.extend_from_slice(b"APv3");
        for text in ["[ÁLOM] üvegváros", "Réka Pécsen dolgozik"] {
            let tb = text.as_bytes();
            buf.extend_from_slice(&(tb.len() as u32).to_le_bytes());
            buf.push(3);
            buf.push(5);
            buf.push(4);
            buf.extend_from_slice(&[0u8; 16]);
            buf.extend_from_slice(&0.1f32.to_le_bytes());
            buf.extend_from_slice(&0.2f32.to_le_bytes());
            buf.extend_from_slice(&0.3f32.to_le_bytes());
            buf.extend_from_slice(tb);
        }
        std::fs::write(&path, &buf).unwrap();
        let stamped = rewrite_append_log_v4(&path).unwrap();
        assert_eq!(stamped, 1);
        let entries = read_append_log(&path);
        assert_eq!(entries.len(), 2);
        assert!(entries[0].is_reverie);
        assert!(!entries[1].is_reverie);
        assert!(std::fs::read(&path).unwrap().starts_with(b"APv4"));
    }

    #[test]
    fn block_header_reverie_bit_roundtrip() {
        let mut h = crate::types::BlockHeader {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            zoom: 0.0,
            depth: 4,
            layer_id: 3,
            data_offset: 0,
            data_len: 0,
            parent_idx: 0,
            child_count: 0,
            crc16: [0, 0],
            project_id: crate::types::ProjectId::GLOBAL,
            importance: 5,
            flags: 0,
        };
        assert!(!h.is_reverie());
        // Epistemic class bits 0-2 must survive the reverie bit.
        h.flags = crate::epistemic::EpistemicClass::Evidence.into_flags(h.flags);
        h.set_reverie(true);
        assert!(h.is_reverie());
        assert_eq!(
            crate::epistemic::EpistemicClass::from_flags(h.flags),
            crate::epistemic::EpistemicClass::Evidence
        );
        h.set_reverie(false);
        assert!(!h.is_reverie());
        assert_eq!(
            crate::epistemic::EpistemicClass::from_flags(h.flags),
            crate::epistemic::EpistemicClass::Evidence
        );
    }
}
