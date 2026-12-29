/* ============================================================
   Mirr's main window. It is only ever doing one thing:
     wait    the name to pick on the phone
     mirror  the phone's screen (a native window docked over #videoHost)
     music   what the phone is playing
   Everything else is in one native menu behind the "..." button.
   ============================================================ */
"use strict";

const STRIP = 40;                       // keep in sync with .strip in styles.css
const WAIT_SIZE = [400, 300];
const COVER = 320;
const ZOOMS = [100, 125, 150, 200, 300];

let mode = "wait";
let engine = { state: "starting", detail: "" };
let peers = [];
let dropped = null;                     // files waiting for the user to pick a device
let wasHidden = false;                  // window sat in the tray before the phone connected

/* ---------- window buttons ---------- */
if (TAURI) {
  const win = window.__TAURI__.window.getCurrentWindow();
  $("minBtn").addEventListener("click", () => win.minimize());
  $("closeBtn").addEventListener("click", () => win.close());
}

/* ---------- one line of news, in the strip or on the waiting card ---------- */
let noteTimer = null;
function note(text, { bad = false, action = "", run = null, keep = false } = {}) {
  clearTimeout(noteTimer);
  [$("stripNote"), $("hint")].forEach((el) => {
    el.textContent = "";
    if (!text) return;
    const line = document.createElement("span");
    line.textContent = text;
    if (bad) line.className = "bad";
    el.title = text;
    el.append(line);
    if (action && run) {
      const b = document.createElement("button");
      b.type = "button";
      b.textContent = action;
      b.addEventListener("click", () => { run(); note(""); });
      el.append(b);
    }
  });
  if (!text) { $("stripNote").title = ""; $("hint").title = ""; showWaitHint(); return; }
  if (!keep) noteTimer = setTimeout(() => note(""), action ? 9000 : 5000);
}
const failed = (what) => (e) => note(`${what}: ${e}`, { bad: true });

/* ---------- waiting ---------- */
function fitName() {
  const name = settings.broadcastName || "Mirr";
  $("name").textContent = name;
  $("name").style.fontSize = Math.max(26, Math.min(84, Math.floor(340 / (0.58 * name.length)))) + "px";
}

function showWaitHint() {
  const el = $("hint");
  if (engine.state === "error") {
    el.textContent = engine.detail || "The receiver didn't start.";
  } else if (engine.state === "ready" || engine.state === "running") {
    el.textContent = "Drop a file here to send it.";
  } else {
    el.textContent = "";
  }
}

let connectTimer = null;
function showEngine(state, detail = "") {
  engine = { state, detail };
  /* the receiver never says that a phone gave up, so stop saying "Connecting" */
  clearTimeout(connectTimer);
  if (state === "connecting") connectTimer = setTimeout(sessionOver, 20000);
  const musicOnly = settings.receiverMode === "airplay2";
  if (musicOnly && state !== "error") engine.state = state = "ready";
  const say = {
    ready: musicOnly ? "On your iPhone, tap AirPlay in a music app and pick" : "On your iPhone, open Screen Mirroring and pick",
    connecting: "Connecting to your phone",
    stopped: "Mirr isn't receiving",
    error: "Mirr can't receive right now"
  };
  $("say").textContent = say[state === "running" ? "ready" : state] || "Getting ready";
  document.body.classList.toggle("busy", !["ready", "running", "connecting"].includes(state));
  $("retry").hidden = !(state === "stopped" || state === "error");
  $("retry").textContent = state === "stopped" ? "Start" : "Try again";
  fitName();
  showWaitHint();
}
const sessionOver = () => { if (engine.state === "connecting") showEngine("ready"); };
$("retry").addEventListener("click", () => {
  showEngine("starting");
  call("start_airplay_receiver").catch((e) => showEngine("error", String(e)));
});

/* ---------- modes ---------- */
function setMode(next) {
  if (mode === next) return;
  if (mode === "mirror" && full) setFull(false);
  mode = next;
  document.body.dataset.mode = next;
  openView("");
  openVolume(false);
  applyPin();
  shapeWindow();
  reportRectSoon();
}

function shapeWindow() {
  if (mode === "mirror") return fitVideo();
  asked = null;
  openView("");                         // the song is measured with nothing open over it
  const [w, h] = mode === "music" ? [COVER, STRIP + COVER + $("song").offsetHeight] : WAIT_SIZE;
  return call("set_window_shape", { w, h, minW: mode === "music" ? 264 : 320, minH: 240 }).catch(() => {});
}

/** Which mode the live sessions call for. Mirroring always wins over music. */
let mirroring = false, playing = false;
function settle() {
  setMode(mirroring ? "mirror" : playing ? "music" : "wait");
}

/* ---------- mirroring: the window takes the picture's shape ---------- */
let picture = { w: 0, h: 0 };
let asked = null;                       // the size Mirr set itself, to tell it from a drag
const longSide = { tall: 700, wide: 900 };
try { Object.assign(longSide, JSON.parse(localStorage.getItem("mirr_size") || "{}")); } catch (_) {}

const wide = () => picture.w > picture.h;

async function fitVideo() {
  if (mode !== "mirror" || full) return;
  const got = await call("fit_video", {
    vw: picture.w, vh: picture.h, longSide: longSide[wide() ? "wide" : "tall"], strip: STRIP
  }).catch(() => null);
  if (got) asked = got;
  else if (TAURI && mode === "mirror" && !full) resizeSoon(); // an edge is still being dragged
}

function setPicture(w, h) {
  w = Number(w) || 0; h = Number(h) || 0;
  if (!w || !h || (w === picture.w && h === picture.h)) return;
  picture = { w, h };
  fitVideo();
}

let resizeTimer = null;
function resizeSoon() {
  clearTimeout(resizeTimer);
  resizeTimer = setTimeout(() => {
    if (mode !== "mirror" || full) return;
    const [w, h] = [innerWidth, innerHeight];
    if (asked && Math.abs(asked[0] - w) <= 2 && Math.abs(asked[1] - h) <= 2) return;
    /* follow the edge that was dragged: a side edge has to work on a tall picture too */
    const [aw, ah] = asked ? [asked[0], asked[1] - STRIP] : [w, h - STRIP];
    const [kw, kh] = [w / aw, (h - STRIP) / ah];
    longSide[wide() ? "wide" : "tall"] = Math.max(aw, ah) * (Math.abs(kw - 1) > Math.abs(kh - 1) ? kw : kh);
    try { localStorage.setItem("mirr_size", JSON.stringify(longSide)); } catch (_) {}
    fitVideo();
  }, 300);
}

async function startMirror(p) {
  if (p && p.width > 0 && p.height > 0) picture = { w: p.width, h: p.height };
  const again = mirroring;
  mirroring = true;
  settle();
  if (again) return fitVideo();
  const size = await call("mirror_size").catch(() => null);
  if (size && (!p || p.engine !== "scrcpy")) setPicture(size[0], size[1]);
  wasHidden = !!(await call("bring_forward").catch(() => false));
  if (settings.autoTheater) setFull(true);
}

function endMirror() {
  if (!mirroring) return;
  mirroring = false;
  android = false;
  setZoom(100);
  sessionOver();
  settle();
  if (wasHidden) call("hide_window").catch(() => {});
  wasHidden = false;
}

/* --- keep the native video glued to #videoHost --- */
let zoom = 100;
let lastRect = "";
function reportRect() {
  if (!TAURI || document.hidden) return;
  const r = $("videoHost").getBoundingClientRect();
  if (r.width < 10 || r.height < 10) return;
  const k = window.devicePixelRatio || 1;
  const rect = {
    x: Math.round(r.left * k), y: Math.round(r.top * k),
    w: Math.round(r.width * k), h: Math.round(r.height * k), radius: 0, zoom
  };
  const key = JSON.stringify(rect);
  if (key === lastRect) return;
  lastRect = key;
  call("set_video_rect", rect).catch(() => {});
}
const reportRectSoon = () => requestAnimationFrame(() => requestAnimationFrame(reportRect));
if (typeof ResizeObserver === "function") new ResizeObserver(reportRect).observe($("videoHost"));
window.addEventListener("resize", () => { reportRect(); if (mode === "mirror") resizeSoon(); });
document.addEventListener("visibilitychange", reportRectSoon);

function setZoom(z) {
  zoom = Math.max(ZOOMS[0], Math.min(ZOOMS[ZOOMS.length - 1], z));
  reportRect();
}
const stepZoom = (by) => {
  const i = ZOOMS.findIndex((z) => z >= zoom);
  setZoom(ZOOMS[Math.max(0, Math.min(ZOOMS.length - 1, i + by))]);
};

/* ---------- full screen: the strip comes down at the top edge ---------- */
let full = false;
let probing = null;
let leftAt = 0;
function setFull(on) {
  on = !!on && mode === "mirror";
  if (full === on) return;
  full = on;
  document.body.classList.toggle("full", on);
  document.body.classList.remove("peek");
  $("fullBtn").setAttribute("aria-pressed", String(on));
  clearInterval(probing);
  probing = on && TAURI ? setInterval(probe, 120) : null;
  call("set_fullscreen", { on }).catch(() => {}).then(() => { reportRectSoon(); if (!on) fitVideo(); });
}
let probeBusy = false;
async function probe() {
  if (probeBusy) return;
  probeBusy = true;
  const p = await call("fullscreen_probe").catch(() => null);
  probeBusy = false;
  if (!p || !full) return;
  if (p.esc) return setFull(false);
  const peeking = document.body.classList.contains("peek");
  const near = p.y >= 0 && p.y < (peeking ? STRIP + 24 : 3);
  if (near) leftAt = 0; else if (!leftAt) leftAt = Date.now();
  const show = near || (peeking && Date.now() - leftAt < 700);
  if (show !== peeking) {
    document.body.classList.toggle("peek", show);
    reportRectSoon();
  }
}
$("fullBtn").addEventListener("click", () => setFull(!full));

/* ---------- keep on top ---------- */
function applyPin() {
  const on = !!settings.alwaysOnTopMirror;
  $("pinBtn").setAttribute("aria-pressed", String(on));
  call("set_always_on_top", { onTop: on && mode !== "wait" }).catch(() => {});
}
$("pinBtn").addEventListener("click", () => {
  saveSettings({ alwaysOnTopMirror: !settings.alwaysOnTopMirror }).then(applyPin, failed("Couldn't save that"));
});

/* ---------- volume ---------- */
let dacpAvailable = false;
let volTimer = null;
function showVolume(v) {
  v = Math.max(0, Math.min(100, Math.round(Number(v) || 0)));
  $("vol").value = String(v);
  $("volIcon").setAttribute("href", v === 0 ? "#i-mute" : "#i-vol");
  return v;
}
function sendVolume(v) {
  const pct = showVolume(v);
  clearTimeout(volTimer);
  volTimer = setTimeout(() => {
    call(dacpAvailable ? "dacp_set_volume" : "audio_set_volume", { pct }).catch(() => {});
  }, 40);
}
function openVolume(open) {
  $("vol").hidden = !open;
  $("volBtn").setAttribute("aria-expanded", String(open));
}
$("volBtn").addEventListener("click", () => openVolume($("vol").hidden));
$("vol").addEventListener("input", (e) => sendVolume(e.target.value));

/* ---------- music ---------- */
let airplay2 = false;                   // the session came over AirPlay 2
let remote = { available: false, commands: null }; // its way to control the phone's player
const PLAY = 0, PAUSE = 1, NEXT = 4, PREVIOUS = 5, SEEK = 24; // that player's own numbers
const offers = (n) => remote.available && (!remote.commands || remote.commands.includes(n));
const song = { at: null, len: null, since: 0, going: false };

const clock = (s) => {
  s = Math.max(0, Math.floor(s));
  return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
};
const position = () => Math.min(song.len, song.at + (song.going ? (Date.now() - song.since) / 1000 : 0));
function drawPosition(at) {
  const bar = $("songBar");
  $("songAt").textContent = clock(at);
  bar.style.setProperty("--at", (at / song.len * 100).toFixed(1) + "%");
  bar.setAttribute("aria-valuetext", clock(at) + " of " + clock(song.len));
}
function showProgress() {
  const known = song.at != null && song.len > 0;
  $("songBar").style.visibility = $("songTimes").style.visibility = known ? "" : "hidden";
  if (!known || moving) return;
  $("songLen").textContent = clock(song.len);
  $("songBar").max = String(Math.floor(song.len));
  $("songBar").value = String(Math.floor(position()));
  drawPosition(position());
}
setInterval(() => { if (mode === "music" && song.going && !document.hidden) showProgress(); }, 1000);

/* ---------- dragging the position: the phone does the moving ---------- */
let moving = false;                     // the handle is being held
let seek = null;                        // a move the phone hasn't confirmed yet
let seekRefused = false;                // this song's app took the request and stayed put
function startMove(at) {
  moving = true;
  $("songBar").classList.add("moving");
  drawPosition(at);
}
function endMove() {
  moving = false;
  $("songBar").classList.remove("moving");
}
async function seekTo(to) {
  endMove();
  if (song.at == null) return;
  if (!TAURI) return setProgress(to, song.len);
  clearTimeout(seek && seek.timer);
  const mine = seek = { to, since: Date.now(), was: seek ? seek.was : { at: position(), since: Date.now() } };
  Object.assign(song, { at: to, since: Date.now() });
  showProgress();
  const code = await call("airplay2_seek", { seconds: to }).catch(() => 0);
  if (seek !== mine) return;
  if (code >= 200 && code < 300) mine.timer = setTimeout(() => { if (seek === mine) seekOver(!!mine.flushed); }, 4000);
  else seekOver(false);
}
/** Settle a move. If the phone never followed, go back to where the song really is. */
function seekOver(worked) {
  const { was, timer } = seek;
  clearTimeout(timer);
  seek = null;
  if (worked) return;
  Object.assign(song, was);
  seekRefused = true;
  showKeys();
  showProgress();
  songNote("Your phone didn't move the song");
}
let songNoteTimer = null;
function songNote(text) {
  clearTimeout(songNoteTimer);
  $("songNote").textContent = text;
  if (text) songNoteTimer = setTimeout(() => songNote(""), 5000);
}
/** The phone drops what it had already sent when it moves, also while paused. */
function songFlushed() {
  if (seek) seek.flushed = true;
}
$("songBar").addEventListener("input", (e) => startMove(Number(e.target.value)));
$("songBar").addEventListener("change", (e) => { if (moving) seekTo(Number(e.target.value)); });
["pointerup", "pointercancel"].forEach((k) => $("songBar").addEventListener(k, () => setTimeout(() => {
  if (moving) { endMove(); showProgress(); }   // dragged away and back again
  $("songBar").blur();                         // so Space still means pause
})));
let keyTimer = null;
$("songBar").addEventListener("keydown", (e) => {
  const by = { ArrowRight: 5, ArrowUp: 5, ArrowLeft: -5, ArrowDown: -5 }[e.key];
  if (!by) return;
  e.preventDefault();
  const to = Math.max(0, Math.min(Number(e.target.max), Number(e.target.value) + by));
  e.target.value = String(to);
  startMove(to);
  clearTimeout(keyTimer);
  keyTimer = setTimeout(() => { if (moving) seekTo(to); }, 350);
});

function setProgress(at, len, ageMs = 0) {
  if (seek) {
    const expected = seek.to + (Date.now() - seek.since) / 1000;
    if (Math.abs(at - expected) > 4) { seek.was = { at, since: Date.now() }; return; }
    seekOver(true);
  }
  Object.assign(song, { at, len, since: Date.now() - ageMs, going: true });
  /* right after a change of song this can still be the length of the last one */
  if (askedLen != null && len > 0 && Math.abs(len - askedLen) > 3) { lyricsOf.delete(songKey); wantLyrics(0); }
  showPlaying();
  showProgress();
}
function setPlaying(going) {
  if (song.at != null && song.going) song.at += (Date.now() - song.since) / 1000;
  song.since = Date.now();
  song.going = going;
  showPlaying();
  showProgress();
}
function showPlaying() {
  $("playIcon").setAttribute("href", song.going ? "#i-pause" : "#i-play");
  $("playBtn").title = song.going ? "Pause" : "Play";
  $("playBtn").setAttribute("aria-label", $("playBtn").title);
}
/** Only show buttons that can do something for this session. */
function showKeys() {
  const canPlay = !!settings.showTransportControls && (dacpAvailable || airplay2);
  const canSkip = !!settings.showTransportControls && (dacpAvailable || remote.available);
  $("playBtn").hidden = !canPlay;
  $("prevBtn").hidden = $("nextBtn").hidden = !canSkip;
  $("prevBtn").disabled = !dacpAvailable && !offers(PREVIOUS);
  $("nextBtn").disabled = !dacpAvailable && !offers(NEXT);
  $("songBar").disabled = !settings.showTransportControls || !offers(SEEK) || seekRefused;
}
let songKey;
function setMeta(m) {
  m = m || {};
  $("songTitle").textContent = m.title || "Playing from your phone";
  $("songArtist").textContent = m.artist || m.album || "";
  /* the phone repeats the same details, for one after it moves within a song */
  const key = JSON.stringify([m.title, m.artist, m.album]);
  if (key !== songKey) {
    songKey = key;
    songMeta = { title: m.title, artist: m.artist, album: m.album };
    wantLyrics(700);
    /* the phone's new list comes a moment later */
    if (upNext.length && upNext[0].title === m.title && upNext[0].artist === (m.artist || "")) setUpNext(upNext.slice(1));
    Object.assign(song, { at: null, len: null });
    clearTimeout(seek && seek.timer);
    seek = null;
    seekRefused = false;
    songNote("");
    endMove();
    showKeys();
    showProgress();
  }
}
function setCover(url) {
  $("cover").style.backgroundImage = url ? `url("${url}")` : "";
}

/* ---------- the songs to come: one line, and a list it opens ---------- */
let upNext = [];                        // [{ title, artist, cover }], soonest first
const badCovers = new Set();            // pictures that didn't load
function setUpNext(songs) {
  const moved = JSON.stringify((songs[0] || {}).title) !== JSON.stringify((upNext[0] || {}).title);
  upNext = songs;
  const none = !songs.length;
  if (none) { if (view === "queue") openView(""); }
  else {
    $("afterTitle").textContent = songs[0].title;
    $("afterArtist").textContent = songs[0].artist;
    $("after").title = [songs[0].title, songs[0].artist].filter(Boolean).join(", ");
  }
  if (none !== $("after").hidden) {
    $("music").classList.remove("open");  // measured with nothing open over it
    const before = $("song").offsetHeight;
    $("after").hidden = none;
    growWindow($("song").offsetHeight - before);
    $("music").classList.toggle("open", !!view);
    followLyrics(true);
  }
  drawList();
  if (moved) $("queue").scrollTop = 0;
}
/** Make room for the line, and give it back, whatever size the window has now. */
function growWindow(by) {
  if (mode !== "music" || !by || innerWidth >= screen.availWidth - 2) return;
  call("set_window_shape", { w: innerWidth, h: innerHeight + by, minW: 264, minH: 240 }).catch(() => {});
}
function drawList() {
  if ($("queue").hidden) return;
  const shown = (s) => s.cover && !badCovers.has(s.cover);
  $("queue").classList.toggle("art", upNext.some(shown));
  $("queue").replaceChildren(...upNext.map((s) => {
    const row = document.createElement("li");
    if (shown(s)) {
      const img = new Image();
      img.alt = "";
      img.referrerPolicy = "no-referrer";
      img.onerror = () => { badCovers.add(s.cover); drawList(); };
      img.src = s.cover;
      row.append(img);
    }
    [["b", s.title], ["span", s.artist]].forEach(([tag, text]) => {
      const el = document.createElement(tag);
      el.textContent = text;
      row.append(el);
    });
    return row;
  }));
}
/** What stands in the cover's place: "" the cover, "queue" the list, "lyrics". */
let view = "";
function openView(next) {
  if (view === next) return;
  view = next;
  $("queue").hidden = view !== "queue";
  $("lyrics").hidden = view !== "lyrics";
  $("music").classList.toggle("open", !!view);
  $("after").setAttribute("aria-expanded", String(view === "queue"));
  $("lyricsBtn").setAttribute("aria-expanded", String(view === "lyrics"));
  drawList();
  if (view === "queue") $("queue").scrollTop = 0;
  if (view === "lyrics") wantLyrics(0);
}
$("after").addEventListener("click", () => openView(view === "queue" ? "" : "queue"));
$("lyricsBtn").addEventListener("click", () => openView(view === "lyrics" ? "" : "lyrics"));

/* ---------- lyrics: looked up in LRCLIB, only while they are shown ----------
   What goes out is the song's title, artist, album and length. Nothing is
   written to disk: what came back is kept until Mirr closes. */
const LRCLIB = "https://lrclib.net/api/";
const lyricsOf = new Map();             // song key -> { lines, plain, instrumental } or null for none
let songMeta = {};
let shownLyrics = null;                 // { rows, now }: the timed lines on screen
let lookup = null;                      // the request under way
let lookupTimer = null;
let askedLen = null;                    // the length this song's lyrics were looked up with

/** "[01:02.30] words", some with several times. A gap in the singing is null. */
function timedLines(text) {
  const lines = [];
  String(text || "").split(/\r?\n/).forEach((row) => {
    const times = [];
    const words = row.replace(/\[(\d+):(\d+(?:[.:]\d+)?)\]/g, (_, m, s) => {
      times.push(Number(m) * 60 + Number(s.replace(":", ".")));
      return "";
    }).replace(/<\d+:\d+(?:\.\d+)?>/g, "").replace(/\s+/g, " ").trim();
    times.forEach((at) => lines.push({ at, words: words || null }));
  });
  lines.sort((a, b) => a.at - b.at);
  if (!lines.some((l) => l.words)) return null;
  if (lines[0].at > 4) lines.unshift({ at: 0, words: null });
  /* a short gap is only a breath, and one is enough between two verses */
  return lines.filter((l, i) => l.words || (lines[i + 1] && lines[i + 1].words && lines[i + 1].at - l.at > 4));
}
/** The name most catalogues use: without who features on it or which release. */
const bareTitle = (t) => t.replace(/\s*[([](?:feat|ft|with|from|music from|bonus|remaster|live from)\b[^)\]]*[)\]]/gi, "")
  .replace(/\s+(?:feat|ft)\.\s.*$/i, "").trim() || t;
const firstArtist = (a) => a.split(/\s*(?:,|;|&| feat\. | ft\. )\s*/i)[0] || a;

async function askLrclib(path, params, signal) {
  const query = new URLSearchParams(Object.entries(params).filter(([, v]) => v));
  const answer = await fetch(LRCLIB + path + "?" + query, {
    signal, headers: { "Lrclib-Client": "Mirr 1.0.0" }, credentials: "omit", referrerPolicy: "no-referrer", cache: "no-store"
  });
  if (answer.status === 404) return null;
  if (!answer.ok) throw new Error("LRCLIB answered " + answer.status);
  return answer.json();
}
/** One question for this very recording, and one search when that finds no timed lyrics. */
async function findLyrics(m, len, signal) {
  if (!TAURI && demoLyrics) return demoLyrics;
  const read = (t) => ({ lines: timedLines(t.syncedLyrics), plain: t.plainLyrics || "", instrumental: !!t.instrumental });
  const exact = await askLrclib("get", { track_name: m.title, artist_name: m.artist, album_name: m.album, duration: len }, signal);
  const best = exact && read(exact);
  if (best && (best.lines || best.instrumental)) return best;
  const others = await askLrclib("search", { track_name: bareTitle(m.title), artist_name: firstArtist(m.artist || "") }, signal);
  /* another recording's times would drift, so only one of the same length will do */
  const near = (len ? [].concat(others || []) : []).filter((t) => Math.abs(t.duration - len) <= 3)
    .sort((a, b) => Math.abs(a.duration - len) - Math.abs(b.duration - len)).map(read);
  const found = near.find((t) => t.lines) || (best && best.plain ? best : null) || near.find((t) => t.plain || t.instrumental);
  return found || null;
}

function sayLyrics(text, again) {
  const p = document.createElement("div");
  p.className = "say";
  p.textContent = text + " ";
  if (again) {
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = "Try again";
    b.addEventListener("click", () => wantLyrics(0));
    p.append(b);
  }
  shownLyrics = null;
  $("lyrics").replaceChildren(p);
}
/** Show this song's lyrics, after `wait` ms so that skipping past songs asks nothing. */
function wantLyrics(wait) {
  clearTimeout(lookupTimer);
  if (lookup) lookup.abort();
  lookup = askedLen = null;
  if (view !== "lyrics") return;
  const key = songKey;
  if (lyricsOf.has(key)) return drawLyrics(lyricsOf.get(key));
  if (!songMeta.title) return sayLyrics("Your phone didn't say which song this is.");
  sayLyrics("Looking for the lyrics");
  lookupTimer = setTimeout(async () => {
    /* the length comes a moment after the title, and tells recordings apart */
    for (let i = 0; i < 20 && !(song.len > 0) && key === songKey; i++) await new Promise((r) => setTimeout(r, 150));
    if (view !== "lyrics" || key !== songKey) return;
    const mine = lookup = new AbortController();
    const timer = setTimeout(() => mine.abort(), 15000);
    try {
      askedLen = Math.round(song.len || 0);
      const found = await findLyrics(songMeta, askedLen, mine.signal);
      lyricsOf.set(key, found);
      if (lyricsOf.size > 50) lyricsOf.delete(lyricsOf.keys().next().value);
      if (lookup === mine && key === songKey && view === "lyrics") drawLyrics(found);
    } catch (e) {
      if (lookup === mine) sayLyrics("Couldn't reach the lyrics library.", true);
    } finally {
      clearTimeout(timer);
      if (lookup === mine) lookup = null;
    }
  }, wait);
}
function drawLyrics(found) {
  if (!found || (!found.lines && !found.plain)) {
    return sayLyrics(found && found.instrumental ? "No words in this one, it's instrumental." : "No lyrics found for this song.");
  }
  const box = document.createElement("div");
  const line = (tag, text) => { const el = document.createElement(tag); el.textContent = text; box.append(el); return el; };
  if (found.lines) {
    const rows = found.lines.map((l) => ({ at: l.at, el: line("p", l.words || "\u2022 \u2022 \u2022") }));
    shownLyrics = { rows, now: -1 };
  } else {
    box.className = "plain";
    line("small", "These lyrics have no times, so they don't follow the song.");
    found.plain.trim().split(/\r?\n/).forEach((l) => line("p", l));
    shownLyrics = null;
  }
  line("small", "Lyrics from LRCLIB");
  $("lyrics").replaceChildren(box);
  $("lyrics").scrollTop = 0;
  followLyrics(true);
}

/* AirPlay 2 counts a second that Mirr still has in store, not yet heard (see
   MAX_BUFFER_SAMPLES in sink.rs). Lines light up a touch early, as one reads. */
const heardAt = () => position() - (airplay2 ? 1 : 0) + 0.2;
let readingUntil = 0;                   // the user scrolled, so leave the page where it is
function followLyrics(jump) {
  if (!shownLyrics || view !== "lyrics" || song.at == null) return;
  const { rows } = shownLyrics;
  const at = moving ? Number($("songBar").value) : heardAt();
  let now = -1;
  while (now + 1 < rows.length && rows[now + 1].at <= at) now++;
  if (now === shownLyrics.now && !jump) return;
  if (rows[shownLyrics.now]) rows[shownLyrics.now].el.classList.remove("now");
  if (rows[now]) rows[now].el.classList.add("now");
  shownLyrics.now = now;
  if (Date.now() < readingUntil && !jump) return;
  const el = rows[Math.max(0, now)].el;
  const calm = jump || matchMedia("(prefers-reduced-motion: reduce)").matches;
  $("lyrics").scrollTo({ top: el.offsetTop - $("lyrics").offsetTop - $("lyrics").clientHeight * 0.22, behavior: calm ? "instant" : "smooth" });
}
setInterval(() => { if (view === "lyrics" && !document.hidden) followLyrics(); }, 100);
["wheel", "touchmove", "pointerdown", "keydown"].forEach((k) => $("lyrics").addEventListener(k, () => { readingUntil = Date.now() + 4000; }, { passive: true }));
document.addEventListener("visibilitychange", () => followLyrics(true));

async function transport(cmd) {
  if (mode !== "music") return;
  if (dacpAvailable) {
    const direct = { playpause: "dacp_play_pause", nextitem: "dacp_next", previtem: "dacp_prev" }[cmd];
    try {
      const code = await call(direct);
      if (cmd === "playpause" && (code == null || (code >= 200 && code < 300))) setPlaying(!song.going);
    } catch (e) {
      note("Your phone didn't answer", { bad: true });
    }
  } else if (remote.available && (cmd !== "playpause" || offers(song.going ? PAUSE : PLAY))) {
    const ask = { nextitem: "next", previtem: "previous", playpause: song.going ? "pause" : "play" }[cmd];
    const code = await call("airplay2_remote", { cmd: ask }).catch(() => 0);
    if (code < 200 || code >= 300) songNote("Your phone didn't answer");
    else if (cmd === "playpause") setPlaying(ask === "play");
  } else if (airplay2 && cmd === "playpause") {
    const paused = song.going;
    await call("airplay2_set_paused", { paused }).catch(() => {});
    setPlaying(!paused);
  }
}
$("playBtn").addEventListener("click", () => transport("playpause"));
$("prevBtn").addEventListener("click", () => transport("previtem"));
$("nextBtn").addEventListener("click", () => transport("nextitem"));
if (navigator.mediaSession) {
  [["play", "playpause"], ["pause", "playpause"], ["previoustrack", "previtem"], ["nexttrack", "nextitem"]]
    .forEach(([k, cmd]) => { try { navigator.mediaSession.setActionHandler(k, () => transport(cmd)); } catch (_) {} });
}

/* ---------- sending files (LocalSend) ---------- */
const basename = (p) => String(p).split(/[\\/]/).pop();

async function sendFiles(peer, paths) {
  for (const path of paths) {
    note(`Sending ${basename(path)} to ${peer.alias}`, { keep: true });
    try {
      await call("localsend_send", { targetIp: peer.ip, port: peer.port, path });
    } catch (e) {
      return note(`Couldn't send ${basename(path)}: ${e}`, { bad: true });
    }
  }
  note(paths.length === 1 ? `Sent ${basename(paths[0])} to ${peer.alias}` : `Sent ${paths.length} files to ${peer.alias}`);
}
async function pickAndSend(peer) {
  const picked = await window.__TAURI__.dialog.open({ multiple: true, title: `Send to ${peer.alias}` }).catch(() => null);
  const paths = [].concat(picked || []).filter(Boolean);
  if (paths.length) sendFiles(peer, paths);
}
function dropFiles(paths, at) {
  if (!paths.length) return;
  if (!peers.length) return note("No device to send to. Open LocalSend on the other device.", { bad: true });
  if (peers.length === 1) return sendFiles(peers[0], paths);
  dropped = paths;
  popup(peers.map((p) => ({ id: "to:" + p.fingerprint, label: "Send to " + p.alias })), at);
}
const openReceived = (path) => call("reveal_in_explorer", { path: path || null }).catch(failed("Couldn't open the folder"));

/* ---------- this PC's sound on a speaker ---------- */
let speakers = [];
let casting = null;                     // { addr, name }
function showCast() {
  $("cast").hidden = !casting;
  if (casting) $("castName").textContent = "Playing on " + casting.name;
}
async function castTo(addr) {
  const s = speakers.find((x) => x.addr === addr);
  if (!s) return;
  note(`Connecting to ${s.name}`, { keep: true });
  try {
    await call("start_aircast", { targetIp: addr });
    casting = { addr, name: s.name };
    note(`Playing this PC's sound on ${s.name}`);
  } catch (e) {
    casting = null;
    note(`Couldn't play on ${s.name}: ${e}`, { bad: true });
  }
  showCast();
}
function stopCast() {
  casting = null;
  showCast();
  call("stop_aircast").catch(() => {});
}
$("castStop").addEventListener("click", stopCast);
$("castVol").addEventListener("change", (e) => {
  if (casting) call("aircast_set_volume", { target: casting.addr, volume: Number(e.target.value) }).catch(failed("Couldn't change the volume"));
});

/* ---------- Android phones (scrcpy) ---------- */
let android = false;
async function mirrorAndroid(target) {
  note("Connecting to the phone", { keep: true });
  try {
    await call("scrcpy_start", { target });
    android = true;
    note("");
  } catch (e) {
    note(`Couldn't mirror the phone: ${e}`, { bad: true });
  }
}
function askAddress(open) {
  $("ask").hidden = !open;
  $("name").hidden = $("say").hidden = open;
  if (open) $("askInput").focus();
}
$("ask").addEventListener("submit", (e) => {
  e.preventDefault();
  const ip = $("askInput").value.trim();
  if (!ip) return;
  askAddress(false);
  mirrorAndroid(ip);
});
$("askCancel").addEventListener("click", () => askAddress(false));

/* ---------- stop ---------- */
async function stopMirroring() {
  if (android) return call("scrcpy_stop").then(endMirror, failed("Couldn't stop"));
  /* restarting the receiver is the only way to drop an iPhone from this side */
  await call("stop_airplay_receiver").catch(() => {});
  endMirror();
  showEngine("starting");
  call("start_airplay_receiver").catch((e) => showEngine("error", String(e)));
}

/* ---------- the menu ---------- */
const off = (label) => ({ id: "none", label, disabled: true });
const within = (promise, ms, fallback) =>
  Promise.race([promise.catch(() => fallback), new Promise((r) => setTimeout(() => r(fallback), ms))]);

async function menuItems() {
  const [found, hasScrcpy] = await Promise.all([
    within(call("list_cast_targets"), 800, speakers),
    within(call("scrcpy_installed"), 800, false)
  ]);
  speakers = (found || []).filter((t) => t.is_cast !== false && t.isCast !== false);
  const phones = hasScrcpy ? (await within(call("scrcpy_list_devices"), 1500, [])) || [] : [];

  const items = [
    { label: "Send a file", items: peers.length
      ? peers.map((p) => ({ id: "send:" + p.fingerprint, label: p.alias }))
      : [off("Open LocalSend on the other device first")] },
    { label: "Play this PC's sound on a speaker", items: speakers.length
      ? speakers.map((s) => ({ id: "cast:" + s.addr, label: s.name, checked: !!casting && casting.addr === s.addr }))
      : [off("No Google Cast speaker found")] },
    { label: "Mirror an Android phone", items: hasScrcpy
      ? [...phones.map((d) => ({ id: "android:" + d.serial, label: d.model || d.serial })), { id: "android-ip", label: "By Wi-Fi address..." }]
      : [off("Needs scrcpy, which isn't installed")] },
    {}
  ];
  if (mode === "mirror") {
    items.push({ label: "Zoom", items: ZOOMS.map((z) => ({ id: "zoom:" + z, label: z + "%", checked: z === zoom })) });
  }
  items.push({ id: "received", label: "Open received files" });
  if (mode === "mirror") items.push({ id: "stop", label: "Stop mirroring" });
  items.push({}, { id: "settings", label: "Settings" });
  return items;
}

function popup(items, at) {
  if (TAURI) return call("popup_menu", { items, x: at.x, y: at.y }).catch(failed("Couldn't open the menu"));
  demoPopup(items);
}

function picked(id) {
  const [kind, ...rest] = String(id).split(":");
  const arg = rest.join(":");
  const peer = peers.find((p) => p.fingerprint === arg);
  switch (kind) {
    case "send": if (peer) pickAndSend(peer); break;
    case "to": if (peer && dropped) sendFiles(peer, dropped); dropped = null; break;
    case "cast": if (casting && casting.addr === arg) stopCast(); else castTo(arg); break;
    case "android": mirrorAndroid(arg); break;
    case "android-ip": if (mode === "wait") askAddress(true); else note("Stop mirroring first", { bad: true }); break;
    case "zoom": setZoom(Number(arg)); break;
    case "received": openReceived(); break;
    case "stop": stopMirroring(); break;
    case "settings": call("open_settings").catch(failed("Couldn't open settings")); if (!TAURI) location.href = "settings.html"; break;
    case "demo": demoMode(arg); break;
  }
}
$("moreBtn").addEventListener("click", async () => {
  const r = $("moreBtn").getBoundingClientRect();
  popup(await menuItems(), { x: r.left, y: r.bottom });
});

/* ---------- keys ---------- */
window.addEventListener("keydown", (e) => {
  if (/^(INPUT|SELECT|TEXTAREA)$/.test((e.target || {}).tagName || "")) {
    if (e.key === "Escape") askAddress(false);
    return;
  }
  if (e.key === "Escape") { openView(""); return setFull(false); }
  if (e.key === "F11") { e.preventDefault(); return setFull(!full); }
  if (mode === "music" && e.key === " " && (e.target || {}).tagName !== "BUTTON") { e.preventDefault(); return transport("playpause"); }
  if (mode !== "mirror") return;
  if (e.key === "+" || e.key === "=") stepZoom(1);
  else if (e.key === "-") stepZoom(-1);
  else if (e.key === "0") setZoom(100);
});

/* ---------- live events from the Rust side ---------- */
async function connect() {
  await Promise.all([
    on("menu://pick", picked),
    on("settings://changed", (s) => {
      settings = { ...settings, ...(s || {}) };
      applyPin(); showKeys(); showEngine(engine.state, engine.detail);
    }),
    on("airplay://status", (p) => {
      if (!p || !p.state) return;
      if (p.state === "stopped" || p.state === "error") {
        /* the receiver going away ends whatever it was showing */
        if (!android) endMirror();
        if (!airplay2) { playing = false; settle(); }
      }
      showEngine(p.state, p.detail);
    }),
    on("mirror://started", startMirror),
    on("mirror://size", (p) => { if (p && !android) setPicture(p.width, p.height); }),
    on("mirror://ended", endMirror),
    on("mirror://detected", reportRect),
    on("nowplaying://session", (p) => {
      playing = !!(p && p.active);
      if (!playing) { dacpAvailable = false; setCover(null); sessionOver(); }
      showKeys();
      settle();
    }),
    on("nowplaying://meta", setMeta),
    on("nowplaying://art", (p) => setCover(p && p.dataUrl)),
    on("nowplaying://progress", (p) => setProgress(Number(p.position) || 0, Number(p.duration) || 0)),
    on("nowplaying://paused", (p) => setPlaying(!(p && p.paused))),
    on("airplay2://session", (p) => { airplay2 = !!(p && p.active); showKeys(); }),
    on("airplay2://remote", (p) => { remote = p || { available: false, commands: null }; showKeys(); }),
    on("airplay2://flushed", songFlushed),
    on("airplay2://upnext", (p) => setUpNext(p || [])),
    on("airplay2://status", (p) => { if (p && p.state === "error") note("Music receiver: " + (p.detail || "failed to start"), { bad: true }); }),
    on("dacp://state", (p) => { dacpAvailable = !!(p && p.available); showKeys(); }),
    on("audio://volume-changed", (p) => { if (p && typeof p.volume === "number") showVolume(p.volume); }),
    on("dlna://volume", (p) => { if (p) sendVolume(p.volume); }),
    on("audio://device-switched", (p) => { if (p && p.device && mode !== "wait") note("Sound: " + p.device.name); }),
    on("aircast://status", (p) => { if (p && p.state === "disconnected" && casting) { note(`${casting.name} disconnected`, { bad: true }); stopCast(); } }),
    on("localsend://peers", (p) => { peers = p || []; }),
    on("localsend://received", (p) => {
      p = p || {};
      note("Received " + (p.name || basename(p.path || "a file")), { action: "Show", run: () => openReceived(p.path), keep: true });
    }),
    on("dial://launch", (p) => { if (p && p.videoId) note(`Your phone sent a YouTube video: https://youtu.be/${p.videoId}`, { keep: true }); }),
    on("dlna://media", (p) => { if (p && p.state === "playing" && p.title) note("Your phone sent " + p.title); }),
    on("tauri://drag-enter", () => document.body.classList.add("drop")),
    on("tauri://drag-leave", () => document.body.classList.remove("drop")),
    on("tauri://drag-drop", (p) => {
      document.body.classList.remove("drop");
      const k = window.devicePixelRatio || 1;
      const at = (p && p.position) || { x: 0, y: STRIP * k };
      dropFiles((p && p.paths) || [], { x: at.x / k, y: at.y / k });
    })
  ]);

  /* events from before the listeners existed are gone, so ask for the present */
  await loadSettings();
  applyPin();
  showKeys();
  const ask = (cmd) => call(cmd).catch(() => null);
  const [state, live, np, dacp, found, vol, phone, songs] = await Promise.all(
    ["receiver_state", "mirror_active", "nowplaying_state", "dacp_state", "list_localsend_peers", "audio_get_volume", "airplay2_remote_state", "airplay2_up_next"].map(ask));
  if (phone && phone.available) { remote = phone; airplay2 = true; }
  setUpNext(songs || []);
  showEngine((state && state.state) || "starting", state && state.detail);
  if (typeof vol === "number") showVolume(vol);
  peers = found || peers;
  dacpAvailable = !!(dacp && dacp.available);
  if (np && np.active) {
    playing = true;
    setMeta(np.meta);
    setCover(np.artDataUrl);
    if (np.progress) setProgress(Number(np.progress.position) || 0, Number(np.progress.duration) || 0, Number(np.progress.ageMs) || 0);
  }
  showKeys();
  if (live) startMirror(null); else settle();
}

/* made up, for the demo */
let demoLyrics = { lines: timedLines(`[00:00.00]
[00:18.00] The harbour lights go out by two
[00:26.00] I count the steps from pier to pier
[00:34.00] And every wave that carries you
[00:42.00] Is one more wave that leaves me here
[00:52.00]
[01:04.00] Last ferry home, don't blow the horn
[01:13.00] She said she'd run the final mile
[01:22.00] Hold the rope until the morn
[01:31.00] Or hold it just a little while
[01:41.00] The city hums a sleepy tune
[01:50.00] The engine knows it word for word
[02:00.00] We left beneath a paper moon
[02:09.00] The kindest lie I ever heard`), plain: "", instrumental: false };

/* ---------- browser demo: the "..." menu can switch between the three states ---------- */
function demoPopup(items) {
  const menu = $("demoMenu");
  const add = (e, inner) => {
    if (!e.id && !e.items) return menu.append(document.createElement("hr"));
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = (e.checked ? "✓ " : "") + e.label;
    b.className = inner ? "in" : "";
    b.disabled = !!(e.disabled || e.items);
    b.addEventListener("click", () => { menu.hidden = true; picked(e.id); });
    menu.append(b);
    (e.items || []).forEach((i) => add(i, true));
  };
  menu.textContent = "";
  items.concat({}, ...["wait", "mirror", "music"].map((m) => ({ id: "demo:" + m, label: "Demo: " + m }))).forEach((e) => add(e));
  menu.hidden = false;
}
function demoMode(m) {
  mirroring = m === "mirror";
  playing = m === "music";
  dacpAvailable = playing;
  remote = { available: playing, commands: null };
  setMeta({ title: "Last ferry home", artist: "Karanfil", rev: 1 });
  setProgress(84, 221);
  setUpNext(!playing ? [] : [
    ["Paper lanterns", "Nil Arda"], ["Slow train north", "The Harbour Lights"], ["Kırık pusula", "Deniz Kaya"],
    ["Seven windows", "Mara Vell"], ["After the rain", "Karanfil"], ["Glass houses", "Otto Lind"],
    ["Yarın yine", "Selin Tuna"], ["Low tide", "The Harbour Lights"], ["Night bus", "Mara Vell"]
  ].map(([title, artist]) => ({ title, artist, cover: null })));
  showKeys();
  settle();
}

if (TAURI) {
  showEngine("starting");
  connect();
} else {
  showEngine("ready");
  peers = [{ alias: "Studio laptop", fingerprint: "demo", ip: "", port: 0 }];
  if (location.hash) demoMode(location.hash.slice(1));
  document.addEventListener("click", (e) => { if (!$("demoMenu").contains(e.target) && !$("moreBtn").contains(e.target)) $("demoMenu").hidden = true; });
}
