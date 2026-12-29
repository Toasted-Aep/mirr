/**
 * Master Volume Deduplication Subsystem (Feature 8 - audio.js)
 * Manages master volume clamping, 40ms debounce coalescing, and mutual exclusivity between DACP and WASAPI IPC.
 */
export function createAudioModule(state, ipc, ui) {
  let volDebounceTimer = null;
  let pendingDebounceResolve = null;

  const audioModule = {
    sendVolume: (pct, options = { debounceMs: 40 }) => {
      const cleanVol = state.setVolume(pct);
      if (ui && typeof ui.updateVolUi === 'function') {
        ui.updateVolUi(cleanVol);
      }

      if (volDebounceTimer) {
        clearTimeout(volDebounceTimer);
        volDebounceTimer = null;
      }
      if (pendingDebounceResolve) {
        const oldResolve = pendingDebounceResolve;
        pendingDebounceResolve = null;
        oldResolve(cleanVol);
      }

      const debounceDelay = options && typeof options.debounceMs === 'number' ? options.debounceMs : 40;

      return new Promise((resolve) => {
        pendingDebounceResolve = resolve;
        volDebounceTimer = setTimeout(async () => {
          pendingDebounceResolve = null;
          volDebounceTimer = null;
          try {
            // Feature 8 Contract: Deduplicate volume IPC dispatch based on DACP session
            if (state.isDacpAvailable()) {
              await ipc.invokeSafe('dacp_set_volume', { pct: cleanVol });
            } else {
              await ipc.invokeSafe('audio_set_volume', { pct: cleanVol });
            }
          } catch (e) {
            // Rejections caught silently without freezing slider
          }
          resolve(cleanVol);
        }, debounceDelay);
      });
    },
    toggleMute: () => {
      const cur = state.getVolume();
      if (cur > 0) {
        return audioModule.sendVolume(0, { debounceMs: 0 });
      } else {
        const restore = state.getLastNonZeroVol() || 70;
        return audioModule.sendVolume(restore, { debounceMs: 0 });
      }
    }
  };

  return audioModule;
}

if (typeof module !== 'undefined' && module.exports) {
  module.exports = { createAudioModule };
}
if (typeof window !== 'undefined') {
  window.Mirr = window.Mirr || {};
  window.Mirr.createAudioModule = createAudioModule;
}
