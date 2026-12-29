/**
 * AirCast Room Volume Slider Subsystem (Feature 18 - aircast.js)
 * Handles multi-room speaker rendering, volume slider input/change wiring, ARIA sync, and dragging concurrency locks.
 */
export function createAirCastModule(doc, ipc, ui) {
  const roomCache = {};
  const activeDraggingSliders = new Set();
  const roomVolumeMap = new Map();

  return {
    renderRooms: (targetId, list, onToggle) => {
      const rc = doc.getElementById(targetId);
      if (!rc) return;
      const json = JSON.stringify(list);
      if (roomCache[targetId] === json) return;
      roomCache[targetId] = json;
      rc.innerHTML = '';

      (list || []).forEach(r => {
        const el = doc.createElement('div');
        el.className = 'room tile';

        let volVal = 60;
        if (roomVolumeMap.has(r.name)) {
          volVal = roomVolumeMap.get(r.name);
          r.vol = volVal;
        } else if (r.vol !== undefined && r.vol !== null && !isNaN(r.vol)) {
          volVal = Math.max(0, Math.min(100, Math.round(Number(r.vol))));
          r.vol = volVal;
          roomVolumeMap.set(r.name, volVal);
        } else {
          r.vol = 60;
          roomVolumeMap.set(r.name, 60);
        }

        const escName = String(r.name || '').replace(/</g, '&lt;').replace(/>/g, '&gt;');
        const escMeta = String(r.meta || '').replace(/</g, '&lt;').replace(/>/g, '&gt;');

        el.innerHTML = `
          <div class="ricon">speaker</div>
          <div class="st" style="flex:1"><div class="rname">${escName}</div><div class="rmeta">${escMeta}</div></div>
          <div class="slider" style="max-width:120px"><input type="range" min="0" max="100" value="${volVal}" aria-label="Speaker volume" aria-valuenow="${volVal}"></div>
          <div class="switch ${r.on ? 'on' : ''}" role="switch" aria-checked="${r.on ? 'true' : 'false'}"></div>
        `;

        const sliderInput = el.querySelector('input[type="range"]') || el.querySelector('input');
        const sw = el.querySelector('.switch');

        // Feature 18 Contract: Bind active input and change event listeners
        if (sliderInput) {
          sliderInput.addEventListener('input', (e) => {
            const nextVol = Math.max(0, Math.min(100, Math.round(Number(e.target.value) || 0)));
            r.vol = nextVol;
            roomVolumeMap.set(r.name, nextVol);
            sliderInput.setAttribute('aria-valuenow', String(nextVol));
            activeDraggingSliders.add(r.name);
          });

          sliderInput.addEventListener('change', async (e) => {
            activeDraggingSliders.delete(r.name);
            const finalVol = Math.max(0, Math.min(100, Math.round(Number(e.target.value) || 0)));
            r.vol = finalVol;
            roomVolumeMap.set(r.name, finalVol);
            sliderInput.setAttribute('aria-valuenow', String(finalVol));
            if (r.on) {
              await ipc.invokeSafe('aircast_set_volume', { target: r.name, volume: finalVol }).catch(() => {});
            }
          });
        }

        if (sw) {
          sw.addEventListener('click', () => {
            const nextOn = !sw.classList.contains('on');
            sw.classList.toggle('on', nextOn);
            sw.setAttribute('aria-checked', String(nextOn));
            r.on = nextOn;
            if (onToggle) onToggle(r, sw, nextOn);
          });
        }

        rc.appendChild(el);
      });
    },
    isDragging: (targetName) => activeDraggingSliders.has(targetName),
    getActiveDraggingCount: () => activeDraggingSliders.size,
    getRoomVolume: (name) => roomVolumeMap.get(name),
    setRoomVolume: (name, vol) => {
      const v = Math.max(0, Math.min(100, Math.round(Number(vol) || 0)));
      roomVolumeMap.set(name, v);
    }
  };
}

if (typeof module !== 'undefined' && module.exports) {
  module.exports = { createAirCastModule };
}
if (typeof window !== 'undefined') {
  window.Mirr = window.Mirr || {};
  window.Mirr.createAirCastModule = createAirCastModule;
}
