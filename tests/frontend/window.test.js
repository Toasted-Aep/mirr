/* Runs the real src/common.js + src/app.js (and settings.js) in a VM with a tiny
   stand-in DOM and a recorded Rust side.
     node --test tests/frontend/window.test.js */
const { describe, it } = require('node:test');
const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const read = (f) => fs.readFileSync(path.join(__dirname, '../../src', f), 'utf8');
const tick = (ms = 5) => new Promise((r) => setTimeout(r, ms));

function el(id = '') {
  const cls = new Set();
  const on = {};
  const e = {
    id, tagName: 'DIV', value: '', textContent: '', title: '', hidden: false, checked: false, dataset: {}, attrs: {}, kids: [], options: [], offsetHeight: 120,
    style: { setProperty() {} },
    classList: { add: (c) => cls.add(c), remove: (c) => cls.delete(c), contains: (c) => cls.has(c), toggle(c, f) { (f === undefined ? !cls.has(c) : f) ? cls.add(c) : cls.delete(c); } },
    setAttribute(k, v) { e.attrs[k] = v; }, append(...k) { e.kids.push(...k); }, replaceChildren(...k) { e.kids = k; }, scrollTo() {}, add(o) { e.options.push(o); },
    addEventListener(t, f) { (on[t] = on[t] || []).push(f); },
    fire(t, ev = {}) { return Promise.all((on[t] || []).map((f) => f({ target: e, preventDefault() {}, ...ev }))); },
    getBoundingClientRect: () => ({ left: 0, top: 40, right: 36, bottom: 40, width: 300, height: 300 }),
    contains: () => false, focus() {}, blur() {}
  };
  Object.defineProperty(e, 'firstElementChild', { get: () => (e.first = e.first || el()) });
  Object.defineProperty(e, 'length', { set(n) { e.options.length = n; } });
  return e;
}

function start(files, replies = {}) {
  const els = {}, calls = [], events = {}, timers = [], winOn = {};
  const html = files.includes('app.js') ? read('index.html') : read('settings.html');
  const startsHidden = (id) => new RegExp(`id="${id}"[^>]*\\shidden\\b`).test(html);
  const doc = el();
  Object.assign(doc, {
    body: el('body'), documentElement: el(), hidden: false, activeElement: null,
    getElementById: (id) => (els[id] = els[id] || Object.assign(el(id), { hidden: startsHidden(id) })), createElement: () => el()
  });
  const answer = (cmd, args) => {
    calls.push({ cmd, args });
    const r = cmd in replies ? replies[cmd] : null;
    return new Promise((ok, no) => { try { ok(typeof r === 'function' ? r(args) : r); } catch (e) { no(e); } });
  };
  const box = {
    console, setTimeout, clearTimeout, clearInterval: (i) => { timers[i] = null; }, setInterval: (f) => timers.push(f) - 1,
    Date, Promise, JSON, Math, Object, Set, String, Number, RegExp, isNaN, parseInt,
    Option: function (t, v) { this.text = t; this.value = v; },
    document: doc, navigator: { clipboard: { writeText: async () => {} } }, location: { hash: '' },
    localStorage: { getItem: () => null, setItem() {} }, requestAnimationFrame: (f) => setTimeout(f, 0),
    innerWidth: 400, innerHeight: 300, screen: { availWidth: 1920 }, devicePixelRatio: 2,
    addEventListener: (t, f) => { (winOn[t] = winOn[t] || []).push(f); },
    __TAURI__: {
      core: { invoke: answer },
      event: { listen: async (n, f) => { events[n] = f; return () => { delete events[n]; }; }, emit: async () => {} },
      window: { getCurrentWindow: () => ({ minimize() {}, close() { calls.push({ cmd: 'close' }); } }) },
      dialog: { open: async () => replies.dialog }
    }
  };
  box.window = box;
  vm.createContext(box);
  files.forEach((f) => vm.runInContext(read(f), box, { filename: f }));
  return {
    box, els, calls, timers, body: doc.body, $: doc.getElementById,
    emit: (n, payload) => events[n]({ payload }), key: (k) => winOn.keydown.forEach((f) => f({ key: k, target: el(), preventDefault() {} })),
    events, resize(w, h) { box.innerWidth = w; box.innerHeight = h; winOn.resize.forEach((f) => f()); },
    last: (cmd) => calls.filter((c) => c.cmd === cmd).pop(), count: (cmd) => calls.filter((c) => c.cmd === cmd).length
  };
}
const SETTINGS = {
  broadcastName: 'Desk', fps: 60, vsync: false, alwaysOnTopMirror: false, autoTheater: false, audioOutputDevice: 'default',
  autoSwitchAudioOutput: true, preferDolbyAtmos: true, showTransportControls: true, receiverMode: 'dual', iphoneVolumeStep: 5, bgTheme: 'ink', closeAction: 'tray'
};
const PEERS = [{ alias: 'Laptop', fingerprint: 'a', ip: '10.0.0.2', port: 53317 }, { alias: 'Tablet', fingerprint: 'b', ip: '10.0.0.3', port: 53317 }];
const main = async (replies = {}) => {
  const t = start(['common.js', 'app.js'], {
    get_settings: { ...SETTINGS }, receiver_state: { state: 'ready', detail: '' }, update_settings: (a) => a.config,
    fit_video: () => [323, 740], ...replies
  });
  await tick();
  return t;
};
const words = (e) => e.textContent + e.kids.map(words).join('');

describe('every element and command the page uses exists', () => {
  it('ids', () => {
    for (const [html, js] of [['index.html', 'app.js'], ['settings.html', 'settings.js']]) {
      const ids = new Set([...read(html).matchAll(/id="([\w-]+)"/g)].map((m) => m[1]));
      for (const [, id] of read(js).matchAll(/\$\("([\w-]+)"\)/g)) assert.ok(ids.has(id), `${js} uses #${id}`);
      for (const [, id] of (read(html) + read(js)).matchAll(/"#(i-[\w]+)"/g)) assert.ok(ids.has(id), `icon ${id}`);
    }
  });
  it('commands are registered in Rust with the same argument names', () => {
    const rs = ['lib.rs', 'shell.rs'].map((f) => fs.readFileSync(path.join(__dirname, '../../src-tauri/src', f), 'utf8')).join('\n');
    const list = rs.match(/generate_handler!\[([\s\S]*?)\]/)[1];
    const js = read('app.js') + read('common.js') + read('settings.js');
    for (const [, cmd] of js.matchAll(/call\("(\w+)"/g)) assert.match(list, new RegExp(`\\b${cmd}\\b`), cmd);
    for (const [, cmd, args] of js.matchAll(/call\("(\w+)", \{([^}]*)\}/g)) {
      const params = rs.match(new RegExp(`fn ${cmd}\\(([\\s\\S]*?)\\)\\s*(->|\\{)`))[1];
      for (const [, k] of args.matchAll(/(?:^|,)\s*(\w+)\s*(?=[:,]|$)/g)) {
        const snake = k.replace(/[A-Z]/g, (c) => '_' + c.toLowerCase());
        assert.match(params, new RegExp(`\\b${snake}:`), `${cmd}(${k})`);
      }
    }
  });
});

describe('waiting', () => {
  it('says the name to pick', async () => {
    const t = await main();
    assert.equal(t.$('name').textContent, 'Desk');
    assert.match(t.$('say').textContent, /Screen Mirroring/);
    assert.equal(t.$('retry').hidden, true);
  });
  it('shows what went wrong and a way to try again', async () => {
    const t = await main();
    t.emit('airplay://status', { state: 'error', detail: 'UxPlay not found' });
    assert.equal(t.$('hint').textContent, 'UxPlay not found');
    assert.equal(t.$('retry').hidden, false);
    await t.$('retry').fire('click');
    assert.equal(t.count('start_airplay_receiver'), 1);
  });
});

describe('mirroring', () => {
  it('comes forward in the phone\'s shape and goes back to the tray after', async () => {
    const t = await main({ bring_forward: true });
    await t.emit('mirror://started', { engine: 'uxplay', width: 1180, height: 2556 });
    assert.equal(t.body.dataset.mode, 'mirror');
    assert.deepEqual([t.last('fit_video').args.vw, t.last('fit_video').args.vh, t.last('fit_video').args.longSide], [1180, 2556, 700]);
    t.emit('mirror://size', { width: 2556, height: 1180 });
    assert.equal(t.last('fit_video').args.longSide, 900);
    t.emit('mirror://ended');
    assert.equal(t.body.dataset.mode, 'wait');
    assert.equal(t.last('set_window_shape').args.w, 400);
    assert.equal(t.count('hide_window'), 1);
  });
  it('stays visible after if it was already open', async () => {
    const t = await main({ bring_forward: false });
    await t.emit('mirror://started', { width: 1180, height: 2556 });
    t.emit('mirror://ended');
    assert.equal(t.count('hide_window'), 0);
  });
  it('keeps the shape when the user drags an edge, and ignores its own resizing', async () => {
    const t = await main();
    await t.emit('mirror://started', { width: 1180, height: 2556 });
    await tick();
    const n = t.count('fit_video');
    t.resize(323, 740); await tick(330);
    assert.equal(t.count('fit_video'), n);
    t.resize(420, 940); await tick(330);
    assert.equal(t.count('fit_video'), n + 1);
    assert.ok(Math.abs(t.last('fit_video').args.longSide - 900) < 15);
    t.resize(485, 740); await tick(330); // only the side edge
    assert.ok(Math.abs(t.last('fit_video').args.longSide - 1050) < 15);
  });
  it('keep on top reaches Windows, only while something is showing', async () => {
    const t = await main();
    await t.$('pinBtn').fire('click'); await tick();
    assert.deepEqual({ ...t.last('set_always_on_top').args }, { onTop: false });
    await t.emit('mirror://started', { width: 9, height: 16 });
    assert.deepEqual({ ...t.last('set_always_on_top').args }, { onTop: true });
    t.emit('mirror://ended');
    assert.deepEqual({ ...t.last('set_always_on_top').args }, { onTop: false });
  });
  it('full screen: the strip follows the pointer, Esc leaves', async () => {
    let p = { y: 300, esc: false };
    const t = await main({ fullscreen_probe: () => p });
    await t.emit('mirror://started', { width: 9, height: 16 });
    await t.$('fullBtn').fire('click');
    const probe = async () => { t.timers.filter(Boolean).pop()(); await tick(); };
    await probe();
    assert.equal(t.body.classList.contains('peek'), false);
    p = { y: 1, esc: false }; await probe();
    assert.equal(t.body.classList.contains('peek'), true);
    p = { y: 300, esc: true }; await probe();
    assert.equal(t.body.classList.contains('full'), false);
    assert.equal(t.last('set_fullscreen').args.on, false);
  });
  it('the receiver dying ends the picture', async () => {
    const t = await main();
    await t.emit('mirror://started', { width: 9, height: 16 });
    t.emit('airplay://status', { state: 'stopped' });
    assert.equal(t.body.dataset.mode, 'wait');
    assert.equal(t.$('retry').textContent, 'Start');
  });
});

describe('music', () => {
  const play = (t, extra = {}) => { t.emit('nowplaying://session', { active: true }); t.emit('nowplaying://meta', { title: 'Song', artist: 'Band', rev: 1, ...extra }); };
  it('shows only buttons that work', async () => {
    const t = await main();
    play(t);
    assert.equal(t.body.dataset.mode, 'music');
    assert.deepEqual([t.$('playBtn').hidden, t.$('nextBtn').hidden], [true, true]);
    t.emit('airplay2://session', { active: true });
    assert.deepEqual([t.$('playBtn').hidden, t.$('nextBtn').hidden], [false, true]);
    t.emit('dacp://state', { available: true });
    assert.equal(t.$('nextBtn').hidden, false);
  });
  it('pauses an AirPlay 2 session here', async () => {
    const t = await main();
    play(t); t.emit('airplay2://session', { active: true }); t.emit('nowplaying://progress', { position: 5, duration: 60 });
    await t.$('playBtn').fire('click'); await tick();
    assert.equal(t.last('airplay2_set_paused').args.paused, true);
    assert.equal(t.$('playBtn').title, 'Play');
  });
  it('gives way to mirroring and comes back', async () => {
    const t = await main();
    play(t);
    await t.emit('mirror://started', { width: 9, height: 16 });
    assert.equal(t.body.dataset.mode, 'mirror');
    t.emit('mirror://ended');
    assert.equal(t.body.dataset.mode, 'music');
  });
  it('volume goes to the phone when it can be reached, else to this PC', async () => {
    const t = await main();
    t.$('vol').value = '30'; await t.$('vol').fire('input'); await tick(60);
    assert.equal(t.last('audio_set_volume').args.pct, 30);
    t.emit('dacp://state', { available: true });
    t.$('vol').value = '0'; await t.$('vol').fire('input'); await tick(60);
    assert.equal(t.last('dacp_set_volume').args.pct, 0);
    assert.equal(t.$('volIcon').attrs.href, '#i-mute');
  });
});

describe('the menu', () => {
  const open = async (t) => { await t.$('moreBtn').fire('click'); await tick(); return t.last('popup_menu').args.items; };
  it('says what is missing instead of offering it', async () => {
    const items = await open(await main());
    assert.deepEqual(items.slice(0, 3).map((i) => i.items[0].disabled), [true, true, true]);
    assert.ok(!items.some((i) => i.id === 'stop'));
  });
  it('lists devices, zoom and stop while mirroring', async () => {
    const t = await main({ list_localsend_peers: PEERS, scrcpy_installed: true, scrcpy_list_devices: [{ serial: 'x:5555', model: 'Pixel' }], list_cast_targets: [{ name: 'Den', addr: '10.0.0.9', is_cast: true }] });
    await t.emit('mirror://started', { width: 9, height: 16 });
    const items = await open(t);
    assert.deepEqual([...items[0].items].map((i) => i.label), ['Laptop', 'Tablet']);
    assert.equal(items[2].items[0].id, 'android:x:5555');
    t.emit('menu://pick', 'zoom:150'); await tick();
    assert.equal(t.last('set_video_rect').args.zoom, 150);
    t.emit('menu://pick', 'android:x:5555'); await tick();
    assert.equal(t.last('scrcpy_start').args.target, 'x:5555');
  });
  it('casts, changes that speaker\'s volume, stops', async () => {
    const t = await main({ list_cast_targets: [{ name: 'Den', addr: '10.0.0.9', is_cast: true }] });
    await open(t);
    t.emit('menu://pick', 'cast:10.0.0.9'); await tick();
    assert.equal(t.last('start_aircast').args.targetIp, '10.0.0.9');
    assert.equal(t.$('cast').hidden, false);
    t.$('castVol').value = '25'; await t.$('castVol').fire('change');
    assert.deepEqual({ ...t.last('aircast_set_volume').args }, { target: '10.0.0.9', volume: 25 });
    await t.$('castStop').fire('click');
    assert.equal(t.count('stop_aircast'), 1);
  });
  it('stopping drops the phone by restarting the receiver', async () => {
    const t = await main();
    await t.emit('mirror://started', { width: 9, height: 16 });
    t.emit('menu://pick', 'stop'); await tick();
    assert.deepEqual([t.count('stop_airplay_receiver'), t.count('start_airplay_receiver'), t.body.dataset.mode], [1, 1, 'wait']);
  });
});

describe('files', () => {
  const drop = (t, paths) => t.emit('tauri://drag-drop', { paths, position: { x: 100, y: 200 } });
  it('one device: a drop sends straight away', async () => {
    const t = await main({ list_localsend_peers: PEERS.slice(0, 1) });
    drop(t, ['C:\\a.pdf', 'C:\\b.pdf']); await tick();
    assert.equal(t.count('localsend_send'), 2);
    assert.match(words(t.$('hint')), /Sent 2 files to Laptop/);
  });
  it('several devices: asks which', async () => {
    const t = await main({ list_localsend_peers: PEERS });
    drop(t, ['C:\\a.pdf']); await tick();
    assert.equal(t.count('localsend_send'), 0);
    assert.deepEqual([t.last('popup_menu').args.x, t.last('popup_menu').args.y], [50, 100]);
    t.emit('menu://pick', 'to:b'); await tick();
    assert.equal(t.last('localsend_send').args.targetIp, '10.0.0.3');
  });
  it('no device, or a failure, is said out loud', async () => {
    const t = await main();
    drop(t, ['C:\\a.pdf']);
    assert.match(words(t.$('hint')), /No device to send to/);
    const u = await main({ list_localsend_peers: PEERS.slice(0, 1), localsend_send: () => { throw 'refused'; } });
    drop(u, ['C:\\a.pdf']); await tick();
    assert.match(words(u.$('hint')), /Couldn't send a.pdf: refused/);
  });
});

describe('settings window', () => {
  const settingsWindow = async (r = {}) => {
    const t = start(['common.js', 'settings.js'], { get_settings: { ...SETTINGS }, update_settings: (a) => a.config, receiver_state: { state: 'ready' }, ...r });
    await tick();
    return t;
  };
  it('shows what is saved', async () => {
    const t = await settingsWindow();
    assert.deepEqual([t.$('broadcastName').value, t.$('picture').value, t.$('closeAction').value, t.$('showTransportControls').checked], ['Desk', 'low', 'tray', true]);
  });
  it('reconnects the phone only for what the receiver reads at start, and keeps the rest', async () => {
    const t = await settingsWindow();
    t.$('alwaysOnTopMirror').checked = true; await t.$('alwaysOnTopMirror').fire('change'); await tick();
    assert.equal(t.last('update_settings').args.restartReceiver, false);
    assert.equal(t.last('update_settings').args.config.bgTheme, 'ink');
    t.$('picture').value = 'saver'; await t.$('picture').fire('change'); await tick();
    assert.equal(t.last('update_settings').args.restartReceiver, true);
    assert.equal(t.last('update_settings').args.config.fps, 30);
  });
  it('does not wake a receiver that was stopped, nor take an empty name', async () => {
    const t = await settingsWindow({ receiver_state: { state: 'stopped' } });
    t.$('picture').value = 'smooth'; await t.$('picture').fire('change'); await tick();
    assert.equal(t.last('update_settings').args.restartReceiver, false);
    const n = t.count('update_settings');
    t.$('broadcastName').value = '  '; await t.$('broadcastName').fire('change'); await tick();
    assert.equal(t.count('update_settings'), n);
  });
});
