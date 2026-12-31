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
    setAttribute(k, v) { e.attrs[k] = v; }, getAttribute: (k) => (k in e.attrs ? e.attrs[k] : null), get children() { return e.kids; }, append(...k) { e.kids.push(...k); }, replaceChildren(...k) { e.kids = k; }, scrollTo() {}, add(o) { e.options.push(o); },
    addEventListener(t, f) { (on[t] = on[t] || []).push(f); },
    fire(t, ev = {}) { return Promise.all((on[t] || []).map((f) => f({ target: e, preventDefault() {}, ...ev }))); },
    getBoundingClientRect: () => ({ left: 0, top: 40, right: 36, bottom: 40, width: 300, height: 300 }),
    contains: () => false, focus() {}, blur() {}
  };
  let text = '';
  Object.defineProperty(e, 'textContent', { get: () => text, set(t) { text = t; e.kids = []; } }); // new text replaces what was inside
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
    URLSearchParams, AbortController, fetch: async () => ({ ok: true, status: 200, json: async () => replies.lrclib }),
    Option: function (t, v) { this.text = t; this.value = v; },
    Image: class { set src(u) { Object.assign(this, replies.pictures && replies.pictures[u]); setTimeout(() => (this.naturalWidth ? this.onload() : this.onerror()), 0); } },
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
    /** A press of the mouse; says whether Tauri, which drags and maximises, still gets to see it. */
    press(on, detail, button = 0) {
      let seen = true;
      const target = { hasAttribute: (k) => k === 'data-tauri-drag-region' && on === 'bar' };
      winOn.mousedown.forEach((f) => f({ target, detail, button, preventDefault() {}, stopImmediatePropagation() { seen = false; } }));
      return seen;
    },
    focus: () => winOn.focus.forEach((f) => f()),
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
    for (const [html, js] of [['index.html', 'app.js'], ['settings.html', 'settings.js'], ['menu.html', 'menu.js']]) {
      const ids = new Set([...read(html).matchAll(/id="([\w-]+)"/g)].map((m) => m[1]));
      for (const [, id] of read(js).matchAll(/\$\("([\w-]+)"\)/g)) assert.ok(ids.has(id), `${js} uses #${id}`);
      for (const [, id] of (read(html) + read(js)).matchAll(/"#(i-[\w]+)"/g)) assert.ok(ids.has(id), `icon ${id}`);
    }
  });
  it('commands are registered in Rust with the same argument names', () => {
    const rs = ['lib.rs', 'shell.rs'].map((f) => fs.readFileSync(path.join(__dirname, '../../src-tauri/src', f), 'utf8')).join('\n');
    const list = rs.match(/generate_handler!\[([\s\S]*?)\]/)[1];
    const js = read('app.js') + read('common.js') + read('settings.js') + read('menu.js');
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
    t.emit('airplay://status', { state: 'error', detail: 'Engine terminated' });
    assert.match(t.$('hint').textContent, /^Engine terminated\. Music still works\.$/);
    assert.equal(t.$('retry').hidden, false);
    await t.$('retry').fire('click');
    assert.equal(t.count('start_airplay_receiver'), 1);
  });
});

describe('starting', () => {
  it('news that comes while it asks counts more than the answer', async () => {
    let answer;
    const t = await main({ receiver_state: { state: 'starting', detail: 'Mirr' }, audio_get_volume: () => new Promise((r) => { answer = r; }) });
    t.emit('airplay://status', { state: 'ready', detail: '' });
    answer(50); await tick();
    assert.match(t.$('say').textContent, /Screen Mirroring/);
  });
});

describe('the firewall', () => {
  const wall = (blocked, unasked = [], network = 'Public') => ({ blocked, unasked, network });
  it('says what to tick when Windows turns phones away', async () => {
    const t = await main({ firewall_state: wall(['Mirr', 'UxPlay']) });
    assert.match(words(t.$('hint')), /tick Mirr and UxPlay under Public\. Open firewall settings$/);
    await t.$('hint').kids[0].fire('click');
    assert.equal(t.count('open_firewall_settings'), 1);
  });
  it('is quiet when phones get in, or when it cannot tell', async () => {
    for (const firewall_state of [wall([]), null, () => { throw 'no'; }]) {
      const t = await main({ firewall_state });
      assert.equal(words(t.$('hint')), 'Drop a file here to send it.');
    }
  });
  it('waits while Windows is still asking, and notices when it is solved', async () => {
    let now = wall([], ['UxPlay'], 'Private');
    const t = await main({ firewall_state: () => now });
    const again = async () => { t.focus(); await tick(); return words(t.$('hint')); };
    assert.equal(words(t.$('hint')), 'Drop a file here to send it.');
    assert.match(await again(), /tick UxPlay under Private/);
    now = wall([]);
    assert.equal(await again(), 'Drop a file here to send it.');
  });
});

describe('two PCs with one name', () => {
  it('shows the new name and says why', async () => {
    const t = await main();
    t.emit('settings://changed', { ...SETTINGS, broadcastName: 'Desk (OMEN)' });
    t.emit('airplay://renamed', { was: 'Desk', name: 'Desk (OMEN)' });
    assert.equal(t.$('name').textContent, 'Desk (OMEN)');
    for (const state of ['starting', 'ready']) t.emit('airplay://status', { state, detail: '' }); // it starts again under the new name
    assert.match(words(t.$('hint')), /already called Desk\. Your phone now shows this PC as Desk \(OMEN\)\./);
    await t.$('hint').kids[1].fire('click');
    assert.equal(words(t.$('hint')), 'Drop a file here to send it.');
  });
});

describe('without UxPlay', () => {
  it('says that music works, and what the screen needs', async () => {
    const t = await main();
    t.emit('airplay://status', { state: 'missing', detail: "UxPlay isn't installed" });
    assert.match(t.$('say').textContent, /^For music, tap AirPlay/);
    assert.match(t.$('hint').textContent, /install UxPlay, then press Try again/);
    assert.equal(t.$('retry').hidden, false);
    t.emit('airplay://status', { state: 'asking' });
    assert.match(t.$('say').textContent, /UxPlay has a question/);
    t.emit('airplay://status', { state: 'missing', detail: "UxPlay isn't installed" });
    t.emit('settings://changed', { receiverMode: 'airplay1' });
    assert.match(t.$('say').textContent, /can't show your phone's screen yet/);
    t.emit('airplay://status', { state: 'ready' });
    assert.match(t.$('say').textContent, /Screen Mirroring/);
  });
  it('a second try that fails keeps the reason', async () => {
    const t = await main({ start_airplay_receiver: () => { t.emit('airplay://status', { state: 'missing' }); throw "UxPlay isn't installed"; } });
    await t.$('retry').fire('click'); await tick();
    assert.match(t.$('hint').textContent, /install UxPlay, then press Try again/);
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
  it('opens in one size, and offers the next songs once the phone has sent some', async () => {
    const t = await main();
    play(t); await tick();
    const { w, h } = t.last('set_window_shape').args;
    assert.deepEqual([w, h], [320, 551]);
    assert.equal(t.$('queueBtn').hidden, true);
    t.emit('airplay2://upnext', [{ id: '1', title: 'Later', artist: 'Band' }]);
    assert.equal(t.$('queueBtn').hidden, false);
    assert.equal(t.$('queueBtn').title, 'Next: Later, Band');
    await t.$('queueBtn').fire('click');
    assert.deepEqual([t.$('queue').hidden, t.$('queueBtn').attrs['aria-expanded']], [false, 'true']);
    t.emit('airplay2://upnext', []);
    assert.deepEqual([t.$('queue').hidden, t.$('queueBtn').hidden], [true, true]);
  });
  it('lies on glass that suits the cover, and only there', async () => {
    const t = await main();
    assert.equal(t.box.toneOf([250, 250, 240, 255, 200, 210, 220, 255]), 'light');
    assert.equal(t.box.toneOf([10, 10, 40, 255, 250, 250, 240, 255, 0, 0, 0, 255]), 'dark');
    play(t); await tick();
    assert.equal(t.$('wins').classList.contains('lg'), true);
    await t.emit('mirror://started', { width: 9, height: 16 });
    assert.equal(t.$('wins').classList.contains('lg'), false);
  });
  it('shows the whole cover above the controls, whatever the window and the cover are like', async () => {
    const t = await main();
    assert.deepEqual([...t.box.coverBox(320, 551, 1)], [0, 0, 320, 320]); // edge to edge at the window's own size
    for (const [w, h] of [[320, 551], [264, 240], [900, 551], [1600, 400], [400, 1200]]) for (const ratio of [1, 16 / 9, 2 / 3]) {
      const [x, y, cw, ch] = t.box.coverBox(w, h, ratio), glass = t.box.glassBoxes(w, h);
      assert.ok(x >= 0 && x + cw <= w && y === 0 && Math.abs(x * 2 + cw - w) < 0.01, `${w}x${h} ${ratio}`);
      assert.ok(Math.abs(cw / ch - ratio) < 0.01 && ch <= glass.song[1], `${w}x${h} ${ratio}`);
      assert.ok(Math.abs(cw - w) < 0.01 || Math.abs(ch - (h - 168)) < 0.01, 'as large as fits');
      for (const [gx, gy, gw, gh] of Object.values(glass)) assert.ok(gx >= 0 && gy >= 0 && gw > 0 && gx + gw <= w && gy + gh <= h);
    }
    const css = read('styles.css'), [, below, blur] = read('app.js').match(/BELOW = (\d+), BLUR = (\d+)/);
    assert.ok(css.includes(`100vh - ${below}px`) && css.includes(`inset: -${blur * 2}vmax`) && css.includes(`filter: blur(${blur}vmax)`));
  });
  it('keeps the old cover until the next one is there, and only the last one asked for counts', async () => {
    const t = await main({ pictures: { a: { naturalWidth: 600, naturalHeight: 600 }, b: { naturalWidth: 640, naturalHeight: 360 } } });
    const shown = () => t.$('cover').style.backgroundImage;
    play(t); t.emit('nowplaying://art', { dataUrl: 'a' }); await tick();
    assert.equal(shown(), 'url("a")');
    t.emit('nowplaying://art', { dataUrl: 'b' });
    assert.equal(shown(), 'url("a")');
    t.emit('nowplaying://art', null); await tick();
    assert.equal(shown(), '');
    t.emit('nowplaying://art', { dataUrl: 'broken' }); await tick();
    assert.equal(shown(), '');
    assert.equal(t.$('song').dataset.tone, 'dark');
  });
  it('has a full screen of its own, and keeps what was open on the way in and out', async () => {
    const t = await main();
    const has = (c) => t.body.classList.contains(c), glass = () => t.$('song').classList.contains('lg');
    play(t); t.emit('airplay2://upnext', [{ id: '1', title: 'Later', artist: 'Band' }]);
    await t.$('queueBtn').fire('click');
    t.key('F11'); await tick();
    assert.equal(t.last('set_fullscreen').args.on, true);
    assert.deepEqual([has('stage'), has('full'), glass(), t.$('wins').classList.contains('lg')], [true, false, false, false]);
    t.key('Escape'); await tick();
    assert.equal(t.last('set_fullscreen').args.on, false);
    assert.deepEqual([has('stage'), glass(), t.$('wins').classList.contains('lg'), t.$('queue').hidden], [false, true, true, false]);
    t.key('F11'); await tick();
    await t.emit('mirror://ended');
  });
  it('stays in full screen when mirroring starts and when it ends', async () => {
    const t = await main();
    const looks = () => [t.body.dataset.mode, ...['stage', 'full', 'idle'].map((c) => t.body.classList.contains(c)), t.$('wins').classList.contains('lg')];
    play(t); t.key('F11'); await tick();
    const [calls, shapes] = [t.count('set_fullscreen'), t.count('set_window_shape')];
    await t.emit('mirror://started', { width: 9, height: 16 }); await tick();
    assert.deepEqual(looks(), ['mirror', false, true, false, false]);
    t.emit('mirror://ended'); await tick();
    assert.deepEqual(looks(), ['music', true, false, false, false]);
    assert.deepEqual([t.count('set_fullscreen'), t.count('set_window_shape')], [calls, shapes]); // the window was left alone
    await t.emit('mirror://started', { width: 9, height: 16 }); await tick();
    const fits = t.count('fit_video');
    t.key('F11'); await tick();                                 // out: a window with the phone's shape
    assert.deepEqual([t.last('set_fullscreen').args.on, t.count('fit_video') > fits], [false, true]);
    t.key('F11'); await tick(); t.emit('mirror://ended'); await tick();
    t.key('Escape'); await tick();                              // entered over the phone, left over a song
    assert.deepEqual(looks(), ['music', false, false, false, true]);
    assert.deepEqual([t.last('set_window_shape').args.w, t.last('set_window_shape').args.h], [320, 551]);
    t.key('F11'); await tick(); t.emit('nowplaying://session', { active: false }); await tick();
    assert.deepEqual([t.body.dataset.mode, t.last('set_fullscreen').args.on, t.last('set_window_shape').args.w], ['wait', false, 400]);
  });
  it('a double click on the bar goes to full screen and back, and never maximises', async () => {
    const t = await main();
    assert.equal(t.press('bar', 2), true);                      // waiting: nothing to show in full screen
    assert.equal(t.count('set_fullscreen'), 0);
    play(t);
    for (const mirror of [false, true]) {
      if (mirror) await t.emit('mirror://started', { width: 9, height: 16 });
      const calls = t.count('set_fullscreen');
      assert.deepEqual([t.press('bar', 1), t.press('button', 2), t.press('bar', 2, 2)], [true, true, true]); // drags, buttons, the right button
      assert.equal(t.count('set_fullscreen'), calls);
      for (const on of [true, false]) {
        assert.equal(t.press('bar', 2), false); await tick();
        assert.equal(t.last('set_fullscreen').args.on, on);
      }
    }
  });
  it('full screen that came by itself with the phone goes with it', async () => {
    const t = await main({ get_settings: { ...SETTINGS, autoTheater: true } });
    play(t); await t.emit('mirror://started', { width: 9, height: 16 }); await tick();
    assert.equal(t.last('set_fullscreen').args.on, true);
    t.emit('mirror://ended'); await tick();
    assert.deepEqual([t.body.dataset.mode, t.last('set_fullscreen').args.on, t.last('set_window_shape').args.w], ['music', false, 320]);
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
  it('its volume slider is its own, whatever the phone can take', async () => {
    const t = await main();
    t.$('vol').value = '30'; await t.$('vol').fire('input'); await tick(60);
    assert.equal(t.last('audio_set_volume').args.pct, 30);
    t.emit('dacp://state', { available: true });
    t.$('vol').value = '0'; await t.$('vol').fire('input'); await tick(60);
    assert.equal(t.last('audio_set_volume').args.pct, 0);
    assert.equal(t.last('dacp_set_volume'), undefined);
    assert.equal(t.$('volIcon').attrs.href, '#i-mute');
  });
  it('says where the phone put the PC\'s volume, and leaves its own slider alone', async () => {
    const t = await main();
    play(t); t.$('vol').value = '70';
    t.emit('audio://pc-volume', { volume: 45 });
    assert.equal(words(t.$('stripNote')), 'PC volume 45%');
    assert.equal(t.$('vol').value, '70');
    t.emit('localsend://received', { name: 'a.pdf' }); t.emit('audio://pc-volume', { volume: 50 });
    assert.match(words(t.$('stripNote')), /Received a\.pdf/);
  });
});

/* a phone that plays from a queue, and sends its list a moment after each change */
describe('going to a song of the list', () => {
  const SONGS = ['Now', 'One', 'Two', 'Three', 'Four'].map((title, i) => ({ id: 'id-' + i, title, artist: 'Band', cover: null }));
  const phone = async ({ commands = [4, 131], direct = () => true, onSkip = () => {} } = {}) => {
    const p = { order: [...SONGS] };
    const changed = () => {
      const now = p.order[0];
      setTimeout(() => p.t.emit('nowplaying://meta', { title: now.title, artist: now.artist }), 5);
      setTimeout(() => p.t.emit('airplay2://upnext', p.order.slice(1)), 30);
    };
    p.t = await main({
      airplay2_play_queued: ({ id }) => {
        if (direct(id)) { p.order = p.order.slice(p.order.findIndex((s) => s.id === id)); changed(); }
        return direct(id) === false ? 404 : 200;
      },
      airplay2_skip: ({ count }) => { p.order = p.order.slice(count - onSkip(p, count) || count); changed(); return 200; }
    });
    p.t.emit('nowplaying://session', { active: true }); p.t.emit('airplay2://session', { active: true });
    p.t.emit('airplay2://remote', { available: true, commands });
    p.t.emit('nowplaying://meta', { title: 'Now', artist: 'Band' }); p.t.emit('airplay2://upnext', SONGS.slice(1));
    p.pick = (i) => p.t.box.playFromList(SONGS[i]);
    return p;
  };
  it('asks for that very song when the phone can do that', async () => {
    const p = await phone();
    await p.pick(3); await tick(50);
    assert.deepEqual([p.order[0].title, p.t.last('airplay2_play_queued').args.id, p.t.count('airplay2_skip')], ['Three', 'id-3', 0]);
    assert.equal(p.t.$('queueBtn').title, 'Next: Four, Band');
  });
  it('skips three times for a song that is three away when it can\'t', async () => {
    const p = await phone({ commands: [4] });
    await p.pick(3); await tick(50);
    assert.deepEqual([p.order[0].title, p.t.last('airplay2_skip').args.count, p.t.count('airplay2_skip'), p.t.count('airplay2_play_queued')], ['Three', 3, 1, 0]);
  });
  it('skips when the phone refuses the direct way, and remembers that', async () => {
    const p = await phone({ direct: () => false });
    await p.pick(1); await p.pick(3); await tick(50);
    assert.deepEqual([p.order[0].title, p.t.count('airplay2_play_queued'), p.t.count('airplay2_skip')], ['Three', 1, 2]);
  });
  it('counts again when a skip got lost', async () => {
    let lost = 1;
    const p = await phone({ commands: [4], onSkip: () => (lost ? lost-- : 0) });
    await p.pick(3); await tick(50);
    assert.deepEqual([p.order[0].title, p.t.count('airplay2_skip'), p.t.last('airplay2_skip').args.count], ['Three', 2, 1]);
  });
  it('a second pick takes the place of the first', async () => {
    const p = await phone();
    p.pick(1); await p.pick(4); await tick(50);
    assert.equal(p.order[0].title, 'Four');
    assert.equal(p.t.count('airplay2_skip'), 0);
  });
  it('does nothing when the phone takes neither', async () => {
    const p = await phone({ commands: [0, 1] });
    await p.pick(2);
    assert.equal(p.t.count('airplay2_play_queued') + p.t.count('airplay2_skip'), 0);
  });
  it('moves the song to a line of its lyrics and lights it at once', async () => {
    const p = await phone({ commands: [24] });
    const t = p.t;
    t.emit('nowplaying://progress', { position: 50, duration: 200 });
    t.box.fetch = async () => ({ ok: true, status: 200, json: async () => ({ duration: 200, syncedLyrics: '[00:01.00] a\n[00:20.00] b\n[00:49.00] c\n[01:30.00] d' }) });
    await t.$('lyricsBtn').fire('click'); await tick(60);
    const lines = t.$('lyrics').kids[0].kids;
    const lit = () => lines.filter((l) => l.classList.contains('now')).map((l) => l.textContent).join();
    assert.equal(lit(), 'c');
    t.box.jumpToLine(1);
    assert.equal(lit(), 'b');
    assert.ok(Math.abs(t.last('airplay2_seek').args.seconds - 19.85) < 0.001);
    t.emit('airplay2://flushed', {}); t.emit('nowplaying://progress', { position: 20, duration: 200 });
    t.timers.forEach((f) => f && f());
    assert.equal(lit(), 'b');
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
  it('its button closes it again instead of opening a second one', async () => {
    const t = await main();
    await open(t);
    assert.equal(t.$('moreBtn').attrs['aria-expanded'], 'true');
    const n = t.count('popup_menu');
    t.emit('menu://closed'); t.$('moreBtn').fire('pointerdown'); // the press outside closes it, and is the button's own
    await t.$('moreBtn').fire('click'); await tick();
    assert.deepEqual([t.count('popup_menu'), t.$('moreBtn').attrs['aria-expanded']], [n, 'false']);
  });
  it('stays on the screen, with every submenu', async () => {
    const { arrange } = start(['common.js', 'menu.js']).box;
    const on = (want) => {
      const at = arrange({ width: 1200, height: 700, ...want }, { w: 260, h: 200 }, [{ w: 200, h: 100, top: 6 }, { w: 300, h: 400, top: 110 }]);
      for (const r of [at.main, ...at.subs]) {
        assert.ok(r.x >= 0 && r.y >= 0 && r.x + r.w <= 1200 && r.y + r.h <= 700, JSON.stringify(r));
        assert.ok(r.x >= at.room.x && r.y >= at.room.y && r.x + r.w <= at.room.x + at.room.w && r.y + r.h <= at.room.y + at.room.h);
      }
      for (const s of at.subs) assert.ok(s.x >= at.main.x + at.main.w || s.x + s.w <= at.main.x, 'a submenu covers its menu');
      return at;
    };
    assert.deepEqual({ ...on({ x: 100, y: 50 }).main }, { x: 100, y: 50, w: 260, h: 200 });
    const low = on({ x: 1190, y: 690 }); // no room on the right
    assert.ok(low.subs[0].x < low.main.x);
    on({ x: -80, y: -20 });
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
    t.$('picture').value = 'saver'; await t.$('picture').fire('change'); await tick();
    assert.equal(t.last('update_settings').args.restartReceiver, false);
    const n = t.count('update_settings');
    t.$('broadcastName').value = '  '; await t.$('broadcastName').fire('change'); await tick();
    assert.equal(t.count('update_settings'), n);
  });
});
