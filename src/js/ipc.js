/**
 * IPC Module & Listener Registry (Features 22, 24 - ipc.js)
 * Wraps Tauri v2 invoke and event listening with lifecycle unlisten registry management.
 */
export function createIpcModule(tauri) {
  const unlistenRegistry = new Set();

  return {
    invokeSafe: async (cmd, args = {}) => {
      if (!tauri || !tauri.core || typeof tauri.core.invoke !== 'function') return null;
      return tauri.core.invoke(cmd, args);
    },
    listenWithRegistry: async (event, callback) => {
      if (!tauri || !tauri.event || typeof tauri.event.listen !== 'function') return () => {};
      const unlisten = await tauri.event.listen(event, callback);
      unlistenRegistry.add(unlisten);
      return () => {
        try {
          if (typeof unlisten === 'function') unlisten();
        } finally {
          unlistenRegistry.delete(unlisten);
        }
      };
    },
    unregisterAllListeners: async () => {
      const errors = [];
      for (const unlisten of Array.from(unlistenRegistry)) {
        try {
          if (typeof unlisten === 'function') {
            await unlisten();
          }
        } catch (e) {
          errors.push(e);
        }
      }
      unlistenRegistry.clear();
      return errors;
    },
    getRegistryCount: () => unlistenRegistry.size
  };
}

if (typeof module !== 'undefined' && module.exports) {
  module.exports = { createIpcModule };
}
if (typeof window !== 'undefined') {
  window.Mirr = window.Mirr || {};
  window.Mirr.createIpcModule = createIpcModule;
}
