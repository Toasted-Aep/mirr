/* The settings window. Every control saves as soon as it changes. */
"use strict";

const SWITCHES = ["alwaysOnTopMirror", "autoTheater", "showTransportControls", "autoSwitchAudioOutput"];
/* what the receiver only reads when it starts */
const NEEDS_RESTART = new Set(["broadcastName", "fps", "audioOutputDevice", "receiverMode"]);

const PICTURE = {
  low: { fps: 60, vsync: false },
  saver: { fps: 30, vsync: false }
};
const pictureOf = (s) => (s.fps === 30 ? "saver" : "low");

function tell(text, bad = false) {
  $("foot").textContent = text;
  animate($("foot"), [{ opacity: 0, transform: "translateY(6px)" }, {}], 320);
  $("foot").classList.toggle("bad", bad);
}

async function change(patch) {
  const restart = Object.keys(patch).some((k) => NEEDS_RESTART.has(k));
  try {
    /* a receiver the user stopped or that failed is not brought back by a setting */
    const state = restart ? await call("receiver_state").catch(() => null) : null;
    await saveSettings(patch, restart && !(state && state.state === "stopped"));
    tell("Saved");
  } catch (e) {
    tell(`Couldn't save that: ${e}`, true);
  }
  show();
}

function show() {
  const s = settings;
  if (document.activeElement !== $("broadcastName")) $("broadcastName").value = s.broadcastName;
  $("picture").value = pictureOf(s);
  SWITCHES.forEach((id) => { $(id).checked = !!s[id]; });
  $("closeAction").value = s.closeAction;
  $("receiverMode").value = s.receiverMode;
  const out = $("audioOutputDevice");
  /* a device that is unplugged now is still the user's choice: keep it listed */
  if (![...out.options].some((o) => o.value === s.audioOutputDevice)) {
    out.add(new Option("A device that isn't connected", s.audioOutputDevice));
  }
  out.value = s.audioOutputDevice;
}

async function listOutputs() {
  const devices = (await call("list_audio_devices").catch(() => null)) || [];
  const out = $("audioOutputDevice");
  out.length = 1;
  devices.forEach((d) => out.add(new Option(d.name, d.id)));
  show();
}

SWITCHES.forEach((id) => $(id).addEventListener("change", () => change({ [id]: $(id).checked })));
$("picture").addEventListener("change", () => change({ ...PICTURE[$("picture").value] }));
["audioOutputDevice", "closeAction", "receiverMode"].forEach((id) =>
  $(id).addEventListener("change", () => change({ [id]: $(id).value })));
$("broadcastName").addEventListener("change", () => {
  const name = $("broadcastName").value.trim();
  if (!name) { tell("Mirr needs a name so your phone can find it", true); $("broadcastName").value = settings.broadcastName; return; }
  if (name !== settings.broadcastName) change({ broadcastName: name });
});
$("form").addEventListener("submit", (e) => { e.preventDefault(); $("broadcastName").blur(); });

/* The glass has its new size at once, because its bending is worked out for one
   size; its painted layers and what lies below glide there. */
$("moreHead").addEventListener("click", (e) => {
  e.preventDefault();
  const box = (id) => $(id).getBoundingClientRect();
  const [plate, foot] = [box("more"), box("footPlate")];
  $("moreRows").open = !$("moreRows").open;
  const by = box("more").height - plate.height;
  ["::before", "::after"].forEach((layer) => animate($("more"), [{ bottom: by + "px" }, { bottom: "0px" }], 520, { pseudoElement: layer }));
  animate($("footPlate"), [{ transform: `translateY(${foot.top - box("footPlate").top}px)` }, {}], 520);
  if (by > 0) $("footPlate").scrollIntoView({ block: "end", behavior: calm() ? "auto" : "smooth" });
  if (by > 0) $("moreRows").querySelectorAll(".row").forEach((row, i) => animate(row, [{ opacity: 0, transform: "translateY(-14px)" }, {}], 420, { delay: 40 + i * 32 }));
});

$("copyAddress").addEventListener("click", () => {
  navigator.clipboard.writeText($("address").textContent).then(() => tell("Copied"), () => tell("Couldn't copy that", true));
});
$("restart").addEventListener("click", async () => {
  try {
    await saveSettings({}, true);
    tell("Restarted");
  } catch (e) {
    tell(`Couldn't restart: ${e}`, true);
  }
});

on("settings://changed", (s) => { if (s) { settings = { ...settings, ...s }; show(); } });
["audio://devices-changed", "audio://default-changed"].forEach((e) => on(e, listOutputs));
loadSettings().then(() => { show(); listOutputs(); });
call("network_diagnostics").then((d) => { $("address").textContent = (d && d.lanIp) || "No network"; }, () => { $("address").textContent = "No network"; });
/* Esc closes an open list first, and only then the window */
let listOpen = false;
document.addEventListener("keydown", () => { try { listOpen = !!document.querySelector("select:open"); } catch (_) { listOpen = false; } }, true);
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && TAURI && !listOpen) window.__TAURI__.window.getCurrentWindow().close();
});
