/**
 * Settings Persistence Subsystem (Feature 4 - settings.js)
 * Serializes settings, handles concurrency queuing, and delegates receiver restarts to backend update_settings.
 */
export function createSettingsModule(state, ipc, ui) {
  let isPersisting = false;
  const pendingQueue = [];

  const executePersist = async (restartReceiver = false) => {
    const settings = state.getSettings();
    const clampedStep = state.clampVolumeStep(settings.iphoneVolumeStep);
    settings.iphoneVolumeStep = clampedStep;
    settings.broadcastName = state.sanitizeBroadcastName(settings.broadcastName);
    state.updateSettings(settings);

    // If engine is stopped, restartReceiver must be false
    const currentEngineState = state.getEngineState().state;
    const effectiveRestart = currentEngineState === 'stopped' ? false : !!restartReceiver;

    try {
      // Feature 4 Contract: Delegate restart strictly to backend update_settings
      await ipc.invokeSafe('update_settings', {
        config: {
          broadcastName: settings.broadcastName,
          fps: settings.fps,
          vsync: settings.vsync,
          receiverMode: settings.receiverMode,
          iphoneVolumeStep: clampedStep,
          bgTheme: settings.bgTheme
        },
        restartReceiver: effectiveRestart
      });

      if (ui) ui.toast(effectiveRestart ? `Receiver restarted (${settings.fps} fps)` : 'Settings saved');
      return true;
    } catch (err) {
      if (ui) ui.toast(String(err), true);
      return false;
    }
  };

  const processQueue = async () => {
    if (isPersisting || pendingQueue.length === 0) return;
    isPersisting = true;
    const { restartReceiver, resolve, reject } = pendingQueue.shift();
    try {
      const res = await executePersist(restartReceiver);
      resolve(res);
    } catch (err) {
      reject(err);
    } finally {
      isPersisting = false;
      if (pendingQueue.length > 0) {
        processQueue();
      }
    }
  };

  return {
    persistSettings: (restartReceiver = false) => {
      return new Promise((resolve, reject) => {
        pendingQueue.push({ restartReceiver, resolve, reject });
        processQueue();
      });
    }
  };
}

if (typeof module !== 'undefined' && module.exports) {
  module.exports = { createSettingsModule };
}
if (typeof window !== 'undefined') {
  window.Mirr = window.Mirr || {};
  window.Mirr.createSettingsModule = createSettingsModule;
}
