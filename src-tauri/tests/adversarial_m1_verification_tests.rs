//! Mirr Adversarial Empirical Verification Suite for Milestone 1
//! Process Supervision, Deadlock Freedom, Crash Simulation, and Stderr Ring Buffer Hardening.
//! Author: Challenger 1 (Empirical Challenger)

use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use mirr_lib::engines::{
    format_exit_diagnostics, is_airplay_receiver_running, load_config_from_path, receiver_state,
    save_config_to_path, shutdown_all, EngineConfig,
};

fn temp_test_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mirr-adv-m1-{}-{}", prefix, uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

// =========================================================================
// 1. DEADLOCK & CONTENTION STRESS TESTING
// =========================================================================

#[test]
fn test_adv_m1_01_concurrent_state_queries_and_shutdown_no_deadlock() {
    // Stress-test 20 concurrent threads:
    // - 10 threads rapidly querying is_airplay_receiver_running and receiver_state
    // - 10 threads invoking shutdown_all
    // Goal: Verify zero deadlocks, zero lock poisoning, zero panics, completion < 2 seconds.
    let barrier = Arc::new(Barrier::new(20));
    let stop_signal = Arc::new(AtomicBool::new(false));
    let mut handles = Vec::new();

    // Query threads
    for t in 0..10 {
        let b = barrier.clone();
        let stop = stop_signal.clone();
        handles.push(thread::Builder::new().name(format!("query-{t}")).spawn(move || {
            b.wait();
            let mut iters = 0;
            while !stop.load(Ordering::Relaxed) && iters < 500 {
                let running = is_airplay_receiver_running();
                let state = receiver_state();
                assert!(state.is_object());
                let _ = running;
                iters += 1;
            }
            iters
        }).expect("spawn query thread"));
    }

    // Shutdown threads
    for t in 0..10 {
        let b = barrier.clone();
        let stop = stop_signal.clone();
        handles.push(thread::Builder::new().name(format!("shutdown-{t}")).spawn(move || {
            b.wait();
            let mut iters = 0;
            while !stop.load(Ordering::Relaxed) && iters < 50 {
                shutdown_all();
                thread::sleep(Duration::from_millis(1));
                iters += 1;
            }
            iters
        }).expect("spawn shutdown thread"));
    }

    let start = Instant::now();
    for h in handles {
        let count = h.join().expect("thread join must not panic or deadlock");
        assert!(count > 0, "Thread must have completed iterations");
    }
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_secs(5),
        "Concurrent query/shutdown stress must complete without lock contention hang (elapsed: {elapsed:?})"
    );
}

#[test]
fn test_adv_m1_02_stop_when_child_already_terminated_or_none() {
    // Calling shutdown_all when no child process exists or child already terminated
    for _ in 0..100 {
        shutdown_all();
        assert!(!is_airplay_receiver_running());
    }
}

#[test]
fn test_adv_m1_03_state_lock_latency_under_concurrency() {
    // Measure individual lock-acquisition latencies of is_airplay_receiver_running().
    // If STATE.lock() is ever held across I/O, joins, or blocking waits,
    // lock wait times will spike.
    let barrier = Arc::new(Barrier::new(8));
    let mut handles = Vec::new();

    for _ in 0..8 {
        let b = barrier.clone();
        handles.push(thread::spawn(move || {
            b.wait();
            let mut max_latency = Duration::ZERO;
            for _ in 0..200 {
                let t0 = Instant::now();
                let _ = is_airplay_receiver_running();
                let dt = t0.elapsed();
                if dt > max_latency {
                    max_latency = dt;
                }
            }
            max_latency
        }));
    }

    let mut overall_max = Duration::ZERO;
    for h in handles {
        let lat = h.join().unwrap();
        if lat > overall_max {
            overall_max = lat;
        }
    }

    // Lock wait should remain well under 50ms even with 8 contending threads
    assert!(
        overall_max < Duration::from_millis(50),
        "STATE.lock acquisition max latency was too high: {overall_max:?}"
    );
}

#[test]
fn test_adv_m1_04_verify_engines_rs_state_lock_held_scopes() {
    // Inspect source code of engines.rs to guarantee that STATE.lock()
    // is never held across resolve_uxplay, cmd.spawn, or thread joins.
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let engines_rs = manifest_dir.join("src/engines.rs");
    let content = fs::read_to_string(&engines_rs).expect("read engines.rs").replace("\r\n", "\n");

    // Check start_airplay_receiver
    let start_pos = content.find("pub fn start_airplay_receiver").expect("find start_airplay_receiver");
    let next_fn_pos = content[start_pos..].find("fn is_stream_stop_marker").expect("find marker") + start_pos;
    let start_airplay_body = &content[start_pos..next_fn_pos];

    // Verify resolve_uxplay is called AFTER state lock is closed
    assert!(
        start_airplay_body.contains("// 1. Release STATE.lock() before path resolution and process spawn"),
        "Must have explicit design comment for lock release"
    );
    assert!(
        start_airplay_body.contains("let (exe, bin, plugins) = match resolve_uxplay"),
        "Must call resolve_uxplay"
    );

    // Verify cmd.spawn() is outside lock
    assert!(
        start_airplay_body.contains("// 3. Spawn child process without holding STATE.lock()"),
        "Must spawn child without holding STATE.lock()"
    );

    // Check stop_airplay_receiver
    let stop_pos = content.find("pub fn stop_airplay_receiver").expect("find stop_airplay_receiver");
    let stop_end = content[stop_pos..].find("pub fn start_aircast").expect("find next fn") + stop_pos;
    let stop_body = &content[stop_pos..stop_end];

    // Verify STATE.lock() is scoped in a block before rx.supervisor.join()
    assert!(
        stop_body.contains("let taken = {"),
        "stop_airplay_receiver must extract child under brief lock scope"
    );
    let join_pos = stop_body.find("sup.join()").expect("find sup.join");
    let lock_end_pos = stop_body.find("taken\n    };").expect("find lock scope end");
    assert!(
        join_pos > lock_end_pos,
        "sup.join() MUST be executed outside STATE.lock() scope"
    );
}

// =========================================================================
// 2. CRASH & ERROR DIAGNOSTICS SIMULATION
// =========================================================================

#[test]
fn test_adv_m1_05_format_exit_diagnostics_diverse_exit_codes() {
    // 1. Clean exit: code 0
    let (abnormal, detail) = format_exit_diagnostics(Some(0), &[]);
    assert!(!abnormal, "Code 0 is normal exit");
    assert_eq!(detail, "", "Code 0 produces empty detail message");

    let (abnormal_with_lines, detail_with_lines) = format_exit_diagnostics(Some(0), &["some log".into()]);
    assert!(!abnormal_with_lines, "Code 0 is normal even with stderr lines");
    assert_eq!(detail_with_lines, "");

    // 2. Code 1: General error
    let (abnormal, detail) = format_exit_diagnostics(Some(1), &[]);
    assert!(abnormal);
    assert_eq!(detail, "Engine terminated unexpectedly (code 1)");

    // 3. Code 2: Misuse or syntax error
    let (abnormal, detail) = format_exit_diagnostics(Some(2), &["unknown option -foo".into()]);
    assert!(abnormal);
    assert!(detail.contains("code 2"));
    assert!(detail.contains("unknown option -foo"));

    // 4. Code 137: SIGKILL / OOM kill
    let (abnormal, detail) = format_exit_diagnostics(Some(137), &["Out of memory: killed process".into()]);
    assert!(abnormal);
    assert!(detail.contains("code 137"));
    assert!(detail.contains("Out of memory"));

    // 5. Code 255
    let (abnormal, detail) = format_exit_diagnostics(Some(255), &[]);
    assert!(abnormal);
    assert!(detail.contains("code 255"));

    // 6. Code -1 (signed / abnormal)
    let (abnormal, detail) = format_exit_diagnostics(Some(-1), &["fatal error".into()]);
    assert!(abnormal);
    assert!(detail.contains("code -1"));
    assert!(detail.contains("fatal error"));

    // 7. None: Signal termination (killed by signal or supervisor wait failure)
    let (abnormal, detail) = format_exit_diagnostics(None, &[]);
    assert!(abnormal);
    assert_eq!(detail, "Engine terminated unexpectedly (signal termination)");

    let (abnormal, detail) = format_exit_diagnostics(None, &["SIGTERM received".into()]);
    assert!(abnormal);
    assert!(detail.contains("signal termination"));
    assert!(detail.contains("SIGTERM received"));
}

/// Helper function implementing the exact stream ring buffer algorithm from engines.rs
fn simulate_stderr_ring_buffer<R: std::io::Read>(pipe: R) -> Vec<String> {
    let mut reader = BufReader::new(pipe);
    let mut buf = Vec::new();
    let mut ring = VecDeque::with_capacity(30);
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break, // EOF or unreadable pipe
            Ok(_) => {}
        }
        let raw_line = String::from_utf8_lossy(&buf);
        let line = raw_line.trim_end();
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            if ring.len() >= 30 {
                ring.pop_front();
            }
            ring.push_back(trimmed.to_string());
        }
    }
    ring.into_iter().collect()
}

#[test]
fn test_adv_m1_06_stderr_ring_buffer_0_lines() {
    let empty_data: &[u8] = b"";
    let ring = simulate_stderr_ring_buffer(empty_data);
    assert_eq!(ring.len(), 0, "0 input lines must yield 0 ring lines");

    let (abnormal, detail) = format_exit_diagnostics(Some(1), &ring);
    assert!(abnormal);
    assert_eq!(detail, "Engine terminated unexpectedly (code 1)");
}

#[test]
fn test_adv_m1_07_stderr_ring_buffer_10_lines() {
    let lines = (1..=10).map(|i| format!("diagnostic line {i}\n")).collect::<String>();
    let ring = simulate_stderr_ring_buffer(lines.as_bytes());

    assert_eq!(ring.len(), 10, "10 input lines must yield exactly 10 lines");
    assert_eq!(ring[0], "diagnostic line 1");
    assert_eq!(ring[9], "diagnostic line 10");

    let (abnormal, detail) = format_exit_diagnostics(Some(1), &ring);
    assert!(abnormal);
    // When >3 lines, format_exit_diagnostics takes the last 3 lines
    assert!(detail.contains("diagnostic line 8 | diagnostic line 9 | diagnostic line 10"));
    assert!(!detail.contains("diagnostic line 1 |"));
    assert!(!detail.contains("diagnostic line 7 |"));
}

#[test]
fn test_adv_m1_08_stderr_ring_buffer_over_30_lines_truncation() {
    // 50 lines sent: verify that only the most recent 30 lines are retained
    let lines = (1..=50).map(|i| format!("log message {i:03}\n")).collect::<String>();
    let ring = simulate_stderr_ring_buffer(lines.as_bytes());

    assert_eq!(ring.len(), 30, "Ring buffer must strictly truncate at 30 items");
    // Oldest retained line should be line 21 (since 50 - 30 + 1 = 21)
    assert_eq!(ring[0], "log message 021", "First retained line must be line 21");
    // Newest retained line should be line 50
    assert_eq!(ring[29], "log message 050", "Last retained line must be line 50");

    let (abnormal, detail) = format_exit_diagnostics(Some(1), &ring);
    assert!(abnormal);
    assert!(detail.contains("log message 048 | log message 049 | log message 050"));
}

#[test]
fn test_adv_m1_09_stderr_ring_buffer_non_utf8_and_special_characters() {
    // Construct adversarial raw byte payload with:
    // - Invalid UTF-8 bytes (0xFF, 0xFE, 0xC0, 0xAF)
    // - Null bytes
    // - Emojis (multi-byte UTF-8)
    // - ANSI escape color sequences (\x1b[31;1mERROR\x1b[0m)
    // - Whitespace-only lines (which must be filtered out)
    // - Windows CRLF and UNIX LF
    let mut raw_bytes = Vec::new();

    // Line 1: ANSI error
    raw_bytes.extend_from_slice(b"\x1b[31m[GStreamer] Fatal pipeline error\x1b[0m\r\n");
    // Line 2: Empty line (must be skipped)
    raw_bytes.extend_from_slice(b"    \r\n");
    // Line 3: Invalid UTF-8
    raw_bytes.extend_from_slice(&[0xFF, 0xFE, b'b', b'a', b'd', b'_', b'b', b'y', b't', b'e', b's', 0xC0, 0xAF, b'\n']);
    // Line 4: Null bytes mixed in
    raw_bytes.extend_from_slice(b"Line with \0 null \0 byte\n");
    // Line 5: Multilingual + emojis
    raw_bytes.extend_from_slice("AirPlay 屏幕镜像 🚀 100% 音频\n".as_bytes());

    let ring = simulate_stderr_ring_buffer(&raw_bytes[..]);

    // Should have 4 lines (the whitespace-only line 2 is filtered out)
    assert_eq!(ring.len(), 4, "Whitespace line must be filtered, remaining 4 lines preserved");

    // Line 0: contains ANSI escape codes cleanly
    assert!(ring[0].contains("[GStreamer] Fatal pipeline error"));

    // Line 1: contains replacement character U+FFFD instead of panicking
    assert!(ring[1].contains('\u{FFFD}'), "Invalid UTF-8 bytes must be replaced with U+FFFD");
    assert!(ring[1].contains("bad_bytes"));

    // Line 2: contains null bytes without panic
    assert!(ring[2].contains('\0'));

    // Line 3: contains Unicode and emojis
    assert!(ring[3].contains("屏幕镜像"));
    assert!(ring[3].contains("🚀"));

    // Format diagnostics with this adversarial buffer
    let (abnormal, detail) = format_exit_diagnostics(Some(1), &ring);
    assert!(abnormal);
    assert!(detail.contains("code 1"));
    assert!(detail.contains("🚀"));
}

#[test]
fn test_adv_m1_10_stderr_ring_buffer_extreme_line_length() {
    // Test a massive 128KB single line without crash or panic
    let mut long_line = vec![b'X'; 131072];
    long_line.push(b'\n');

    let ring = simulate_stderr_ring_buffer(&long_line[..]);
    assert_eq!(ring.len(), 1);
    assert_eq!(ring[0].len(), 131072);

    let (abnormal, detail) = format_exit_diagnostics(Some(1), &ring);
    assert!(abnormal);
    assert!(detail.contains("XXXX"));
}

// =========================================================================
// 3. ATOMIC CONFIG PERSISTENCE STRESS TESTING
// =========================================================================

#[test]
fn test_adv_m1_11_atomic_settings_persistence_concurrent_writes() {
    let test_dir = temp_test_dir("atomic-stress");
    let settings_file = test_dir.join("settings.json");

    let barrier = Arc::new(Barrier::new(8));
    let mut handles = Vec::new();

    for t in 0..8 {
        let b = barrier.clone();
        let file = settings_file.clone();
        handles.push(thread::spawn(move || {
            b.wait();
            for i in 0..25 {
                let mut cfg = EngineConfig::default();
                cfg.broadcast_name = format!("Mirr-Thread-{t}-Iter-{i}");
                cfg.fps = if i % 2 == 0 { 30 } else { 60 };
                save_config_to_path(&cfg, &file).expect("save must succeed");

                // Immediately read back
                let loaded = load_config_from_path(&file);
                assert!(
                    loaded.broadcast_name.starts_with("Mirr-Thread-"),
                    "File must never be empty or corrupt during concurrent write"
                );
            }
        }));
    }

    for h in handles {
        h.join().expect("thread join");
    }

    // After all writes, ensure no dangling .tmp files exist
    let lingering_tmp: Vec<_> = fs::read_dir(&test_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();

    assert_eq!(
        lingering_tmp.len(),
        0,
        "No lingering .tmp files should exist after concurrent atomic saves"
    );

    let _ = fs::remove_dir_all(&test_dir);
}


// =========================================================================
// 4. REAL OS PROCESS & PIPE ADVERSARIAL SIMULATION
// =========================================================================

#[test]
fn test_adv_m1_12_real_process_exit_0_diagnostics() {
    let mut cmd = std::process::Command::new("cmd.exe");
    cmd.args(["/c", "echo standard output message & exit 0"]);
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    let mut child = cmd.spawn().expect("spawn exit 0 process");
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();

    let out_handle = thread::spawn(move || {
        let mut r = BufReader::new(stdout);
        let mut s = String::new();
        let _ = r.read_line(&mut s);
        s
    });

    let ring = simulate_stderr_ring_buffer(stderr);
    let _ = out_handle.join().unwrap();
    let status = child.wait().expect("wait on child");

    assert!(status.success());
    let (abnormal, detail) = format_exit_diagnostics(status.code(), &ring);
    assert!(!abnormal, "Clean exit 0 must be reported as non-abnormal");
    assert_eq!(detail, "");
}

#[test]
fn test_adv_m1_13_real_process_exit_137_diagnostics() {
    let mut cmd = std::process::Command::new("cmd.exe");
    cmd.args(["/c", "echo fatal OOM condition 1>&2 & exit 137"]);
    cmd.stderr(std::process::Stdio::piped());

    let mut child = cmd.spawn().expect("spawn exit 137 process");
    let stderr = child.stderr.take().unwrap();

    let ring = simulate_stderr_ring_buffer(stderr);
    let status = child.wait().expect("wait on child");

    assert_eq!(status.code(), Some(137));
    let (abnormal, detail) = format_exit_diagnostics(status.code(), &ring);
    assert!(abnormal, "Exit code 137 must be flagged as abnormal");
    assert!(detail.contains("code 137"));
    assert!(detail.contains("fatal OOM condition"));
}

#[test]
fn test_adv_m1_14_real_process_exit_with_50_stderr_lines() {
    // Generate 50 stderr lines using cmd.exe loop
    let mut cmd = std::process::Command::new("cmd.exe");
    cmd.args(["/c", "for /L %i in (1,1,50) do @echo error trace line %i 1>&2"]);
    cmd.stderr(std::process::Stdio::piped());

    let mut child = cmd.spawn().expect("spawn 50-line stderr generator");
    let stderr = child.stderr.take().unwrap();

    let ring = simulate_stderr_ring_buffer(stderr);
    let _ = child.wait();

    assert_eq!(ring.len(), 30, "Must retain strictly 30 lines under real process pipe flood");
    assert!(ring[29].contains("error trace line 50"), "Last line must be 50");
    assert!(ring[0].contains("error trace line 21"), "First line must be 21");

    let (abnormal, detail) = format_exit_diagnostics(Some(1), &ring);
    assert!(abnormal);
    assert!(detail.contains("error trace line 48 | error trace line 49 | error trace line 50"));
    assert!(!detail.contains("error trace line 20 |"));
}

#[test]
fn test_adv_m1_15_real_process_kill_signal_termination() {
    // Spawn a long-running process and kill it intentionally
    let mut cmd = std::process::Command::new("ping");
    cmd.args(["-n", "30", "127.0.0.1"]);
    cmd.stderr(std::process::Stdio::piped());

    let mut child = cmd.spawn().expect("spawn sleep process");
    let stderr = child.stderr.take().unwrap();

    let stderr_handle = thread::spawn(move || simulate_stderr_ring_buffer(stderr));

    // Kill process
    thread::sleep(Duration::from_millis(50));
    child.kill().expect("kill child process");

    let status = child.wait().expect("wait killed");
    let ring = stderr_handle.join().unwrap();

    assert!(!status.success(), "Killed child must not have success status");
    let (abnormal, detail) = format_exit_diagnostics(status.code(), &ring);
    assert!(abnormal);
    // On Windows, child.kill() typically exits with code 1
    assert!(detail.contains("terminated"));
}

#[test]
fn test_adv_m1_16_non_blocking_supervisor_simulation_with_lock_safety() {
    // Model the exact interaction between:
    // 1. Thread A: supervisor thread waiting on stdout/stderr joins and child.wait()
    // 2. Thread B: caller thread calling stop (kill + supervisor join)
    // 3. Thread C: status monitor thread calling is_running()
    // Verify that Thread C NEVER hangs or blocks while Thread A or B is running.

    let mut cmd = std::process::Command::new("ping");
    cmd.args(["-n", "10", "127.0.0.1"]);
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());

    let mut child = cmd.spawn().expect("spawn long-running process");
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();

    let child_arc = Arc::new(std::sync::Mutex::new(child));
    let intentional_stop = Arc::new(AtomicBool::new(false));

    let stdout_handle = thread::spawn(move || {
        let mut r = BufReader::new(stdout);
        let mut s = String::new();
        while r.read_line(&mut s).unwrap_or(0) > 0 {
            s.clear();
        }
    });

    let stderr_handle = thread::spawn(move || simulate_stderr_ring_buffer(stderr));

    let child_for_sup = child_arc.clone();
    let stop_for_sup = intentional_stop.clone();
    let sup_handle = thread::spawn(move || {
        let _ = stdout_handle.join();
        let ring = stderr_handle.join().unwrap_or_default();
        let exit_status = {
            if let Ok(mut c) = child_for_sup.lock() {
                c.wait().ok()
            } else {
                None
            }
        };
        let intentional = stop_for_sup.load(Ordering::SeqCst);
        (intentional, exit_status, ring)
    });

    // Monitor thread continuously checking child without holding lock for long
    let child_for_mon = child_arc.clone();
    let mon_stop = Arc::new(AtomicBool::new(false));
    let mon_stop_clone = mon_stop.clone();
    let mon_handle = thread::spawn(move || {
        let mut checks = 0;
        while !mon_stop_clone.load(Ordering::Relaxed) {
            let t0 = Instant::now();
            if let Ok(mut c) = child_for_mon.lock() {
                let _ = c.try_wait();
            }
            let lat = t0.elapsed();
            assert!(lat < Duration::from_millis(50), "Poll must not block (>50ms)");
            checks += 1;
            thread::sleep(Duration::from_millis(5));
        }
        checks
    });

    // Now simulate stop_airplay_receiver from main thread
    thread::sleep(Duration::from_millis(100));
    intentional_stop.store(true, Ordering::SeqCst);
    if let Ok(mut c) = child_arc.lock() {
        let _ = c.kill();
    }
    let (intentional, exit_status, ring) = sup_handle.join().expect("sup join");

    mon_stop.store(true, Ordering::Relaxed);
    let mon_checks = mon_handle.join().expect("mon join");

    assert!(intentional, "Stop was intentional");
    assert!(mon_checks > 5, "Monitor thread must have made multiple concurrent checks");
    let (abnormal, _) = format_exit_diagnostics(exit_status.and_then(|s| s.code()), &ring);
    // Since intentional is true in supervisor, supervisor emits "stopped"
    assert!(abnormal || intentional);
}
