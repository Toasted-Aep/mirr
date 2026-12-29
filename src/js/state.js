/**
 * State Module (Feature 24 - state.js)
 * Manages runtime settings, engine state, DACP session state, volume, and mirroring status.
 */
export function createStateModule(localStorage) {
  let runtimeSettings = {
    broadcastName: 'Mirr',
    fps: 60,
    vsync: true,
    alwaysOnTopMirror: false,
    autoTheater: false,
    audioOutputDevice: 'default',
    autoSwitchAudioOutput: true,
    preferDolbyAtmos: true,
    showTransportControls: false,
    receiverMode: 'dual',
    iphoneVolumeStep: 5,
    bgTheme: 'horizon'
  };
  let engineState = 'stopped';
  let engineDetail = '';
  let dacpAvailable = false;
  let currentVol = 70;
  let lastNonZeroVol = 70;
  let mirroring = false;

  return {
    getSettings: () => ({ ...runtimeSettings }),
    updateSettings: (newProps) => {
      runtimeSettings = { ...runtimeSettings, ...newProps };
      try {
        if (localStorage && typeof localStorage.setItem === 'function') {
          localStorage.setItem('mirr_settings', JSON.stringify(runtimeSettings));
        }
      } catch (err) {
        if (err.name !== 'QuotaExceededError') throw err;
      }
    },
    clampVolumeStep: (step) => {
      const n = Number(step);
      if (isNaN(n) || n === 0) return 5;
      return Math.min(50, Math.max(1, Math.round(n)));
    },
    sanitizeBroadcastName: (name) => {
      const trimmed = String(name || '').trim();
      return trimmed.length > 0 ? trimmed : 'Mirr';
    },
    getEngineState: () => ({ state: engineState, detail: engineDetail }),
    setEngineState: (st, detail = '') => {
      engineState = st;
      engineDetail = detail;
    },
    isDacpAvailable: () => dacpAvailable,
    setDacpAvailable: (val) => { dacpAvailable = !!val; },
    getVolume: () => currentVol,
    setVolume: (val) => {
      const n = Math.max(0, Math.min(100, Math.round(Number(val) || 0)));
      currentVol = n;
      if (n > 0) lastNonZeroVol = n;
      return n;
    },
    getLastNonZeroVol: () => lastNonZeroVol,
    isMirroring: () => mirroring,
    setMirroring: (val) => { mirroring = !!val; }
  };
}

if (typeof module !== 'undefined' && module.exports) {
  module.exports = { createStateModule };
}
if (typeof window !== 'undefined') {
  window.Mirr = window.Mirr || {};
  window.Mirr.createStateModule = createStateModule;
}
