/**
 * Scrcpy UI Controls Subsystem (Feature 23 - scrcpy.js)
 * Manages connected Android ADB device enumeration, sidecar process start/stop, and mirroring UI visibility.
 */
export function createScrcpyModule(doc, ipc, ui) {
  let activeMirrorTarget = null;

  return {
    refreshDevices: async () => {
      const container = doc.getElementById('scrcpyDevicesList');
      if (!container) return [];
      const devices = (await ipc.invokeSafe('scrcpy_list_devices')) || [];
      container.innerHTML = '';

      if (devices.length === 0) {
        container.innerHTML = '<div class="empty-msg">No Android devices found</div>';
        return [];
      }

      devices.forEach(dev => {
        const item = doc.createElement('div');
        item.className = 'device-item tile';
        item.dataset.serial = dev.serial;
        const connType = dev.conn_type || (dev.is_wireless ? 'wireless' : 'usb');
        item.innerHTML = `<span class="dev-model">${dev.model || dev.serial}</span><span class="dev-type">${connType}</span>`;
        container.appendChild(item);
      });
      return devices;
    },
    startMirror: async (targetSerial) => {
      if (!targetSerial) {
        if (ui) ui.toast('Please select an Android device', true);
        return false;
      }
      activeMirrorTarget = targetSerial;
      try {
        await ipc.invokeSafe('scrcpy_start', { target: targetSerial });
        const stopBtn = doc.getElementById('scrcpyStopBtn');
        if (stopBtn) stopBtn.hidden = false;
        return true;
      } catch (err) {
        activeMirrorTarget = null;
        if (ui) ui.toast(String(err), true);
        throw err;
      }
    },
    stopMirror: async () => {
      await ipc.invokeSafe('scrcpy_stop');
      activeMirrorTarget = null;
      const stopBtn = doc.getElementById('scrcpyStopBtn');
      if (stopBtn) stopBtn.hidden = true;
      return true;
    },
    getActiveTarget: () => activeMirrorTarget
  };
}

if (typeof module !== 'undefined' && module.exports) {
  module.exports = { createScrcpyModule };
}
if (typeof window !== 'undefined') {
  window.Mirr = window.Mirr || {};
  window.Mirr.createScrcpyModule = createScrcpyModule;
}
