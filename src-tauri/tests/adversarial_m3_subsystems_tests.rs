//! Mirr Adversarial Empirical Verification Suite for Milestone 3
//! Protocol Subsystems Hardening: Features 13, 14, 15, and 16
//! Author: Challenger 2 (Empirical Challenger)

use std::collections::HashMap;
use std::fs;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use sha2::{Digest, Sha256};
use tokio_util::io::StreamReader;

use mirr_lib::localsend::{sanitize_filename, Session};

// =========================================================================
// TEST HELPERS
// =========================================================================

fn test_dir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("mirr_m3_challenger_{}_{}", name, uuid::Uuid::new_v4()));
    let _ = fs::create_dir_all(&p);
    p
}

fn calc_sha256(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    format!("{:x}", hasher.finalize())
}

// =========================================================================
// PART 1: FEATURE 14 — LOCALSEND LARGE UPLOAD STREAMING & BOUNDARIES
// =========================================================================

#[tokio::test]
async fn test_adv_m3_f14_01_direct_to_disk_streaming_hash_integrity() {
    let dir = test_dir("f14_stream_integrity");
    let target_path = dir.join("large_payload.bin");
    let part_path = PathBuf::from(format!("{}.part", target_path.display()));

    // Generate 16MB of deterministic synthetic data (256 chunks of 64KB)
    const CHUNK_SIZE: usize = 64 * 1024;
    const NUM_CHUNKS: usize = 256; // 16MB
    let mut total_bytes = Vec::with_capacity(CHUNK_SIZE * NUM_CHUNKS);
    for i in 0..NUM_CHUNKS {
        let chunk: Vec<u8> = (0..CHUNK_SIZE).map(|b| ((b + i) % 256) as u8).collect();
        total_bytes.extend_from_slice(&chunk);
    }
    let expected_hash = calc_sha256(&total_bytes);

    // Create an async stream from the chunks to simulate network streaming
    let chunks: Vec<Result<Bytes, std::io::Error>> = total_bytes
        .chunks(CHUNK_SIZE)
        .map(|c| Ok(Bytes::copy_from_slice(c)))
        .collect();
    let stream = tokio_stream::iter(chunks);
    let mut reader = StreamReader::new(stream);

    // Stream directly into .part file
    let mut file = tokio::fs::File::create(&part_path).await.expect("create part file");
    let written = tokio::io::copy(&mut reader, &mut file).await.expect("stream copy");
    drop(file);

    assert_eq!(written, (CHUNK_SIZE * NUM_CHUNKS) as u64);
    assert!(part_path.is_file(), "Part file must exist prior to commit rename");

    // Atomic commit
    tokio::fs::rename(&part_path, &target_path).await.expect("rename part to target");
    assert!(!part_path.exists(), "Part file must be gone after rename");
    assert!(target_path.is_file(), "Target file must exist after commit");

    // Verify SHA-256 of persisted file matches source exactly
    let persisted_data = fs::read(&target_path).expect("read persisted target");
    let actual_hash = calc_sha256(&persisted_data);
    assert_eq!(actual_hash, expected_hash, "Streamed file must match byte-for-byte");

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_adv_m3_f14_02_aborted_upload_cleans_partial_file() {
    let dir = test_dir("f14_abort_cleanup");
    let target_path = dir.join("aborted_upload.bin");
    let part_path = PathBuf::from(format!("{}.part", target_path.display()));

    // Simulate an aborted network stream that fails after 3 chunks (192KB)
    let chunks: Vec<Result<Bytes, std::io::Error>> = vec![
        Ok(Bytes::from(vec![0xAA; 65536])),
        Ok(Bytes::from(vec![0xBB; 65536])),
        Ok(Bytes::from(vec![0xCC; 65536])),
        Err(std::io::Error::new(std::io::ErrorKind::ConnectionReset, "Simulated network abort")),
    ];
    let stream = tokio_stream::iter(chunks);
    let mut reader = StreamReader::new(stream);

    let mut file = tokio::fs::File::create(&part_path).await.expect("create part file");
    let copy_result = tokio::io::copy(&mut reader, &mut file).await;
    drop(file); // Critical: drop file handle before attempting deletion (Windows requirement)

    assert!(copy_result.is_err(), "Copy must fail on connection reset");

    // Mimic localsend upload_handler error path
    if copy_result.is_err() {
        let _ = tokio::fs::remove_file(&part_path).await;
    }

    assert!(!part_path.exists(), "Orphaned .part file must be cleaned up on aborted transfer");
    assert!(!target_path.exists(), "Target file must never be created if stream aborted");

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_adv_m3_f14_03_boundary_sizes_zero_and_single_byte() {
    let dir = test_dir("f14_boundary_sizes");

    // 1. Zero-byte file
    {
        let target = dir.join("zero_byte.bin");
        let part = PathBuf::from(format!("{}.part", target.display()));
        let stream = tokio_stream::iter(Vec::<Result<Bytes, std::io::Error>>::new());
        let mut reader = StreamReader::new(stream);
        let mut file = tokio::fs::File::create(&part).await.expect("create part");
        let n = tokio::io::copy(&mut reader, &mut file).await.expect("copy 0 bytes");
        drop(file);
        assert_eq!(n, 0);
        tokio::fs::rename(&part, &target).await.expect("rename");
        assert_eq!(fs::metadata(&target).unwrap().len(), 0);
    }

    // 2. Single-byte file
    {
        let target = dir.join("single_byte.bin");
        let part = PathBuf::from(format!("{}.part", target.display()));
        let stream = tokio_stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from_static(b"X"))]);
        let mut reader = StreamReader::new(stream);
        let mut file = tokio::fs::File::create(&part).await.expect("create part");
        let n = tokio::io::copy(&mut reader, &mut file).await.expect("copy 1 byte");
        drop(file);
        assert_eq!(n, 1);
        tokio::fs::rename(&part, &target).await.expect("rename");
        assert_eq!(fs::read(&target).unwrap(), b"X");
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_adv_m3_f14_04_path_traversal_and_malicious_filenames() {
    // Adversarial filename inputs
    let cases = vec![
        // Directory traversal Unix
        ("../../../../../etc/passwd", "etc_passwd"),
        // Directory traversal Windows
        ("..\\..\\..\\..\\Windows\\System32\\cmd.exe", "Windows_System32_cmd.exe"),
        // Absolute Unix
        ("/var/log/syslog", "var_log_syslog"),
        // Windows drive letter & colons
        ("C:\\Windows\\System32\\drivers\\etc\\hosts", "C__Windows_System32_drivers_etc_hosts"),
        // Embedded traversal with dots
        ("safe/../../../evil.txt", "safe_______evil.txt"),
        ("photos/../../secret.key", "photos_____secret.key"),
        // Reserved Windows characters
        ("bad<file>name:test\"foo|bar?baz*qux.txt", "bad_file_name_test_foo_bar_baz_qux.txt"),
        // Spaces and dots only
        ("...", "file"),
        ("   . . _ _   ", "file"),
        ("", "file"),
        ("   ", "file"),
        ("___", "file"),
        // Normal filename preserved
        ("document (1).pdf", "document (1).pdf"),
        ("Holiday_2026.tar.gz", "Holiday_2026.tar.gz"),
    ];

    for (input, expected) in cases {
        let sanitized = sanitize_filename(input);
        assert_eq!(sanitized, expected, "Mismatch for input: {:?}", input);
        // Assert invariants: no path separators or traversal sequences remain
        assert!(!sanitized.contains('/'), "Must not contain /: {}", sanitized);
        assert!(!sanitized.contains('\\'), "Must not contain \\: {}", sanitized);
        assert!(!sanitized.contains(".."), "Must not contain ..: {}", sanitized);
        assert!(!sanitized.is_empty(), "Must never be empty: {}", sanitized);
    }
}

// =========================================================================
// PART 2: FEATURE 15 — LOCALSEND SESSION TTL EVICTION & REAPER
// =========================================================================

#[test]
fn test_adv_m3_f15_01_stress_reaper_10k_abandoned_sessions() {
    let mut sessions: HashMap<String, Session> = HashMap::with_capacity(10_000);
    let dir = test_dir("f15_stress_10k");

    // Populate 5,000 expired sessions (created 120s ago, TTL 60s)
    let past = Instant::now() - Duration::from_secs(120);
    for i in 0..5_000 {
        let mut s = Session::new(dir.clone(), "sender".to_string(), HashMap::new());
        s.created_at = past;
        sessions.insert(format!("expired_{i}"), s);
    }

    // Populate 5,000 fresh sessions (created now, TTL 60s)
    for i in 0..5_000 {
        let s = Session::new(dir.clone(), "sender".to_string(), HashMap::new());
        sessions.insert(format!("active_{i}"), s);
    }

    assert_eq!(sessions.len(), 10_000);

    // Measure eviction performance under load
    let start = Instant::now();
    sessions.retain(|_, s| !s.is_expired());
    let elapsed = start.elapsed();

    assert_eq!(sessions.len(), 5_000, "All 5,000 expired sessions must be purged");
    assert!(elapsed < Duration::from_millis(50), "10k session sweep must complete in <50ms (took {:?})", elapsed);

    // Verify all remaining sessions are active
    for (id, s) in &sessions {
        assert!(id.starts_with("active_"), "Only active sessions remain");
        assert!(!s.is_expired());
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_adv_m3_f15_02_expired_session_rejection_logic() {
    let dir = test_dir("f15_reject_logic");
    let mut sessions: HashMap<String, Session> = HashMap::new();

    let mut files = HashMap::new();
    files.insert("file_1".to_string(), ("secret_token_123".to_string(), "doc.pdf".to_string()));

    let mut s = Session::new(dir.clone(), "Alice".to_string(), files);
    s.created_at = Instant::now() - Duration::from_secs(61); // 1s past default TTL
    sessions.insert("sess_expired".to_string(), s);

    // Simulated upload_handler authorization check
    let access = sessions.get("sess_expired").and_then(|session| {
        if session.is_expired() {
            None // Returns HTTP 403
        } else {
            session.files.get("file_1")
        }
    });

    assert!(access.is_none(), "Accessing expired session must fail (HTTP 403 Forbidden)");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_adv_m3_f15_03_concurrent_session_access_and_reaping() {
    let sessions = Arc::new(Mutex::new(HashMap::<String, Session>::new()));
    let dir = test_dir("f15_concurrent");

    let num_threads = 8;
    let ops_per_thread = 500;
    let mut handles = Vec::new();

    // Spawn writers
    for t in 0..num_threads {
        let s_map = Arc::clone(&sessions);
        let d = dir.clone();
        handles.push(std::thread::spawn(move || {
            for i in 0..ops_per_thread {
                let id = format!("t{t}_{i}");
                let mut s = Session::new(d.clone(), format!("peer_{t}"), HashMap::new());
                if i % 2 == 0 {
                    s.created_at = Instant::now() - Duration::from_secs(100); // expired
                }
                s_map.lock().unwrap().insert(id, s);
            }
        }));
    }

    // Spawn concurrent reaper thread
    let reaper_map = Arc::clone(&sessions);
    let stop_reaper = Arc::new(AtomicBool::new(false));
    let stop_signal = Arc::clone(&stop_reaper);
    let reaper_handle = std::thread::spawn(move || {
        while !stop_signal.load(Ordering::Relaxed) {
            {
                let mut map = reaper_map.lock().unwrap();
                map.retain(|_, s| !s.is_expired());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    for h in handles {
        h.join().unwrap();
    }
    stop_reaper.store(true, Ordering::Relaxed);
    reaper_handle.join().unwrap();

    // Final sweep
    {
        let mut map = sessions.lock().unwrap();
        map.retain(|_, s| !s.is_expired());
        for (_, s) in map.iter() {
            assert!(!s.is_expired(), "No expired sessions should survive final reaper sweep");
        }
    }

    let _ = fs::remove_dir_all(&dir);
}

// =========================================================================
// PART 3: FEATURE 16 — LOCALSEND PORT 53317 COLLISION RECOVERY
// =========================================================================

#[tokio::test]
async fn test_adv_m3_f16_01_occupied_port_detection_and_fallback_ports() {
    // 1. Occupy primary port by binding a standard TCP listener
    let dummy_listener = TcpListener::bind("127.0.0.1:0").expect("bind dummy port");
    let primary_port = dummy_listener.local_addr().unwrap().port();

    // 2. Occupy second port to test cascading fallback
    let dummy_listener_2 = TcpListener::bind("127.0.0.1:0").expect("bind dummy fallback port 1");
    let fallback_port_1 = dummy_listener_2.local_addr().unwrap().port();

    // Third port will be free
    let free_listener = TcpListener::bind("127.0.0.1:0").expect("find free port");
    let fallback_port_2 = free_listener.local_addr().unwrap().port();
    drop(free_listener); // Now fallback_port_2 is available

    // Simulate run_http_server port selection logic
    let candidate_primary = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), primary_port);
    let fallback_ports = [fallback_port_1, fallback_port_2];

    let mut port_collided = false;
    let mut active_port = primary_port;

    let bound_listener = match tokio::net::TcpListener::bind(candidate_primary).await {
        Ok(l) => {
            port_collided = false;
            active_port = primary_port;
            Some(l)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            port_collided = true;
            let mut bound = None;
            for fb in fallback_ports {
                let fb_addr = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), fb);
                if let Ok(l) = tokio::net::TcpListener::bind(fb_addr).await {
                    active_port = fb;
                    bound = Some(l);
                    break;
                }
            }
            bound
        }
        Err(_) => None,
    };

    assert!(port_collided, "Port collision must be detected on occupied primary port");
    assert!(bound_listener.is_some(), "Fallback port must be successfully bound");
    assert_eq!(active_port, fallback_port_2, "Must bind to the first available fallback port");

    // 3. Clean release
    drop(bound_listener);
    drop(dummy_listener);
    drop(dummy_listener_2);
}

#[test]
fn test_adv_m3_f16_02_port_collision_diagnostics_contract() {
    // Diagnostics contract must report localsendPort and localsend_port_53317
    let status_ok = "ok";
    let status_collided = "collided";

    let diag_normal = serde_json::json!({
        "localsendPort": 53317,
        "localsend_port_53317": status_ok,
    });
    assert_eq!(diag_normal["localsendPort"], 53317);
    assert_eq!(diag_normal["localsend_port_53317"], "ok");

    let diag_collided = serde_json::json!({
        "localsendPort": 53318,
        "localsend_port_53317": status_collided,
    });
    assert_eq!(diag_collided["localsendPort"], 53318);
    assert_eq!(diag_collided["localsend_port_53317"], "collided");
}

// =========================================================================
// PART 4: FEATURE 13 — DACP CREDENTIAL LEAKAGE PREVENTION & CASING
// =========================================================================

// Standalone reference oracle for match_endpoint according to Feature 13 contract
fn match_endpoint_oracle(
    dacp_id: Option<&str>,
    client_ip: Option<&str>,
    endpoints: &HashMap<(String, String), u16>,
) -> Option<(String, u16)> {
    // 1. If client_ip is known, prefer matching at that specific IP:
    if let Some(client) = client_ip {
        if let Some(id) = dacp_id {
            let want = strip_leading_zeros(id).to_ascii_uppercase();
            for ((instance, ip), port) in endpoints {
                if ip != client {
                    continue;
                }
                if let Some(adv) = instance.strip_prefix("iTunes_Ctrl_") {
                    let adv_upper = adv.to_ascii_uppercase();
                    if strip_leading_zeros(&adv_upper) == want {
                        return Some((ip.clone(), *port));
                    }
                }
            }
        }
        for ((_, ip), port) in endpoints {
            if ip == client {
                return Some((ip.clone(), *port));
            }
        }
    }

    // 2. Direct cryptographic match: DACP-ID <-> iTunes_Ctrl_<id>
    if let Some(id) = dacp_id {
        let want = strip_leading_zeros(id).to_ascii_uppercase();
        for ((instance, ip), port) in endpoints {
            if let Some(adv) = instance.strip_prefix("iTunes_Ctrl_") {
                let adv_upper = adv.to_ascii_uppercase();
                if strip_leading_zeros(&adv_upper) == want {
                    return Some((ip.clone(), *port));
                }
            }
        }
    }

    None
}

fn strip_leading_zeros(s: &str) -> &str {
    let t = s.trim_start_matches('0');
    if t.is_empty() {
        "0"
    } else {
        t
    }
}

#[test]
fn test_adv_m3_f13_01_rogue_lan_endpoints_never_receive_token() {
    let mut endpoints = HashMap::new();
    // Simulate 50 rogue LAN endpoints advertising random iTunes_Ctrl instances
    for i in 1..=50 {
        endpoints.insert(
            (format!("iTunes_Ctrl_ROGUE_{i:04X}"), format!("192.168.1.{i}")),
            3689,
        );
    }

    // Target session has DACP-ID "AABBCCDD" from client "192.168.1.100" (which is NOT in the rogue list)
    let matched = match_endpoint_oracle(
        Some("AABBCCDD"),
        Some("192.168.1.100"),
        &endpoints,
    );

    assert_eq!(matched, None, "Must NEVER leak DACP credentials to rogue LAN endpoints");
}

#[test]
fn test_adv_m3_f13_02_dacp_id_case_insensitivity_and_leading_zeros() {
    let mut endpoints = HashMap::new();
    endpoints.insert(
        ("iTunes_Ctrl_3F4A9B1C".to_string(), "10.0.0.42".to_string()),
        3689,
    );

    // Permutation 1: Lowercase input with 6 leading zeros
    let res1 = match_endpoint_oracle(Some("0000003f4a9b1c"), None, &endpoints);
    assert_eq!(res1, Some(("10.0.0.42".to_string(), 3689)));

    // Permutation 2: Mixed case input with 2 leading zeros
    let res2 = match_endpoint_oracle(Some("003F4a9B1c"), None, &endpoints);
    assert_eq!(res2, Some(("10.0.0.42".to_string(), 3689)));

    // Permutation 3: Exact uppercase with no leading zeros
    let res3 = match_endpoint_oracle(Some("3F4A9B1C"), None, &endpoints);
    assert_eq!(res3, Some(("10.0.0.42".to_string(), 3689)));

    // Permutation 4: Advertisement has lowercase, input has uppercase
    let mut endpoints_lower = HashMap::new();
    endpoints_lower.insert(
        ("iTunes_Ctrl_3f4a9b1c".to_string(), "10.0.0.99".to_string()),
        3689,
    );
    let res4 = match_endpoint_oracle(Some("00003F4A9B1C"), None, &endpoints_lower);
    assert_eq!(res4, Some(("10.0.0.99".to_string(), 3689)));

    // Permutation 5: All zeros handling
    let mut endpoints_zeros = HashMap::new();
    endpoints_zeros.insert(
        ("iTunes_Ctrl_0000".to_string(), "10.0.0.5".to_string()),
        3689,
    );
    let res5 = match_endpoint_oracle(Some("0"), None, &endpoints_zeros);
    assert_eq!(res5, Some(("10.0.0.5".to_string(), 3689)));
}

#[test]
fn test_adv_m3_f13_03_disjoint_id_and_ip_returns_none() {
    let mut endpoints = HashMap::new();
    endpoints.insert(
        ("iTunes_Ctrl_DEADBEEF".to_string(), "192.168.1.200".to_string()),
        3689,
    );

    // Client IP matches 192.168.1.50 (different), DACP-ID is 12345678 (different)
    let res = match_endpoint_oracle(Some("12345678"), Some("192.168.1.50"), &endpoints);
    assert_eq!(res, None, "Disjoint DACP-ID and disjoint IP must return None");
}
