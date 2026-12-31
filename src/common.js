/* Shared by the main window and the settings window. No build step, no imports.
   Under Tauri it talks to the Rust side; in a plain browser every call falls
   back to demo data so the interface can still be looked at. */
"use strict";

const TAURI = !!(window.__TAURI__ && window.__TAURI__.core);
const $ = (id) => document.getElementById(id);

const DEMO_SETTINGS = {
  broadcastName: "Mirr", fps: 60, vsync: false, alwaysOnTopMirror: false, autoTheater: false,
  audioOutputDevice: "default", autoSwitchAudioOutput: true, preferDolbyAtmos: true,
  showTransportControls: true, receiverMode: "dual", iphoneVolumeStep: 5, bgTheme: "horizon", closeAction: "tray"
};

/** Call the Rust side. In the browser it resolves to nothing. */
function call(cmd, args) {
  return TAURI ? window.__TAURI__.core.invoke(cmd, args) : Promise.resolve(null);
}

const unlisteners = new Set();
async function on(event, fn) {
  if (!TAURI) return;
  unlisteners.add(await window.__TAURI__.event.listen(event, (e) => fn(e.payload === undefined ? null : e.payload)));
}
window.addEventListener("beforeunload", () => {
  unlisteners.forEach((un) => { try { un(); } catch (_) {} });
  unlisteners.clear();
});

/* ---------- motion ----------
   Every movement runs on one of these bezier curves; styles.css has the same
   ones. Movement never holds anything up: a click works from the first frame,
   and with Windows' animation effects off nothing moves at all. */
const EASE = "cubic-bezier(.16, 1, .3, 1)";      // quick to start, soft to stop
const EASE_POP = "cubic-bezier(.34, 1.5, .64, 1)"; // a touch past the mark: icons
const calm = () => typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
/** Play keyframes on an element, over whatever it is doing already. */
function animate(el, frames, ms, { ease = EASE, delay = 0, ...more } = {}) {
  if (!el || !el.animate || calm()) return null;
  return el.animate(frames, { duration: ms, easing: ease, delay, fill: "backwards", ...more });
}
/** Leave a copy of an element behind, lying exactly over it, to fade away
    while the real one has already moved on. */
function leaveGhost(el, frames, ms, ease = EASE) {
  if (!el || !el.animate || calm() || document.hidden) return null;
  const box = el.offsetParent, r = el.getBoundingClientRect();
  if (!box || !r.width || !r.height) return null;
  const from = box.getBoundingClientRect();
  const ghost = el.cloneNode(true);
  [ghost, ...ghost.querySelectorAll("[id]")].forEach((n) => n.removeAttribute("id"));
  ghost.className += " ghost";
  ghost.inert = true;
  ghost.setAttribute("aria-hidden", "true");
  Object.assign(ghost.style, {
    left: r.left - from.left - box.clientLeft + box.scrollLeft + "px",
    top: r.top - from.top - box.clientTop + box.scrollTop + "px",
    width: r.width + "px", height: r.height + "px"
  });
  el.after(ghost);
  ghost.scrollTop = el.scrollTop;
  ghost.animate(frames, { duration: ms, easing: ease, fill: "forwards" });
  setTimeout(() => ghost.remove(), ms);
  return ghost;
}

let settings = { ...DEMO_SETTINGS };

async function loadSettings() {
  const saved = await call("get_settings").catch(() => null);
  if (saved) settings = { ...settings, ...saved };
  return settings;
}

/** Save a few fields. `restart` reconnects the receiver, which ends a session,
    so only pass it for settings the receiver reads at start. */
async function saveSettings(patch, restart = false) {
  const config = { ...settings, ...patch };
  const saved = await call("update_settings", { config, restartReceiver: !!restart });
  settings = { ...config, ...(saved || {}) };
  if (TAURI && window.__TAURI__.event.emit) window.__TAURI__.event.emit("settings://changed", settings);
  return settings;
}

/** Black or white text, whichever reads better on the accent colour. */
function textOn(hex) {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const c = parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.3 ? "#000" : "#fff";
}

/** "light" or "dark", from the average brightness of a picture's pixels (RGBA). */
function toneOf(px) {
  let sum = 0;
  for (let i = 0; i < px.length; i += 4) sum += 0.2126 * px[i] + 0.7152 * px[i + 1] + 0.0722 * px[i + 2];
  return sum / (px.length / 4) > 140 ? "light" : "dark";
}
async function applyAccent() {
  const hex = await call("accent_color").catch(() => null);
  if (!/^#[0-9a-f]{6}$/i.test(hex || "")) return;
  document.documentElement.style.setProperty("--accent", hex);
  document.documentElement.style.setProperty("--on-accent", textOn(hex));
}
applyAccent();
window.addEventListener("focus", applyAccent);
