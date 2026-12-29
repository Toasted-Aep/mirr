/**
 * Diagnostics & Badge Status Subsystem (Feature 19 - diagnostics.js)
 * Manages dynamic diagnostics badge status across receiver engine states and network diagnostics.
 */
export function createDiagnosticsModule(doc, state) {
  const updateDiagBadge = (st) => {
    const badge = doc.getElementById('diagBadge');
    if (!badge) return;

    badge.classList.remove('fb-yes', 'fb-part', 'fb-bad');
    if (st === 'ready' || st === 'running' || st === 'mirroring') {
      badge.textContent = 'ONLINE';
      badge.classList.add('fb-yes');
    } else if (st === 'starting' || st === 'connecting') {
      badge.textContent = 'STARTING';
      badge.classList.add('fb-part');
    } else if (st === 'stopped') {
      badge.textContent = 'STOPPED';
      badge.classList.add('fb-bad');
    } else if (st === 'error') {
      badge.textContent = 'ERROR';
      badge.classList.add('fb-bad');
    } else {
      // Safe fallback
      badge.textContent = 'ONLINE';
      badge.classList.add('fb-yes');
    }
  };

  return {
    updateDiagBadge,
    applyEngineState: (st, detail = '') => {
      state.setEngineState(st, detail);
      updateDiagBadge(st);
    },
    refreshDiagnostics: async (diagnosticsData) => {
      if (diagnosticsData && !diagnosticsData.lanIp) {
        updateDiagBadge('error');
        return;
      }
      const { state: st } = state.getEngineState();
      updateDiagBadge(st);
    }
  };
}

if (typeof module !== 'undefined' && module.exports) {
  module.exports = { createDiagnosticsModule };
}
if (typeof window !== 'undefined') {
  window.Mirr = window.Mirr || {};
  window.Mirr.createDiagnosticsModule = createDiagnosticsModule;
}
