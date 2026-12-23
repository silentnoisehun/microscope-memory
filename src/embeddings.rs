#![allow(dead_code)]
// Embedding module for semantic vector search
// Supports OpenAI, HuggingFace, and custom embeddings

use std::collections::HashMap;
use std::f32;

pub const EMBEDDING_DIM: usize = 1536; // OpenAI ada-002 dimension

/// Embedding provider trait
pub trait EmbeddingProvider: Send + Sync {
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError>;
    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError>;
    fn dimension(&self) -> usize;
}

/// Stable fingerprint of the semantic model that produced a vector index.
///
/// The vector width alone cannot identify a model: the old mock provider and
/// the real multilingual MiniLM both produced 384-dimensional vectors.
/// Mixing those sets silently returns plausible but wrong matches, so every
/// embedding index carries this fingerprint.
///
/// The encoder revision is part of the fingerprint as well.  Provider and
/// model names are not sufficient: the native BERT provider changed how
/// sequences are pooled (special tokens are now excluded), so vectors from
/// the old and new revisions describe different semantic spaces even though
/// both are 384-dimensional MiniLM vectors.
pub const ENCODER_REVISION: &str = "bert-mean-pool-special-excluded-v2";

/// Pinned Hugging Face revision of the default candle model. First use
/// downloads tokenizer/weights/config from Hugging Face; pinning the
/// revision means that download is a fixed version, never moving `main`.
pub const DEFAULT_MODEL_ID: &str = "sentence-transformers/all-MiniLM-L6-v2";
pub const DEFAULT_MODEL_REVISION: &str = "1110a243fdf4706b3f48f1d95db1a4f5529b4d41";

/// Built-in pin for a model id, if one is known.
pub fn pinned_model_revision(model_id: &str) -> Option<&'static str> {
    match model_id {
        DEFAULT_MODEL_ID => Some(DEFAULT_MODEL_REVISION),
        _ => None,
    }
}

/// Effective revision: explicit config wins, else the built-in pin.
pub fn effective_model_revision<'a>(
    model_id: &str,
    configured: Option<&'a str>,
) -> Option<&'a str> {
    configured
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .or_else(|| pinned_model_revision(model_id))
}

/// A revision becomes a URL segment and a cache directory name, so it
/// must be a plain token: no path separators, no traversal.
pub fn valid_model_revision(revision: &str) -> bool {
    !revision.is_empty()
        && revision.len() <= 128
        && revision
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !revision.contains("..")
}

pub fn hf_resolve_url(model_id: &str, revision: &str, filename: &str) -> String {
    format!(
        "https://huggingface.co/{}/resolve/{}/{}",
        model_id, revision, filename
    )
}

pub fn provider_fingerprint(provider: &str, model: &str) -> u64 {
    provider_fingerprint_with_revision(provider, model, ENCODER_REVISION)
}

/// Fingerprint a provider/model/encoder-revision triple.
///
/// Kept public so compatibility tests can construct the historical revision
/// explicitly instead of duplicating the hash algorithm.
pub fn provider_fingerprint_with_revision(provider: &str, model: &str, revision: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in provider
        .as_bytes()
        .iter()
        .chain(model.as_bytes().iter())
        .chain(revision.as_bytes().iter())
        .chain([0u8].iter())
    {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[derive(Debug)]
pub enum EmbeddingError {
    ApiError(String),
    InvalidDimension,
    NetworkError,
}

impl std::fmt::Display for EmbeddingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EmbeddingError::ApiError(msg) => write!(f, "API error: {}", msg),
            EmbeddingError::InvalidDimension => write!(f, "Invalid embedding dimension"),
            EmbeddingError::NetworkError => write!(f, "Network error"),
        }
    }
}

/// Cached embedding storage
pub struct EmbeddingCache {
    embeddings: HashMap<String, Vec<f32>>,
    dimension: usize,
}

impl EmbeddingCache {
    pub fn new(dimension: usize) -> Self {
        Self {
            embeddings: HashMap::new(),
            dimension,
        }
    }

    pub fn insert(&mut self, text: String, embedding: Vec<f32>) {
        if embedding.len() == self.dimension {
            self.embeddings.insert(text, embedding);
        }
    }

    pub fn get(&self, text: &str) -> Option<&Vec<f32>> {
        self.embeddings.get(text)
    }

    pub fn contains(&self, text: &str) -> bool {
        self.embeddings.contains_key(text)
    }
}

/// Fast SIMD-accelerated cosine similarity
#[cfg(target_arch = "x86_64")]
pub fn cosine_similarity_simd(a: &[f32], b: &[f32]) -> f32 {
    use std::arch::x86_64::*;

    if a.len() != b.len() {
        return 0.0;
    }

    unsafe {
        let mut dot_sum = _mm256_setzero_ps();
        let mut norm_a = _mm256_setzero_ps();
        let mut norm_b = _mm256_setzero_ps();

        let chunks = a.len() / 8;

        for i in 0..chunks {
            let va = _mm256_loadu_ps(a.as_ptr().add(i * 8));
            let vb = _mm256_loadu_ps(b.as_ptr().add(i * 8));

            dot_sum = _mm256_fmadd_ps(va, vb, dot_sum);
            norm_a = _mm256_fmadd_ps(va, va, norm_a);
            norm_b = _mm256_fmadd_ps(vb, vb, norm_b);
        }

        // Sum the vector components
        let dot = horizontal_sum_ps256(dot_sum);
        let na = horizontal_sum_ps256(norm_a).sqrt();
        let nb = horizontal_sum_ps256(norm_b).sqrt();

        // Handle remaining elements
        let mut dot_rem = 0.0;
        let mut na_rem = 0.0;
        let mut nb_rem = 0.0;

        for i in (chunks * 8)..a.len() {
            dot_rem += a[i] * b[i];
            na_rem += a[i] * a[i];
            nb_rem += b[i] * b[i];
        }

        (dot + dot_rem) / ((na + na_rem.sqrt()) * (nb + nb_rem.sqrt()))
    }
}

#[cfg(not(target_arch = "x86_64"))]
pub fn cosine_similarity_simd(a: &[f32], b: &[f32]) -> f32 {
    cosine_similarity_scalar(a, b)
}

/// Fallback scalar cosine similarity
pub fn cosine_similarity_scalar(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }

    let mut dot = 0.0;
    let mut norm_a = 0.0;
    let mut norm_b = 0.0;

    for i in 0..a.len() {
        dot += a[i] * b[i];
        norm_a += a[i] * a[i];
        norm_b += b[i] * b[i];
    }

    dot / (norm_a.sqrt() * norm_b.sqrt())
}

#[cfg(target_arch = "x86_64")]
unsafe fn horizontal_sum_ps256(v: std::arch::x86_64::__m256) -> f32 {
    use std::arch::x86_64::*;

    let high = _mm256_extractf128_ps(v, 1);
    let low = _mm256_castps256_ps128(v);
    let sum = _mm_add_ps(high, low);
    let shuf = _mm_shuffle_ps(sum, sum, 0x0E);
    let sums = _mm_add_ps(sum, shuf);
    let shuf2 = _mm_movehl_ps(sums, sums);
    let result = _mm_add_ss(sums, shuf2);
    _mm_cvtss_f32(result)
}

/// Mock embedding provider for testing — explicit opt-in only.
///
/// Hash-based vectors with no semantic content. This provider exists so
/// tests can exercise the vector plumbing without a model; it must never
/// be the default and never be a silent fallback (see `provider_from_config`).
pub struct MockEmbeddingProvider {
    dimension: usize,
}

/// Fail-closed provider for `provider = "none"`: semantic embeddings are
/// disabled, so every embed call fails loudly instead of returning
/// plausible-looking hash vectors. Callers that need a vector must check
/// the provider first or handle the error; none of them may silently
/// continue with meaningless numbers.
pub struct DisabledEmbeddingProvider {
    dimension: usize,
}

impl DisabledEmbeddingProvider {
    pub fn new(dimension: usize) -> Self {
        Self { dimension }
    }
}

fn disabled_error() -> EmbeddingError {
    EmbeddingError::ApiError(
        "embedding provider is 'none': semantic embeddings are disabled; \
         set [embedding] provider to a real model (candle / bge-small / python) \
         or to 'mock' explicitly for tests"
            .to_string(),
    )
}

impl EmbeddingProvider for DisabledEmbeddingProvider {
    fn embed(&self, _text: &str) -> Result<Vec<f32>, EmbeddingError> {
        Err(disabled_error())
    }

    fn embed_batch(&self, _texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        Err(disabled_error())
    }

    fn dimension(&self) -> usize {
        self.dimension
    }
}

impl MockEmbeddingProvider {
    pub fn new(dimension: usize) -> Self {
        Self { dimension }
    }
}

impl EmbeddingProvider for MockEmbeddingProvider {
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        // Simple hash-based embedding for testing
        let mut embedding = vec![0.0; self.dimension];
        let hash = text
            .bytes()
            .fold(0u64, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u64));

        for (i, slot) in embedding.iter_mut().enumerate() {
            let val = ((hash.wrapping_mul(i as u64 + 1)) % 1000) as f32 / 1000.0;
            *slot = val * 2.0 - 1.0; // Normalize to [-1, 1]
        }

        // Normalize to unit vector
        let norm: f32 = embedding.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            for val in &mut embedding {
                *val /= norm;
            }
        }

        Ok(embedding)
    }

    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        texts.iter().map(|t| self.embed(t)).collect()
    }

    fn dimension(&self) -> usize {
        self.dimension
    }
}

// ─── Python subprocess embedding provider ────────────
/// Real embedding provider backed by the bundled `embed.py` subprocess
/// (sentence-transformers / MiniLM). Wire protocol (see embed.py):
/// the script writes a u32 LE dimension header on stdout, then for every
/// line it reads on stdin it writes `dim * f32 LE` bytes on stdout.
///
/// The child is spawned once and kept alive; reads are bounded by a timeout
/// so a hung model can never block the host process forever.
#[cfg(not(target_arch = "wasm32"))]
pub struct PythonEmbeddingProvider {
    child: std::sync::Mutex<std::process::Child>,
    stdin: std::sync::Mutex<std::process::ChildStdin>,
    rx: std::sync::Mutex<std::sync::mpsc::Receiver<Result<Vec<u8>, String>>>,
    dim: usize,
    timeout: std::time::Duration,
}

#[cfg(not(target_arch = "wasm32"))]
impl PythonEmbeddingProvider {
    /// Spawn `embed.py` with the given HuggingFace model id and read the
    /// dimension header. Python binary, script path and timeout can be
    /// overridden via MICROSCOPE_PYTHON, MICROSCOPE_EMBED_SCRIPT and
    /// MICROSCOPE_EMBED_TIMEOUT_MS respectively.
    pub fn new(model: &str) -> Result<Self, EmbeddingError> {
        let python = std::env::var("MICROSCOPE_PYTHON").unwrap_or_else(|_| "python".to_string());
        let script = std::env::var("MICROSCOPE_EMBED_SCRIPT").unwrap_or_else(|_| {
            let manifest = format!("{}/embed.py", env!("CARGO_MANIFEST_DIR"));
            if std::path::Path::new(&manifest).exists() {
                manifest
            } else {
                std::env::var("MICROSCOPE_HOME")
                    .map(|h| format!("{}/embed.py", h))
                    .unwrap_or_else(|_| "embed.py".to_string())
            }
        });
        let timeout_ms = std::env::var("MICROSCOPE_EMBED_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(120_000);

        let mut child = std::process::Command::new(&python)
            .arg(&script)
            .arg(model)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| EmbeddingError::ApiError(format!("spawn {} {}: {}", python, script, e)))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| EmbeddingError::ApiError("embedding stdin unavailable".into()))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| EmbeddingError::ApiError("embedding stdout unavailable".into()))?;

        // Persistent reader thread: header first, then one vector per line.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::Read;
            let mut header = [0u8; 4];
            let dim = match stdout.read_exact(&mut header) {
                Ok(()) => u32::from_le_bytes(header) as usize,
                Err(e) => {
                    let _ = tx.send(Err(format!("read dim header: {}", e)));
                    return;
                }
            };
            let _ = tx.send(Ok(header.to_vec()));
            let mut buf = vec![0u8; dim * 4];
            loop {
                match stdout.read_exact(&mut buf) {
                    Ok(()) => {
                        if tx.send(Ok(buf.clone())).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(format!("read embedding: {}", e)));
                        break;
                    }
                }
            }
        });

        let timeout = std::time::Duration::from_millis(timeout_ms);
        let header_msg = rx
            .recv_timeout(timeout)
            .map_err(|_| {
                let _ = child.kill();
                EmbeddingError::ApiError(format!(
                    "embedding model '{}' did not initialize within {} ms",
                    model, timeout_ms
                ))
            })?
            .map_err(EmbeddingError::ApiError)?;
        let dim = u32::from_le_bytes(header_msg[0..4].try_into().unwrap()) as usize;

        Ok(Self {
            child: std::sync::Mutex::new(child),
            stdin: std::sync::Mutex::new(stdin),
            rx: std::sync::Mutex::new(rx),
            dim,
            timeout,
        })
    }

    fn read_vector(&self) -> Result<Vec<f32>, EmbeddingError> {
        let rx = self
            .rx
            .lock()
            .map_err(|_| EmbeddingError::ApiError("embedding receiver lock poisoned".into()))?;
        match rx.recv_timeout(self.timeout) {
            Ok(Ok(bytes)) => {
                let mut v = Vec::with_capacity(bytes.len() / 4);
                for chunk in bytes.as_chunks::<4>().0 {
                    v.push(f32::from_le_bytes(*chunk));
                }
                Ok(v)
            }
            Ok(Err(e)) => Err(EmbeddingError::ApiError(e)),
            Err(_) => {
                let mut child = self.child.lock().map_err(|_| {
                    EmbeddingError::ApiError("embedding child lock poisoned".into())
                })?;
                let _ = child.kill();
                Err(EmbeddingError::ApiError(format!(
                    "embedding provider timed out after {} ms",
                    self.timeout.as_millis()
                )))
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for PythonEmbeddingProvider {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl EmbeddingProvider for PythonEmbeddingProvider {
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        use std::io::Write;
        let mut stdin = self
            .stdin
            .lock()
            .map_err(|_| EmbeddingError::ApiError("embedding stdin lock poisoned".into()))?;
        writeln!(stdin, "{}", text)
            .map_err(|e| EmbeddingError::ApiError(format!("write stdin: {}", e)))?;
        stdin
            .flush()
            .map_err(|e| EmbeddingError::ApiError(format!("flush stdin: {}", e)))?;
        drop(stdin);
        self.read_vector()
    }

    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        use std::io::Write;
        let mut stdin = self
            .stdin
            .lock()
            .map_err(|_| EmbeddingError::ApiError("embedding stdin lock poisoned".into()))?;
        for t in texts {
            writeln!(stdin, "{}", t)
                .map_err(|e| EmbeddingError::ApiError(format!("write stdin: {}", e)))?;
        }
        stdin
            .flush()
            .map_err(|e| EmbeddingError::ApiError(format!("flush stdin: {}", e)))?;
        drop(stdin);
        let mut out = Vec::with_capacity(texts.len());
        for _ in texts {
            out.push(self.read_vector()?);
        }
        Ok(out)
    }

    fn dimension(&self) -> usize {
        self.dim
    }
}

/// Run `f` with the configured provider, reusing the previous instance when
/// (provider, model, dimension) is unchanged.
///
/// A long-lived process used to rebuild the provider on every call, and for the
/// candle provider that means re-reading the tokenizer and re-faulting the model
/// weights: measured at 127-137 ms of a recall on the eval index, paid again for
/// every query. The MCP server is the case that matters — one process, many
/// queries — and it was doing exactly that.
///
/// A cache is keyed by the configuration, so a different provider, model or
/// dimension rebuilds it. A construction failure for a real provider exits
/// the process loudly (see `provider_from_config`); nothing here falls back
/// to the mock. A panic inside `f` must not poison the cache for the next call, so the
/// lock recovers rather than propagating.
pub fn with_cached_provider<R>(
    cfg: &crate::config::Embedding,
    idx_dim: usize,
    f: impl FnOnce(&dyn EmbeddingProvider) -> R,
) -> R {
    type Cache = (
        String,
        String,
        Option<String>,
        usize,
        Box<dyn EmbeddingProvider>,
    );
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<Cache>>> = std::sync::OnceLock::new();
    let mut guard = CACHE
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let rebuild = match guard.as_ref() {
        Some((p, m, r, d, _)) => {
            (p, m, r, d) != (&cfg.provider, &cfg.model, &cfg.model_revision, &idx_dim)
        }
        None => true,
    };
    if rebuild {
        *guard = Some((
            cfg.provider.clone(),
            cfg.model.clone(),
            cfg.model_revision.clone(),
            idx_dim,
            provider_from_config(cfg, idx_dim),
        ));
    }
    match guard.as_ref() {
        Some((_, _, _, _, provider)) => f(provider.as_ref()),
        None => unreachable!("the provider was installed above"),
    }
}

/// Build the embedding provider requested by config with an honest fallback:
/// a configured provider that cannot be initialized is reported on stderr
/// instead of silently degrading to the mock. The mock is returned only for
/// an explicit `"mock"` (test-only opt-in); `"none"` returns a provider
/// whose every embed call fails loudly, so disabled semantics can never
/// produce plausible-looking hash vectors.
pub fn provider_from_config(
    cfg: &crate::config::Embedding,
    idx_dim: usize,
) -> Box<dyn EmbeddingProvider> {
    match cfg.provider.as_str() {
        #[cfg(not(target_arch = "wasm32"))]
        "python" => match PythonEmbeddingProvider::new(&cfg.model) {
            Ok(p) => Box::new(p),
            Err(e) => {
                eprintln!(
                    "  ERROR: python embedding provider unavailable: {}\n  \
                     Refusing to fall back to mock: it would silently return \
                     meaningless semantic results.",
                    e
                );
                std::process::exit(2);
            }
        },
        "candle" => {
            #[cfg(feature = "embeddings")]
            {
                match CandleEmbeddingProvider::with_revision(
                    &cfg.model,
                    cfg.model_revision.as_deref(),
                ) {
                    Ok(p) => Box::new(p),
                    Err(e) => {
                        // A silent fallback to the hash-based mock provider
                        // produces plausible-looking but semantically empty
                        // results, and previously it printed a WARN and
                        // continued. That is worse than failing: it makes a
                        // misconfigured build look like a working one.
                        eprintln!(
                            "  ERROR: candle provider '{}' failed to load: {:?}\n  \
                             Rebuild with --features \"native embeddings\", or set \
                             [embedding] provider = \"python\" / \"mock\" explicitly.\n  \
                             Refusing to fall back to mock: it would silently \
                             return meaningless results.",
                            cfg.model, e
                        );
                        std::process::exit(2);
                    }
                }
            }
            #[cfg(not(feature = "embeddings"))]
            {
                eprintln!(
                    "  ERROR: [embedding] provider = \"candle\" requires the \
                     'embeddings' feature, but the binary was built without it.\n  \
                     Rebuild with --features \"native embeddings\", or set \
                     [embedding] provider = \"python\" / \"mock\" explicitly.\n  \
                     Refusing to fall back to mock: it would silently return \
                     meaningless results."
                );
                std::process::exit(2);
            }
        }
        "none" => Box::new(DisabledEmbeddingProvider::new(idx_dim)),
        "mock" => Box::new(MockEmbeddingProvider::new(idx_dim)),
        "bge-small" => {
            #[cfg(feature = "embeddings")]
            {
                // BAAI/bge-small-en-v1.5: 33M params, 384 dim
                // Config is loaded from the model's config.json on first use.
                match CandleEmbeddingProvider::with_config(
                    "BAAI/bge-small-en-v1.5",
                    cfg.model_revision.as_deref(),
                    None,
                    384,
                    cfg.use_gpu,
                ) {
                    Ok(p) => {
                        eprintln!(
                            "  [bge-small] Provider ready (dim=384, use_gpu={})",
                            cfg.use_gpu
                        );
                        Box::new(p)
                    }
                    Err(EmbeddingError::NetworkError) => {
                        eprintln!("  ERROR: [bge-small] Network/model download failed. Check internet / HuggingFace cache. Refusing to fall back to mock provider.");
                        std::process::exit(2);
                    }
                    Err(e) => {
                        eprintln!(
                            "  ERROR: [bge-small] Init failed: {}. Refusing to fall back to mock provider.",
                            e
                        );
                        std::process::exit(2);
                    }
                }
            }
            #[cfg(not(feature = "embeddings"))]
            {
                eprintln!("  ERROR: bge-small requires the 'embeddings' feature. Refusing to fall back to mock provider.");
                std::process::exit(2);
            }
        }
        other => {
            eprintln!(
                "  ERROR: unknown embedding provider '{}'. Refusing to fall back to mock provider.",
                other
            );
            std::process::exit(2);
        }
    }
}

/// Embedding-enhanced block header
#[repr(C, packed)]
pub struct EmbeddedBlockHeader {
    // Original fields
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub zoom: f32,
    pub depth: u8,
    pub layer_id: u8,
    pub data_offset: u32,
    pub data_len: u16,
    pub parent_idx: u32,
    pub child_count: u16,
    pub crc16: [u8; 2], // CRC16-CCITT (0x0000 = no checksum)

    // New embedding fields
    pub embedding_offset: u32, // Offset into embedding file
    pub has_embedding: bool,   // Whether this block has an embedding
}

// ─── Candle-based real embedding provider ────────────
#[cfg(feature = "embeddings")]
fn hf_hub_cache_dir() -> std::path::PathBuf {
    if let Ok(p) = std::env::var("HF_HUB_CACHE") {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return std::path::PathBuf::from(trimmed);
        }
    }
    if let Ok(p) = std::env::var("HF_HOME") {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return std::path::PathBuf::from(trimmed).join("hub");
        }
    }
    if let Ok(p) = std::env::var("XDG_CACHE_HOME") {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            return std::path::PathBuf::from(trimmed)
                .join("huggingface")
                .join("hub");
        }
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".to_string());
    std::path::PathBuf::from(home)
        .join(".cache")
        .join("huggingface")
        .join("hub")
}

#[cfg(feature = "embeddings")]
fn resolve_hf_model_file(
    model_id: &str,
    revision: Option<&str>,
    filename: &str,
) -> Result<std::path::PathBuf, EmbeddingError> {
    let revision = effective_model_revision(model_id, revision);
    if let Some(rev) = revision {
        if !valid_model_revision(rev) {
            return Err(EmbeddingError::ApiError(format!(
                "invalid embedding model_revision '{}': plain token only",
                rev
            )));
        }
    }
    // Pinned revision downloads/reads exactly that snapshot; unpinned
    // models keep the historical `main` behaviour.
    let revision_name = revision.unwrap_or("main");
    let cache_dir = hf_hub_cache_dir();
    let repo_dir = cache_dir.join(format!("models--{}", model_id.replace('/', "--")));
    let snapshots_dir = repo_dir.join("snapshots");

    // 1. Check `refs/<revision>` snapshot if present (hf-hub layout).
    if let Ok(rev) = std::fs::read_to_string(repo_dir.join("refs").join(revision_name)) {
        let rev = rev.trim();
        if !rev.is_empty() && valid_model_revision(rev) {
            let candidate = snapshots_dir.join(rev).join(filename);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }

    // 2. The pinned snapshot directory itself. Any other snapshot is a
    // different model version and must not be substituted silently.
    let main_dir = snapshots_dir.join(revision_name);
    let main_candidate = main_dir.join(filename);
    if main_candidate.is_file() {
        return Ok(main_candidate);
    }
    if revision.is_none() {
        if let Ok(entries) = std::fs::read_dir(&snapshots_dir) {
            for entry in entries.flatten() {
                let candidate = entry.path().join(filename);
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }

    // 3. Download via rustls-backed reqwest (no OpenSSL dependency).
    let url = hf_resolve_url(model_id, revision_name, filename);
    let manual_hint = || {
        format!(
            "If offline or behind a firewall, manually download tokenizer.json, \
             model.safetensors, and config.json from https://huggingface.co/{}/tree/{} \
             and place them in: {}",
            model_id,
            revision_name,
            main_dir.display()
        )
    };

    if let Err(e) = std::fs::create_dir_all(&main_dir) {
        return Err(EmbeddingError::ApiError(format!(
            "cannot create HuggingFace cache dir {}: {}. {}",
            main_dir.display(),
            e,
            manual_hint()
        )));
    }

    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|e| {
            EmbeddingError::ApiError(format!(
                "HTTP client init failed while fetching '{}' for '{}': {}. {}",
                filename,
                model_id,
                e,
                manual_hint()
            ))
        })?;

    let resp = client.get(&url).send().map_err(|e| {
        EmbeddingError::ApiError(format!(
            "failed to download '{}' from {}: {}. {}",
            filename,
            url,
            e,
            manual_hint()
        ))
    })?;

    if !resp.status().is_success() {
        return Err(EmbeddingError::ApiError(format!(
            "HTTP {} while downloading '{}' from {}. {}",
            resp.status(),
            filename,
            url,
            manual_hint()
        )));
    }

    let bytes = resp.bytes().map_err(|e| {
        EmbeddingError::ApiError(format!(
            "failed reading '{}' body from {}: {}. {}",
            filename,
            url,
            e,
            manual_hint()
        ))
    })?;

    let part_path = main_dir.join(format!("{}.part", filename));
    if let Err(e) = std::fs::write(&part_path, &bytes) {
        return Err(EmbeddingError::ApiError(format!(
            "failed writing {}: {}. {}",
            part_path.display(),
            e,
            manual_hint()
        )));
    }
    if let Err(e) = std::fs::rename(&part_path, &main_candidate) {
        let _ = std::fs::remove_file(&part_path);
        return Err(EmbeddingError::ApiError(format!(
            "failed finalizing {}: {}. {}",
            main_candidate.display(),
            e,
            manual_hint()
        )));
    }

    Ok(main_candidate)
}

#[cfg(feature = "embeddings")]
pub struct CandleEmbeddingProvider {
    model: candle_transformers::models::bert::BertModel,
    tokenizer: tokenizers::Tokenizer,
    dim: usize,
    device: candle_core::Device,
}

#[cfg(feature = "embeddings")]
impl CandleEmbeddingProvider {
    pub fn new(model_id: &str) -> Result<Self, EmbeddingError> {
        // 0 means "derive from the model's own config.json (hidden_size)".
        // Hardcoding 768 made every non-BERT-large model fail: the embedding
        // index rejects any vector whose length differs from `dim`, so a
        // 384-dim model such as all-MiniLM-L6-v2 stored zero vectors while the
        // build still reported success.
        Self::with_config(model_id, None, None, 0, false)
    }

    pub fn with_revision(model_id: &str, revision: Option<&str>) -> Result<Self, EmbeddingError> {
        Self::with_config(model_id, revision, None, 0, false)
    }

    /// Create with explicit BERT config (for non-standard models like bge-small).
    pub fn with_config(
        model_id: &str,
        revision: Option<&str>,
        config_override: Option<candle_transformers::models::bert::Config>,
        dim_override: usize,
        use_gpu: bool,
    ) -> Result<Self, EmbeddingError> {
        use candle_core::Device;

        // Lazy GPU activation: try CUDA only if requested and available.
        let device = if use_gpu {
            match Device::cuda_if_available(0) {
                Ok(d) => {
                    eprintln!("  [bge] GPU device: {:?}", d);
                    d
                }
                Err(e) => {
                    eprintln!("  [bge] CUDA unavailable ({}) — falling back to CPU", e);
                    Device::Cpu
                }
            }
        } else {
            Device::Cpu
        };

        // Load tokenizer
        let tokenizer_path = resolve_hf_model_file(model_id, revision, "tokenizer.json")?;
        let tokenizer = tokenizers::Tokenizer::from_file(tokenizer_path)
            .map_err(|e| EmbeddingError::ApiError(format!("tokenizer load: {}", e)))?;

        // Load model weights
        let weights_path = resolve_hf_model_file(model_id, revision, "model.safetensors")?;
        // Safety: safetensors file is valid and will remain mapped for the lifetime of the model
        let vb = unsafe {
            candle_nn::VarBuilder::from_mmaped_safetensors(
                &[weights_path],
                candle_core::DType::F32,
                &device,
            )
        }
        .map_err(|e| EmbeddingError::ApiError(format!("varbuilder: {}", e)))?;

        // Load config: either from override, or from model's config.json
        let config_path = if config_override.is_none() || dim_override == 0 {
            Some(resolve_hf_model_file(model_id, revision, "config.json")?)
        } else {
            None
        };
        let config = if let Some(cfg) = config_override {
            cfg
        } else {
            let config_path = config_path.as_ref().expect("resolved above");
            let config_str = std::fs::read_to_string(config_path)
                .map_err(|e| EmbeddingError::ApiError(format!("config read: {}", e)))?;
            serde_json::from_str(&config_str)
                .map_err(|e| EmbeddingError::ApiError(format!("config parse: {}", e)))?
        };
        // Derive the embedding width from the model's own config.json.
        // `candle_transformers`' Config keeps hidden_size private, and
        // hardcoding a width breaks every model that is not BERT-large: the
        // embedding index rejects vectors whose length differs from `dim`, so
        // a 384-dim model (all-MiniLM-L6-v2) stored zero vectors and the build
        // still reported success.
        let declared_dim: usize = if dim_override > 0 {
            dim_override
        } else {
            // Re-read the raw JSON: the typed Config does not expose hidden_size.
            let raw = config_path
                .as_ref()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .and_then(|v| v.get("hidden_size").and_then(|h| h.as_u64()))
                .ok_or_else(|| {
                    EmbeddingError::ApiError(
                        "cannot determine embedding dimension: config.json has no \
                         hidden_size, and no dim override was given"
                            .into(),
                    )
                })?;
            raw as usize
        };
        if declared_dim == 0 {
            return Err(EmbeddingError::ApiError(
                "embedding dimension resolved to 0".into(),
            ));
        }

        let model = candle_transformers::models::bert::BertModel::load(vb, &config)
            .map_err(|e| EmbeddingError::ApiError(format!("model load: {}", e)))?;

        Ok(Self {
            model,
            tokenizer,
            dim: declared_dim,
            device,
        })
    }

    fn embed_inner(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        use candle_core::Tensor;

        let encoding = self
            .tokenizer
            .encode(text, true)
            .map_err(|e| EmbeddingError::ApiError(format!("tokenize: {}", e)))?;

        // The tokenizer pads to 512 (the model max), and candle's
        // BertModel::forward takes no attention mask -- it never constructs
        // one. So a padded sequence was attended to and then mean-pooled over
        // all 512 positions: five real tokens and 507 [PAD]. That made every
        // embedding ~99% padding, which is why the stored vectors score
        // 0.32-0.37 against the reference model where a correct implementation
        // scores 1.0, while still being perfectly self-consistent (the same
        // text always gave the same padding-dominated vector, so every
        // consistency check passed).
        //
        // Trimming to the real length before the forward fixes both halves at
        // once: the encoder no longer attends to padding, and the mean is over
        // real tokens only. The attention mask is the source of truth for how
        // long the real sequence is, because the ids alone cannot tell a
        // genuine [PAD] from padding.
        let mask = encoding.get_attention_mask();
        let real_len = mask.iter().filter(|&&m| m != 0).count().max(1);
        let all_ids = encoding.get_ids();
        let all_type_ids = encoding.get_type_ids();
        let ids = &all_ids[..real_len.min(all_ids.len())];
        let type_ids = &all_type_ids[..real_len.min(all_type_ids.len())];
        let len = ids.len();

        // Diagnostic: `MICROSCOPE_EMBED_DEBUG=<path>` appends the token ids
        // and the input text for every embed, so the tokenizer can be compared
        // against a reference implementation. This exists because the provider
        // is internally consistent and still does not reproduce the model it
        // loads -- the stored vectors score 0.32-0.37 against the reference
        // all-MiniLM-L6-v2 embedding of the same text, where a correct
        // implementation scores 1.0. Nothing here runs unless the variable is
        // set, and nothing here can influence the result.
        if let Ok(path) = std::env::var("MICROSCOPE_EMBED_DEBUG") {
            use std::io::Write as _;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let _ = writeln!(f, "ids\t{:?}\ttext\t{:?}", ids, text);
            }
        }

        let input_ids = Tensor::new(ids, &self.device)
            .map_err(|e| EmbeddingError::ApiError(e.to_string()))?
            .reshape((1, len))
            .map_err(|e| EmbeddingError::ApiError(e.to_string()))?;
        let token_type_ids = Tensor::new(type_ids, &self.device)
            .map_err(|e| EmbeddingError::ApiError(e.to_string()))?
            .reshape((1, len))
            .map_err(|e| EmbeddingError::ApiError(e.to_string()))?;

        let output = self
            .model
            .forward(&input_ids, &token_type_ids)
            .map_err(|e| EmbeddingError::ApiError(format!("forward: {}", e)))?;

        // Mean pooling over real content tokens only.
        //
        // Averaging every position included [CLS] and [SEP].  The reference
        // Sentence-Transformers implementation excludes special tokens from
        // mean pooling, so the native provider was systematically a different
        // encoder from the reference even with identical weights.  The
        // difference was measurable on the 318-query long-horizon suite.
        //
        // The attention mask removes padding; the special-token mask removes
        // [CLS]/[SEP].  Both are needed: padding is fake input, while special
        // tokens are control markers, not sentence content.
        let special_mask = encoding.get_special_tokens_mask();
        let pool_weights: Vec<f32> = mask
            .iter()
            .zip(special_mask.iter())
            .map(|(&attention, &special)| {
                if attention != 0 && special == 0 {
                    1.0
                } else {
                    0.0
                }
            })
            .collect();
        let weight_sum: f32 = pool_weights.iter().sum();
        if weight_sum <= 0.0 {
            return Err(EmbeddingError::ApiError(
                "input contained no poolable content tokens".into(),
            ));
        }
        let hidden = output
            .to_vec3::<f32>()
            .map_err(|e| EmbeddingError::ApiError(format!("to_vec3: {}", e)))?;
        let sequence = hidden
            .first()
            .ok_or_else(|| EmbeddingError::ApiError("empty model output".into()))?;
        let mut embedding = vec![0.0f32; sequence.first().map(|row| row.len()).unwrap_or(0)];
        for (position, row) in sequence.iter().enumerate() {
            let weight = pool_weights.get(position).copied().unwrap_or(0.0);
            if weight == 0.0 {
                continue;
            }
            for (target, value) in embedding.iter_mut().zip(row.iter()) {
                *target += value * weight;
            }
        }
        for value in &mut embedding {
            *value /= weight_sum;
        }

        // L2 normalize
        let norm: f32 = embedding.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            for val in &mut embedding {
                *val /= norm;
            }
        }

        Ok(embedding)
    }
}

#[cfg(feature = "embeddings")]
impl EmbeddingProvider for CandleEmbeddingProvider {
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        self.embed_inner(text)
    }

    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        texts.iter().map(|t| self.embed_inner(t)).collect()
    }

    fn dimension(&self) -> usize {
        self.dim
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoder_revision_changes_provider_fingerprint() {
        let old = provider_fingerprint_with_revision(
            "candle",
            "paraphrase-multilingual-MiniLM-L12-v2",
            "bert-mean-pool-all-v1",
        );
        let current = provider_fingerprint("candle", "paraphrase-multilingual-MiniLM-L12-v2");
        assert_ne!(
            old, current,
            "old and corrected pooling revisions must not share an embedding index"
        );
    }

    #[test]
    fn default_model_download_is_pinned_not_main() {
        // Teknium review: first-use Hugging Face download must be a
        // fixed version, and a configured revision must win over the pin.
        assert_eq!(
            effective_model_revision(DEFAULT_MODEL_ID, None),
            Some(DEFAULT_MODEL_REVISION)
        );
        assert_eq!(
            effective_model_revision(DEFAULT_MODEL_ID, Some("abc123")),
            Some("abc123")
        );
        assert_eq!(effective_model_revision("other/model", None), None);
        let url = hf_resolve_url(DEFAULT_MODEL_ID, DEFAULT_MODEL_REVISION, "config.json");
        assert!(url.contains(&format!("/resolve/{}/", DEFAULT_MODEL_REVISION)));
        assert!(!url.contains("/resolve/main/"));
        assert!(valid_model_revision(DEFAULT_MODEL_REVISION));
        assert!(!valid_model_revision("../escape"));
        assert!(!valid_model_revision("a/b"));
        assert!(!valid_model_revision(""));
    }

    #[test]
    fn test_cosine_similarity() {
        let a = vec![1.0, 0.0, 0.0];
        let b = vec![1.0, 0.0, 0.0];
        assert!((cosine_similarity_scalar(&a, &b) - 1.0).abs() < 0.001);

        let c = vec![0.0, 1.0, 0.0];
        assert!((cosine_similarity_scalar(&a, &c) - 0.0).abs() < 0.001);

        let d = vec![-1.0, 0.0, 0.0];
        assert!((cosine_similarity_scalar(&a, &d) - -1.0).abs() < 0.001);
    }

    #[test]
    fn test_mock_embeddings() {
        let provider = MockEmbeddingProvider::new(128);
        let embedding = provider.embed("test text").unwrap();

        assert_eq!(embedding.len(), 128);

        // Check normalization
        let norm: f32 = embedding.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 0.001);
    }

    #[test]
    fn provider_none_fails_closed_instead_of_hash_vectors() {
        let cfg = crate::config::Embedding {
            provider: "none".to_string(),
            dim: 128,
            ..crate::config::Embedding::default()
        };
        let provider = provider_from_config(&cfg, 128);
        assert!(provider.embed("test text").is_err());
        assert!(provider.embed_batch(&["a".to_string()]).is_err());
    }

    #[test]
    fn provider_mock_is_explicit_only_and_still_works() {
        let cfg = crate::config::Embedding {
            provider: "mock".to_string(),
            dim: 128,
            ..crate::config::Embedding::default()
        };
        let provider = provider_from_config(&cfg, 128);
        assert_eq!(provider.embed("test text").unwrap().len(), 128);
    }

    #[test]
    fn test_embedding_cache() {
        let mut cache = EmbeddingCache::new(3);
        let embedding = vec![1.0, 0.0, 0.0];

        cache.insert("test".to_string(), embedding.clone());
        assert!(cache.contains("test"));
        assert_eq!(cache.get("test"), Some(&embedding));
    }
}
