/* The settings window. Every control saves as soon as it changes. */
"use strict";

const SWITCHES = ["alwaysOnTopMirror", "autoTheater", "showTransportControls", "autoSwitchAudioOutput", "preferDolbyAtmos"];
/* what the receiver only reads when it starts */
const NEEDS_RESTART = new Set(["broadcastName", "fps", "audioOutputDevice", "receiverMode", "preferDolbyAtmos"]);

const PICTURE = {
  low: { fps: 60, vsync: false },
  smooth: { fps: 60, vsync: true },
  saver: { fps: 30, vsync: false }
};
function pictureOf(s) {
  if (s.fps === 30) return "saver";
  return s.vsync ? "smooth" : "low";
}

function tell(text, bad = false) {
  $("foot").textContent = text;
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
  $("iphoneVolumeStep").value = String(s.iphoneVolumeStep);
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
$("iphoneVolumeStep").addEventListener("change", () => {
  const n = Math.round(Number($("iphoneVolumeStep").value)) || 5;
  change({ iphoneVolumeStep: Math.min(50, Math.max(1, n)) });
});
$("broadcastName").addEventListener("change", () => {
  const name = $("broadcastName").value.trim();
  if (!name) { tell("Mirr needs a name so your phone can find it", true); $("broadcastName").value = settings.broadcastName; return; }
  if (name !== settings.broadcastName) change({ broadcastName: name });
});
$("form").addEventListener("submit", (e) => { e.preventDefault(); $("broadcastName").blur(); });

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
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && TAURI) window.__TAURI__.window.getCurrentWindow().close();
});
