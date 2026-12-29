/**
 * Defensive Dialog File Picking Subsystem (Feature 21 - localsend.js)
 * Wraps file selection dialog with reentrancy protection, existence verification, path normalization, and error toasts.
 */
export function createLocalSendModule(tauri, ipc, ui) {
  let isPicking = false;

  return {
    pickAndSendFile: async (targetIp, port) => {
      if (isPicking) return null;
      isPicking = true;
      try {
        // Feature 21 Contract: Defensively verify window.__TAURI__?.dialog?.open
        if (!tauri || !tauri.dialog || typeof tauri.dialog.open !== 'function') {
          if (ui) ui.toast('File picker dialog is not available on this platform', true);
          return null;
        }

        let res = null;
        try {
          res = await tauri.dialog.open({
            multiple: false,
            title: 'Send a file with LocalSend'
          });
        } catch (err) {
          if (ui) ui.toast(String(err), true);
          return null;
        }

        if (!res) return null;

        const filePath = Array.isArray(res)
          ? (res.length > 0 ? res[0] : null)
          : (typeof res === 'string' && res.trim().length > 0 ? res.trim() : null);

        if (!filePath) return null;

        await ipc.invokeSafe('localsend_send', {
          targetIp,
          port: Number(port) || 53317,
          path: filePath
        });

        const fileName = filePath.replace(/^.*[\\\/]/, '');
        if (ui) ui.toast(`Sending ${fileName}...`);
        return filePath;
      } finally {
        isPicking = false;
      }
    }
  };
}

if (typeof module !== 'undefined' && module.exports) {
  module.exports = { createLocalSendModule };
}
if (typeof window !== 'undefined') {
  window.Mirr = window.Mirr || {};
  window.Mirr.createLocalSendModule = createLocalSendModule;
}
