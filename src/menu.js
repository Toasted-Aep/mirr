/* The "..." menu. It has a window of its own (shell.rs), because the phone's
   picture is another program's window that covers whatever the main page draws,
   and because the main window can be smaller than the menu.
   Glass on a page can't see the desktop, so Windows hands over a picture of what
   lies behind the menu, taken as it opens. It stays in memory and goes with it. */
"use strict";

const PAD = 6;                          // inside the glass, as in styles.css
const AIR = 4;                          // between a menu and its submenu
const RIM = 40;                         // room around them for the shadow
let turn = 0;                           // counts what was opened, so that an older one stops
let shown = null;                       // { main, subs, open }: the panes on screen
let hovering = null;

/** Where everything goes, in a work area of `want.width` x `want.height`: the
    menu under the button or above it, a submenu to its right or left, all of it
    on the screen. `room` is the part of the screen the window has to cover. */
function arrange(want, main, subs) {
  const keep = (v, size, all) => Math.max(AIR, Math.min(v, all - size - AIR));
  const m = { x: keep(want.x, main.w, want.width), y: keep(want.y, main.h, want.height), w: main.w, h: main.h };
  const s = subs.map((sub) => {
    const right = m.x + m.w + AIR;
    const x = right + sub.w + AIR <= want.width ? right : m.x - AIR - sub.w;
    return { x: keep(x, sub.w, want.width), y: keep(m.y + sub.top - PAD, sub.h, want.height), w: sub.w, h: sub.h };
  });
  const all = [m, ...s];
  const [x, y] = ["x", "y"].map((k) => Math.floor(Math.min(...all.map((r) => r[k])) - RIM));
  const room = {
    x, y, w: Math.ceil(Math.max(...all.map((r) => r.x + r.w)) + RIM - x), h: Math.ceil(Math.max(...all.map((r) => r.y + r.h)) + RIM - y)
  };
  return { main: m, subs: s, room };
}

function drawPane(items, label) {
  const el = document.createElement("div");
  el.className = "pane";
  el.innerHTML = '<div class="behind"></div><div class="pop lg"><div class="rows" role="menu" tabindex="-1"></div></div>';
  const list = el.querySelector(".rows");
  list.setAttribute("aria-label", label);
  const ticks = items.some((i) => i.checked != null);
  const rows = [];
  items.forEach((item) => {
    if (!item.id && !item.items) return list.append(document.createElement("hr"));
    const b = document.createElement("button");
    const icon = (id) => b.insertAdjacentHTML("beforeend", `<svg aria-hidden="true">${id ? `<use href="#${id}"/>` : ""}</svg>`);
    b.type = "button";
    b.tabIndex = -1;
    b.setAttribute("role", item.checked != null ? "menuitemcheckbox" : "menuitem");
    if (item.checked != null) b.setAttribute("aria-checked", String(!!item.checked));
    if (item.disabled) b.setAttribute("aria-disabled", "true");
    if (ticks) icon(item.checked ? "i-tick" : "");
    const text = document.createElement("span");
    text.textContent = text.title = item.label;
    b.append(text);
    if (item.items) {
      b.setAttribute("aria-haspopup", "menu");
      b.setAttribute("aria-expanded", "false");
      icon("i-more");
    }
    list.append(b);
    rows.push({ el: b, item, sub: null });
  });
  return { el, list, rows };
}

async function open() {
  const want = await call("menu_request").catch(() => null);
  if (!want) return;
  const mine = ++turn;
  const main = drawPane(want.items, "More");
  const subs = main.rows.filter((r) => r.item.items).map((r) => (r.sub = { ...drawPane(r.item.items, r.item.label), row: r }));
  const panes = [main, ...subs];
  clearTimeout(hovering);
  $("stage").replaceChildren(...panes.map((p) => p.el));
  document.documentElement.style.setProperty("--tallest", want.height - 2 * AIR + "px");
  const size = (p) => { const r = p.el.getBoundingClientRect(); return { w: Math.ceil(r.width), h: Math.ceil(r.height) }; };
  const at = arrange(want, size(main), subs.map((s) => ({ ...size(s), top: s.row.el.offsetTop + PAD })));
  const picture = await call("place_menu", at.room).catch(() => null);
  if (mine !== turn) return;
  const tone = await lay(panes, [at.main, ...at.subs], at.room, picture);
  if (mine !== turn) return;
  panes.forEach((p) => { const glass = p.el.querySelector(".lg"); glass.dataset.tone = glass.dataset.lgTone = tone; });
  if (window.LiquidGlass) window.LiquidGlass.init($("stage"));
  shown = { main, subs, open: null };
  reveal(main, at.main.y < want.y - 1 ? "0 100%" : "0 0", "translateY(-8px) scale(.96)");
  await call("show_menu").catch(() => {});
  if (mine === turn) main.list.focus();
}
/** Put the panes in place, each over its own piece of the picture, and say
    whether the glass has to be light or dark there. */
async function lay(panes, places, room, bytes) {
  panes.forEach((p, i) => Object.assign(p.el.style, {
    left: places[i].x - room.x + "px", top: places[i].y - room.y + "px", width: places[i].w + "px", height: places[i].h + "px"
  }));
  if (!bytes || !bytes.byteLength) return "dark";
  const blob = new Blob([bytes], { type: "image/bmp" });
  const url = URL.createObjectURL(blob);
  let left = panes.length;
  panes.forEach((p, i) => {
    const img = new Image();
    img.alt = "";
    img.decoding = "sync";              // there from the first frame on
    img.onload = img.onerror = () => { if (!--left) URL.revokeObjectURL(url); };
    img.src = url;
    Object.assign(img.style, { left: room.x - places[i].x + "px", top: room.y - places[i].y + "px", width: room.w + "px", height: room.h + "px" });
    p.el.firstElementChild.append(img);
  });
  try {
    const all = await createImageBitmap(blob);
    const k = all.width / room.w;
    const m = places[0];
    const pen = Object.assign(document.createElement("canvas"), { width: 64, height: 64 }).getContext("2d", { willReadFrequently: true });
    pen.drawImage(all, (m.x - room.x) * k, (m.y - room.y) * k, m.w * k, m.h * k, 0, 0, 64, 64);
    all.close();
    return toneOf(pen.getImageData(0, 0, 64, 64).data);
  } catch (_) { return "dark"; }
}
function reveal(pane, from, away) {
  pane.el.classList.add("on");
  pane.el.style.transformOrigin = from;
  animate(pane.el, [{ opacity: 0, transform: away }, {}], 320);
}

/* ---------- submenus ---------- */
function openSub(row, focus) {
  if (!shown) return;
  clearTimeout(hovering);
  const sub = row && row.sub;
  if (shown.open !== sub) {
    if (shown.open) {
      const old = shown.open;
      old.row.el.setAttribute("aria-expanded", "false");
      old.el.classList.remove("on");
    }
    shown.open = sub || null;
    if (sub) {
      row.el.setAttribute("aria-expanded", "true");
      const left = sub.el.offsetLeft < shown.main.el.offsetLeft;
      reveal(sub, `${left ? 100 : 0}% ${row.el.offsetTop + shown.main.el.offsetTop - sub.el.offsetTop}px`, `translateX(${left ? 8 : -8}px) scale(.97)`);
    }
  }
  if (sub && focus) sub.rows[0].el.focus();
}

/* ---------- choosing and closing ---------- */
const paneOf = (el) => shown && [shown.main, ...shown.subs].find((p) => p.el.contains(el));
const rowOf = (el) => { const p = paneOf(el); return p && p.rows.find((r) => r.el.contains(el)); };
function choose(row, byKey) {
  if (!row || row.item.disabled) return;
  if (row.sub) return openSub(row, byKey);
  call("menu_pick", { id: row.item.id }).catch(() => {});
  shut();
}
/** Fade, and only then hide the window: a hidden window would show its last
    picture for a moment the next time. */
async function shut() {
  if (!shown) return;
  shown = null;
  clearTimeout(hovering);
  const mine = ++turn;
  const fade = animate($("stage"), [{}, { opacity: 0 }], 130, { fill: "forwards" });
  if (fade) await Promise.race([fade.finished, new Promise((r) => setTimeout(r, 200))]);
  if (mine === turn) {
    $("stage").replaceChildren();
    await Promise.race([new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))), new Promise((r) => setTimeout(r, 100))]);
  }
  if (fade) fade.cancel();
  if (mine === turn) call("hide_menu").catch(() => {});
}

$("stage").addEventListener("click", (e) => choose(rowOf(e.target), !e.detail));
$("stage").addEventListener("pointermove", (e) => {
  const row = rowOf(e.target);
  if (!row || row.el === document.activeElement) return;
  row.el.focus({ preventScroll: true });
  clearTimeout(hovering);
  /* the way into a submenu may lead over the next row, so it stays a moment */
  if (paneOf(row.el) === shown.main) hovering = setTimeout(() => openSub(row), shown.open ? 260 : 120);
});
document.addEventListener("pointerdown", (e) => { if (!paneOf(e.target)) shut(); });
document.addEventListener("contextmenu", (e) => e.preventDefault());

let typed = "", typedAt = 0;
document.addEventListener("keydown", (e) => {
  if (!shown) return;
  if (e.key === "Alt" || (e.altKey && e.key === "F4")) return; // coming to the front sends an Alt of its own
  e.preventDefault();
  if (e.key === "Escape" || e.key === "Tab" || e.key === "F10") return shut();
  const pane = paneOf(document.activeElement) || shown.main;
  const { rows } = pane;
  const at = rows.findIndex((r) => r.el === document.activeElement);
  const go = (i) => { rows[(i + rows.length) % rows.length].el.focus(); if (pane === shown.main) openSub(null); };
  switch (e.key) {
    case "ArrowDown": return go(at + 1);
    case "ArrowUp": return go(at < 0 ? -1 : at - 1);
    case "Home": return go(0);
    case "End": return go(-1);
    case "ArrowRight": if (at >= 0 && rows[at].sub) openSub(rows[at], true); return;
    case "ArrowLeft": if (pane !== shown.main) { pane.row.el.focus(); openSub(null); } return;
    case "Enter": case " ": return choose(rows[at], true);
  }
  if (e.key.length !== 1 || e.ctrlKey) return;
  /* a letter goes to the next line that starts with what was typed */
  typed = Date.now() - typedAt < 700 ? typed + e.key.toLowerCase() : e.key.toLowerCase();
  typedAt = Date.now();
  const from = typed.length > 1 ? at : at + 1;
  for (let i = 0; i < rows.length; i++) {
    const n = (from + i + rows.length) % rows.length;
    if (rows[n].item.label.toLowerCase().startsWith(typed)) return go(n);
  }
});

on("menu://open", open);
on("menu://closed", shut);
open();                                 // asked for while this page was still loading
