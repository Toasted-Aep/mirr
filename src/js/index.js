/**
 * Mirr Frontend Modular Architecture Entry Point (Feature 24 - index.js)
 * Consolidates and re-exports all subsystem modules.
 */
import { createStateModule } from './state.js';
import { createIpcModule } from './ipc.js';
import { createSettingsModule } from './settings.js';
import { createAudioModule } from './audio.js';
import { createAirCastModule } from './aircast.js';
import { createDiagnosticsModule } from './diagnostics.js';
import { createDiscoveryModule } from './discovery.js';
import { createLocalSendModule } from './localsend.js';
import { createScrcpyModule } from './scrcpy.js';

export {
  createStateModule,
  createIpcModule,
  createSettingsModule,
  createAudioModule,
  createAirCastModule,
  createDiagnosticsModule,
  createDiscoveryModule,
  createLocalSendModule,
  createScrcpyModule
};

if (typeof module !== 'undefined' && module.exports) {
  module.exports = {
    createStateModule,
    createIpcModule,
    createSettingsModule,
    createAudioModule,
    createAirCastModule,
    createDiagnosticsModule,
    createDiscoveryModule,
    createLocalSendModule,
    createScrcpyModule
  };
}
