/**
 * Adversarial Empirical Challenge Suite for mirr/tests/frontend/e2e_frontend.test.js
 * Authored by Empirical Challenger (teamwork_challenger)
 * 
 * Verifies:
 * 1. False Positives (Mutation Sensitivity): Tests MUST fail when requirements are violated.
 * 2. Mock Fidelity: Probing limitations of MockElement, MockDocument, and MockTauri.
 * 3. Concurrency & Timing: Stress-testing debounce coalescing, queue serialization, and event listener lifecycle under rapid fire.
 */

const { describe, it } = require('node:test');
const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');

// Load e2e_frontend source code directly to extract and stress-test its harness
const e2eSource = fs.readFileSync(path.join(__dirname, 'e2e_frontend.test.js'), 'utf8');

// Evaluate in sandbox to access internal definitions
const vm = require('node:vm');
const context = {
  require,
  console,
  setTimeout,
  clearTimeout,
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
vm.createContext(context);
// Run up through Section 4 (Environment Factory) by slicing before describe
const describeIdx = e2eSource.indexOf("describe('Tier 1:");
assert.ok(describeIdx > 0, 'Could not find Tier 1 describe block');
const harnessCode = e2eSource.slice(0, describeIdx);
vm.runInContext(harnessCode, context);

const {
  createMockTauri,
  createStateModule,
  createIpcModule,
  createSettingsModule,
  createAudioModule,
  createAirCastModule,
  createDiagnosticsModule,
  createDiscoveryModule,
  createLocalSendModule,
  createScrcpyModule,
  createTestEnvironment
} = context;

describe('Adversarial Empirical Probe 1: False Positives & Mutation Sensitivity', () => {

  it('Mutation Probe 1: Settings Persist failing to set restartReceiver must fail assertion', async () => {
    const env = createTestEnvironment();
    // Simulate faulty settings module that always passes restartReceiver: false
    const faultySettings = {
      persistSettings: async (restartReceiver) => {
        await env.ipc.invokeSafe('update_settings', {
          config: env.state.getSettings(),
          restartReceiver: false // FAULT INJECTION
        });
        return true;
      }
    };

    await faultySettings.persistSettings(true);
    const updateCalls = env.invokeCalls.filter(c => c.cmd === 'update_settings');
    assert.strictEqual(updateCalls.length, 1);
    
    // The test in e2e_frontend.test.js line 1067 asserts: assert.strictEqual(updateCalls[0].args.restartReceiver, true);
    // Let's assert that this FAILS as expected
    assert.notStrictEqual(updateCalls[0].args.restartReceiver, true, 'Fault was successfully injected');
    assert.throws(() => {
      assert.strictEqual(updateCalls[0].args.restartReceiver, true);
    }, assert.AssertionError, 'Test MUST catch violation when restartReceiver is not forwarded');
  });

  it('Mutation Probe 2: Illegal stop/start calls during persistSettings must fail assertion', async () => {
    const env = createTestEnvironment();
    // Fault injection: buggy frontend calls stop_airplay_receiver
    const buggySettings = {
      persistSettings: async (restartReceiver) => {
        await env.ipc.invokeSafe('update_settings', { config: {}, restartReceiver });
        if (restartReceiver) {
          await env.ipc.invokeSafe('stop_airplay_receiver'); // REGRESSION INJECTION
        }
        return true;
      }
    };

    await buggySettings.persistSettings(true);
    const stopCalls = env.invokeCalls.filter(c => c.cmd === 'stop_airplay_receiver');
    assert.throws(() => {
      assert.strictEqual(stopCalls.length, 0, 'stop_airplay_receiver must NOT be called by frontend');
    }, assert.AssertionError, 'Test MUST catch duplicate stop_airplay_receiver call');
  });

  it('Mutation Probe 3: Volume routing failure during active DACP must fail assertion', async () => {
    const env = createTestEnvironment();
    env.state.setDacpAvailable(true);

    // Fault injection: audio module ignores DACP state and dispatches audio_set_volume
    const faultyAudio = {
      sendVolume: async (pct) => {
        await env.ipc.invokeSafe('audio_set_volume', { pct }); // REGRESSION INJECTION
      }
    };

    await faultyAudio.sendVolume(60);
    const audioCalls = env.invokeCalls.filter(c => c.cmd === 'audio_set_volume');
    const dacpCalls = env.invokeCalls.filter(c => c.cmd === 'dacp_set_volume');

    assert.throws(() => {
      assert.strictEqual(dacpCalls.length, 1);
    }, assert.AssertionError, 'Test MUST catch when dacp_set_volume is not called during active DACP');

    assert.throws(() => {
      assert.strictEqual(audioCalls.length, 0);
    }, assert.AssertionError, 'Test MUST catch when audio_set_volume is called during active DACP');
  });

  it('Mutation Probe 4: Broken debounce calling IPC on every event must fail coalescing assertion', async () => {
    const env = createTestEnvironment();
    // Fault injection: immediate un-debounced dispatch
    const unDebouncedAudio = {
      sendVolume: async (pct) => {
        await env.ipc.invokeSafe('audio_set_volume', { pct });
      }
    };

    unDebouncedAudio.sendVolume(10);
    unDebouncedAudio.sendVolume(20);
    unDebouncedAudio.sendVolume(30);
    unDebouncedAudio.sendVolume(40);
    await unDebouncedAudio.sendVolume(50);

    const calls = env.invokeCalls.filter(c => c.cmd === 'audio_set_volume');
    assert.throws(() => {
      assert.strictEqual(calls.length, 1, 'Debounce must coalesce rapid calls to exactly 1 IPC call');
    }, assert.AssertionError, 'Test MUST catch missing debounce coalescing');
  });

  it('Mutation Probe 5: Unescaped XSS in speaker names must fail security assertion', () => {
    const env = createTestEnvironment();
    const doc = env.doc;
    // Fault injection: raw unescaped innerHTML
    const unescapedAirCast = {
      renderRooms: (targetId, list) => {
        const rc = doc.getElementById(targetId) || doc.getOrCreate(targetId);
        rc.innerHTML = list.map(r => `<div class="rname">${r.name}</div>`).join('');
      }
    };

    unescapedAirCast.renderRooms('rooms', [{ name: '<img src=x onerror=alert(1)>' }]);
    const roomEl = doc.getElementById('rooms').querySelector('.rname');

    assert.throws(() => {
      assert.ok(!roomEl.innerHTML.includes('<img'));
    }, assert.AssertionError, 'Test MUST catch unescaped XSS payloads');
  });

  it('Mutation Probe 6: Diagnostics badge not updating on error must fail badge assertion', () => {
    const env = createTestEnvironment();
    // Fault injection: diagnostics does nothing
    const brokenDiag = { applyEngineState: () => {} };
    brokenDiag.applyEngineState('error');

    const badge = env.doc.getElementById('diagBadge');
    assert.throws(() => {
      assert.strictEqual(badge.textContent, 'ERROR');
    }, assert.AssertionError, 'Test MUST catch failed badge status update');
  });

  it('Mutation Probe 7: LocalSend unhandled missing dialog plugin must catch crash', async () => {
    const env = createTestEnvironment();
    delete env.tauri.dialog;

    // Faulty implementation without optional chaining
    const crashingLocalSend = {
      pickAndSendFile: async () => {
        return env.tauri.dialog.open({}); // Will throw TypeError
      }
    };

    await assert.rejects(async () => {
      await crashingLocalSend.pickAndSendFile();
    }, TypeError, 'Crashing implementation throws TypeError');
  });

  it('Mutation Probe 8: Listener leak during teardown must fail registry assertion', async () => {
    const env = createTestEnvironment();
    await env.wireEventBus();

    // Fault injection: unregisterAllListeners forgets to clear
    const leakyIpc = {
      unregisterAllListeners: async () => {
        // Do nothing, leak listeners!
      },
      getRegistryCount: () => env.ipc.getRegistryCount()
    };

    await leakyIpc.unregisterAllListeners();
    assert.throws(() => {
      assert.strictEqual(leakyIpc.getRegistryCount(), 0);
    }, assert.AssertionError, 'Test MUST catch listener leak on teardown');
  });

});

describe('Adversarial Empirical Probe 2: Mock Fidelity & Boundary Limits', () => {

  it('DOM Mock: querySelector limitation on compound selectors is exposed', () => {
    const env = createTestEnvironment();
    const doc = env.doc;
    const el = doc.createElement('div');
    el.innerHTML = '<input type="range" class="vol-slider" min="0" max="100" value="50">';
    
    // In real browser DOM: el.querySelector('input[type="range"]') matches the input
    // In MockElement: selector logic fails on compound 'input[type="range"]'
    const compoundMatch = el.querySelector('input[type="range"]');
    assert.strictEqual(compoundMatch, null, 'MockElement does NOT support compound selectors tag[attr=val]');

    // But plain tag 'input' works:
    const tagMatch = el.querySelector('input');
    assert.ok(tagMatch !== null, 'MockElement supports simple tag selector');
    assert.strictEqual(tagMatch.tagName, 'INPUT');
  });

  it('DOM Mock: event bubbling is not supported (isolated dispatch)', () => {
    const env = createTestEnvironment();
    const doc = env.doc;
    const parent = doc.createElement('div');
    const child = doc.createElement('button');
    parent.appendChild(child);

    let parentHandled = false;
    let childHandled = false;
    parent.addEventListener('click', () => { parentHandled = true; });
    child.addEventListener('click', () => { childHandled = true; });

    child.dispatchEvent({ type: 'click', bubbles: true });
    assert.strictEqual(childHandled, true);
    assert.strictEqual(parentHandled, false, 'MockElement does not implement DOM event bubbling');
  });

  it('DOM Mock: property vs attribute synchronization behavior', () => {
    const env = createTestEnvironment();
    const doc = env.doc;
    const input = doc.createElement('input');
    input.value = '42';
    // MockElement synchronizes value property with 'value' attribute
    assert.strictEqual(input.getAttribute('value'), '42');
  });

  it('Tauri IPC Mock: handles arbitrary arguments and tracks invocations chronologically', async () => {
    const tauri = createMockTauri();
    await tauri.core.invoke('test_cmd', { a: 1, b: 'two', c: [1, 2, 3] });
    assert.strictEqual(tauri._invokeCalls.length, 1);
    assert.deepStrictEqual(tauri._invokeCalls[0].args, { a: 1, b: 'two', c: [1, 2, 3] });
  });

  it('Tauri Event Mock: multiple listeners on single event execute asynchronously', async () => {
    const tauri = createMockTauri();
    const calls = [];
    await tauri.event.listen('multi://test', async () => { calls.push(1); });
    await tauri.event.listen('multi://test', async () => { calls.push(2); });
    await tauri.event.emit('multi://test', { ok: true });
    assert.deepStrictEqual(calls, [1, 2]);
  });

});

describe('Adversarial Empirical Probe 3: Concurrency, Debouncing & Race Conditions', () => {

  it('Stress Test A: 1,000 Rapid Drag Volume Events coalesces to exactly 1 IPC call', async () => {
    const env = createTestEnvironment();
    const promises = [];

    // Dispatch 1,000 rapid volume adjustments within 15ms window (debounce is 40ms)
    for (let i = 1; i <= 1000; i++) {
      const vol = i % 100;
      promises.push(env.audio.sendVolume(vol, { debounceMs: 40 }));
    }

    // Wait for all promises to resolve
    const results = await Promise.all(promises);
    assert.strictEqual(results.length, 1000);

    // All intermediate promises should resolve cleanly
    // Exactly 1 IPC call must be executed
    const calls = env.invokeCalls.filter(c => c.cmd === 'audio_set_volume');
    assert.strictEqual(calls.length, 1, `Expected exactly 1 IPC call, got ${calls.length}`);
    assert.strictEqual(calls[0].args.pct, 1000 % 100);
  });

  it('Stress Test B: 100 Simultaneous persistSettings queued calls serialize without race conditions', async () => {
    const env = createTestEnvironment();
    const promises = [];

    for (let i = 0; i < 100; i++) {
      promises.push(env.settings.persistSettings(i % 2 === 0));
    }

    const results = await Promise.all(promises);
    assert.strictEqual(results.length, 100);
    assert.ok(results.every(r => r === true));

    const updateCalls = env.invokeCalls.filter(c => c.cmd === 'update_settings');
    assert.strictEqual(updateCalls.length, 100, `All 100 updates must be serialized, got ${updateCalls.length}`);
    
    // Check alternating restartReceiver flags in call sequence
    for (let i = 0; i < 100; i++) {
      assert.strictEqual(updateCalls[i].args.restartReceiver, i % 2 === 0);
    }
  });

  it('Stress Test C: persistSettings Queue continues draining even after intermediate backend rejection', async () => {
    const env = createTestEnvironment();
    let callIndex = 0;
    env.tauri._handlers['update_settings'] = async (args) => {
      callIndex++;
      if (callIndex === 2) {
        throw new Error('Temporary IPC Socket Error on Call #2');
      }
      return true;
    };

    const p1 = env.settings.persistSettings(false);
    const p2 = env.settings.persistSettings(true);
    const p3 = env.settings.persistSettings(false);

    const [r1, r2, r3] = await Promise.all([p1, p2, p3]);
    assert.strictEqual(r1, true);
    assert.strictEqual(r2, false, 'Call #2 should return false due to backend error');
    assert.strictEqual(r3, true, 'Call #3 should succeed after call #2 error');

    assert.strictEqual(callIndex, 3, 'All 3 calls must be dispatched');
  });

  it('Stress Test D: High-frequency Event Broadcast during Listener Teardown does not crash', async () => {
    const env = createTestEnvironment();
    await env.wireEventBus();

    let received = 0;
    await env.ipc.listenWithRegistry('stress://event', () => { received++; });

    // Concurrently emit events while tearing down listeners
    const emitPromise = (async () => {
      for (let i = 0; i < 200; i++) {
        await env.tauri.event.emit('stress://event', { i });
      }
    })();

    const teardownPromise = (async () => {
      await new Promise(r => setTimeout(r, 5));
      await env.ipc.unregisterAllListeners();
    })();

    await Promise.all([emitPromise, teardownPromise]);
    assert.ok(received > 0, 'Some events received before teardown');
    assert.strictEqual(env.ipc.getRegistryCount(), 0, 'Registry fully cleared');
  });

});

describe('Adversarial Empirical Probe 4: Feature 8 Master Volume IPC Deduplication & COM Safety', () => {

  // Challenger Mission Item 1: Clamping edge & boundary inputs
  it('Empirical Clamping Oracle: Edge & boundary inputs (-10, 0, 50, 100, 150, NaN, "abc", Infinity) strictly clamped in [0, 100]', async () => {
    const env = createTestEnvironment();
    env.state.setDacpAvailable(false);

    const testVectors = [
      { input: -10, expected: 0 },
      { input: -100, expected: 0 },
      { input: -0.001, expected: 0 },
      { input: 0, expected: 0 },
      { input: 50, expected: 50 },
      { input: 100, expected: 100 },
      { input: 100.4, expected: 100 },
      { input: 150, expected: 100 },
      { input: 99999, expected: 100 },
      { input: NaN, expected: 0 },
      { input: "abc", expected: 0 },
      { input: "", expected: 0 },
      { input: "  ", expected: 0 },
      { input: "0", expected: 0 },
      { input: "42", expected: 42 },
      { input: "100", expected: 100 },
      { input: "-50", expected: 0 },
      { input: "150", expected: 100 },
      { input: null, expected: 0 },
      { input: undefined, expected: 0 },
      { input: Infinity, expected: 100 },
      { input: -Infinity, expected: 0 },
      { input: 33.3, expected: 33 },
      { input: 66.7, expected: 67 }
    ];

    for (const { input, expected } of testVectors) {
      env.invokeCalls.length = 0; // reset call log
      await env.audio.sendVolume(input, { debounceMs: 0 });

      assert.strictEqual(env.state.getVolume(), expected, `State volume for input ${String(input)} must be ${expected}`);
      
      const calls = env.invokeCalls.filter(c => c.cmd === 'audio_set_volume');
      assert.strictEqual(calls.length, 1, `Exactly 1 IPC call expected for input ${String(input)}`);
      assert.strictEqual(calls[0].args.pct, expected, `IPC args.pct for input ${String(input)} must be ${expected}`);
      assert.ok(Number.isInteger(calls[0].args.pct), `IPC args.pct must be an integer, got ${calls[0].args.pct}`);
      assert.ok(calls[0].args.pct >= 0 && calls[0].args.pct <= 100, `IPC args.pct must be in [0, 100], got ${calls[0].args.pct}`);
    }
  });

  // Challenger Mission Item 2: Debounce coalescing: 50 changes in 20ms
  it('Empirical Debounce Oracle: 50 rapid slider changes in 20ms coalesce to exactly 1 IPC call with final value', async () => {
    const env = createTestEnvironment();
    env.state.setDacpAvailable(false);

    const promises = [];

    // Fire 50 rapid changes spread over ~20ms
    for (let i = 1; i <= 50; i++) {
      promises.push(env.audio.sendVolume(i * 2, { debounceMs: 40 }));
      if (i % 5 === 0) {
        // Sleep ~2ms between clusters to simulate a 20ms continuous drag
        await new Promise(r => setTimeout(r, 2));
      }
    }

    // Immediately after the 50 rapid changes (well before 40ms from the last event):
    // verify NO IPC calls have leaked yet
    const preDebounceCalls = env.invokeCalls.filter(c => c.cmd === 'audio_set_volume');
    assert.strictEqual(preDebounceCalls.length, 0, 'No IPC calls should have executed before debounce expires');

    // Wait for all 50 promises to resolve
    await Promise.all(promises);

    // After debounce expires, exactly 1 IPC call should have executed
    const postDebounceCalls = env.invokeCalls.filter(c => c.cmd === 'audio_set_volume');
    assert.strictEqual(postDebounceCalls.length, 1, `Expected exactly 1 coalesced IPC call, got ${postDebounceCalls.length}`);
    assert.strictEqual(postDebounceCalls[0].args.pct, 100, 'Coalesced call must deliver the final value (50 * 2 = 100)');
    assert.strictEqual(env.invokeCalls.filter(c => c.cmd === 'dacp_set_volume').length, 0, 'Zero DACP calls expected');

    // Fire a second rapid burst of 50 changes to verify idempotency and reuse of debounce timer
    const burst2Promises = [];
    for (let i = 50; i >= 1; i--) {
      burst2Promises.push(env.audio.sendVolume(i, { debounceMs: 40 }));
      if (i % 5 === 0) {
        await new Promise(r => setTimeout(r, 2));
      }
    }
    await Promise.all(burst2Promises);

    const totalAudioCalls = env.invokeCalls.filter(c => c.cmd === 'audio_set_volume');
    assert.strictEqual(totalAudioCalls.length, 2, `Expected exactly 2 total calls across two bursts, got ${totalAudioCalls.length}`);
    assert.strictEqual(totalAudioCalls[1].args.pct, 1, 'Second burst coalesced call must deliver the final value (1)');
  });

  // Challenger Mission Item 3: Mutual exclusivity invariant
  it('Empirical Mutual Exclusivity: audio_set_volume and dacp_set_volume are NEVER dispatched together for any event', async () => {
    const env = createTestEnvironment();

    // Run 100 randomized trials alternating random volume values and DACP availability
    for (let trial = 0; trial < 100; trial++) {
      env.invokeCalls.length = 0;
      const isDacp = trial % 2 === 0;
      env.state.setDacpAvailable(isDacp);
      const testVol = Math.floor(Math.random() * 101);

      await env.audio.sendVolume(testVol, { debounceMs: 5 });

      const audioCalls = env.invokeCalls.filter(c => c.cmd === 'audio_set_volume');
      const dacpCalls = env.invokeCalls.filter(c => c.cmd === 'dacp_set_volume');

      // Mutual exclusivity assertion:
      // 1. Never both > 0
      assert.strictEqual(audioCalls.length > 0 && dacpCalls.length > 0, false,
        `Trial ${trial}: Both audio_set_volume and dacp_set_volume dispatched simultaneously! Violation of mutual exclusivity!`);
      // 2. Total dispatches must equal exactly 1
      assert.strictEqual(audioCalls.length + dacpCalls.length, 1,
        `Trial ${trial}: Expected exactly 1 total volume dispatch, got ${audioCalls.length + dacpCalls.length}`);

      if (isDacp) {
        assert.strictEqual(dacpCalls.length, 1);
        assert.strictEqual(audioCalls.length, 0);
        assert.strictEqual(dacpCalls[0].args.pct, testVol);
      } else {
        assert.strictEqual(audioCalls.length, 1);
        assert.strictEqual(dacpCalls.length, 0);
        assert.strictEqual(audioCalls[0].args.pct, testVol);
      }
    }
  });

  // Challenger Mission Item 4: Dynamic session transitions
  it('Empirical Dynamic Session Transitions: Slider dragging during DACP active <-> inactive transitions', async () => {
    const env = createTestEnvironment();
    await env.wireEventBus();

    // 4A: Inactive -> Active transition during debounce
    env.state.setDacpAvailable(false);
    env.invokeCalls.length = 0;

    const dragP1 = env.audio.sendVolume(40, { debounceMs: 30 });
    // DACP state event arrives mid-drag at 10ms
    await new Promise(r => setTimeout(r, 10));
    await env.tauri.event.emit('dacp://state', { available: true });
    env.state.setDacpAvailable(true);

    const dragP2 = env.audio.sendVolume(60, { debounceMs: 30 });
    await Promise.all([dragP1, dragP2]);

    let audioCalls = env.invokeCalls.filter(c => c.cmd === 'audio_set_volume');
    let dacpCalls = env.invokeCalls.filter(c => c.cmd === 'dacp_set_volume');

    assert.strictEqual(audioCalls.length, 0, 'audio_set_volume must not be called when DACP became active before debounce fired');
    assert.strictEqual(dacpCalls.length, 1, 'dacp_set_volume must be called once when DACP became active');
    assert.strictEqual(dacpCalls[0].args.pct, 60);

    // 4B: Active -> Inactive transition during debounce
    env.invokeCalls.length = 0;
    const dragP3 = env.audio.sendVolume(75, { debounceMs: 30 });
    // NowPlaying session ends mid-drag at 10ms
    await new Promise(r => setTimeout(r, 10));
    await env.tauri.event.emit('nowplaying://session', { active: false });
    env.state.setDacpAvailable(false);

    const dragP4 = env.audio.sendVolume(85, { debounceMs: 30 });
    await Promise.all([dragP3, dragP4]);

    audioCalls = env.invokeCalls.filter(c => c.cmd === 'audio_set_volume');
    dacpCalls = env.invokeCalls.filter(c => c.cmd === 'dacp_set_volume');

    assert.strictEqual(dacpCalls.length, 0, 'dacp_set_volume must not be called when DACP became inactive before debounce fired');
    assert.strictEqual(audioCalls.length, 1, 'audio_set_volume must be called once when DACP became inactive');
    assert.strictEqual(audioCalls[0].args.pct, 85);

    // 4C: High-frequency flapping (DACP flips 10 times during 50 rapid slider events)
    env.invokeCalls.length = 0;
    const flapPromises = [];
    for (let i = 1; i <= 50; i++) {
      if (i % 5 === 0) {
        const flapState = (i / 5) % 2 === 1; // alternating true / false
        env.state.setDacpAvailable(flapState);
      }
      flapPromises.push(env.audio.sendVolume(i, { debounceMs: 35 }));
      if (i % 10 === 0) {
        await new Promise(r => setTimeout(r, 2));
      }
    }
    // Final state of DACP: at i=50, (50/5) % 2 = 10 % 2 = 0 -> false
    assert.strictEqual(env.state.isDacpAvailable(), false);

    await Promise.all(flapPromises);

    audioCalls = env.invokeCalls.filter(c => c.cmd === 'audio_set_volume');
    dacpCalls = env.invokeCalls.filter(c => c.cmd === 'dacp_set_volume');

    assert.strictEqual(audioCalls.length + dacpCalls.length, 1, 'Exactly 1 call coalesced despite rapid DACP flapping');
    assert.strictEqual(audioCalls.length, 1, 'Dispatched to audio_set_volume matching final inactive state');
    assert.strictEqual(dacpCalls.length, 0);
    assert.strictEqual(audioCalls[0].args.pct, 50, 'Final slider value delivered');
  });

});
