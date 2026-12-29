//! Adversarial Atomic Configuration Persistence Tests
//! Written by Challenger 2 for Milestone 1 Empirical Verification
//!
//! Verifies:
//! 1. 50-thread concurrent stampede write to the exact same path.
//! 2. Heavy concurrent writer-reader loop (200 writes with simultaneous reads) to ensure zero corruption or partial reads.
//! 3. Write failure handling on unwritable / read-only paths to verify clean deletion of temporary files (.tmp).

use mirr_lib::engines::{load_config_from_path, save_config_to_path, EngineConfig};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

/// Helper to generate a unique isolated test directory
fn unique_test_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mirr-adv-test-{label}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("Failed to create test dir");
    dir
}

/// Helper to count lingering .tmp files in a directory
fn count_lingering_tmp_files(dir: &std::path::Path) -> usize {
    if !dir.exists() {
        return 0;
    }
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .count()
}

#[test]
fn test_50_thread_concurrent_stampede_writes() {
    let test_dir = unique_test_dir("50-thread-stampede");
    let target_file = test_dir.join("settings.json");

    const NUM_THREADS: usize = 50;
    let barrier = Arc::new(Barrier::new(NUM_THREADS));
    let success_count = Arc::new(AtomicUsize::new(0));
    let failure_count = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::with_capacity(NUM_THREADS);

    for i in 0..NUM_THREADS {
        let b = Arc::clone(&barrier);
        let s_cnt = Arc::clone(&success_count);
        let f_cnt = Arc::clone(&failure_count);
        let file_path = target_file.clone();

        handles.push(thread::spawn(move || {
            let mut cfg = EngineConfig::default();
            cfg.broadcast_name = format!("Stampede-Worker-{i}");
            cfg.fps = if i % 2 == 0 { 30 } else { 60 };
            cfg.vsync = i % 3 != 0;

            // Synchronize all 50 threads to hit the filesystem at the exact same instant
            b.wait();

            match save_config_to_path(&cfg, &file_path) {
                Ok(_) => {
                    s_cnt.fetch_add(1, Ordering::SeqCst);
                }
                Err(_e) => {
                    // Under intense Windows rename collisions, retry exhaustion may occur,
                    // which is an acceptable error as long as no partial/corrupted files leak.
                    f_cnt.fetch_add(1, Ordering::SeqCst);
                }
            }
        }));
    }

    for h in handles {
        h.join().expect("Thread joined successfully");
    }

    let successes = success_count.load(Ordering::SeqCst);
    let failures = failure_count.load(Ordering::SeqCst);
    println!("[Stampede Test] 50 threads completed: {successes} succeeded, {failures} failed on collision");

    // At least one write MUST have succeeded
    assert!(successes > 0, "At least one write must succeed");

    // Target file must exist and be strictly non-empty
    assert!(target_file.is_file(), "Target settings.json file must exist");
    let metadata = fs::metadata(&target_file).expect("Metadata query failed");
    assert!(metadata.len() > 0, "Target file must not be 0 bytes! Observed: {} bytes", metadata.len());

    // File contents must be valid JSON deserializable into EngineConfig
    let loaded = load_config_from_path(&target_file);
    assert!(
        loaded.broadcast_name.starts_with("Stampede-Worker-"),
        "Loaded broadcast name was invalid: {}",
        loaded.broadcast_name
    );
    assert!(loaded.fps == 30 || loaded.fps == 60);

    // CRITICAL ADVERSARIAL CHECK: Zero .tmp files may leak in the directory
    let lingering_tmp = count_lingering_tmp_files(&test_dir);
    assert_eq!(
        lingering_tmp, 0,
        "LEAK DETECTED: {lingering_tmp} lingering .tmp files found in {test_dir:?}"
    );

    let _ = fs::remove_dir_all(&test_dir);
}

#[test]
fn test_concurrent_writer_reader_stream_integrity() {
    let test_dir = unique_test_dir("writer-reader-integrity");
    let target_file = test_dir.join("settings.json");

    // Initialize with a known baseline config
    let initial_cfg = EngineConfig::default();
    save_config_to_path(&initial_cfg, &target_file).expect("Initial write");

    let stop_signal = Arc::new(AtomicBool::new(false));
    let read_corruption_count = Arc::new(AtomicUsize::new(0));
    let successful_reads = Arc::new(AtomicUsize::new(0));

    // Spawn 10 Reader Threads
    let mut reader_handles = Vec::new();
    for _ in 0..10 {
        let stop = Arc::clone(&stop_signal);
        let corrupt_cnt = Arc::clone(&read_corruption_count);
        let succ_reads = Arc::clone(&successful_reads);
        let path = target_file.clone();

        reader_handles.push(thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                if path.exists() {
                    match fs::read_to_string(&path) {
                        Ok(content) => {
                            if content.is_empty() {
                                corrupt_cnt.fetch_add(1, Ordering::SeqCst);
                            } else {
                                match serde_json::from_str::<EngineConfig>(&content) {
                                    Ok(_) => {
                                        succ_reads.fetch_add(1, Ordering::SeqCst);
                                    }
                                    Err(_) => {
                                        corrupt_cnt.fetch_add(1, Ordering::SeqCst);
                                    }
                                }
                            }
                        }
                        Err(_) => {
                            // Transient Windows read lock during rename is possible
                        }
                    }
                }
                thread::sleep(Duration::from_millis(1));
            }
        }));
    }

    // Spawn 10 Writer Threads each performing 20 writes in rapid succession
    let mut writer_handles = Vec::new();
    for w in 0..10 {
        let path = target_file.clone();
        writer_handles.push(thread::spawn(move || {
            for i in 0..20 {
                let mut cfg = EngineConfig::default();
                cfg.broadcast_name = format!("Burst-{w}-{i}");
                cfg.fps = (i % 2 + 1) * 30;
                let _ = save_config_to_path(&cfg, &path);
                thread::sleep(Duration::from_millis(2));
            }
        }));
    }

    for wh in writer_handles {
        wh.join().expect("Writer thread finished");
    }

    // Signal readers to stop
    stop_signal.store(true, Ordering::SeqCst);
    for rh in reader_handles {
        rh.join().expect("Reader thread finished");
    }

    let corruptions = read_corruption_count.load(Ordering::SeqCst);
    let total_reads = successful_reads.load(Ordering::SeqCst);
    println!("[Writer-Reader Test] Total valid reads: {total_reads}, Corrupt reads: {corruptions}");

    assert_eq!(
        corruptions, 0,
        "CONCURRENCY DEFECT: Reader threads observed {corruptions} partial or corrupted reads!"
    );
    assert!(total_reads > 50, "Must have performed significant number of reads");

    // Final file must be valid
    let final_cfg = load_config_from_path(&target_file);
    assert!(final_cfg.broadcast_name.starts_with("Burst-"));

    // Check for temp file leaks
    let lingering_tmp = count_lingering_tmp_files(&test_dir);
    assert_eq!(
        lingering_tmp, 0,
        "LEAK DETECTED: {lingering_tmp} lingering .tmp files found in {test_dir:?}"
    );

    let _ = fs::remove_dir_all(&test_dir);
}

#[test]
fn test_write_failure_cleans_temporary_file_without_leak() {
    let test_dir = unique_test_dir("write-failure-cleanup");
    let target_file = test_dir.join("settings.json");

    // Create an initial valid file
    let cfg = EngineConfig::default();
    save_config_to_path(&cfg, &target_file).expect("Initial write");

    // On Windows, marking the target file as read-only causes std::fs::rename to fail with Access Denied
    let mut perms = fs::metadata(&target_file).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&target_file, perms).expect("Set readonly");

    // Now attempt to overwrite the read-only file
    let mut updated_cfg = EngineConfig::default();
    updated_cfg.broadcast_name = "ShouldFailWrite".to_string();

    let err = save_config_to_path(&updated_cfg, &target_file);
    assert!(err.is_err(), "Writing over a read-only file must return an Err");

    // Adversarial verification: verify that the temporary file (.tmp) was cleaned up and NOT left on disk
    let lingering_tmp = count_lingering_tmp_files(&test_dir);
    assert_eq!(
        lingering_tmp, 0,
        "LEAK DETECTED: Temporary file was not cleaned up on write failure! Found: {lingering_tmp}"
    );

    // Revert read-only permission so cleanup can delete the test directory
    let mut perms = fs::metadata(&target_file).unwrap().permissions();
    perms.set_readonly(false);
    fs::set_permissions(&target_file, perms).expect("Reset readonly");

    let _ = fs::remove_dir_all(&test_dir);
}

#[test]
fn test_unwritable_path_fails_cleanly() {
    let test_dir = unique_test_dir("unwritable-path");
    
    // Try to write to a path where a directory already exists with the target file's name
    let dir_as_file = test_dir.join("dir_blocking_file.json");
    fs::create_dir_all(&dir_as_file).expect("Create blocking dir");

    let cfg = EngineConfig::default();
    // Passing dir_as_file as path should fail on rename or create
    let res = save_config_to_path(&cfg, &dir_as_file);
    assert!(res.is_err(), "Must fail when target path is a directory");

    // Verify no .tmp files leak
    let lingering_tmp = count_lingering_tmp_files(&test_dir);
    assert_eq!(
        lingering_tmp, 0,
        "LEAK DETECTED: Temporary file was left behind when targeting existing directory: {lingering_tmp}"
    );

    let _ = fs::remove_dir_all(&test_dir);
}
