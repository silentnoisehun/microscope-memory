//! AI Adapter for direct binary communication with Microscope Memory.
//!
//! Provides a high-performance interface for AI systems to interact with the memory
//! using fixed 256-byte binary commands over Unix domain sockets or named pipes.
//!
//! Zero-JSON, zero-copy, zero-latency communication protocol.
//!
//! **Wired in as an explicit local command only** (2026-12-17, at Máté's
//! request): `microscope-mem ai-adapter [--socket <path>]` starts the
//! listener; nothing auto-starts it and it never opens a network port —
//! Unix domain socket on Unix (mode 0600; a pre-existing non-socket file at
//! the path is refused, never deleted), named pipe on Windows. There is no
//! authentication beyond filesystem permissions: anyone who can connect can
//! read blocks, append memories and record activations, so treat the socket
//! path like the memory files themselves.
//!
//! Op codes: 0 read block, 1 write (append log; joins the Merkle tree at the
//! next rebuild, like every append), 2 learn (Hebbian activation),
//! 3 flush (apply any pending incremental Merkle update, reply with root),
//! 4 Merkle root. Error replies use op code 255 with `[len][UTF-8 message]`.
//! A connection may carry any number of sequential 256-byte commands.
//!
//! The incremental Merkle path (`update_merkle_tree`) rehashes dirty leaves
//! from the current index data, recomputes only their paths to the root, and
//! rewrites `merkle.bin` plus the root stored in `meta.bin` atomically. Any
//! failure leaves the dirty set intact, so a stale root can never be
//! reported as freshly verified.

use crate::config::Config;
use crate::reader::MicroscopeReader;
use crate::{store_memory, LAYER_NAMES};
use std::path::Path;
use std::sync::Arc;
#[cfg(unix)]
use std::{io::Read, io::Write};

// ─── Binary Protocol Definition ──────────────────────────

/// Fixed 256-byte binary command structure for AI communication.
/// Repr(C) ensures consistent layout across platforms.
#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct AICommand {
    pub block_id: u64,      // Block identifier (0 for new blocks)
    pub weight_delta: f32,  // Learning weight delta for Hebbian updates
    pub op_code: u8,        // 0: Read, 1: Write, 2: Learn/Drift
    pub layer: u8,          // Target layer (0-9)
    pub payload: [u8; 242], // Data payload (fits in 256 bytes total)
}

impl AICommand {
    /// Create a new read command
    pub fn read(layer: u8, block_id: u64) -> Self {
        Self {
            op_code: 0,
            layer,
            block_id,
            weight_delta: 0.0,
            payload: [0; 242],
        }
    }

    /// Create a new write command
    pub fn write(layer: u8, block_id: u64, data: &[u8]) -> Self {
        let mut payload = [0u8; 242];
        let len = data.len().min(242);
        payload[..len].copy_from_slice(&data[..len]);

        Self {
            op_code: 1,
            layer,
            block_id,
            weight_delta: 0.0,
            payload,
        }
    }

    /// Create a learning/drift command
    pub fn learn(block_id: u64, weight_delta: f32) -> Self {
        Self {
            op_code: 2,
            layer: 0,
            block_id,
            weight_delta,
            payload: [0; 242],
        }
    }

    /// Wire layout, little-endian, exactly 256 bytes:
    /// `[0..8] block_id u64, [8..12] weight_delta f32, [12] op_code,
    /// [13] layer, [14..256] payload`. Serialised field by field — never by
    /// transmuting the struct, whose alignment the wire does not guarantee.
    pub fn to_bytes(&self) -> [u8; 256] {
        let mut buf = [0u8; 256];
        buf[0..8].copy_from_slice(&self.block_id.to_le_bytes());
        buf[8..12].copy_from_slice(&self.weight_delta.to_le_bytes());
        buf[12] = self.op_code;
        buf[13] = self.layer;
        buf[14..256].copy_from_slice(&self.payload);
        buf
    }

    pub fn from_bytes(buf: &[u8; 256]) -> Self {
        let mut payload = [0u8; 242];
        payload.copy_from_slice(&buf[14..256]);
        Self {
            block_id: u64::from_le_bytes(buf[0..8].try_into().unwrap()),
            weight_delta: f32::from_le_bytes(buf[8..12].try_into().unwrap()),
            op_code: buf[12],
            layer: buf[13],
            payload,
        }
    }
}

impl Default for AICommand {
    fn default() -> Self {
        Self {
            op_code: 0,
            layer: 0,
            block_id: 0,
            weight_delta: 0.0,
            payload: [0; 242],
        }
    }
}

const _: () = assert!(std::mem::size_of::<AICommand>() == 256);

// ─── AI Adapter Implementation ───────────────────────────

/// High-performance AI adapter for binary protocol communication.
pub struct AIAdapter {
    config: Arc<Config>,
    reader: Arc<MicroscopeReader>,
    dirty_blocks: std::collections::HashSet<u64>, // Blocks that need Merkle update
    command_count: usize,                         // Commands processed since last Merkle update
}

impl AIAdapter {
    /// Create a new AI adapter with the given configuration.
    pub fn new(config: Config) -> Result<Self, String> {
        let reader = MicroscopeReader::open(&config)?;
        Ok(Self {
            config: Arc::new(config),
            reader: Arc::new(reader),
            dirty_blocks: std::collections::HashSet::new(),
            command_count: 0,
        })
    }

    /// Process an AI command and return a response.
    pub fn process_command(&mut self, cmd: AICommand) -> Result<AICommand, String> {
        self.command_count += 1;

        let result = match cmd.op_code {
            0 => self.handle_read(cmd),
            1 => self.handle_write(cmd),
            2 => self.handle_learn(cmd),
            3 => self.handle_flush(cmd),
            4 => self.handle_root(cmd),
            _ => Err(format!("Unknown op_code: {}", cmd.op_code)),
        };

        // Lazy Merkle update: batch updates every 100 commands or when explicitly requested
        if self.command_count.is_multiple_of(100) && !self.dirty_blocks.is_empty() {
            self.update_merkle_tree()?;
        }

        result
    }

    /// Handle read operations.
    fn handle_read(&self, cmd: AICommand) -> Result<AICommand, String> {
        if cmd.block_id as usize >= self.reader.block_count {
            return Err("Block ID out of range".to_string());
        }

        let text = self.reader.text(cmd.block_id as usize);
        let data = text.as_bytes();
        let mut response = AICommand {
            op_code: 0, // Read response
            layer: cmd.layer,
            block_id: cmd.block_id,
            ..AICommand::default()
        };
        let len = data.len().min(242);
        response.payload[..len].copy_from_slice(&data[..len]);

        Ok(response)
    }

    /// Handle write operations.
    /// The payload format is: [1 byte length][UTF-8 text bytes].
    /// The text is stored into the append log via store_memory, using the
    /// layer encoded in cmd.layer and a default importance of 5.
    fn handle_write(&mut self, cmd: AICommand) -> Result<AICommand, String> {
        let len = cmd.payload[0] as usize;
        if len == 0 || len > 241 {
            return Err("Invalid payload length".to_string());
        }
        let text = String::from_utf8(cmd.payload[1..1 + len].to_vec())
            .map_err(|e| format!("Invalid UTF-8 payload: {}", e))?;
        if text.trim().is_empty() {
            return Err("Empty memory text".to_string());
        }
        // An unknown layer is an error, never a silent reroute: the caller
        // must learn where its memory did NOT go.
        let layer_name = LAYER_NAMES
            .get(cmd.layer as usize)
            .copied()
            .ok_or_else(|| format!("Unknown layer id: {}", cmd.layer))?;

        store_memory(
            &self.config,
            &text,
            layer_name,
            5, // default importance
        )?;

        // No Merkle dirty marking: appends and Hebbian state are not
        // Merkle leaves; appends join the tree at the next rebuild.

        Ok(AICommand {
            op_code: 1, // Write response
            layer: cmd.layer,
            block_id: cmd.block_id,
            ..AICommand::default()
        })
    }

    /// Handle learning/drift operations.
    /// Records a Hebbian activation for the given block with the supplied weight delta.
    fn handle_learn(&mut self, cmd: AICommand) -> Result<AICommand, String> {
        use crate::hebbian::HebbianState;

        if cmd.block_id as usize >= self.reader.block_count {
            return Err("Block ID out of range".to_string());
        }
        if !cmd.weight_delta.is_finite() || cmd.weight_delta.abs() > 1.0 {
            return Err("weight_delta must be finite and within [-1, 1]".to_string());
        }

        let mut state = HebbianState::load_or_init(
            Path::new(&self.config.paths.output_dir),
            self.reader.block_count,
        );

        let block_idx = cmd.block_id as u32;
        let query_hash = cmd.block_id; // use block id as query identifier
        state.record_activation(&[(block_idx, cmd.weight_delta)], query_hash);

        state.save(Path::new(&self.config.paths.output_dir))?;

        // No Merkle dirty marking: Hebbian state is not a Merkle leaf.

        Ok(AICommand {
            op_code: 2, // Learn response
            layer: cmd.layer,
            block_id: cmd.block_id,
            ..AICommand::default()
        })
    }

    /// Flush: apply any pending incremental Merkle update, reply with root.
    fn handle_flush(&mut self, cmd: AICommand) -> Result<AICommand, String> {
        self.update_merkle_tree()?;
        self.root_response(cmd)
    }

    /// Root: reply with the current Merkle root, changing nothing.
    fn handle_root(&self, cmd: AICommand) -> Result<AICommand, String> {
        self.root_response(cmd)
    }

    fn root_response(&self, cmd: AICommand) -> Result<AICommand, String> {
        let root = self.current_merkle_root()?;
        let mut response = AICommand {
            op_code: cmd.op_code,
            layer: cmd.layer,
            block_id: cmd.block_id,
            ..AICommand::default()
        };
        response.payload[..32].copy_from_slice(&root);
        Ok(response)
    }

    /// Force immediate Merkle tree update for dirty blocks.
    ///
    /// Each dirty leaf is rehashed from the block's current raw bytes in the
    /// index and only its path to the root is recomputed
    /// (`MerkleTree::update_leaf`, identical to a full rebuild). The updated
    /// tree is written to `merkle.bin` and the new root into `meta.bin`,
    /// both atomically; the dirty set is cleared only after both writes
    /// succeed. On any error the dirty set survives untouched, so a stale
    /// root is never reported as freshly verified and a retry is idempotent.
    pub fn update_merkle_tree(&mut self) -> Result<(), String> {
        if self.dirty_blocks.is_empty() {
            return Ok(());
        }
        let output_dir = Path::new(&self.config.paths.output_dir);
        let merkle_path = output_dir.join("merkle.bin");
        let merkle_data =
            std::fs::read(&merkle_path).map_err(|e| format!("Failed to read merkle.bin: {}", e))?;
        let mut tree = crate::merkle::MerkleTree::from_bytes(&merkle_data)
            .ok_or("Invalid merkle.bin format")?;
        if tree.leaf_count != self.reader.block_count {
            return Err(format!(
                "merkle.bin has {} leaves but the index has {} blocks; rebuild before updating",
                tree.leaf_count, self.reader.block_count
            ));
        }

        // Sorted for a deterministic update order; all validation happens
        // before any file is written.
        let mut dirty: Vec<u64> = self.dirty_blocks.iter().copied().collect();
        dirty.sort_unstable();
        for block_id in dirty {
            let index = usize::try_from(block_id)
                .map_err(|_| format!("dirty block id {block_id} does not fit usize"))?;
            if index >= self.reader.block_count {
                return Err(format!(
                    "dirty block {index} out of range ({} blocks)",
                    self.reader.block_count
                ));
            }
            let header = self.reader.header(index);
            let start = header.data_offset as usize;
            let end = start
                .checked_add(header.data_len as usize)
                .ok_or_else(|| format!("dirty block {index} data range overflows"))?;
            if end > self.reader.data.len() {
                return Err(format!(
                    "dirty block {index} data range {start}..{end} exceeds data.bin ({} bytes)",
                    self.reader.data.len()
                ));
            }
            // Raw bytes, not reader.text(): the leaf is the stored data
            // exactly as build hashed it, empty blocks included.
            if !tree.update_leaf(index, &self.reader.data[start..end]) {
                return Err(format!(
                    "merkle.bin node layout does not match {} leaves",
                    tree.leaf_count
                ));
            }
        }

        crate::atomic_write::write_atomic(&merkle_path, &tree.to_bytes())?;

        // meta.bin stores the same root; leaving it stale would make
        // `verify` report corruption. Older metas without a root slot are
        // left alone.
        let meta_path = output_dir.join("meta.bin");
        if let Ok(mut meta) = std::fs::read(&meta_path) {
            let root_offset = crate::META_HEADER_SIZE + 9 * crate::DEPTH_ENTRY_SIZE;
            let has_root = meta.len() >= root_offset + 32
                && matches!(&meta[0..4], b"MSC2" | b"MSC3" | b"MSC4");
            if has_root {
                meta[root_offset..root_offset + 32].copy_from_slice(&tree.root);
                crate::atomic_write::write_atomic(&meta_path, &meta)?;
            }
        }

        self.dirty_blocks.clear();
        Ok(())
    }

    /// Get current Merkle root for integrity verification.
    pub fn current_merkle_root(&self) -> Result<[u8; 32], String> {
        let output_dir = Path::new(&self.config.paths.output_dir);
        let merkle_data = std::fs::read(output_dir.join("merkle.bin"))
            .map_err(|e| format!("Failed to read merkle.bin: {}", e))?;
        let tree = crate::merkle::MerkleTree::from_bytes(&merkle_data)
            .ok_or("Invalid merkle.bin format")?;
        Ok(tree.root)
    }
}

// ─── Windows Named Pipe Implementation ──────────────────

#[cfg(windows)]
mod windows_pipe {
    use std::ffi::CString;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile, PIPE_ACCESS_DUPLEX};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeA, DisconnectNamedPipe, PIPE_READMODE_MESSAGE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT,
    };

    pub struct NamedPipeListener {
        handle: HANDLE,
    }

    impl NamedPipeListener {
        pub fn new(name: &str) -> Result<Self, String> {
            // Ensure pipe name uses Windows named pipe format
            let pipe_name = if name.starts_with("\\\\.\\pipe\\") {
                name.to_string()
            } else {
                format!("\\\\.\\pipe\\{}", name)
            };
            let c_name =
                CString::new(pipe_name).map_err(|e| format!("Invalid pipe name: {}", e))?;

            let handle = unsafe {
                CreateNamedPipeA(
                    c_name.as_ptr() as *const u8,
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_MESSAGE
                        | PIPE_READMODE_MESSAGE
                        | PIPE_WAIT
                        | PIPE_REJECT_REMOTE_CLIENTS,
                    1,                // max instances
                    256,              // out buffer
                    256,              // in buffer
                    0,                // default timeout
                    std::ptr::null(), // no security attrs
                )
            };

            if handle == INVALID_HANDLE_VALUE {
                return Err("Failed to create named pipe".to_string());
            }

            Ok(Self { handle })
        }

        pub fn accept(&self) -> Result<NamedPipeConnection, String> {
            let connected = unsafe { ConnectNamedPipe(self.handle, std::ptr::null_mut()) };
            if connected == 0 {
                // Client may already be connected; GetLastError would tell, but we proceed
            }
            Ok(NamedPipeConnection {
                handle: self.handle,
            })
        }
    }

    impl Drop for NamedPipeListener {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }

    pub struct NamedPipeConnection {
        handle: HANDLE,
    }

    impl NamedPipeConnection {
        pub fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), String> {
            let mut total = 0usize;
            while total < buf.len() {
                let mut read = 0u32;
                let ok = unsafe {
                    ReadFile(
                        self.handle,
                        buf.as_mut_ptr().add(total),
                        (buf.len() - total) as u32,
                        &mut read,
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err("ReadFile failed".to_string());
                }
                if read == 0 {
                    return Err("Pipe closed".to_string());
                }
                total += read as usize;
            }
            Ok(())
        }

        pub fn write_all(&mut self, buf: &[u8]) -> Result<(), String> {
            let mut total = 0usize;
            while total < buf.len() {
                let mut written = 0u32;
                let ok = unsafe {
                    WriteFile(
                        self.handle,
                        buf.as_ptr().add(total),
                        (buf.len() - total) as u32,
                        &mut written,
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err("WriteFile failed".to_string());
                }
                total += written as usize;
            }
            Ok(())
        }
    }

    impl Drop for NamedPipeConnection {
        fn drop(&mut self) {
            unsafe {
                DisconnectNamedPipe(self.handle);
            }
        }
    }
} // ─── Cross-Platform Socket Listener ─────────────────────

/// Platform-specific socket listener for AI communication.
pub struct AISocketListener {
    #[cfg(unix)]
    listener: std::os::unix::net::UnixListener,
    #[cfg(windows)]
    listener: windows_pipe::NamedPipeListener,
}

impl AISocketListener {
    /// Create a new socket listener at the given path.
    #[cfg(unix)]
    pub fn new(path: &str) -> Result<Self, String> {
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};

        // A stale socket file may be replaced; anything else at the path
        // (a regular file, a directory) is refused, never deleted.
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_socket() => {
                std::fs::remove_file(path)
                    .map_err(|e| format!("Failed to remove stale socket {path}: {e}"))?;
            }
            Ok(_) => {
                return Err(format!(
                    "Refusing to bind ai-adapter socket over existing non-socket path: {path}"
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Failed to inspect socket path {path}: {e}")),
        }

        let listener = std::os::unix::net::UnixListener::bind(path)
            .map_err(|e| format!("Failed to bind Unix socket: {}", e))?;
        // Owner-only: connecting grants read/write access to memory.
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("Failed to restrict socket permissions: {}", e))?;

        Ok(Self { listener })
    }

    #[cfg(windows)]
    pub fn new(path: &str) -> Result<Self, String> {
        let listener = windows_pipe::NamedPipeListener::new(path)
            .map_err(|e| format!("Failed to create named pipe listener: {}", e))?;
        Ok(Self { listener })
    }

    /// Accept incoming connections and handle commands until killed.
    /// Each connection may carry sequential 256-byte commands; a clean
    /// close between commands ends the connection, not the listener.
    pub fn listen(&self, adapter: &mut AIAdapter) -> Result<(), String> {
        #[cfg(unix)]
        {
            for stream in self.listener.incoming() {
                let mut stream = match stream {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("ai-adapter connection error: {}", e);
                        continue;
                    }
                };
                loop {
                    let mut buffer = [0u8; 256];
                    match stream.read_exact(&mut buffer) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                        Err(e) => {
                            eprintln!("ai-adapter read error: {}", e);
                            break;
                        }
                    }
                    let response = respond(adapter, AICommand::from_bytes(&buffer));
                    if let Err(e) = stream.write_all(&response.to_bytes()) {
                        eprintln!("ai-adapter write error: {}", e);
                        break;
                    }
                }
            }
        }

        #[cfg(windows)]
        {
            loop {
                let mut conn = match self.listener.accept() {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("ai-adapter connection error: {}", e);
                        continue;
                    }
                };
                loop {
                    let mut buffer = [0u8; 256];
                    if conn.read_exact(&mut buffer).is_err() {
                        break;
                    }
                    let response = respond(adapter, AICommand::from_bytes(&buffer));
                    if conn.write_all(&response.to_bytes()).is_err() {
                        break;
                    }
                }
            }
        }

        #[cfg(not(windows))]
        Ok(())
    }
}

/// One command in, one response out; errors become op 255 with the message
/// in the payload as `[len][UTF-8]`, so the caller learns what failed.
fn respond(adapter: &mut AIAdapter, cmd: AICommand) -> AICommand {
    match adapter.process_command(cmd) {
        Ok(response) => response,
        Err(e) => {
            eprintln!("ai-adapter command error: {}", e);
            let mut response = AICommand {
                op_code: 255,
                ..AICommand::default()
            };
            let msg = e.as_bytes();
            let len = msg.len().min(241);
            response.payload[0] = len as u8;
            response.payload[1..1 + len].copy_from_slice(&msg[..len]);
            response
        }
    }
}

// ─── Tests ──────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn test_config() -> Config {
        let mut config = Config::default();
        config.paths.output_dir = "test_output".to_string();
        config.paths.layers_dir = "test_layers".to_string();
        config
    }

    #[test]
    fn test_ai_command_creation() {
        let read_cmd = AICommand::read(1, 42);
        assert_eq!(read_cmd.op_code, 0);
        assert_eq!(read_cmd.layer, 1);
        assert_eq!(read_cmd.block_id, 42);

        let write_cmd = AICommand::write(2, 0, b"Hello AI");
        assert_eq!(write_cmd.op_code, 1);
        assert_eq!(write_cmd.layer, 2);
        assert_eq!(write_cmd.payload[0], b'H');
    }

    #[test]
    fn wire_layout_roundtrip() {
        let mut cmd = AICommand::learn(0x0102_0304_0506_0708, -0.25);
        cmd.layer = 7;
        cmd.payload[0] = 3;
        cmd.payload[1..4].copy_from_slice(b"abc");
        let bytes = cmd.to_bytes();
        assert_eq!(&bytes[0..8], &cmd.block_id.to_le_bytes());
        assert_eq!(bytes[12], 2);
        assert_eq!(bytes[13], 7);
        let back = AICommand::from_bytes(&bytes);
        assert_eq!(back.block_id, cmd.block_id);
        assert_eq!(back.weight_delta, cmd.weight_delta);
        assert_eq!(back.op_code, cmd.op_code);
        assert_eq!(back.layer, cmd.layer);
        assert_eq!(back.payload, cmd.payload);
    }

    #[cfg(unix)]
    #[test]
    fn listener_refuses_to_delete_regular_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("not-a-socket.txt");
        std::fs::write(&path, "fontos fájl").unwrap();
        let err = AISocketListener::new(path.to_str().unwrap())
            .err()
            .expect("must refuse");
        assert!(err.contains("Refusing"), "err: {err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "fontos fájl");
    }

    #[test]
    fn test_ai_adapter_creation() {
        // This test requires actual built memory files
        // For now, just test that the struct can be created
        let _config = test_config();
        // Note: This will fail without actual memory files
        // let adapter = AIAdapter::new(config);
        // assert!(adapter.is_ok());
    }

    #[test]
    fn update_merkle_tree_updates_dirty_blocks_and_stays_honest_on_error() {
        let tmp = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        config.paths.layers_dir = tmp.path().join("layers").to_string_lossy().to_string();
        config.paths.output_dir = tmp.path().join("data").to_string_lossy().to_string();
        config.memory_layers.layers = vec!["long_term".to_string()];
        config.embedding.provider = "none".to_string();
        std::fs::create_dir_all(&config.paths.layers_dir).unwrap();
        std::fs::write(
            std::path::Path::new(&config.paths.layers_dir).join("long_term.txt"),
            "Első emlék a Merkle-frissítéshez.\n\nMásodik emlék, másik levél.",
        )
        .unwrap();
        crate::build::build(&config, true, true).unwrap();
        let output_dir = std::path::PathBuf::from(&config.paths.output_dir);

        let mut adapter = AIAdapter::new(config).unwrap();
        assert!(adapter.reader.block_count > 0);

        // Clean state: no pending work, Ok.
        assert!(adapter.update_merkle_tree().is_ok());

        // Dirty valid block: incremental update succeeds, clears the dirty
        // set, and merkle.bin / meta.bin agree on the root afterwards.
        adapter.dirty_blocks.insert(0);
        adapter.update_merkle_tree().unwrap();
        assert!(adapter.dirty_blocks.is_empty());
        let root = adapter.current_merkle_root().unwrap();
        let meta = std::fs::read(output_dir.join("meta.bin")).unwrap();
        let root_offset = crate::META_HEADER_SIZE + 9 * crate::DEPTH_ENTRY_SIZE;
        assert_eq!(&meta[root_offset..root_offset + 32], &root);

        // Dirty out-of-range block: must fail loudly and must NOT clear the
        // dirty set — a stale root is never reported as freshly verified.
        adapter.dirty_blocks.insert(999_999);
        let err = adapter.update_merkle_tree().unwrap_err();
        assert!(err.contains("out of range"), "err: {err}");
        assert!(
            adapter.dirty_blocks.contains(&999_999),
            "dirty set must survive a failed update"
        );
    }
}
