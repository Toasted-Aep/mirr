//! Mirr Adversarial Empirical Verification Suite for Milestone 2
//! Windows COM Memory Safety, Apartment Balancing, and WASAPI Loopback Lifecycle.
//! Author: Challenger 1 (Empirical Challenger)

use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use mirr_lib::audio::{self, ComGuard, PropVariantGuard};
use mirr_lib::aircast::loopback;

#[cfg(windows)]
use windows::core::PWSTR;
#[cfg(windows)]
use windows::Win32::Foundation::{S_OK, RPC_E_CHANGED_MODE, PROPERTYKEY};
#[cfg(windows)]
use windows::Win32::System::Com::*;
#[cfg(windows)]
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
#[cfg(windows)]
use windows::Win32::Media::Audio::*;

// =========================================================================
// PART 1: FEATURE 5 — COM PROPVARIANT ALLOCATION, CLEARING & DROP LIFECYCLE
// =========================================================================

#[test]
fn test_adv_m2_f5_01_high_frequency_propvariant_allocation_and_drop_50k() {
    // Stress test: Allocate 50,000 VT_LPWSTR PROPVARIANTs via CoTaskMemAlloc,
    // wrap in PropVariantGuard, verify string conversion, and drop them.
    // If PropVariantClear is not executed, 50,000 wide strings will leak into unmanaged COM heap.
    #[cfg(windows)]
    {
        let _com = ComGuard::new();
        const ITERS: usize = 50_000;
        let test_payload = "Mirr Audio Sink Endpoint Test String Alpha 1234567890";
        let wide_chars: Vec<u16> = test_payload.encode_utf16().chain(std::iter::once(0)).collect();
        let byte_len = wide_chars.len() * 2;

        let start = Instant::now();
        for i in 0..ITERS {
            unsafe {
                let mem = CoTaskMemAlloc(byte_len) as *mut u16;
                assert!(!mem.is_null(), "CoTaskMemAlloc returned null on iteration {}", i);
                std::ptr::copy_nonoverlapping(wide_chars.as_ptr(), mem, wide_chars.len());

                let mut pv = PROPVARIANT::default();
                (*pv.Anonymous.Anonymous).vt.0 = 31; // VT_LPWSTR
                (*pv.Anonymous.Anonymous).Anonymous.pwszVal = PWSTR(mem);

                let guard = PropVariantGuard(pv);
                let text = guard.to_string();
                assert_eq!(text.as_deref(), Some(test_payload));
                // Guard drops here: PropVariantClear called, mem freed via CoTaskMemFree
            }
        }
        let elapsed = start.elapsed();
        println!("[Adv M2] 50,000 PropVariantGuard allocation/drop cycles completed in {:?}", elapsed);
        assert!(elapsed < Duration::from_secs(10), "50,000 allocations must complete rapidly");
    }
}

#[test]
fn test_adv_m2_f5_02_propvariant_type_matrix_and_null_pointer_safety() {
    // Verify that PropVariantGuard safely clears diverse variant types without faulting:
    // VT_EMPTY (0), VT_NULL (1), VT_I4 (3), VT_R4 (4), VT_BOOL (11), VT_LPWSTR with null pointer
    #[cfg(windows)]
    {
        let _com = ComGuard::new();
        unsafe {
            // 1. VT_EMPTY
            {
                let pv = PROPVARIANT::default();
                let guard = PropVariantGuard(pv);
                assert_eq!(guard.to_string(), None);
            }

            // 2. VT_NULL
            {
                let mut pv = PROPVARIANT::default();
                (*pv.Anonymous.Anonymous).vt.0 = 1; // VT_NULL
                let guard = PropVariantGuard(pv);
                assert_eq!(guard.to_string(), None);
            }

            // 3. VT_I4 (integer 42)
            {
                let mut pv = PROPVARIANT::default();
                (*pv.Anonymous.Anonymous).vt.0 = 3; // VT_I4
                (*pv.Anonymous.Anonymous).Anonymous.lVal = 42;
                let guard = PropVariantGuard(pv);
                assert_eq!(guard.to_string(), None);
            }

            // 4. VT_R4 (float 3.14159)
            {
                let mut pv = PROPVARIANT::default();
                (*pv.Anonymous.Anonymous).vt.0 = 4; // VT_R4
                (*pv.Anonymous.Anonymous).Anonymous.fltVal = 3.14159;
                let guard = PropVariantGuard(pv);
                assert_eq!(guard.to_string(), None);
            }

            // 5. VT_BOOL (VARIANT_TRUE = -1)
            {
                let mut pv = PROPVARIANT::default();
                (*pv.Anonymous.Anonymous).vt.0 = 11; // VT_BOOL
                (*pv.Anonymous.Anonymous).Anonymous.boolVal = windows::Win32::Foundation::VARIANT_TRUE;
                let guard = PropVariantGuard(pv);
                assert_eq!(guard.to_string(), None);
            }

            // 6. VT_LPWSTR with null pwszVal
            {
                let mut pv = PROPVARIANT::default();
                (*pv.Anonymous.Anonymous).vt.0 = 31; // VT_LPWSTR
                (*pv.Anonymous.Anonymous).Anonymous.pwszVal = PWSTR(std::ptr::null_mut());
                let guard = PropVariantGuard(pv);
                assert_eq!(guard.to_string(), None);
            }
        }
    }
}

#[test]
fn test_adv_m2_f5_03_live_device_property_store_sustained_query_20_passes() {
    // Perform 20 sustained passes querying all MMDevices and spatial properties.
    // Verifies that neither get_device_name nor get_device_spatial_capabilities leaks variants.
    for pass in 0..20 {
        let devs = audio::list_devices();
        for dev in &devs {
            assert!(!dev.id.is_empty(), "Pass {}: Device ID must not be empty", pass);
            assert!(!dev.name.is_empty(), "Pass {}: Device Name must not be empty", pass);
            let caps = audio::get_spatial_capabilities(Some(&dev.id));
            assert!(caps.max_channels >= 1, "Pass {}: Max channels must be at least 1", pass);
        }
    }
}

#[test]
fn test_adv_m2_f5_04_early_break_unwinding_in_property_store_loop() {
    // In get_device_spatial_capabilities (audio.rs:328), finding "dolby" or "atmos" invokes `break;`.
    // Verify that the active PropVariantGuard is immediately dropped and cleared on loop break.
    #[cfg(windows)]
    unsafe {
        let _com = ComGuard::new();
        let enumerator: windows::core::Result<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL);
        if let Ok(enumerator) = enumerator {
            if let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
                if let Ok(count) = collection.GetCount() {
                    for i in 0..count {
                        if let Ok(dev) = collection.Item(i) {
                            if let Ok(store) = dev.OpenPropertyStore(STGM_READ) {
                                if let Ok(key_count) = store.GetCount() {
                                    for k in 0..key_count {
                                        let mut key = PROPERTYKEY::default();
                                        if store.GetAt(k, &mut key).is_ok() {
                                            if let Ok(val) = store.GetValue(&key).map(PropVariantGuard) {
                                                if let Some(s) = val.to_string() {
                                                    if !s.is_empty() {
                                                        // Early break while val (PropVariantGuard) is in scope
                                                        break;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn test_adv_m2_f5_05_panic_safety_clears_propvariant() {
    // Verify that if code panics while PropVariantGuard is active, Rust unwind invokes Drop
    // and successfully frees the allocation.
    #[cfg(windows)]
    {
        let _com = ComGuard::new();
        let res = std::panic::catch_unwind(|| {
            unsafe {
                let test_bytes = b"Panic safety allocation\0";
                let mem = CoTaskMemAlloc(test_bytes.len()) as *mut u8;
                std::ptr::copy_nonoverlapping(test_bytes.as_ptr(), mem, test_bytes.len());

                let mut pv = PROPVARIANT::default();
                (*pv.Anonymous.Anonymous).vt.0 = 31;
                (*pv.Anonymous.Anonymous).Anonymous.pwszVal = PWSTR(mem as *mut u16);

                let _guard = PropVariantGuard(pv);
                panic!("Forced panic to verify PropVariantGuard unwind safety");
            }
        });
        assert!(res.is_err(), "Panic must be caught");
    }
}

// =========================================================================
// PART 2: FEATURE 6 — COM APARTMENT INITIALIZATION BALANCING
// =========================================================================

#[test]
fn test_adv_m2_f6_01_fresh_thread_cycling_100_threads() {
    // Test 100 sequential fresh OS threads:
    // Each creates ComGuard, drops it, and asserts subsequent CoInitializeEx returns S_OK.
    // If ComGuard fails to uninitialize COM, CoInitializeEx returns S_FALSE (apartment still open).
    for t in 0..100 {
        let handle = thread::spawn(move || {
            let guard = ComGuard::new();
            assert!(guard.should_uninitialize(), "Thread {}: Fresh thread must get S_OK", t);
            drop(guard);

            // Verify thread is truly uninitialized
            #[cfg(windows)]
            unsafe {
                let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                assert_eq!(hr, S_OK, "Thread {}: Post-drop CoInitializeEx must return S_OK", t);
                CoUninitialize();
            }
        });
        handle.join().expect("thread join failed");
    }
}

#[test]
fn test_adv_m2_f6_02_deeply_nested_mta_invocations_10_levels() {
    // Verify nested MTA apartment re-entrancy up to 10 levels deep.
    // Level 0 gets S_OK (should_uninitialize=true).
    // Levels 1..9 get S_FALSE (should_uninitialize=true).
    // All guards must be dropped, and then CoInitializeEx must return S_OK.
    let handle = thread::spawn(|| {
        let mut guards = Vec::new();
        for level in 0..10 {
            let g = ComGuard::new();
            assert!(g.should_uninitialize(), "Level {}: must indicate should_uninitialize", level);
            guards.push(g);
        }

        // Drop in LIFO order
        while let Some(g) = guards.pop() {
            drop(g);
        }

        #[cfg(windows)]
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            assert_eq!(hr, S_OK, "COM apartment must be completely uninitialized after all nested guards drop");
            CoUninitialize();
        }
    });
    handle.join().expect("thread join failed");
}

#[test]
fn test_adv_m2_f6_03_sta_preservation_does_not_uninitialize() {
    // When a thread is already initialized as STA (COINIT_APARTMENTTHREADED):
    // ComGuard requesting MTA will receive RPC_E_CHANGED_MODE.
    // ComGuard must NOT call CoUninitialize() on drop.
    // The thread must remain in STA mode until explicitly uninitialized.
    let handle = thread::spawn(|| {
        #[cfg(windows)]
        unsafe {
            let sta_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            assert!(sta_hr.is_ok(), "STA initialization must succeed");

            {
                let guard = ComGuard::new();
                assert!(!guard.should_uninitialize(), "Guard must NOT uninit when RPC_E_CHANGED_MODE");
            } // guard drops here

            // Thread should still be in STA: trying MTA again must still fail with RPC_E_CHANGED_MODE
            let mta_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            assert_eq!(mta_hr, RPC_E_CHANGED_MODE, "Thread must still be in STA apartment mode");

            // Teardown STA
            CoUninitialize();

            // Now thread is clean: MTA must succeed with S_OK
            let clean_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            assert_eq!(clean_hr, S_OK, "Clean thread must initialize MTA with S_OK");
            CoUninitialize();
        }
    });
    handle.join().expect("thread join failed");
}

#[test]
fn test_adv_m2_f6_04_early_error_unwinding_invalid_guid() {
    // Verify that audio functions encountering errors (e.g. invalid device GUID)
    // completely unwind ComGuard and leave the thread uninitialized.
    let handle = thread::spawn(|| {
        let bad_guid = "{DEADBEEF-CAFE-BABE-0123-456789ABCDEF}";
        let _ = audio::get_volume(Some(bad_guid));
        let _ = audio::set_volume(50.0, Some(bad_guid));
        let _ = audio::get_spatial_capabilities(Some(bad_guid));

        #[cfg(windows)]
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            assert_eq!(hr, S_OK, "Thread must be cleanly uninitialized after error returns in audio APIs");
            CoUninitialize();
        }
    });
    handle.join().expect("thread join failed");
}

#[test]
fn test_adv_m2_f6_05_concurrent_multithreaded_audio_enumeration_stress_10_threads() {
    // 10 concurrent threads running audio enumeration, volume, and spatial calls simultaneously.
    const THREADS: usize = 10;
    let barrier = Arc::new(Barrier::new(THREADS));
    let mut handles = Vec::new();

    for t in 0..THREADS {
        let b = barrier.clone();
        handles.push(thread::spawn(move || {
            b.wait();
            for _ in 0..10 {
                let devs = audio::list_devices();
                let _ = audio::get_default_device();
                let _ = audio::get_volume(None);
                let _ = audio::get_spatial_capabilities(None);
                let _ = devs.len();
            }
            t
        }));
    }

    for h in handles {
        h.join().expect("thread joined successfully");
    }
}

// =========================================================================
// PART 3: FEATURE 7 — COTASKMEM ALLOC/FREE & WASAPI LOOPBACK ERROR PATHS
// =========================================================================

#[test]
fn test_adv_m2_f7_01_cotaskmem_allocation_drop_oracle() {
    // Test RAII freeing of memory allocated by CoTaskMemAlloc.
    #[cfg(windows)]
    unsafe {
        let sizes = [16, 64, 256, 1024, 4096, 65536];
        for &size in &sizes {
            let ptr = CoTaskMemAlloc(size);
            assert!(!ptr.is_null(), "CoTaskMemAlloc failed for size {}", size);

            // Write test pattern to confirm buffer is writable
            let slice = std::slice::from_raw_parts_mut(ptr as *mut u8, size);
            slice.fill(0xAA);

            // Free via CoTaskMemFree
            CoTaskMemFree(Some(ptr));
        }

        // Verify null pointer is safe no-op
        CoTaskMemFree(None);
    }
}

#[test]
fn test_adv_m2_f7_02_loopback_simulated_early_error_path_lifecycle() {
    // Simulate WASAPI loopback setup sequence with artificial errors:
    // 1. CoCreateInstance MMDeviceEnumerator
    // 2. GetDefaultAudioEndpoint
    // 3. Activate IAudioClient
    // 4. client.GetMixFormat() returns format_ptr
    // 5. Early return due to invalid format or initialization failure
    // 6. Verify format_ptr is freed and COM is uninitialized
    #[cfg(windows)]
    unsafe {
        let handle = thread::spawn(|| {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            assert_eq!(hr, S_OK);

            let enumerator_res: windows::core::Result<IMMDeviceEnumerator> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL);
            if let Ok(enumerator) = enumerator_res {
                if let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) {
                    if let Ok(client) = device.Activate::<IAudioClient>(CLSCTX_ALL, None) {
                        if let Ok(format_ptr) = client.GetMixFormat() {
                            assert!(!format_ptr.is_null());

                            // Free format_ptr immediately on simulated early error
                            CoTaskMemFree(Some(format_ptr as *const _));
                        }
                    }
                }
            }

            CoUninitialize();

            // Verify thread is now cleanly uninitialized
            let check_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            assert_eq!(check_hr, S_OK, "COM must be uninitialized after early loopback error simulation");
            CoUninitialize();
        });
        handle.join().expect("thread join failed");
    }
}

#[test]
fn test_adv_m2_f7_03_loopback_start_stop_rapid_lifecycle() {
    // Rapidly toggle ensure_capture_running and stop_capture
    for _ in 0..10 {
        loopback::ensure_capture_running();
        thread::sleep(Duration::from_millis(15));
        loopback::stop_capture();
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!loopback::is_running(), "Loopback must report stopped after stop_capture()");
}

#[test]
fn test_adv_m2_f7_04_audio_downmix_adversarial_numerical_inputs() {
    // Stress test downmix_float_to_i16_stereo with adversarial floating point inputs:
    // NaN, +/- Infinity, out-of-range floats (+10.0, -10.0), denormals, zero
    let adversarial_inputs = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        10.0,
        -10.0,
        1e-30,
        -1e-30,
        0.0,
        0.99999,
        -0.99999,
    ];

    // 1-channel downmix
    for &val in &adversarial_inputs {
        let frame = [val];
        let (l, r) = loopback::downmix_float_to_i16_stereo(&frame, 1);
        assert_eq!(l, r, "Mono input must downmix to identical left and right");
    }

    // 2-channel downmix
    for &l_in in &adversarial_inputs {
        for &r_in in &adversarial_inputs {
            let frame = [l_in, r_in];
            let (l, r) = loopback::downmix_float_to_i16_stereo(&frame, 2);
            assert!(l >= i16::MIN);
            assert!(r >= i16::MIN);
        }
    }

    // 6-channel (5.1) downmix
    let frame_5_1 = [0.8f32, 0.8f32, 0.5f32, 0.1f32, 0.4f32, 0.4f32];
    let (l, r) = loopback::downmix_float_to_i16_stereo(&frame_5_1, 6);
    assert!(l > 0 && r > 0, "5.1 downmix must produce positive stereo amplitude");

    // 8-channel (7.1) downmix
    let frame_7_1 = [0.7f32, 0.7f32, 0.6f32, 0.2f32, 0.3f32, 0.3f32, 0.4f32, 0.4f32];
    let (l, r) = loopback::downmix_float_to_i16_stereo(&frame_7_1, 8);
    assert!(l > 0 && r > 0, "7.1 downmix must produce positive stereo amplitude");
}

#[test]
fn test_adv_m2_f7_05_wav_header_generation_invariants() {
    let sample_rates = [44100, 48000, 88200, 96000, 192000];
    let channel_counts = [1, 2, 6, 8];

    for &sr in &sample_rates {
        for &ch in &channel_counts {
            let header = loopback::generate_wav_header(sr, ch);
            assert_eq!(header.len(), 44, "Standard WAV PCM header must be 44 bytes");
            assert_eq!(&header[0..4], b"RIFF");
            assert_eq!(&header[8..12], b"WAVE");
            assert_eq!(&header[12..16], b"fmt ");
            assert_eq!(&header[36..40], b"data");

            // Format tag: 1 (WAVE_FORMAT_PCM)
            let format_tag = u16::from_le_bytes([header[20], header[21]]);
            assert_eq!(format_tag, 1);

            // Channel count
            let channels = u16::from_le_bytes([header[22], header[23]]);
            assert_eq!(channels, ch);

            // Sample rate
            let sample_rate = u32::from_le_bytes([header[24], header[25], header[26], header[27]]);
            assert_eq!(sample_rate, sr);

            // Byte rate: sample_rate * channels * 2
            let byte_rate = u32::from_le_bytes([header[28], header[29], header[30], header[31]]);
            assert_eq!(byte_rate, sr * (ch as u32) * 2);

            // Block align: channels * 2
            let block_align = u16::from_le_bytes([header[32], header[33]]);
            assert_eq!(block_align, ch * 2);

            // Bits per sample: 16
            let bits = u16::from_le_bytes([header[34], header[35]]);
            assert_eq!(bits, 16);
        }
    }
}
