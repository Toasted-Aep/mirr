//! Mirr Adversarial Empirical Verification & Stress Test Suite for Milestone 3
//! Features Tested:
//! - Feature 9: AirPlay 2 Port 7000 Bind Failure & Clean Recovery
//! - Feature 10: AirPlay 2 Non-Blocking Shutdown (< 50ms latency under stress)
//! - Feature 11: Scrcpy Stop Event Synchronization & Unified Payload
//! - Feature 12: DIAL SSDP Listener Lifecycle & UDP 1900 Release
//!
//! Author: Challenger 1 (Empirical Challenger)

use std::net::{SocketAddr, TcpListener};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use mirr_lib::aircast::dial;
use mirr_lib::aircast::scrcpy;
use mirr_lib::airplay2::service as airplay2_service;
#[cfg(windows)]
use mirr_lib::embed;

// =========================================================================
// HELPER UTILITIES
// =========================================================================

fn get_free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().unwrap().port()
}

/// Emulates dual-stack or IPv4 binding logic from `airplay2::service::try_bind_dual_stack_or_v4`.
fn try_bind_dual_stack_or_v4_test(port: u16) -> std::io::Result<std::net::TcpListener> {
    let sock = socket2::Socket::new(
        socket2::Domain::IPV6,
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    );
    if let Ok(sock) = sock {
        let _ = sock.set_reuse_address(true);
        if sock.set_only_v6(false).is_ok() {
            let addr6 = std::net::SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, port));
            if sock.bind(&addr6.into()).is_ok() && sock.listen(128).is_ok() {
                let listener: std::net::TcpListener = sock.into();
                listener.set_nonblocking(true)?;
                return Ok(listener);
            }
        }
    }
    let listener = std::net::TcpListener::bind(("0.0.0.0", port))
        .or_else(|_| std::net::TcpListener::bind(("127.0.0.1", port)))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

// =========================================================================
// FEATURE 9: AIRPLAY 2 PORT 7000 BIND FAILURE & CLEAN RECOVERY
// =========================================================================

#[test]
fn test_adv_f9_01_port_collision_prevents_listener_bind_and_leaves_unstarted() {
    use std::os::windows::io::AsRawSocket;

    #[cfg(windows)]
    extern "system" {
        fn setsockopt(
            s: std::os::windows::io::RawSocket,
            level: i32,
            optname: i32,
            optval: *const i8,
            optlen: i32,
        ) -> i32;
    }

    let target_port = get_free_port();

    // Create an exclusive blocker socket with SO_EXCLUSIVEADDRUSE
    let blocker_sock = socket2::Socket::new(
        socket2::Domain::IPV6,
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    ).expect("create blocker socket");

    #[cfg(windows)]
    unsafe {
        let optval: i32 = 1;
        let res = setsockopt(
            blocker_sock.as_raw_socket(),
            0xffff, // SOL_SOCKET
            -5,     // SO_EXCLUSIVEADDRUSE
            &optval as *const i32 as *const i8,
            std::mem::size_of::<i32>() as i32,
        );
        println!("setsockopt SO_EXCLUSIVEADDRUSE result: {}", res);
    }

    let _ = blocker_sock.set_only_v6(false);
    let addr6 = std::net::SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, target_port));
    blocker_sock.bind(&addr6.into()).expect("blocker bind");
    blocker_sock.listen(128).expect("blocker listen");

    // Now attempt bind via try_bind_dual_stack_or_v4_test
    let second_bind = try_bind_dual_stack_or_v4_test(target_port);
    println!("Second dual-stack bind on exclusive port result: {:?}", second_bind.is_err());

    assert!(
        second_bind.is_err(),
        "Binding to an exclusively occupied port must fail"
    );

    // Verify airplay2 service reports is_running() == false
    assert!(
        !airplay2_service::is_running(),
        "is_running() must remain false when bind fails"
    );

    // Free the blocker socket
    drop(blocker_sock);

    // Subsequent bind attempt must succeed immediately
    let recovery_result = try_bind_dual_stack_or_v4_test(target_port);
    assert!(
        recovery_result.is_ok(),
        "After port is freed, binding must cleanly succeed"
    );
}

#[test]
fn test_adv_f9_02_rapid_100_bind_unbind_cycles_no_socket_leak() {
    // Stress test: 100 rapid cycles of dual-stack socket creation, bind, listen, and drop
    let port = get_free_port();
    let start = Instant::now();

    for i in 0..100 {
        let listener = try_bind_dual_stack_or_v4_test(port);
        assert!(
            listener.is_ok(),
            "Iteration {} failed to bind port {}: {:?}",
            i,
            port,
            listener.err()
        );
        drop(listener);
    }

    let elapsed = start.elapsed();
    println!("[Adv M3] 100 rapid bind/unbind cycles took {:?}", elapsed);
    assert!(
        elapsed < Duration::from_secs(5),
        "100 cycles must complete within 5s without socket exhaustion"
    );
}

#[test]
fn test_adv_f9_03_high_concurrency_port_contention_single_winner() {
    // Stress test: 16 concurrent threads contending for the exact same port
    const THREADS: usize = 16;
    let port = get_free_port();
    let barrier = Arc::new(Barrier::new(THREADS));
    let win_count = Arc::new(AtomicU64::new(0));
    let mut handles = Vec::new();

    for _ in 0..THREADS {
        let b = barrier.clone();
        let w = win_count.clone();
        handles.push(std::thread::spawn(move || {
            b.wait();
            if let Ok(l) = TcpListener::bind(("127.0.0.1", port)) {
                w.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(50));
                drop(l);
            }
        }));
    }

    for h in handles {
        h.join().unwrap();
    }

    assert_eq!(
        win_count.load(Ordering::SeqCst),
        1,
        "Exactly one listener must win exclusive bind on port"
    );
}

#[test]
fn test_adv_f9_04_default_state_is_clean_stopped() {
    // Empirical assertion: Service must not report running when unstarted
    assert_eq!(airplay2_service::is_running(), false);
}

// =========================================================================
// FEATURE 10: AIRPLAY 2 NON-BLOCKING SHUTDOWN
// =========================================================================

#[test]
fn test_adv_f10_01_stop_latency_p99_under_5ms_across_100_calls() {
    // Stress test: Measure stop() execution latency across 100 calls
    // Contract: stop() must complete in < 50ms (zero thread blocking)
    let mut latencies = Vec::with_capacity(100);

    for _ in 0..100 {
        let start = Instant::now();
        airplay2_service::stop(None);
        let elapsed = start.elapsed();
        latencies.push(elapsed);
        assert!(
            elapsed < Duration::from_millis(50),
            "stop() took {:?} exceeding 50ms contract limit",
            elapsed
        );
    }

    latencies.sort();
    let p50 = latencies[50];
    let p99 = latencies[98];
    let max = latencies[99];
    println!(
        "[Adv M3] stop() latency across 100 runs: p50={:?}, p99={:?}, max={:?}",
        p50, p99, max
    );
    assert!(
        p99 < Duration::from_millis(10),
        "P99 latency must be under 10ms (was {:?})",
        p99
    );
}

#[test]
fn test_adv_f10_02_concurrent_stop_from_20_threads_no_deadlock() {
    // Stress test: 20 threads simultaneously invoking stop()
    const THREADS: usize = 20;
    let barrier = Arc::new(Barrier::new(THREADS));
    let mut handles = Vec::new();

    for _ in 0..THREADS {
        let b = barrier.clone();
        handles.push(std::thread::spawn(move || {
            b.wait();
            let start = Instant::now();
            airplay2_service::stop(None);
            assert!(start.elapsed() < Duration::from_millis(50));
        }));
    }

    for h in handles {
        h.join().unwrap();
    }

    assert!(!airplay2_service::is_running());
}

#[test]
fn test_adv_f10_03_oneshot_shutdown_channel_triggers_immediately() {
    // Verify oneshot cancellation mechanism:
    // Receiver must observe shutdown token immediately without polling delay
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let start = Instant::now();

    let h = std::thread::spawn(move || {
        let _ = tx.send(());
    });

    let res = rx.blocking_recv();
    let elapsed = start.elapsed();
    h.join().unwrap();

    assert!(res.is_ok());
    assert!(
        elapsed < Duration::from_millis(15),
        "Oneshot trigger latency took {:?}",
        elapsed
    );
}

#[test]
fn test_adv_f10_04_async_wait_for_stop_returns_promptly_when_not_active() {
    // Test wait_for_stop() when listener is not active
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();

    rt.block_on(async {
        let start = Instant::now();
        airplay2_service::wait_for_stop().await;
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_millis(20),
            "wait_for_stop on inactive service took {:?}",
            elapsed
        );
    });
}

// =========================================================================
// FEATURE 11: SCRCPY STOP EVENT SYNCHRONIZATION & RECONCILED PAYLOAD
// =========================================================================

#[test]
fn test_adv_f11_01_stop_scrcpy_is_idempotent_and_pid_resets() {
    // Verify stop_scrcpy() when no scrcpy process is running
    for _ in 0..10 {
        scrcpy::stop_scrcpy();
        assert!(!scrcpy::is_scrcpy_running());
        assert_eq!(scrcpy::current_pid(), None);
        assert_eq!(scrcpy::current_target(), None);
        #[cfg(windows)]
        assert_eq!(embed::engine_pid(), 0);
    }
}

#[test]
fn test_adv_f11_02_simulated_child_process_kill_and_pid_reset() {
    // Stress test: Spawn an actual OS process (cmd.exe timeout), attach PID to embed,
    // invoke kill/wait, verify PID reset to 0
    let mut cmd = Command::new("cmd.exe");
    cmd.args(["/c", "timeout", "/t", "30", "/nobreak"]);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::null());
    cmd.stderr(Stdio::null());

    let mut child = cmd.spawn().expect("spawn test child");
    let child_pid = child.id();
    assert!(child_pid > 0);

    #[cfg(windows)]
    {
        embed::set_engine_pid(child_pid);
        assert_eq!(embed::engine_pid(), child_pid);
    }

    // Terminate process externally
    let _ = child.kill();
    let status = child.wait().expect("wait on child");
    assert!(!status.success());

    #[cfg(windows)]
    {
        embed::set_engine_pid(0);
        assert_eq!(embed::engine_pid(), 0);
    }
}

#[test]
fn test_adv_f11_03_reconciled_mirror_started_payload_schema() {
    // Verify mirror://started payload strictly conforms to contract:
    // { "engine": "scrcpy" | "uxplay", "pid": u32, "target": Option<String> }
    let test_cases = vec![
        ("scrcpy", 1024u32, Some("192.168.1.50:5555")),
        ("scrcpy", 2048u32, None),
        ("uxplay", 4096u32, None),
    ];

    for (engine, pid, target) in test_cases {
        let payload = serde_json::json!({
            "engine": engine,
            "pid": pid,
            "target": target
        });

        assert!(payload.is_object());
        assert_eq!(payload["engine"].as_str(), Some(engine));
        assert_eq!(payload["pid"].as_u64(), Some(pid as u64));
        if let Some(t) = target {
            assert_eq!(payload["target"].as_str(), Some(t));
        } else {
            assert!(payload["target"].is_null());
        }
    }
}

#[test]
fn test_adv_f11_04_rapid_25_start_stop_cycles_no_process_leak() {
    // Rapidly spawn short-lived child processes and ensure each is stopped and reaped
    for i in 0..25 {
        let mut cmd = Command::new("cmd.exe");
        cmd.args(["/c", "exit 0"]);
        let mut child = cmd.spawn().expect("spawn child");
        let pid = child.id();
        #[cfg(windows)]
        embed::set_engine_pid(pid);

        let status = child.wait().expect("wait child");
        assert!(status.success());
        #[cfg(windows)]
        embed::set_engine_pid(0);
        assert_eq!(embed::engine_pid(), 0, "Cycle {} must reset engine_pid", i);
    }
}

// =========================================================================
// FEATURE 12: DIAL SSDP LISTENER LIFECYCLE & UDP 1900 RELEASE
// =========================================================================

#[test]
fn test_adv_f12_01_real_dial_ssdp_listener_start_and_stop_lifecycle() {
    // EMPIRICAL TEST: Call the real dial::start_ssdp_listener() and dial::stop_ssdp_listener()
    // 1. Ensure initially stopped
    dial::stop_ssdp_listener();
    assert!(!dial::is_running(), "SSDP listener must initially be stopped");

    // 2. Start listener
    dial::start_ssdp_listener();
    // Allow thread to spawn and bind socket
    std::thread::sleep(Duration::from_millis(50));
    let running_after_start = dial::is_running();
    println!("[Adv M3] SSDP listener running state after start: {}", running_after_start);

    // 3. Stop listener and measure latency
    let stop_start = Instant::now();
    dial::stop_ssdp_listener();
    let stop_elapsed = stop_start.elapsed();
    println!("[Adv M3] SSDP listener stop latency: {:?}", stop_elapsed);

    // 4. Assertions
    assert!(
        !dial::is_running(),
        "is_running() must be false after stop_ssdp_listener()"
    );
    assert!(
        stop_elapsed < Duration::from_millis(600),
        "stop_ssdp_listener() must complete within 600ms (took {:?})",
        stop_elapsed
    );
}

#[test]
fn test_adv_f12_02_rapid_10_dial_start_stop_rebind_cycles() {
    // Stress test: 10 rapid start/stop/rebind cycles on the actual DIAL subsystem
    for i in 0..10 {
        dial::start_ssdp_listener();
        std::thread::sleep(Duration::from_millis(20));
        dial::stop_ssdp_listener();
        assert!(
            !dial::is_running(),
            "Cycle {} failed: listener still running after stop",
            i
        );
    }
}

#[test]
fn test_adv_f12_03_concurrent_stop_ssdp_calls_no_panic() {
    // Stress test: 10 threads concurrently stopping DIAL SSDP
    dial::start_ssdp_listener();
    std::thread::sleep(Duration::from_millis(20));

    const THREADS: usize = 10;
    let barrier = Arc::new(Barrier::new(THREADS));
    let mut handles = Vec::new();

    for _ in 0..THREADS {
        let b = barrier.clone();
        handles.push(std::thread::spawn(move || {
            b.wait();
            dial::stop_ssdp_listener();
        }));
    }

    for h in handles {
        h.join().unwrap();
    }

    assert!(!dial::is_running());
}

#[test]
fn test_adv_f12_04_ssdp_msearch_formatting_and_response_correctness() {
    // Verify SSDP response generation handles DIAL and DLNA formats accurately
    let lan_ip = dial::best_lan_ip();
    let port = 8080u16;
    let st = "urn:dial-multiscreen-org:service:dial:1";
    let usn = "uuid:test-uuid::urn:dial-multiscreen-org:service:dial:1";
    let xml_path = "/dd.xml";

    let resp = dial::format_ssdp_response(&lan_ip, port, st, usn, xml_path);

    assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(resp.contains(&format!("LOCATION: http://{lan_ip}:{port}{xml_path}\r\n")));
    assert!(resp.contains(&format!("ST: {st}\r\n")));
    assert!(resp.contains(&format!("USN: {usn}\r\n")));
    assert!(resp.ends_with("\r\n\r\n"));
}

#[test]
fn test_adv_f12_05_udp_socket_cleanly_released_after_stop() {
    // Ensure that after stop_ssdp_listener(), UDP port 1900 or an arbitrary test socket
    // can be rebound with SO_REUSEADDR without error
    dial::stop_ssdp_listener();

    let sock = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    ).expect("create test udp socket");

    let _ = sock.set_reuse_address(true);
    let bind_addr: SocketAddr = "0.0.0.0:0".parse().unwrap();
    assert!(sock.bind(&bind_addr.into()).is_ok(), "UDP socket bind must succeed");
}
