//! AI Integration Tests
//!
//! Tests the AI Adapter functionality for binary protocol communication.

use microscope_memory::ai_adapter::{AIAdapter, AICommand};
use microscope_memory::config::Config;

fn setup_test_memory() -> (tempfile::TempDir, Config) {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let output_dir = tmp.path().join("data");
    let layers_dir = tmp.path().join("layers");
    std::fs::create_dir_all(&output_dir).unwrap();
    std::fs::create_dir_all(&layers_dir).unwrap();

    // Create test layer file
    let layer_content = "Rust programming language for systems development.\n\nMemory management with ownership and borrowing.\n\nMicroscope Memory: hierarchical cognitive storage.";
    std::fs::write(layers_dir.join("long_term.txt"), layer_content).unwrap();

    let mut config = Config::default();
    config.paths.layers_dir = layers_dir.to_string_lossy().to_string();
    config.paths.output_dir = output_dir.to_string_lossy().to_string();
    config.paths.temp_dir = tmp.path().join("tmp").to_string_lossy().to_string();
    config.memory_layers.layers = vec!["long_term".to_string()];
    config.embedding.provider = "mock".to_string();

    // Build the memory
    microscope_memory::build::build(&config, true, true).expect("Failed to build test memory");

    (tmp, config)
}

#[test]
fn test_ai_adapter_read_operations() {
    let (_tmp, config) = setup_test_memory();
    let mut adapter = AIAdapter::new(config).expect("Failed to create AI adapter");

    // Test reading block 0
    let cmd = AICommand::read(1, 0);
    let result = adapter.process_command(cmd);
    assert!(result.is_ok());
    let response = result.unwrap();
    assert_eq!(response.op_code, 0); // Read response
    assert_eq!(response.block_id, 0);

    // The response should contain valid data
    assert!(response.payload.len() == 242); // Should be full payload size
}

#[test]
fn test_ai_adapter_write_operations() {
    let (_tmp, config) = setup_test_memory();
    let mut adapter = AIAdapter::new(config).expect("Failed to create AI adapter");

    // Test write command: payload is stored via the append log
    let mut payload = [0u8; 242];
    let text = b"Test data";
    payload[0] = text.len() as u8;
    payload[1..1 + text.len()].copy_from_slice(text);
    let cmd = AICommand {
        op_code: 1,
        layer: 1, // long_term
        block_id: 0,
        weight_delta: 0.0,
        payload,
    };
    let result = adapter.process_command(cmd);
    assert!(result.is_ok());
    let response = result.unwrap();
    assert_eq!(response.op_code, 1); // Write response
}

#[test]
fn test_ai_adapter_learning_operations() {
    let (_tmp, config) = setup_test_memory();
    let mut adapter = AIAdapter::new(config).expect("Failed to create AI adapter");

    // Test learning command: records Hebbian activation for block 0
    let cmd = AICommand::learn(0, 0.1);
    let result = adapter.process_command(cmd);
    assert!(result.is_ok());
    let response = result.unwrap();
    assert_eq!(response.op_code, 2); // Learn response
    assert_eq!(response.block_id, 0);
}

#[test]
fn test_ai_adapter_merkle_integrity() {
    let (_tmp, config) = setup_test_memory();
    let adapter = AIAdapter::new(config).expect("Failed to create AI adapter");

    // Test that we can get the current Merkle root
    let root = adapter.current_merkle_root();
    assert!(root.is_ok());
    let root_bytes = root.unwrap();
    assert_eq!(root_bytes.len(), 32); // SHA-256 is 32 bytes
}

#[test]
fn test_lazy_merkle_updates() {
    let (_tmp, config) = setup_test_memory();
    let mut adapter = AIAdapter::new(config).expect("Failed to create AI adapter");

    // Send multiple commands to trigger lazy updates
    for i in 0..150 {
        let cmd = AICommand::read(1, (i % 3) as u64);
        let _ = adapter.process_command(cmd);
        // Every 100 commands, Merkle update should be attempted
    }

    // Adapter should still function normally
    let cmd = AICommand::read(1, 0);
    let result = adapter.process_command(cmd);
    assert!(result.is_ok());
}

#[test]
fn test_ai_adapter_root_flush_and_validation() {
    let (_tmp, config) = setup_test_memory();
    let mut adapter = AIAdapter::new(config).expect("Failed to create AI adapter");

    // Op 4: root, op 3: flush + root — same root, in payload[..32].
    for op in [4u8, 3] {
        let cmd = AICommand {
            op_code: op,
            ..AICommand::default()
        };
        let response = adapter.process_command(cmd).expect("root/flush");
        assert_eq!(response.op_code, op);
        assert_eq!(
            &response.payload[..32],
            &adapter.current_merkle_root().unwrap()
        );
    }

    // Unknown layer is an error, not a silent reroute to long_term.
    let mut payload = [0u8; 242];
    payload[0] = 4;
    payload[1..5].copy_from_slice(b"test");
    let cmd = AICommand {
        op_code: 1,
        layer: 99,
        block_id: 0,
        weight_delta: 0.0,
        payload,
    };
    assert!(adapter.process_command(cmd).is_err());

    // Learn outside the index / with a nonsense delta is an error.
    assert!(adapter
        .process_command(AICommand::learn(999_999, 0.1))
        .is_err());
    assert!(adapter
        .process_command(AICommand::learn(0, f32::NAN))
        .is_err());
}

#[cfg(unix)]
#[test]
fn test_ai_adapter_socket_roundtrip() {
    use microscope_memory::ai_adapter::AISocketListener;
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;

    let (tmp, config) = setup_test_memory();
    let socket_path = tmp.path().join("ai.sock");
    let listener = AISocketListener::new(socket_path.to_str().unwrap()).expect("bind socket");
    // Owner-only permissions.
    let mode = std::fs::metadata(&socket_path)
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);

    let mut adapter = AIAdapter::new(config).expect("Failed to create AI adapter");
    std::thread::spawn(move || {
        let _ = listener.listen(&mut adapter);
    });

    let mut stream = UnixStream::connect(&socket_path).expect("connect");
    // Two sequential commands on one connection: read block 0, then root.
    for cmd in [
        AICommand::read(1, 0),
        AICommand {
            op_code: 4,
            ..AICommand::default()
        },
    ] {
        stream.write_all(&cmd.to_bytes()).unwrap();
        let mut buf = [0u8; 256];
        stream.read_exact(&mut buf).unwrap();
        let response = AICommand::from_bytes(&buf);
        assert_eq!(response.op_code, cmd.op_code);
        if cmd.op_code == 4 {
            assert!(response.payload[..32].iter().any(|b| *b != 0));
        }
    }
    // Unknown op: error reply 255 with a readable message.
    let cmd = AICommand {
        op_code: 99,
        ..AICommand::default()
    };
    stream.write_all(&cmd.to_bytes()).unwrap();
    let mut buf = [0u8; 256];
    stream.read_exact(&mut buf).unwrap();
    let response = AICommand::from_bytes(&buf);
    assert_eq!(response.op_code, 255);
    let len = response.payload[0] as usize;
    let msg = std::str::from_utf8(&response.payload[1..1 + len]).unwrap();
    assert!(msg.contains("Unknown op_code"), "msg: {msg}");
}
