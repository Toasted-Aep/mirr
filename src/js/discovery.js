/**
 * Ecosystem Drawer Tag Subsystem (Feature 20 - discovery.js)
 * Synchronizes discovery status tags across the main stage header and slide-over ecosystem drawer.
 */
export function createDiscoveryModule(doc) {
  return {
    initDiscoveryTags: (isLive = true) => {
      const mainTag = doc.getElementById('rxEngineTag');
      const drawerTag = doc.getElementById('rxEngineTagDrawer');
      const text = isLive ? '· mDNS live' : '· demo';

      if (mainTag) mainTag.textContent = text;
      // Feature 20 Contract: Populate rxEngineTagDrawer alongside rxEngineTag
      if (drawerTag) drawerTag.textContent = text;
    },
    stopDiscoveryTags: () => {
      const mainTag = doc.getElementById('rxEngineTag');
      const drawerTag = doc.getElementById('rxEngineTagDrawer');
      if (mainTag) mainTag.textContent = '· offline';
      if (drawerTag) drawerTag.textContent = '· offline';
    }
  };
}

if (typeof module !== 'undefined' && module.exports) {
  module.exports = { createDiscoveryModule };
}
if (typeof window !== 'undefined') {
  window.Mirr = window.Mirr || {};
  window.Mirr.createDiscoveryModule = createDiscoveryModule;
}
