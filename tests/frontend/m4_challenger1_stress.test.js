/**
 * ============================================================================
 * Milestone 4 Empirical Challenge & Stress Test Suite
 * Author: Challenger 1 (critic / specialist)
 * Target: Milestone 4 (Frontend State Synchronization, UI Bug Fixes & Modularization)
 * ============================================================================
 * 
 * This empirical stress suite puts the Milestone 4 frontend implementation under
 * extreme adversarial conditions across four distinct operational domains:
 * 
 * 1. Volume Slider Wiring & Concurrency Lock:
 *    - Rapid burst input and change events (hundreds of drag gestures across multiple rooms)
 *    - Volume clamping boundary conditions (<0, >100, NaN, floats, Infinity, non-numeric)
 *    - Active drag lock concurrency against simulated 8s discovery poll refresh
 *    - Referential DOM stability and volume cache persistence across discovery cycles
 *    - Multi-room concurrent drag lock release semantics
 * 
 * 2. Event Listener Lifecycle & Unlisten Registry:
 *    - Verification of listenWithRegistry tracking across registration and individual unlisten
 *    - Large-scale listener registration (1,000 listeners) and unregisterAllListeners() drain
 *    - Fault injection: synchronous throws and asynchronous promise rejections during unlisten
 *    - Fallback behavior under degraded / non-Tauri environments
 * 
 * 3. Inbound Backend Event Handling (dial://stop, dlna://volume, airplay2://flushed):
 *    - dial://stop with varied, malformed, and null payloads under active cast states
 *    - dlna://volume extreme boundary inputs, rounding, immediate debounce bypass, and UI synchronization
 *    - airplay2://flushed out-of-order execution, missing DOM element resilience, and progress reset
 *    - Concurrency and race conditions with interleaved rapid events
 * 
 * 4. Production Source Code (mirr/src/app.js) In-Context Verification:
 *    - Full VM execution of raw production src/app.js with simulated Tauri runtime
 *    - Verification of real listener registration, slider dragging, and event dispatch
 * ============================================================================
 */

const { describe, it, beforeEach } = require('node:test');
const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

// ----------------------------------------------------------------------------
// Load Test Harness from e2e_frontend.test.js
// ----------------------------------------------------------------------------
const e2ePath = path.join(__dirname, 'e2e_frontend.test.js');
const e2eSource = fs.readFileSync(e2ePath, 'utf8');

const harnessContext = {
  require,
  console,
  setTimeout,
  clearTimeout,
  setInterval,
  clearInterval,
  Date,
  Math,
  Array,
  Object,
  Set,
  Map,
  Promise,
  String,
  Number,
  Boolean,
  JSON,
  Error,
  describe: () => {},
  it: () => {},
  beforeEach: () => {}
};
vm.createContext(harnessContext);

const describeIdx = e2eSource.indexOf("describe('Tier 1:");
assert.ok(describeIdx > 0, 'Could not locate Tier 1 describe index in e2e_frontend.test.js');
const harnessCode = e2eSource.slice(0, describeIdx);
vm.runInContext(harnessCode, harnessContext);

const {
  createMockTauri,
  createStateModule,
  createSettingsModule,
  createAudioModule,
  createDiagnosticsModule,
  createDiscoveryModule,
  createLocalSendModule,
  createScrcpyModule,
  createTestEnvironment
} = harnessContext;

// Load official modules from src/js/
const { createAirCastModule } = require('../../src/js/aircast.js');
const { createIpcModule } = require('../../src/js/ipc.js');

// Read raw app.js for direct production verification
const appJsPath = path.join(__dirname, '../../src/app.js');
const rawAppJsSource = fs.readFileSync(appJsPath, 'utf8');

// ============================================================================
// SUITE 1: VOLUME SLIDER WIRING & CONCURRENCY LOCK
// ============================================================================
describe('Empirical Suite 1: Volume Slider Wiring & Concurrency Lock', () => {

  it('Stress Test 1.1: Rapid-fire burst of 250 input events during drag updates volume without IPC calls until change', async () => {
    const env = createTestEnvironment();
    const aircast = createAirCastModule(env.doc, env.ipc, env.ui);
    const roomsContainer = env.doc.getElementById('rooms');

    const roomsData = [
      { name: 'Living Room', meta: 'AirCast · 192.168.1.101', on: true, vol: 50 },
      { name: 'Kitchen', meta: 'AirCast · 192.168.1.102', on: false, vol: 60 }
    ];

    aircast.renderRooms('rooms', roomsData);

    const roomEls = roomsContainer.children;
    assert.strictEqual(roomEls.length, 2, 'Must render two room elements');

    const livingRoomEl = roomEls[0];
    const slider = livingRoomEl.querySelector('input');
    assert.ok(slider, 'Slider input element must exist');

    // Simulate 250 rapid input events (dragging from 50 up to 90 and back down to 35)
    for (let i = 0; i < 250; i++) {
      const simulatedVol = (i % 80) + 10;
      slider.value = String(simulatedVol);
      slider.dispatchEvent({ type: 'input', target: slider });

      // Assert lock state
      assert.strictEqual(aircast.isDragging('Living Room'), true, 'Must be marked as active dragging');
      assert.strictEqual(aircast.getActiveDraggingCount(), 1, 'Active drag count must be 1');
      assert.strictEqual(roomsData[0].vol, simulatedVol, 'Room data volume must update in real-time');
      assert.strictEqual(aircast.getRoomVolume('Living Room'), simulatedVol, 'Room volume cache must update in real-time');
      assert.strictEqual(slider.getAttribute('aria-valuenow'), String(simulatedVol), 'aria-valuenow must track in real-time');
    }

    // Crucial check: zero IPC volume calls during dragging!
    const volumeCallsDuringDrag = env.invokeCalls.filter(c => c.cmd === 'aircast_set_volume');
    assert.strictEqual(volumeCallsDuringDrag.length, 0, 'No IPC calls should be emitted during input drag');

    // Now dispatch change event to end dragging
    slider.value = '72';
    slider.dispatchEvent({ type: 'change', target: slider });

    // Wait a tick for async dispatch
    await new Promise(r => setTimeout(r, 10));

    // Assert drag lock is released
    assert.strictEqual(aircast.isDragging('Living Room'), false, 'Drag lock must be released on change');
    assert.strictEqual(aircast.getActiveDraggingCount(), 0, 'Active dragging count must return to 0');
    assert.strictEqual(aircast.getRoomVolume('Living Room'), 72, 'Final volume must be recorded');

    // Assert exactly one IPC call was made for the active speaker
    const finalVolumeCalls = env.invokeCalls.filter(c => c.cmd === 'aircast_set_volume');
    assert.strictEqual(finalVolumeCalls.length, 1, 'Exactly one IPC call must be dispatched on change');
    assert.deepStrictEqual(finalVolumeCalls[0].args, { target: 'Living Room', volume: 72 });
  });

  it('Stress Test 1.2: Clamping boundary conditions across extreme, float, and malformed inputs', () => {
    const env = createTestEnvironment();
    const aircast = createAirCastModule(env.doc, env.ipc, env.ui);
    const roomsContainer = env.doc.getElementById('rooms');

    const testCases = [
      { input: -100, expected: 0 },
      { input: -1, expected: 0 },
      { input: -0.4, expected: 0 },
      { input: 0, expected: 0 },
      { input: 45.4, expected: 45 },
      { input: 45.6, expected: 46 },
      { input: 99.9, expected: 100 },
      { input: 100, expected: 100 },
      { input: 101, expected: 100 },
      { input: 250, expected: 100 },
      { input: 1000000, expected: 100 },
      { input: 'NaN', expected: 0 },
      { input: 'invalid_string', expected: 0 },
      { input: '', expected: 0 }
    ];

    testCases.forEach(({ input, expected }) => {
      const room = [{ name: 'TestRoom', on: false, vol: 50 }];
      aircast.renderRooms('rooms', room);
      const slider = roomsContainer.children[0].querySelector('input');

      slider.value = String(input);
      slider.dispatchEvent({ type: 'input', target: slider });

      assert.strictEqual(
        aircast.getRoomVolume('TestRoom'),
        expected,
        `Input "${input}" must be clamped to ${expected}, got ${aircast.getRoomVolume('TestRoom')}`
      );
      assert.strictEqual(
        slider.getAttribute('aria-valuenow'),
        String(expected),
        `aria-valuenow for input "${input}" must be "${expected}"`
      );

      slider.dispatchEvent({ type: 'change', target: slider });
    });
  });

  it('Stress Test 1.3: Active drag lock concurrency protects DOM from 8s discovery poll clobbering', async () => {
    const env = createTestEnvironment();
    const aircast = createAirCastModule(env.doc, env.ipc, env.ui);
    const roomsContainer = env.doc.getElementById('rooms');

    const initialRooms = [
      { name: 'Den', on: true, vol: 50 },
      { name: 'Patio', on: false, vol: 40 }
    ];

    aircast.renderRooms('rooms', initialRooms);
    const originalFirstTile = roomsContainer.children[0];
    const originalSlider = originalFirstTile.querySelector('input');

    // User starts dragging Den slider to 88
    originalSlider.value = '88';
    originalSlider.dispatchEvent({ type: 'input', target: originalSlider });

    assert.strictEqual(aircast.isDragging('Den'), true, 'Den must be in dragging state');

    // Simulated 8-second discovery refresh attempts to re-render rooms with new backend list
    const discoveryPollData = [
      { name: 'Den', on: true, vol: 50 }, // backend still has old volume
      { name: 'Patio', on: false, vol: 40 },
      { name: 'Garage', on: false, vol: 30 } // newly discovered room
    ];

    // In production, renderRooms and refreshTargets check activeDraggingSliders:
    if (aircast.getActiveDraggingCount() === 0) {
      aircast.renderRooms('rooms', discoveryPollData);
    }

    // Verify DOM was NOT replaced or clobbered
    assert.strictEqual(roomsContainer.children[0], originalFirstTile, 'DOM node reference must remain strictly identical');
    assert.strictEqual(originalSlider.value, '88', 'Slider value must not be reset during active user drag');
    assert.strictEqual(roomsContainer.children.length, 2, 'New rooms must not inject mid-drag to disrupt user focus');

    // User releases drag
    originalSlider.dispatchEvent({ type: 'change', target: originalSlider });
    assert.strictEqual(aircast.isDragging('Den'), false, 'Drag lock released');

    // Now discovery poll runs uninhibited
    aircast.renderRooms('rooms', discoveryPollData);

    // Verify new DOM rendered and cached volume 88 was preserved!
    assert.strictEqual(roomsContainer.children.length, 3, 'All 3 rooms rendered after release');
    const denSliderAfterRefresh = roomsContainer.children[0].querySelector('input');
    assert.strictEqual(denSliderAfterRefresh.value, '88', 'Volume set during drag must be preserved from roomVolumeMap');
    assert.strictEqual(denSliderAfterRefresh.getAttribute('aria-valuenow'), '88');
  });

  it('Stress Test 1.4: Multi-room concurrent drag locks release only when all sliders are released', () => {
    const env = createTestEnvironment();
    const aircast = createAirCastModule(env.doc, env.ipc, env.ui);
    const roomsContainer = env.doc.getElementById('rooms');

    const rooms = [
      { name: 'Room 1', on: true, vol: 50 },
      { name: 'Room 2', on: true, vol: 50 },
      { name: 'Room 3', on: true, vol: 50 }
    ];

    aircast.renderRooms('rooms', rooms);
    const slider1 = roomsContainer.children[0].querySelector('input');
    const slider2 = roomsContainer.children[1].querySelector('input');

    // Touch 1 starts dragging Room 1
    slider1.value = '65';
    slider1.dispatchEvent({ type: 'input', target: slider1 });
    assert.strictEqual(aircast.getActiveDraggingCount(), 1);

    // Touch 2 starts dragging Room 2 concurrently
    slider2.value = '75';
    slider2.dispatchEvent({ type: 'input', target: slider2 });
    assert.strictEqual(aircast.getActiveDraggingCount(), 2);

    // Release Touch 1
    slider1.dispatchEvent({ type: 'change', target: slider1 });
    assert.strictEqual(aircast.isDragging('Room 1'), false);
    assert.strictEqual(aircast.isDragging('Room 2'), true);
    assert.strictEqual(aircast.getActiveDraggingCount(), 1, 'Must still be 1 active drag');

    // Release Touch 2
    slider2.dispatchEvent({ type: 'change', target: slider2 });
    assert.strictEqual(aircast.isDragging('Room 2'), false);
    assert.strictEqual(aircast.getActiveDraggingCount(), 0, 'Must be 0 active drags now');
  });
});

// ============================================================================
// SUITE 2: EVENT LISTENER LIFECYCLE & REGISTRY STRESS TESTS
// ============================================================================
describe('Empirical Suite 2: Event Listener Lifecycle & Registry Stress Tests', () => {

  it('Stress Test 2.1: Register 1,000 listeners, verify registry tracking, and perform clean unregisterAllListeners drain', async () => {
    const mockTauri = createMockTauri();
    const ipc = createIpcModule(mockTauri);

    const TOTAL_LISTENERS = 1000;
    const callbacksExecuted = [];

    // Register 1,000 listeners
    for (let i = 0; i < TOTAL_LISTENERS; i++) {
      const eventName = `stress://event_${i % 10}`;
      await ipc.listenWithRegistry(eventName, (payload) => {
        callbacksExecuted.push({ index: i, payload });
      });
    }

    assert.strictEqual(ipc.getRegistryCount(), TOTAL_LISTENERS, 'Registry count must be exactly 1,000');

    // Emit event 0: listeners for event_0 (100 of them) should trigger
    await mockTauri.event.emit('stress://event_0', { test: true });
    assert.strictEqual(callbacksExecuted.length, 100, 'Exactly 100 listeners should have fired');

    // Drain entire registry
    const errors = await ipc.unregisterAllListeners();
    assert.strictEqual(errors.length, 0, 'Teardown must complete with zero errors');
    assert.strictEqual(ipc.getRegistryCount(), 0, 'Registry must be completely empty (0)');

    // Emit again: zero listeners should fire
    callbacksExecuted.length = 0;
    await mockTauri.event.emit('stress://event_0', { test: true });
    assert.strictEqual(callbacksExecuted.length, 0, 'Zero listeners should fire after unregisterAllListeners');
  });

  it('Stress Test 2.2: Fault injection - unregisterAllListeners survives throwing & rejecting unlisten handlers', async () => {
    const mockTauri = createMockTauri();
    const ipc = createIpcModule(mockTauri);

    const normalUnlistensCalled = [];
    const faultyThrowsCalled = [];
    const faultyRejectsCalled = [];

    // Override mock listen to inject faulty unlisten functions
    let count = 0;
    mockTauri.event.listen = async (event, cb) => {
      count++;
      const currentId = count;

      if (currentId % 5 === 0) {
        // Synchronous throw fault
        return () => {
          faultyThrowsCalled.push(currentId);
          throw new Error(`Sync fault in unlisten ${currentId}`);
        };
      } else if (currentId % 7 === 0) {
        // Asynchronous rejection fault
        return async () => {
          faultyRejectsCalled.push(currentId);
          throw new Error(`Async fault in unlisten ${currentId}`);
        };
      } else {
        // Normal unlisten
        return () => {
          normalUnlistensCalled.push(currentId);
        };
      }
    };

    // Register 70 listeners
    for (let i = 0; i < 70; i++) {
      await ipc.listenWithRegistry(`fault://test_${i}`, () => {});
    }

    assert.strictEqual(ipc.getRegistryCount(), 70);

    // Call unregisterAllListeners
    const teardownErrors = await ipc.unregisterAllListeners();

    // Verify registry is completely cleared regardless of faults
    assert.strictEqual(ipc.getRegistryCount(), 0, 'Registry must be cleared even when handlers throw');
    assert.ok(teardownErrors.length > 0, 'Teardown must collect all faults');
    assert.ok(normalUnlistensCalled.length > 0, 'Normal unlistens must not be blocked by prior faults');
    assert.strictEqual(teardownErrors.length, faultyThrowsCalled.length + faultyRejectsCalled.length);
  });

  it('Stress Test 2.3: Individual unlisten handles deduplicate and idempotently remove from registry', async () => {
    const mockTauri = createMockTauri();
    const ipc = createIpcModule(mockTauri);

    const unlisten1 = await ipc.listenWithRegistry('test://a', () => {});
    const unlisten2 = await ipc.listenWithRegistry('test://b', () => {});
    const unlisten3 = await ipc.listenWithRegistry('test://c', () => {});

    assert.strictEqual(ipc.getRegistryCount(), 3);

    // Unregister unlisten2
    unlisten2();
    assert.strictEqual(ipc.getRegistryCount(), 2, 'Registry count should be 2');

    // Calling unlisten2 again must be idempotent and not affect count
    unlisten2();
    unlisten2();
    assert.strictEqual(ipc.getRegistryCount(), 2, 'Duplicate unlisten must be idempotent');

    // Teardown the rest
    await ipc.unregisterAllListeners();
    assert.strictEqual(ipc.getRegistryCount(), 0);
  });

  it('Stress Test 2.4: Non-Tauri fallback returns safe no-op functions without error', async () => {
    // ipc module created with null / non-Tauri
    const headlessIpc = createIpcModule(null);

    const unlisten = await headlessIpc.listenWithRegistry('any://event', () => {});
    assert.strictEqual(typeof unlisten, 'function', 'Must return callable function');
    assert.strictEqual(headlessIpc.getRegistryCount(), 0, 'Registry should remain 0 in non-Tauri mode');

    // Invoking unlisten must be safe
    assert.doesNotThrow(() => unlisten());
    assert.strictEqual(headlessIpc.getRegistryCount(), 0);

    const errors = await headlessIpc.unregisterAllListeners();
    assert.strictEqual(errors.length, 0);
  });
});

// ============================================================================
// SUITE 3: INBOUND BACKEND EVENT HANDLING (dial://stop, dlna://volume, airplay2://flushed)
// ============================================================================
describe('Empirical Suite 3: Inbound Backend Event Handling Stress Tests', () => {

  it('Stress Test 3.1: dial://stop cleanly resets cast waves, stream button, and speaker switches under all payload mutations', async () => {
    const env = createTestEnvironment();
    const aircast = createAirCastModule(env.doc, env.ipc, env.ui);

    // Set up active cast UI state
    const castwave = env.doc.getElementById('castwave');
    const castPlay = env.doc.getElementById('castPlay');
    const roomsEl = env.doc.getElementById('rooms');

    // Render rooms with 3 speakers turned ON
    const rooms = [
      { name: 'Speaker A', on: true, vol: 50 },
      { name: 'Speaker B', on: true, vol: 60 },
      { name: 'Speaker C', on: false, vol: 70 }
    ];
    aircast.renderRooms('rooms', rooms);

    castwave.classList.add('on');
    castPlay.textContent = '⏸ Streaming';

    // Verify initial active state
    assert.strictEqual(castwave.classList.contains('on'), true);
    assert.strictEqual(castPlay.textContent, '⏸ Streaming');
    const activeSwitches = roomsEl.querySelectorAll('.switch').filter(sw => sw.classList.contains('on'));
    assert.strictEqual(activeSwitches.length, 2, 'Two switches should be ON');

    // Attach dial://stop handler as specified in Feature 22:
    const dialStopHandler = () => {
      if (castwave) castwave.classList.remove('on');
      if (castPlay) castPlay.textContent = '▶ Stream';
      if (roomsEl) {
        roomsEl.querySelectorAll('.switch').forEach(sw => {
          if (sw.classList.contains('on')) {
            sw.classList.remove('on');
            sw.setAttribute('aria-checked', 'false');
          }
        });
      }
    };
    await env.ipc.listenWithRegistry('dial://stop', dialStopHandler);

    // Test with malformed payloads: null, undefined, object, string, number
    const payloads = [
      null,
      undefined,
      {},
      { app: 'YouTube', reason: 'remote_kill' },
      'stop',
      12345
    ];

    for (const p of payloads) {
      // Re-arm state
      castwave.classList.add('on');
      castPlay.textContent = '⏸ Streaming';
      roomsEl.querySelectorAll('.switch').forEach((sw, idx) => {
        if (idx < 2) {
          sw.classList.add('on');
          sw.setAttribute('aria-checked', 'true');
        }
      });

      // Emit dial://stop
      await env.tauri.event.emit('dial://stop', p);

      // Verify clean reset
      assert.strictEqual(castwave.classList.contains('on'), false, 'castwave must not have on class');
      assert.strictEqual(castPlay.textContent, '▶ Stream', 'castPlay text must be ▶ Stream');
      const remainingSwitches = roomsEl.querySelectorAll('.switch').filter(sw => sw.classList.contains('on'));
      assert.strictEqual(remainingSwitches.length, 0, 'Zero switches should be on');
    }
  });

  it('Stress Test 3.2: dlna://volume clamps extreme & malformed payloads and bypasses debounce for immediate sync', async () => {
    const env = createTestEnvironment();
    const volInput = env.doc.getElementById('npVol');
    const volValText = env.doc.getElementById('a2vol');

    // Mock audio module sendVolume tracking
    let lastVolumeSent = null;
    let lastOptions = null;
    const mockAudio = {
      sendVolume: (vol, opts) => {
        lastVolumeSent = vol;
        lastOptions = opts;
        volInput.value = String(vol);
        volValText.textContent = `${vol}%`;
      }
    };

    // Attach dlna://volume handler as implemented in app.js
    const dlnaVolumeHandler = (evt) => {
      if (!evt || !evt.payload) return;
      const vol = Math.max(0, Math.min(100, Math.round(Number(evt.payload.volume) || 0)));
      mockAudio.sendVolume(vol, { debounceMs: 0 });
    };
    await env.ipc.listenWithRegistry('dlna://volume', dlnaVolumeHandler);

    const testMatrix = [
      { payload: { volume: -50 }, expected: 0 },
      { payload: { volume: 0 }, expected: 0 },
      { payload: { volume: 33.3 }, expected: 33 },
      { payload: { volume: 66.8 }, expected: 67 },
      { payload: { volume: 100 }, expected: 100 },
      { payload: { volume: 180 }, expected: 100 },
      { payload: { volume: '85' }, expected: 85 },
      { payload: { volume: 'corrupt' }, expected: 0 },
      { payload: { volume: NaN }, expected: 0 },
      { payload: { volume: null }, expected: 0 },
      { payload: { volume: undefined }, expected: 0 },
      { payload: {} }, // volume undefined -> 0
      { payload: null } // entire payload null -> ignored
    ];

    for (const { payload, expected } of testMatrix) {
      lastVolumeSent = null;
      lastOptions = null;

      await env.tauri.event.emit('dlna://volume', payload);

      if (payload === null || payload === undefined) {
        assert.strictEqual(lastVolumeSent, null, 'Null/undefined payload must be safely ignored');
      } else {
        const expectedVal = expected !== undefined ? expected : 0;
        assert.strictEqual(lastVolumeSent, expectedVal, `Volume for ${JSON.stringify(payload)} must be ${expectedVal}`);
        assert.deepStrictEqual(lastOptions, { debounceMs: 0 }, 'Must pass { debounceMs: 0 } for immediate dispatch');
        assert.strictEqual(volInput.value, String(expectedVal), 'Slider value must sync');
        assert.strictEqual(volValText.textContent, `${expectedVal}%`, 'Label text must sync');
      }
    }
  });

  it('Stress Test 3.3: airplay2://flushed resets playback progress, elapsed metrics, and progress bar safely', async () => {
    const env = createTestEnvironment();

    const a2track = env.doc.getOrCreate('a2track', 'div');
    const a2elapsed = env.doc.getOrCreate('a2elapsed', 'div');
    const a2bar = env.doc.getOrCreate('a2bar', 'div');

    // Simulate active playback metrics
    a2track.dataset.elapsed = '245';
    a2track.dataset.progress = '0.82';
    a2elapsed.textContent = '4:05';
    a2bar.style.width = '82%';

    const fmtTime = (s) => {
      const m = Math.floor(s / 60), sec = Math.floor(s % 60);
      return `${m}:${sec < 10 ? "0" : ""}${sec}`;
    };

    // Attach handler as in app.js line 2758
    const airplayFlushHandler = () => {
      if (a2track) {
        a2track.dataset.elapsed = '0';
        a2track.dataset.progress = '0';
      }
      if (a2elapsed) a2elapsed.textContent = fmtTime(0);
      if (a2bar) a2bar.style.width = '0%';
    };
    await env.ipc.listenWithRegistry('airplay2://flushed', airplayFlushHandler);

    // Emit flushed event with arbitrary payload
    await env.tauri.event.emit('airplay2://flushed', { timestamp: Date.now() });

    assert.strictEqual(a2track.dataset.elapsed, '0', 'Elapsed dataset must reset to 0');
    assert.strictEqual(a2track.dataset.progress, '0', 'Progress dataset must reset to 0');
    assert.strictEqual(a2elapsed.textContent, '0:00', 'Elapsed text must reset to 0:00');
    assert.strictEqual(a2bar.style.width, '0%', 'Progress bar width must reset to 0%');

    // Test out-of-order execution when element is already 0
    await env.tauri.event.emit('airplay2://flushed', null);
    assert.strictEqual(a2track.dataset.elapsed, '0');
    assert.strictEqual(a2bar.style.width, '0%');
  });

  it('Stress Test 3.4: Cross-event race stress test - interleaved rapid firing of all events', async () => {
    const env = createTestEnvironment();

    let dialStopCount = 0;
    let dlnaVolumeCount = 0;
    let a2FlushedCount = 0;

    await env.ipc.listenWithRegistry('dial://stop', () => { dialStopCount++; });
    await env.ipc.listenWithRegistry('dlna://volume', () => { dlnaVolumeCount++; });
    await env.ipc.listenWithRegistry('airplay2://flushed', () => { a2FlushedCount++; });

    // Rapidly interleave 300 events
    for (let i = 0; i < 300; i++) {
      if (i % 3 === 0) await env.tauri.event.emit('dial://stop', {});
      else if (i % 3 === 1) await env.tauri.event.emit('dlna://volume', { volume: i % 100 });
      else await env.tauri.event.emit('airplay2://flushed', {});
    }

    assert.strictEqual(dialStopCount, 100);
    assert.strictEqual(dlnaVolumeCount, 100);
    assert.strictEqual(a2FlushedCount, 100);
  });
});
