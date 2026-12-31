/* Liquid Glass – edge refraction, lenses, press and menu for .lg, no dependencies.
   One map per size/radius: distance to the edge -> displacement -> feDisplacementMap in the backdrop-filter.
   Only Chromium renders url() in backdrop-filter; elsewhere the CSS fallback remains (blur + saturation + fine rim).
   Safari 26.4+ and Firefox still refract for real via [data-lg-mirror]: on a copy of the background inside the glass (see reflect). */
(() => {
  'use strict';
  const NS = 'http://www.w3.org/2000/svg';
  const refracts = !!window.chrome && /Chrome\/\d+/.test(navigator.userAgent) && CSS.supports('backdrop-filter', 'url(#a)');
  const root = document.documentElement;
  /* Who can refract copies: Firefox, and WebKit from Safari 26.4 (detected by display: grid-lanes), which tiles feDisplacementMap without gaps. <html data-lg-mirrors="on|off"> overrides */
  const gecko = /Gecko\/\d/.test(navigator.userAgent) && CSS.supports('-moz-appearance', 'none'), webkit = /AppleWebKit/.test(navigator.userAgent) && !/Chrome\//.test(navigator.userAgent);
  const mirrors = !refracts && (root.dataset.lgMirrors ? root.dataset.lgMirrors === 'on' : gecko || webkit && CSS.supports('display', 'grid-lanes'));
  const calm = matchMedia('(prefers-reduced-transparency: reduce)');
  const bold = matchMedia('(prefers-contrast: more)');
  const night = matchMedia('(prefers-color-scheme: dark)');
  const still = matchMedia('(prefers-reduced-motion: reduce)');
  const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
  let defs, uid = 0;
  const cache = new Map(), state = new WeakMap(), all = new Set();

  /* One spring for everything that moves: computes in real time, so it runs equally fast at 60 and 120 Hz, and can be reversed at any moment */
  const moving = new Set(); let beat = 0, last = 0;
  function tick(now) {
    const dt = clamp((now - last) / 1000, .001, .034); last = now;
    for (const s of [...moving]) {
      for (let n = Math.ceil(dt * 240), h = dt / n; n--;) { s.v += ((s.to - s.x) * s.k - s.v * s.c) * h; s.x += s.v * h; }
      if (Math.abs(s.to - s.x) < s.eps && Math.abs(s.v) < s.eps * 20) { s.x = s.to; s.v = 0; moving.delete(s); }
      s.show(s.x, s.v); if (!moving.has(s)) s.rest?.();
    }
    beat = moving.size ? requestAnimationFrame(tick) : 0;
  }
  function spring(k, c, show, x = 0, eps = .002) {
    const s = { k, c, show, x, v: 0, to: x, eps, go(to) {
      s.to = to;
      if (still.matches) { s.x = to; s.v = 0; moving.delete(s); show(to, 0); s.rest?.(); return; }
      moving.add(s); if (!beat) { last = performance.now(); beat = requestAnimationFrame(tick); }
    } };
    return s;
  }

  /* Optics per variant. H = half the short side in px. All glasses are the same lens, only of different widths:
     bevel: depth of the curved edge in px (to the center if omitted); inside it the glass is flat.
     zoom:  shrinks the background in the curved part, lines bend toward the edge.
     fold:  in the outer share the view runs back inward, up to edge * bevel: the subject closes before the edge and is mirrored in it.
     swell: instead of zoom: center 1:1, only beyond it is the background compressed toward the edge (lens of the bar)
     side:  different values for the flanks (at the top and bottom the bar edge runs through, at the sides symbols bend)
     disp:  color fringe: red is refracted less, blue more */
  const optics = {
    regular: H => ({ bevel: Math.min(H, H < 90 ? 24 + .22 * H : 34), zoom: .7, fold: .36, edge: .3, disp: 0 }),
    clear:   H => ({ zoom: .76, fold: .25, edge: .4, disp: .1 }),
    lens:    H => ({ zoom: H < 26 ? .7 : .82, fold: .3, edge: .3, disp: .5 }),
    bar:     H => ({ zoom: 1, swell: .14, fold: .14, edge: .02, disp: .85, side: { swell: .03, fold: .28, edge: .36 } }),
  };
  optics.tint = optics.regular;

  /* Displacement (px, positive = sample inward) at depth s below the edge, B = depth of the curve. One single smooth curve without a kink, never beyond
     its own edge. k = --lg-strength up to 1 */
  function lens(s, o, B) {
    const u = 1 - clamp(s / B, 0, 1), k = clamp((u - 1 + o.fold) / o.fold, 0, 1), S = k * k;
    if (o.swell) { const t = clamp((u - .48) / .32, 0, 1); const v = B * (u - (u + o.swell * t * t * (3 - 2 * t)) * (1 - S) - (1 - o.edge) * S) * (o.k ?? 1), m = Math.max(.01, s - .5) / (1 + o.disp / 2);
      return v < 0 ? v / (1 + (-v / m) ** 3) ** (1 / 3) : v; }   // softly limited: blue never samples beyond its own edge either
    return B * (u - u / (o.zoom ** 5 + (o.zoom < 1 ? (u / .96) ** 5 : 0)) ** .2 * (1 - S) - o.edge * S) * (o.k ?? 1);
  }

  /* Distance fields: return [depth, nx, ny] (n = outward) */
  function rectField(w, h, r, soft) {
    const rf = clamp(Math.max(r, soft), 0, Math.min(w, h) / 2);
    const f = (x, y) => {
      const px = x - w / 2, py = y - h / 2, ax = Math.abs(px), ay = Math.abs(py);
      const qx = ax - w / 2 + r, qy = ay - h / 2 + r;
      const s = r - Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) - Math.min(Math.max(qx, qy), 0);
      let nx = Math.max(ax - w / 2 + rf, 0), ny = Math.max(ay - h / 2 + rf, 0);
      if (!nx && !ny) w - 2 * ax < h - 2 * ay ? nx = 1 : ny = 1;
      const l = Math.hypot(nx, ny);
      return [s, Math.sign(px) * nx / l, Math.sign(py) * ny / l];
    };
    f.rect = [r, rf]; return f;
  }
  function blobField(shapes, k) {
    const one = shapes.map(([x, y, w, h, r]) => (X, Y) => {
      const qx = Math.abs(X - x - w / 2) - w / 2 + r, qy = Math.abs(Y - y - h / 2) - h / 2 + r;
      return Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) + Math.min(Math.max(qx, qy), 0) - r;
    });
    const d = (X, Y) => one.reduce((m, f) => {
      const v = f(X, Y); if (m === null) return v;
      const e = Math.max(k - Math.abs(m - v), 0) / k; return Math.min(m, v) - e * e * e * k / 6;
    }, null);
    return (X, Y) => {
      const gx = d(X + .5, Y) - d(X - .5, Y), gy = d(X, Y + .5) - d(X, Y - .5), l = Math.hypot(gx, gy) || 1;
      return [-d(X, Y), gx / l, gy / l];
    };
  }

  const canvas = (w, h, paint) => {
    const c = document.createElement('canvas'); c.width = w; c.height = h;
    const x = c.getContext('2d', { willReadFrequently: true }), img = x.createImageData(w, h);   // stays in main memory: no detour over the graphics chip just to read it back
    paint(img.data); x.putImageData(img, 0, 0); return c.toDataURL();
  };

  /* The browser displaces with 8 bits per axis and without interpolation. Hence four maps at device resolution, each computed with an offset of
     a fraction of a pixel (rotated grid): their average is true 4x antialiasing without any blur. */
  const TAPS = [[-.125, -.375], [.375, -.125], [.125, .375], [-.375, .125]];
  function makeMap(w, h, H, field, o, inset, pad = 0) {
    const dpr = clamp(devicePixelRatio, 1, 3), tall = h + 2 * pad, q = Math.min(dpr, Math.sqrt(420000 / (w * tall))), W = Math.ceil(w * q), G = Math.ceil(tall * q);
    const lut = new Float32Array(Math.ceil(H) * 8 + 9).map((_, i) => lens(i / 8, o, o.bevel || H)), flank = o.side ? lut.map((_, i) => lens(i / 8, { ...o, ...o.side }, o.bevel || H)) : lut;
    const max = [...lut, ...flank].reduce((m, v) => Math.max(m, Math.abs(v)), 1) + 1, scale = 2 * max, unit = 255 / scale;
    const urls = TAPS.map(([tx, ty]) => canvas(W, G, D => {
      const P = new Uint32Array(D.buffer), calm = 0xff008080;
      tx /= dpr; ty /= dpr;
      if (field.rect) {                                            // same sums as below for a plain rounded rectangle, without a call and two arrays per pixel: several times faster
        const [r, rf] = field.rect, hw = w / 2, hh = h / 2, B = o.bevel || H, from = Math.ceil(inset * W / w - .5), to = Math.floor((w - inset) * W / w - .5); P.fill(calm);
        for (let j = 0; j < G; j++) {
          const Y = pad ? clamp((j + .5) * tall / G - pad, .5, h - .5) : (j + .5) * h / G, py = Y + ty - hh, ay = Math.abs(py), qy = ay - hh + r, dy = Math.max(qy, 0), my = Math.max(ay - hh + rf, 0), flat = Y > inset && Y < h - inset;
          let run = 0, end = 0;                                    // between the round ends of a row every pixel is the same: worked out once, then filled
          if (my) { const lo = Math.ceil((Math.max(r, rf) - tx) * W / w + .5), hi = Math.floor((w - Math.max(r, rf) - tx) * W / w - 1.5); if (hi > lo && !(flat && from < to)) { run = lo; end = hi; } }
          for (let k = 0, i = j * W; k < W; k++, i++) {
            if (end && k === run + 1) { P.fill(P[i - 1], i, i + end - run); i += end - run - 1; k = end; continue; }
            if (flat && k > from && k < to) { i += to - 1 - k; k = to - 1; continue; }
            const X = (k + .5) * w / W; if (flat && X > inset && X < w - inset) continue;
            const px = X + tx - hw, ax = Math.abs(px), qx = ax - hw + r, dx = Math.max(qx, 0), s = r - Math.sqrt(dx * dx + dy * dy) - Math.min(Math.max(qx, qy), 0); if (s >= o.bevel) continue;
            let nx = Math.max(ax - hw + rf, 0), ny = my; if (!nx && !ny) w - 2 * ax < h - 2 * ay ? nx = 1 : ny = 1;
            const l = Math.sqrt(nx * nx + ny * ny); nx = Math.sign(px) * nx / l; ny = Math.sign(py) * ny / l;
            const f = clamp(s, 0, H) * 8, n = f | 0, a = lut[n] + (lut[n + 1] - lut[n]) * (f - n), d = Math.min(o.side ? a + (flank[n] + (flank[n + 1] - flank[n]) * (f - n) - a) * nx * nx : a, max - 1);
            P[i] = (0xff000000 | Math.round(255 * clamp(1.6 - 4 * s / B, 0, 1)) << 16 | Math.round(127.5 + (ty - ny * d) * unit) << 8 | Math.round(127.5 + (tx - nx * d) * unit)) >>> 0;
          }
        }
        return;
      }
      for (let j = 0, i = 0; j < G; j++) for (let k = 0; k < W; k++, i++) {
        const X = (k + .5) * w / W, Y = pad ? clamp((j + .5) * tall / G - pad, .5, h - .5) : (j + .5) * h / G;   // pad: beyond the edge the refraction of the edge carries on
        if (X > inset && X < w - inset && Y > inset && Y < h - inset) { P[i] = calm; continue; }
        const [s, nx, ny] = field(X + tx, Y + ty), c = clamp(s, 0, H);
        if (s >= o.bevel) { P[i] = calm; continue; }   // center untouched = razor-sharp
        const f = c * 8, n = f | 0;
        const at = L => L[n] + (L[n + 1] - L[n]) * (f - n), a = at(lut), d = Math.min(o.side ? a + (at(flank) - a) * nx * nx : a, max - 1);
        P[i] = (0xff000000 | Math.round(255 * clamp(1.6 - 4 * s / (o.bevel || H), 0, 1)) << 16 | Math.round(127.5 + (ty - ny * d) * unit) << 8 | Math.round(127.5 + (tx - nx * d) * unit)) >>> 0;
      }
    }));
    return { urls, scale };
  }
  const mapFor = (key, w, h, H, field, o, inset, pad = 0) => {
    if (key) key += '|' + pad + '|' + devicePixelRatio;
    let m = cache.get(key);
    if (!m) { m = makeMap(w, h, H, field(), o, inset, pad); if (key) { cache.set(key, m); if (cache.size > 48) cache.delete(cache.keys().next().value); } }
    m.ready ||= Promise.all(m.urls.map(u => { const p = new Image(); p.src = u; return p.decode().catch(() => {}); }));
    return m;
  };

  const el = (n, a, p) => { const e = document.createElementNS(NS, n); for (const k in a) e.setAttribute(k, a[k]); p.append(e); return e; };
  const dye = (f, hue) => { const t = el('feComponentTransfer', {}, f); ['R', 'G', 'B'].forEach((c, i) => el('feFunc' + c, { type: 'linear', slope: .45 * hue[i], intercept: .55 * hue[i] }, t)); };
  /* steps = [{ map, power(m) }]: several refractions in a row, each with its own strength (menu: the button edge goes, the menu edge comes).
     Region in percent: maps stretch with the body. f.lgPower(x) sets the strength without a new map. */
  function makeFilter(steps, disp = 0, hue, ground, lite) {
    if (!defs) {
      const svg = el('svg', { width: 0, height: 0, 'aria-hidden': 'true', style: 'position:absolute;pointer-events:none' }, document.body);
      defs = el('defs', {}, svg);
    }
    const f = el('filter', { id: 'lg' + ++uid, x: 0, y: 0, width: '100%', height: '100%', 'color-interpolation-filters': 'sRGB' }, defs), set = [];
    if (lite) {                                                   // a single sample, for as long as the ground is moving
      const [{ map }] = steps; el('feImage', { href: map.urls[0], preserveAspectRatio: 'none', result: 'm' }, f);
      const d = el('feDisplacementMap', { in: 'SourceGraphic', in2: 'm', xChannelSelector: 'R', yChannelSelector: 'G', result: 't' }, f); f.lgPower = x => d.setAttribute('scale', map.scale * x); f.lgPower(1);
      if (refracts) { const m = el('feMerge', {}, f); ['SourceGraphic', 't'].forEach(i => el('feMergeNode', { in: i }, m)); }
      if (hue) dye(f, hue); return f;
    }
    const wide = disp > .4, N = wide && refracts ? 6 : 4, taps = [...Array(N).keys()];       // strong color fringe: six samples in Chromium so that it blends smoothly; WebKit computes on the CPU, so four there
    taps.forEach(t => {
      let from = 'SourceGraphic';
      steps.forEach(({ map, power }, i) => {
        el('feImage', { href: map.urls[t % 4], preserveAspectRatio: 'none', result: 'm' }, f);
        const d = el('feDisplacementMap', { in: from, in2: 'm', xChannelSelector: 'R', yChannelSelector: 'G', result: from = 't' + t + i }, f);
        set.push(x => d.setAttribute('scale', map.scale * (power ? power(x) : x) * (1 + (t / (N - 1) - .5) * disp)));
      });
      if (ground && !t) el('feFlood', { 'flood-color': ground, result: 'g' }, f);
      const m = el('feMerge', { result: 's' + t }, f); el('feMergeNode', { in: ground ? 'g' : 'SourceGraphic' }, m); el('feMergeNode', { in: from }, m);   // sampled outside: unrefracted background instead of a hole
    });
    const mean = (a, b, r) => el('feComposite', { in: a, in2: b, operator: 'arithmetic', k1: 0, k2: .5, k3: .5, k4: 0, result: r }, f);
    if (N === 6) {
      const third = (a, b, c, r) => { mean(a, b, r + 1); el('feComposite', { in: r + 1, in2: c, operator: 'arithmetic', k1: 0, k2: .667, k3: .333, k4: 0, result: r }, f); };
      third('s0', 's1', 's2', 'a'); third('s3', 's4', 's5', 'b'); mean('s2', 's3', 'o');
    } else { mean('s0', 's1', 'a'); mean('s2', 's3', 'b'); disp ? mean('s1', 's2', 'o') : mean('a', 'b', 'o'); }
    if (disp) {                                                   // color fringe: red from the weaker taps, blue from the stronger ones
      [['a', '1 0 0 0 0 0 0 0 0 0 0 0 0 0 0'], ['o', '0 0 0 0 0 0 1 0 0 0 0 0 0 0 0'], ['b', '0 0 0 0 0 0 0 0 0 0 0 0 1 0 0']]
        .forEach(([r, m], i) => el('feColorMatrix', { in: r, values: m + ' 0 0 0 1 0', result: 'c' + i }, f));
      el('feBlend', { in: 'c0', in2: 'c1', mode: 'screen', result: 'd' }, f); el('feBlend', { in: 'd', in2: 'c2', mode: 'screen', result: 'o' }, f);
    }
    if (wide) {                                                   // the color fringe at the rim is smoothed by half a pixel, the center stays sharp (weight: blue channel of the map)
      el('feGaussianBlur', { in: 'o', stdDeviation: .55, result: 'q' }, f); el('feColorMatrix', { in: 'm', values: '0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0 0', result: 'w' }, f);
      el('feComposite', { in: 'q', in2: 'w', operator: 'in', result: 'q' }, f); const m = el('feMerge', { result: 'o' }, f); ['o', 'q'].forEach(i => el('feMergeNode', { in: i }, m));
    }
    if (ground) {                                                 // own content on a transparent background: compute the color fringe against an assumed background, then clip to the symbols
      const u = el('feMerge', { result: 'u' }, f); taps.forEach(t => el('feMergeNode', { in: 't' + t + (steps.length - 1) }, u)); el('feComposite', { in: 'o', in2: 'u', operator: 'in' }, f);
    }
    if (hue) {                                                    // tinted glass: background times color, the darks lifted to 55%
      dye(f, hue);
    }
    f.lgPower = x => set.forEach(s => s(x)); f.lgPower(1);
    return f;
  }

  /* Mask and rim for merged shapes */
  function blobImages(w, h, field) {
    const z = devicePixelRatio > 1 ? 2 : 1, P = 32;
    const mask = canvas(w * z, h * z, D => {
      for (let i = 0; i < D.length; i += 4) { const p = i / 4, s = field((p % (w * z) + .5) / z, ((p / (w * z) | 0) + .5) / z)[0]; D[i + 3] = 255 * clamp(s * z + .5, 0, 1); }
    });
    const W = Math.round((w + 2 * P) * z), G = Math.round((h + 2 * P) * z);
    const rim = canvas(W, G, D => {
      for (let j = 0, i = 0; j < G; j++) for (let k = 0; k < W; k++, i += 4) {
        const x = (k + .5) / z - P, y = (j + .5) / z - P, [s, nx, ny] = field(x, y);
        if (s > -.5) {
          const L = Math.abs(nx * .6 + ny * .8), core = clamp(1.2 - Math.abs(s - .5), 0, 1), glow = Math.exp(-Math.max(s, 0) / 4);
          D[i] = D[i + 1] = D[i + 2] = 255; D[i + 3] = 255 * clamp((.12 + .7 * L * L * L) * core + .14 * glow * L, 0, 1) * clamp(s * z + .5, 0, 1);
        } else D[i + 3] = 255 * .16 * Math.exp(Math.min(field(x, y - 8)[0], 0) / 9);
      }
    });
    return { mask, rim };
  }

  /* Color of --lg-tint as [r, g, b] from 0 to 1, no matter how it is written */
  const ink = color => { const x = document.createElement('canvas').getContext('2d', { willReadFrequently: true }); x.fillStyle = color; x.fillRect(0, 0, 1, 1); return [...x.getImageData(0, 0, 1, 1).data].slice(0, 3).map(v => v / 255); };
  function hueOf(node) { const s = add(node, ''); s.style.cssText = 'position:absolute;background:var(--lg-tint)'; const c = getComputedStyle(s).backgroundColor; s.remove(); return c; }
  /* --lg-strength: strength of the refraction. Below 1 the offset gets smaller, above it the curve and the fold get stronger */
  const strength = node => { const v = parseFloat(getComputedStyle(node).getPropertyValue('--lg-strength')); return clamp(isNaN(v) ? 1 : v, 0, 2); };
  const forced = (o, k) => k === 1 ? o : k < 1 ? { ...o, k, disp: o.disp * k } : { ...o, disp: o.disp * k, zoom: o.zoom / (1 + .3 * (k - 1)), fold: Math.min(.7, o.fold * (.5 + .5 * k)), ...(o.swell && { swell: Math.min(.18, o.swell * k) }) };
  /* Can the browser refract its own content with filter: url()? Chromium can. WebKit and Firefox prove it with a test image: a square must land shifted in the canvas */
  let warps = refracts;
  function prove() {
    if (warps || !(webkit || gecko) || root.dataset.lgWarps === 'off' || !CSS.supports('contain', 'strict')) return;
    const map = canvas(8, 8, D => { for (let i = 0; i < D.length; i += 4) { D[i] = 255; D[i + 1] = 128; D[i + 2] = 0; D[i + 3] = 255; } }), p = new Image();
    p.onload = async () => {
      const c = document.createElement('canvas'); c.width = 40; c.height = 20; const x = c.getContext('2d', { willReadFrequently: true });
      for (let n = 0; n < 6 && !warps; n++) {                       // in WebKit the inner image sometimes arrives a moment later
        x.clearRect(0, 0, 40, 20); x.drawImage(p, 0, 0); let d; try { d = x.getImageData(0, 10, 40, 1).data; } catch { return; }
        warps = d[4 * 15 + 3] > 200 && d[4 * 25 + 3] < 50; if (!warps) await new Promise(r => setTimeout(r, 60));
      }
      if (warps) { all.forEach(n => state.get(n)?.echo && draw(n)); for (const z of document.querySelectorAll('[data-lg-mirror]')) if (document.querySelector('.lg-tabs:not(.lg-seg)')) { await new Promise(r => setTimeout(r, 120)); plateOf(z); } }
    };
    p.src = 'data:image/svg+xml,' + encodeURIComponent(`<svg xmlns="${NS}" width="40" height="20"><filter id="a" x="0" y="0" width="40" height="20" filterUnits="userSpaceOnUse" color-interpolation-filters="sRGB"><feImage href="${map}" preserveAspectRatio="none" result="m"/><feDisplacementMap in="SourceGraphic" in2="m" scale="20" xChannelSelector="R" yChannelSelector="G"/></filter><g filter="url(#a)"><path d="M20 0h10v20H20z"/></g></svg>`);
  }
  /* Glass above its own content (symbols of the bar, track of the slider) carries a copy of it inside, refracted and with a color fringe. The original is cut out
     beneath the lens. That way the lens also refracts where backdrop-filter does not support url(). */
  function echoIn(knob) {
    const box = add(knob, 'lg-echo'), lens = add(box, ''); knob.inert = true;
    const st = state.get(knob) || {}; st.echo = lens; state.set(knob, st); return lens;
  }
  const hole = (x, y, w, h) => { const r = Math.min(w, h) / 2, a = `a${r} ${r} 0 0 1 `; return `path(evenodd,"M-99 -99H4999V999H-99ZM${x + r} ${y}h${w - 2 * r}${a}0 ${h}h${2 * r - w}${a}0 ${-h}z")`; };
  /* ---- Mirror copy: WebKit supports url() only in the ordinary filter. So glass that lies entirely above a [data-lg-mirror] and scrolls with it carries a
     copy of that background inside (shadow DOM: invisible to page, search and screen readers), aligned exactly and refracted through the same map.
     Tint and blur are still done by the backdrop-filter above it. ---- */
  const plates = new Map();   // source area -> finished copy
  const SOLID = 'input, select, textarea, video, canvas, iframe, object', MAXNODES = 400, MAXPAGE = 1500, MAXAREA = 100000;
  /* Pane that a mirror copy is clipped to: without contain, WebKit adds everything that overflows to the filter region and the map ends up misplaced */
  const pane = (...n) => { const p = own('div', 'position:absolute;inset:0;overflow:hidden;contain:strict'); p.append(...n); return p; };
  const own = (tag, css) => { const e = document.createElement(tag); e.style.cssText = css; return e; };
  function bake(src, parts) {                                      // parts: only these children (symbols of a bar), in the color of their surroundings
    const host = own('div', `all:initial;position:absolute;left:0;top:0;width:${src.offsetWidth}px;height:0;overflow:hidden;visibility:hidden`), pairs = [];
    const twin = n => {
      if (n.nodeType === 3) return n.cloneNode(); if (n.nodeType !== 1 || n.matches('script, style, template')) return '';
      const cs = getComputedStyle(n), glass = n.matches('.lg'); if (cs.display === 'none' || cs.position === 'fixed' || n.matches('.lg-mirror, .lg-echo, .lg-menu') || cs.position === 'sticky' && (glass || n.querySelector('.lg'))) return '';
      if (n.matches('use')) {                                      // <use> cannot find its symbol inside the shadow DOM: insert the symbol
        const s = document.querySelector(n.getAttribute('href') || '#_'), v = document.createElementNS(NS, 'svg'); if (!s) return '';
        if (s.getAttribute('viewBox')) v.setAttribute('viewBox', s.getAttribute('viewBox')); v.append(...[...s.childNodes].map(k => k.cloneNode(true))); return v;
      }
      const solid = n.matches(SOLID), c = solid ? document.createElement('div') : n.cloneNode(false); c.removeAttribute('style'); pairs.push([c, cs, solid, n]);
      if (solid) return c;
      if (n.localName === 'img' && n.complete) { c.loading = 'eager'; c.decoding = 'sync'; }      // already in memory: no flash when swapping
      const extra = p => { const q = getComputedStyle(n, p), t = q.content; if (n.namespaceURI === NS || !t || /^(none|normal)$/.test(t) || q.display === 'none') return ''; const e = document.createElement('span'); if (/^"/.test(t)) e.textContent = t.slice(1, -1); pairs.push([e, q]); return e; };
      c.append(extra('::before'), ...[...n.childNodes].map(twin), extra('::after')); return c;
    };
    const copy = parts ? own('div', 'position:absolute;left:0;top:0') : twin(src); if (!copy) return null;
    if (parts) copy.append(...parts.map(twin));
    host.attachShadow({ mode: 'open' }).append(copy); document.body.append(host);
    /* only what differs from the browser default is recorded: from top to bottom, so that inherited values are already right */
    /* level by level, first read everything, then write everything: otherwise the browser recomputes style and layout after every element */
    const rows = []; for (const p of pairs) { let k = 0; for (let n = p[0]; n.parentNode; n = n.parentNode) k++; (rows[k] ||= []).push(p); }
    let props; for (const row of rows) row?.map(([c, cs, solid]) => {
      const mine = getComputedStyle(c); let css = '';
      props ||= [...cs].filter(p => !/^(--|anim|trans(ition|form-o)|persp|content|cursor|(min-|max-)?(inline|block)-size|.*-(inline|block))/.test(p));
      for (const p of props) { const v = cs.getPropertyValue(p); if (v !== mine.getPropertyValue(p)) css += p + ':' + v + ';'; }
      if (!c.parentElement || parts && c.parentElement === copy) css += 'font-family:' + cs.fontFamily + ';';   // WebKit keeps the page's font even under all: initial, so the comparison finds nothing, and inside a button the copy would take the button's font
      return css + 'animation:none;transition:none;will-change:auto;-webkit-backdrop-filter:none;backdrop-filter:none;' + (/auto|scroll/.test(cs.overflow) ? 'overflow:hidden;' : '') + (solid ? 'visibility:hidden;' : '') + (cs.position === 'sticky' ? 'position:relative;inset:auto;' : '');   // nothing may form a layer of its own: otherwise WebKit would drop the whole filter
    }).forEach((css, i) => { row[i][0].style.cssText = css; });
    /* WebKit drops the whole filter when a negative z-index sits inside another one. The inner element moves to the front of its parent instead, and its siblings are positioned so they still paint above it */
    const styles = new Map(pairs), sunk = pairs.filter(([, cs]) => cs.position !== 'static' && cs.zIndex < 0).map(p => p[0]);
    for (const c of sunk) if (sunk.some(o => o !== c && o.contains(c))) {
      const up = c.parentNode; c.style.zIndex = 0; if (styles.get(c).position === 'absolute') up.prepend(c);
      for (const k of [...up.childNodes]) {
        if (k.nodeType === 3 && k.data.trim()) { const t = document.createElement('span'); t.style.position = 'relative'; k.replaceWith(t); t.append(k); }
        else if (styles.get(k)?.position === 'static' && ![...k.querySelectorAll('*')].some(n => styles.get(n)?.position === 'absolute')) k.style.position = 'relative';
      }
    }
    /* Topmost margin: in the original it collapses through the area, in the copy it does not. The difference is removed again at the first child */
    const lead = !parts && pairs.find(([c, cs, , n]) => n?.parentElement === src && /static|relative/.test(cs.position) && cs.float === 'none' && n.offsetHeight);
    if (lead) {
      copy.style.cssText += `position:absolute;margin:0;box-sizing:border-box;width:${src.offsetWidth}px`; const [c, cs, , n] = lead, off = n.getBoundingClientRect().top - src.getBoundingClientRect().top - c.getBoundingClientRect().top + copy.getBoundingClientRect().top;
      if (Math.abs(off) > .4 && /block|flow-root|list-item/.test(getComputedStyle(src).display)) c.style.marginTop = parseFloat(cs.marginTop) + off + 'px';
    }
    host.remove();
    if (parts) {
      let ink; for (const [c, cs] of pairs) {
        const i = [...copy.children].indexOf(c), n = parts[i], z = c.style; if (n) { ink = cs.color; z.cssText += `;position:absolute;margin:0;left:${n.offsetLeft}px;top:${n.offsetTop}px;width:${n.offsetWidth}px;height:${n.offsetHeight}px;scale:none;clip-path:none`; }
        if (cs.color === ink) z.color = 'inherit'; for (const p of ['fill', 'stroke', 'webkitTextFillColor', 'webkitTextStrokeColor', 'textDecorationColor']) if (cs[p] === ink) z[p] = 'currentColor'; z.textShadow = z.filter = 'none';
      }
      return copy;
    }
    const base = [src]; while (base[0] && /^(transparent|rgba\(.*, 0\))$/.test(getComputedStyle(base[0]).backgroundColor)) base.unshift(base[0].parentElement);
    copy.style.cssText += `position:absolute;margin:0;right:auto;bottom:auto;box-sizing:border-box;width:${src.offsetWidth}px;height:${src.offsetHeight}px;background-color:${base[0] ? getComputedStyle(base[0]).backgroundColor : 'Canvas'}`;
    if (base[0] !== src) copy.style.zIndex = 0;                      // ground comes from an ancestor: content with a negative z-index belongs above it, not behind it
    copy.lgSize = src.offsetWidth + 'x' + src.offsetHeight; return copy;
  }
  /* Rebake: small areas in the next frame. Whatever was expensive waits until scrolling ends and runs at most often enough to take up a sixth of the time */
  const renew = new Set(), cost = new Map(); let later = 0, scrolled = -1e9;
  const outdated = src => { if (!plates.has(src)) return; renew.add(src); later ||= setTimeout(again, clamp((cost.get(src) || 0) * 6, 16, 1000)); };
  const again = () => {
    if (performance.now() - scrolled < 150 && [...renew].some(s => cost.get(s) > 8)) { later = setTimeout(again, 160); return; }
    later = 0; for (const s of renew) plates.set(s, null); const was = new Set(renew); renew.clear(); all.forEach(n => { const st = state.get(n); if (st && (!st.src || was.has(st.src))) draw(n); });
  };
  const above = t => { if (t?.closest && !t.closest('.lg, .lg-slider, .lg-switch')) for (let z = t.closest('[data-lg-mirror]'); z; z = z.parentElement?.closest('[data-lg-mirror]')) outdated(z); };
  const srcSize = !refracts && new ResizeObserver(es => es.forEach(({ target: t }) => { const p = plates.get(t); if (p && p.lgSize !== t.offsetWidth + 'x' + t.offsetHeight) outdated(t); }));
  const srcEdit = !refracts && new MutationObserver(es => { for (const t of new Set(es.map(e => e.target.nodeType === 1 ? e.target : e.target.parentElement))) above(t); });
  if (!refracts) for (const t of ['transitionend', 'animationend']) addEventListener(t, e => above(e.target), true);   // content that faded in: the copy should show the final state
  let awake = false;   // only after loading and one glass per frame: building the page never waits for this
  const wake = async () => { awake = true; for (const n of [...all]) if (n.closest('[data-lg-mirror]') || floats(n)) { draw(n); await new Promise(r => setTimeout(r, 16)); }
    if ([...all].some(n => state.get(n)?.prints)) { for (const z of pages()) if (!z.parentElement.closest('[data-lg-mirror=page]')) { plateOf(z); await new Promise(r => setTimeout(r, 16)); } rideAll(true); }   // every area ready before the first scroll
    if (document.querySelector('[data-lg-menu]')) for (const z of document.querySelectorAll('[data-lg-mirror]')) if (z.offsetHeight) { await new Promise(r => setTimeout(r, 120)); plateOf(z); } };   // prepare for menus, otherwise the first opening stutters
  if (mirrors) document.readyState === 'complete' ? setTimeout(wake) : addEventListener('load', () => setTimeout(wake));
  const rebake = () => plates.forEach((_, src) => outdated(src));
  if (!refracts) { document.fonts?.addEventListener('loadingdone', rebake); night.addEventListener('change', rebake); }
  function plateOf(src) {
    if (!plates.has(src)) { srcSize.observe(src); srcEdit.observe(src, { subtree: true, childList: true, characterData: true, attributeFilter: ['class', 'style', 'src', 'hidden'] }); }
    if (plates.get(src) == null) { const t = performance.now(); plates.set(src, src.querySelectorAll('*').length > (src.dataset.lgMirror === 'page' ? MAXPAGE : MAXNODES) ? 0 : bake(src)); cost.set(src, performance.now() - t); }
    return plates.get(src);
  }
  /* A separate copy for one glass. bare: other glass in it stays empty, otherwise a button would see itself */
  function printOf(plate, bare) {
    const c = plate.cloneNode(true); if (bare) for (const g of c.querySelectorAll('.lg')) { g.replaceChildren(); g.style.visibility = 'hidden'; g.style.boxShadow = 'none'; } return c;
  }
  /* Glass that stays put above the page (fixed bar). It refracts the areas with data-lg-mirror="page" that currently lie beneath it */
  const floats = (node, how = /fixed|sticky/) => { for (let n = node; n; n = n.parentElement) if (how.test(getComputedStyle(n).position)) return true; return false; };
  const pages = () => [...document.querySelectorAll('[data-lg-mirror=page]')].filter(z => z.offsetHeight);
  /* Rubber-banding: Safari reports a fixed bar as if it moved along with the page, although it stays put on screen. The difference shows on a fixed probe; zero wherever the reported positions are right */
  let probe;
  const bounce = () => {
    const y = scrollY, over = Math.min(0, y) || Math.max(0, y - Math.max(0, root.scrollHeight - innerHeight)); if (!over) return 0;
    if (!probe?.isConnected) { probe = own('div', 'position:fixed;left:0;top:0;width:0;height:0;visibility:hidden;pointer-events:none'); probe.setAttribute('aria-hidden', 'true'); document.body.append(probe); }
    const off = probe.getBoundingClientRect().top - root.getBoundingClientRect().top - y; return clamp(off, Math.min(0, -over), Math.max(0, -over));
  };
  /* Move copies along beneath floating glass: only left/top, nothing is rebaked. Next to the area (overscrolling) the copy stays put and the real background shows through */
  function ride(node, st, all) {
    const b = node.getBoundingClientRect(), x = b.x + b.width / 2 - node.offsetWidth / 2, y = b.y + b.height / 2 - node.offsetHeight / 2 + lead - (st.fixed ? slip : 0) - PAD, on = [];
    for (const z of pages()) {
      const a = z.getBoundingClientRect(); if (!all && (a.bottom < b.top - 200 || a.top > b.bottom + 200) || a.right < b.left || a.left > b.right || on.some(o => o.contains(z))) continue;
      const plate = plateOf(z); if (!plate) { st.prints.get(z)?.remove(); st.prints.delete(z); continue; }                  // too large: use the areas inside it instead
      on.push(z); let c = st.prints.get(z);
      if (c?.plate !== plate) { const n = printOf(plate); n.plate = plate; c ? c.replaceWith(n) : st.pane.append(n); st.prints.set(z, c = n); }
      const l = (a.x - x).toFixed(2) + 'px', t = (a.y - y).toFixed(2) + 'px'; if (c.lgAt !== l + t) { c.lgAt = l + t; c.style.left = l; c.style.top = t; }
    }
    for (const [z, c] of st.prints) if (!on.includes(z)) {   // out of reach: park the copy, cloning it again in the middle of a scroll would stutter
      if (!z.isConnected || on.some(o => o.contains(z))) { c.remove(); st.prints.delete(z); } else if (c.lgAt) { c.lgAt = ''; c.style.top = '-99999px'; }
    }
  }
  /* In the scroll event itself (same frame) and for a short while after, in case the bar moves by itself */
  let riding = 0, until = 0, brisk = false, slip = 0;
  const rideAll = every => { slip = bounce(); for (const n of all) { const st = state.get(n); if (st?.prints && n.isConnected) { ride(n, st, every === true); if (GLIDE) glide(st); } } };
  const pace = on => { if (brisk !== on) { brisk = on; all.forEach(n => { const st = state.get(n); if (st?.prints || refracts && st?.quick) dress(st, n); }); } };
  /* No prediction holds in a hard fling. Above 3 px/ms the copy goes within two frames and leaves the plain, clear glass, which the browser keeps in step by itself.
     It returns softly below 2. Two thresholds, so it never flickers in between */
  let solid = 1, plain = false;
  const yieldTo = () => {
    const v = Math.abs(speed); plain = v > (plain ? 2 : 3);
    const x = clamp(plain ? 0 : 1, solid - .5, solid + .15); if (x === solid) return; solid = x;
    for (const n of all) { const st = state.get(n); if (st?.prints) st.mirror.style.opacity = x < 1 ? x.toFixed(3) : ''; }
  };
  const coast = () => { if (performance.now() - scrolled > 50) lead = speed = 0; rideAll(); if (touch) yieldTo(); riding = performance.now() < until || solid < 1 ? requestAnimationFrame(coast) : 0; if (!riding) pace(false); };
  /* Touch devices scroll on their own thread and show our copy a little late. So it is placed where the page will be by then, one and a half frames on, or <html data-lg-ahead="ms">.
     Speed is the straight line through the last five frames, plus how much it is changing (finger, fling running out). Our clock jitters by milliseconds while frames do not, so steps
     are rounded to whole frames. Never past either end of the page unless already beyond it */
  const touch = webkit && navigator.maxTouchPoints > 0; let lead = 0, speed = 0, lastAt = -1e9, frame = 16.7, path = [];
  const foresee = () => {
    const y = scrollY, now = performance.now(), dt = now - lastAt, end = root.scrollHeight - innerHeight; if (dt < 4) return;   // several events in one frame count once
    lastAt = now; const unit = dt < 12 ? 8.33 : 16.67, step = Math.max(1, Math.round(dt / unit)) * unit;
    if (dt > 70) path = []; else frame = clamp(frame * .8 + step * .2, 8.33, 34);
    path = [...path.map(([t, v]) => [t - step, v]).slice(-4), [0, y]]; const n = path.length, ahead = parseFloat(root.dataset.lgAhead || frame * 1.5) || 0; lead = speed = 0; if (n < 2) return;
    let t = 0, d = 0, tt = 0, td = 0; for (const [a, b] of path) { t += a; d += b - y; tt += a * a; td += a * (b - y); }
    speed = (n * td - t * d) / (n * tt - t * t); let v = speed;
    if (n > 2) {
      const c = path[n >> 1], [t0, y0] = path[0], half = -t0 / 2, most = Math.abs(speed) * .004, turn = clamp(((y - c[1]) / -c[0] - (c[1] - y0) / (c[0] - t0)) / half, -most, most);
      v += turn * (half + ahead / 2); speed += turn * half;
    }
    lead = clamp(v * ahead, -200, 200); if (y >= 0 && y <= end) lead = clamp(lead, -y, end - y);
  };
  /* We can only redraw 60 times a second, Safari scrolls up to 120 times. In between, a scroll timeline moves the refracted picture with the page on the compositor; every frame of
     ours puts it back in place. The picture is taller than the glass by PAD on both sides, so its edge never shows. <html data-lg-glide="0 to 1">: how much of the way it moves along, 0 = off */
  const GLIDE = touch && 'ScrollTimeline' in window ? clamp(parseFloat(root.dataset.lgGlide || .6) || 0, 0, 1) : 0, PAD = GLIDE ? 24 : 0;
  function glide(st) {
    const max = Math.max(0, root.scrollHeight - innerHeight), y = clamp(scrollY + lead, 0, max) * GLIDE, s = st.lens.style;
    if (st.glideMax !== max) { st.glide?.cancel(); st.glideMax = max; st.glide = max ? st.lens.animate({ transform: ['translateY(0px)', `translateY(${-max * GLIDE}px)`] }, { timeline: new ScrollTimeline({ source: root, axis: 'block' }), fill: 'both' }) : null; }
    s.top = y - PAD + 'px'; s.bottom = -y - PAD + 'px';
  }
  if (refracts) {
    let rest = 0; const ease = () => { const w = scrolled + 250 - performance.now(); rest = w > 0 ? setTimeout(ease, w) : 0; if (!rest) pace(false); };
    addEventListener('scroll', () => { scrolled = performance.now(); pace(true); rest ||= setTimeout(ease, 250); }, { passive: true, capture: true });
  }
  if (mirrors) {
    addEventListener('scroll', e => { if (touch && e.target === document) foresee(); scrolled = performance.now(); until = scrolled + 250; pace(true); rideAll(); riding ||= requestAnimationFrame(coast); }, { passive: true, capture: true });
    addEventListener('transitionrun', e => { if (e.target.closest && !e.target.closest('[data-lg-mirror]')) { until = performance.now() + 700; riding ||= requestAnimationFrame(coast); } }, true);
    addEventListener('resize', rideAll);
  }
  /* Safari 26 paints a black box when a filter lies completely off screen (WebKit bug 314999): so it is never attached there */
  const glimpse = mirrors && new IntersectionObserver(es => es.forEach(e => { const st = state.get(e.target); if (st) { st.seen = e.isIntersecting; dress(st); } }));
  /* In Firefox the backdrop-filter does not see the mirror copy beneath it: there, blur and tint go straight into the filter */
  const dress = (st, node) => {
    if (refracts) { node.style.setProperty('--lg-ref', brisk && st.quick || st.url); return; }
    if (!st.lens || !st.mirror) return; const url = brisk && st.prints && st.quick || st.url; st.lens.style.filter = !st.seen || !url ? '' : gecko ? `blur(var(--lg-blur)) ${url} saturate(var(--lg-sat)) brightness(var(--lg-bright))` : url; };
  function reflect(node, w, h, st) {
    const drop = () => { if (st.mirror) { st.mirror.remove(); glimpse.unobserve(node); } st.mirror = st.src = st.copy = st.prints = st.glideMax = null; return false; };
    if (!mirrors || !awake || calm.matches || bold.matches || w * h > MAXAREA || node.matches('.lg-knob, .lg-seg, [data-lg-blob]') || node.parentElement.closest('.lg')) return drop();
    const menu = node.matches('.lg-menu'), page = floats(node) && pages().length > 0;
    if (menu && (open?.menu !== node || !open.full || open.host.closest('dialog') || !page && node.style.position === 'fixed' && scrollY > 4)) return drop();   // above a dialog or a dissolved scroll edge the mirror copy would be wrong
    if (!page !== !st.prints) drop();
    const stage = () => { if (!st.mirror) { st.url = ''; st.mirror = add(node, 'lg-mirror'); glimpse.observe(node); st.mirror.inert = true; st.lens = add(st.mirror, ''); st.lens.style.cssText = 'position:absolute;inset:0'; st.lens.attachShadow({ mode: 'open' }); } };   // shape outside, filter inside: refract first, then clip
    if (page) {
      if (!st.prints) { stage(); st.prints = new Map(); st.fixed = floats(node, /fixed/); st.pane = pane(); st.lens.shadowRoot.replaceChildren(st.pane); }
      ride(node, st); if (GLIDE) glide(st); return true;
    }
    if (!menu && floats(node)) return drop();                       // without a page mirror the copy would lag behind the background while scrolling
    const b = node.getBoundingClientRect(), x = b.x + b.width / 2 - w / 2, y = b.y + b.height / 2 - h / 2;      // center: also right while the pressed button grows
    const src = menu ? [...document.querySelectorAll('[data-lg-mirror]')].find(z => { const r = z.getBoundingClientRect(); return r.width && y >= r.y - .5 && y + h <= r.bottom + .5; }) : node.closest('[data-lg-mirror]'), a = src?.getBoundingClientRect();
    if (!a || x < a.x - .5 || y < a.y - .5 || x + w > a.right + .5 || y + h > a.bottom + .5) return drop();
    const plate = plateOf(src); if (!plate) return drop();
    stage();
    if (st.plate !== plate || !st.copy) { st.plate = plate; st.copy = printOf(plate, true); st.lens.shadowRoot.replaceChildren(pane(st.copy)); }
    st.src = src; st.copy.style.left = x - a.x === 0 ? '0' : a.x - x + 'px'; st.copy.style.top = a.y - y + 'px';
    return true;
  }

  /* Depth inside the lens at which an edge appears that really lies `at` px below its rim */
  const seen = (at, o, B) => { let s = B; while (s > 0 && s + lens(s, o, B) > at) s -= .25; return s; };

  function draw(node) {
    if (!node.isConnected) { if (!node.matches('.lg-menu')) all.delete(node); state.get(node)?.f?.remove(); state.get(node)?.lite?.remove(); return; }
    const w = node.offsetWidth, h = node.offsetHeight; if (!w || !h) return;
    const H = Math.min(w, h) / 2, blob = node.dataset.lgBlob, kind = node.dataset.lgKind || node.dataset.lg || 'regular';
    node.dataset.lgSize = H < 40 ? 's' : H < 90 ? 'm' : 'l';
    const rad = getComputedStyle(node).borderTopLeftRadius;
    const r = Math.min(H, rad.endsWith('%') ? parseFloat(rad) / 100 * w : parseFloat(rad) || 0);
    const form = [w, h, r, kind, blob, node.dataset.lgK, node.dataset.lgOptics].join('|'), hue = kind === 'tint' ? hueOf(node) : '', k = strength(node);
    const st = state.get(node) || {}, copied = reflect(node, w, h, st), key = form + hue + '|' + k + copied + (st.echo ? warps + bold.matches + node.dataset.tone : ''); if (st.key === key && st.dpr === devicePixelRatio) return;
    st.key = key; st.dpr = devicePixelRatio; state.set(node, st);
    let field, size = H;
    const pre = optics[kind] || optics.regular;
    if (blob) {
      const list = JSON.parse(blob); size = Math.max(...list.map(s => Math.min(s[2], s[3]) / 2));
      field = blobField(list, +node.dataset.lgK || 40);
      const im = blobImages(w, h, field);
      node.style.setProperty('--lg-mask', `url(${im.mask})`); node.style.setProperty('--lg-rimimg', `url(${im.rim})`);
    }
    const echo = st.echo && warps && !calm.matches && !bold.matches; if (st.echo) node.toggleAttribute('data-lg-echo', echo);
    if (!(refracts || copied || echo) || calm.matches) {
      node.style.removeProperty('--lg-ref'); delete node.dataset.lgHue; return;
    }
    const o = forced({ ...pre(size), ...JSON.parse(node.dataset.lgOptics || '{}') }, k);
    const map = st.map = mapFor(blob ? null : form + '|' + k, w, h, size, () => field || rectField(w, h, r, o.bevel ? o.bevel * 1.6 : r), o, blob || !o.bevel ? 1e9 : o.bevel + .3 * r, st.prints ? PAD : 0);
    if (kind === 'bar') node.style.setProperty('--lg-band', seen(-node.offsetTop, o, size).toFixed(2) + 'px');
    const fringe = o.disp * clamp(devicePixelRatio - .6, 0, 1);   // the color fringe stays narrower than one pixel
    if (echo) {
      const old = st.ef, f = st.ef = makeFilter([{ map }], o.disp * clamp(devicePixelRatio - 1, 0, 1), null, node.dataset.tone === 'dark' ? '#5b5f69' : '#f1f1f4');
      map.ready.then(() => { if (st.ef === f) st.echo.style.filter = `url(#${f.id})`; setTimeout(() => old?.remove(), 80); });
    }
    if (!(refracts || copied)) return;
    const dyed = hue && !copied && ink(hue), light = st.prints || refracts && o.disp <= .1 && !node.matches('.lg-menu, .lg-knob');   // a second, light filter for as long as the page is moving
    wear(node, st, makeFilter([{ map }], fringe, dyed), map.ready, light ? makeFilter([{ map }], 0, dyed, null, true) : null);
  }
  /* Attach the filter as soon as its maps are decoded; the old one stays until then */
  function wear(node, st, f, ready, lite = null) {
    const old = st.f, prev = st.lite, turn = st.turn = (st.turn || 0) + 1;
    st.lite = lite; st.f = f; if (st.power !== undefined) f.lgPower(st.power);
    return ready.then(() => new Promise(done => requestAnimationFrame(() => {
      if (turn === st.turn) { if (st.mirror || refracts) { st.url = `url(#${f.id})`; st.quick = lite && `url(#${lite.id})`; dress(st, node); } node.toggleAttribute('data-lg-hue', node.dataset.lg === 'tint' && !st.mirror); }
      setTimeout(() => { old?.remove(); prev?.remove(); }, 80); done();
    })));
  }
  const power = (node, x) => { const st = state.get(node) || {}; state.set(node, st); st.power = x; st.f?.lgPower(x); };

  /* Light/dark: small elements follow the [data-lg-bg="dark|light [busy|plain]"] beneath them */
  function tone(anew) {
    const zones = [...document.querySelectorAll('[data-lg-bg]')].map(z => [z, z.getBoundingClientRect()]);
    for (const n of all) {
      if (n.matches('.lg-menu') && !anew && n.dataset.tone) continue;   // a menu keeps the tone it opened with
      const want = n.dataset.lgTone; let t = want, over = '';
      if (want !== 'light' && want !== 'dark') {
        const b = n.getBoundingClientRect(), x = b.x + b.width / 2, y = b.y + b.height / 2;
        const holder = n.parentElement.closest('.lg');
        const under = !holder && zones.findLast(([, r]) => x >= r.left && x < r.right && y >= r.top && y < r.bottom);
        const bg = under ? under[0].dataset.lgBg : '';
        t = holder ? holder.dataset.tone : /dark|light/.exec(bg)?.[0] || (night.matches ? 'dark' : 'light');
        if (n.dataset.lgSize === 'l' && n.dataset.tone && !anew) t = n.dataset.tone;   // large surfaces flip only with the system theme
        over = bg.replace(/dark|light/, '').trim();
      }
      if (n.dataset.tone !== t) { n.dataset.tone = t; if (state.get(n)?.echo) draw(n); }
      if (n.dataset.lgOver !== (over || undefined)) { if (over) n.dataset.lgOver = over; else delete n.dataset.lgOver; }
    }
  }
  let queued = 0, toned = 0, late = 0;
  const soon = () => { queued ||= requestAnimationFrame(() => { queued = 0; toned = performance.now(); tone(); }); };
  const lazily = () => { const w = toned + 80 - performance.now(); if (w <= 0) soon(); else late ||= setTimeout(() => { late = 0; soon(); }, w); };   // while scrolling, twelve times a second is plenty

  const ro = new ResizeObserver(es => { for (const e of es) draw(e.target); soon(); });
  const add = (parent, cls, kind) => { const s = document.createElement('span'); s.className = cls; if (kind) s.dataset.lg = kind; s.setAttribute('aria-hidden', 'true'); parent.append(s); return s; };
  /* Thumb and lens are ONE body: --lg-live 0 = solid thumb, 1 = clear lens. Size, fill, rim, shadow and refraction all depend on it */
  const melt = (knob, more) => spring(300, 25, x => {
    knob.style.setProperty('--lg-live', x.toFixed(4)); power(knob, clamp(x, 0, 1)); knob.toggleAttribute('data-live', x > .02); more?.(x);
  });

  function tabs(nav) {
    const items = [...nav.querySelectorAll(':scope > button')], knob = add(nav, 'lg lg-knob', 'lens');
    let on = Math.max(0, items.findIndex(b => b.ariaCurrent === 'true')), drag = null;
    const at = i => items[i].offsetLeft + items[i].offsetWidth / 2;
    const near = x => items.reduce((m, _, i) => Math.abs(at(i) - x) < Math.abs(at(m) - x) ? i : m, 0);
    const glass = echoIn(knob); glass.attachShadow({ mode: 'open' }); knob.dataset.lgKind = 'bar';
    let stale = true, held = false, copy, dx = 0, dy = 0;
    const fresh = () => {
      if (!stale || !nav.offsetWidth) return; stale = held = false; copy = bake(nav, items);
      glass.shadowRoot.replaceChildren(pane(copy));
    };
    /* Without url() in backdrop-filter: the page background around the bar also goes into the lens as a copy (areas with data-lg-mirror), so that at the top and bottom
       it runs in as a compressed band. Inside the bar itself the real, blurred background stays */
    let ring = [];
    const around = () => {
      const w = nav.offsetWidth, h = nav.offsetHeight, P = 16, b = nav.getBoundingClientRect();
      if (!held) {
        held = true; copy.querySelector('[data-ring]')?.remove(); ring = [];
        const box = own('div', `position:absolute;left:${-P}px;top:${-P}px;width:${w + 2 * P}px;height:${h + 2 * P}px;overflow:hidden;clip-path:${hole(P, P, w, h)}`), seam = own('div', `position:absolute;inset:${P - 1}px;border-radius:999px;border:1px solid var(--lg-seam)`); box.dataset.ring = '';
        for (const src of document.querySelectorAll('[data-lg-mirror]')) {
          const a = src.getBoundingClientRect(); if (a.bottom < b.top - P || a.top > b.bottom + P) continue;
          const baked = plateOf(src), plate = baked && printOf(baked, true); if (plate) { ring.push([src, plate]); box.append(plate); }
        }
        box.append(seam); copy.prepend(box);
      }
      for (const [src, plate] of ring) { const a = src.getBoundingClientRect(); plate.style.left = a.x - b.x + P + 'px'; plate.style.top = a.y - b.y + P + 'px'; }
    };
    if (!refracts) addEventListener('scroll', () => { if (held) around(); }, { passive: true });
    const place = () => {
      const w = items[on].offsetWidth, k = clamp(Math.abs(pos.v) / 9000, 0, .12), W = w + 2 * dx, G = nav.offsetHeight - 2 * top, X = pos.x - W / 2, sx = k > .002 ? 1 + k : 1;
      knob.style.width = W + 'px'; knob.style.transform = `translateX(${X}px)` + (sx > 1 ? ` scale(${sx},${1 / sx})` : '');
      const live = lens.x > .02, cut = live && knob.hasAttribute('data-lg-echo');
      if (!live) held = false;
      if (cut) { fresh(); if (!refracts && !held) around(); copy.style.transformOrigin = `${pos.x}px ${nav.offsetHeight / 2}px`; copy.style.transform = `translate(${-X}px,${-top}px) scale(${1 / sx},${sx})`; }
      const a = (1 - lens.x) * dx, b = (1 - lens.x) * dy, Q = (W - 2 * a) * sx, R = (G - 2 * b) / sx, L = pos.x - Q / 2, T = nav.offsetHeight / 2 - R / 2;
      nav.toggleAttribute('data-lg-echo', cut); if (cut) nav.style.setProperty('--lg-cut', hole(L, T, Q, R));
      items.forEach((b, i) => { b.style.clipPath = cut ? hole(L - b.offsetLeft, T - b.offsetTop, Q, R) : ''; b.toggleAttribute('data-near', i === near(pos.x)); });
    };
    let top = 0;
    const measure = () => { top = knob.offsetTop; dx = dy = parseFloat(getComputedStyle(nav).paddingTop) - top; };   // the same amount all around: the lens stays concentric with the bar
    const pos = spring(300, 26, () => { if (!drag && Math.abs(pos.to - pos.x) < 5) lens.go(0); place(); }, 0, .2);
    const lens = melt(knob, () => place());
    const choose = i => {
      if (i !== on) { on = i; items.forEach((b, j) => b.ariaCurrent = String(j === i)); nav.dispatchEvent(new CustomEvent('lg-change', { detail: i, bubbles: true })); }
    };
    const go = i => { choose(i); if (Math.abs(at(i) - pos.x) > 5) lens.go(1); pos.go(at(i)); };
    items.forEach((b, i) => { b.ariaCurrent = String(i === on); b.addEventListener('click', e => { if (e.detail === 0) go(i); }); });
    const local = e => clamp(e.clientX - nav.getBoundingClientRect().left, at(0), at(items.length - 1));
    nav.addEventListener('pointerdown', e => { if (e.button) return; nav.setPointerCapture(e.pointerId); drag = true; lens.go(1); pos.go(local(e)); });
    nav.addEventListener('pointermove', e => { if (drag) { pos.go(local(e)); choose(near(pos.to)); } });
    const end = () => { if (!drag) return; drag = null; go(near(pos.to)); };
    nav.addEventListener('pointerup', end); nav.addEventListener('pointercancel', end);
    new ResizeObserver(() => { measure(); stale = true; setTimeout(fresh, 60); if (!drag) { pos.x = pos.to = at(on); pos.v = 0; place(); } }).observe(nav);
    new MutationObserver(es => { if (es.some(e => !knob.contains(e.target) && e.target !== nav)) { stale = true; if (!lens.x) setTimeout(fresh, 60); } }).observe(nav, { subtree: true, childList: true, characterData: true, attributeFilter: ['class', 'href', 'hidden'] });
    measure(); pos.x = pos.to = at(on); lens.show(0);
    nav.lgSelect = go;
  }
  function knobbed(box) {
    const inp = box.querySelector('input'), range = inp.type === 'range'; const track = add(box, 'lg-track'), knob = add(box, 'lg lg-knob', 'lens'), lens = melt(knob, () => { if (!refracts) follow(); });
    const bed = refracts ? null : own('div', ''); if (bed) { bed.className = 'lg-bed'; add(bed, 'lg-track'); echoIn(knob).append(pane(bed)); }
    let run = 0;
    /* Without url() in backdrop-filter: the track runs through the lens as a copy, the original is cut out beneath it */
    const follow = () => { run ||= requestAnimationFrame(() => {
      run = 0; const live = knob.hasAttribute('data-live') && knob.hasAttribute('data-lg-echo'); if (!live) { track.style.clipPath = ''; return; }
      const c = getComputedStyle(knob), x = parseFloat(c.left), a = (1 - lens.x) * 10, b = (1 - lens.x) * 7;
      bed.style.cssText = `left:${-x}px;top:${-knob.offsetTop}px;width:${box.offsetWidth}px;height:${box.offsetHeight}px`;
      track.style.clipPath = hole(x + a - track.offsetLeft, knob.offsetTop + b - track.offsetTop, knob.offsetWidth - 2 * a, knob.offsetHeight - 2 * b); follow();
    }); };
    lens.show(0);
    if (range) {
      knob.dataset.lgOptics = '{"zoom":1,"edge":0.68}';          // the track runs straight through and only widens at the edge
      const val = () => (inp.value - (inp.min || 0)) / ((inp.max || 100) - (inp.min || 0));
      let seen = 0, x0 = 0;
      const p = spring(900, 60, x => box.style.setProperty('--p', x), val(), .001); p.show(p.x);
      const pull = spring(260, 22, s => knob.style.scale = s > .004 ? `${1 + s} ${1 - .75 * s}` : '');   // dragged fast: longer and flatter
      const sync = () => {
        const v = val(), now = performance.now(), run = box.offsetWidth - 38, dx = Math.abs(v - x0) * run, dt = Math.max(now - seen, 8);
        if (dx > 24 && dt > 60) p.go(v); else { p.x = p.to = v; p.v = 0; moving.delete(p); p.show(v); }
        if (lens.to && dt < 60) { pull.go(clamp(dx / dt * .09, 0, .16)); clearTimeout(pull.t); pull.t = setTimeout(() => pull.go(0), 70); }
        x0 = v; seen = now;
      };
      x0 = val(); inp.addEventListener('input', sync); inp.addEventListener('change', sync); inp.form?.addEventListener('reset', () => setTimeout(sync));
    }
    let timer, held = false;
    inp.addEventListener('pointerdown', e => { if (e.button || inp.disabled) return; clearTimeout(timer); held = true; lens.go(1); });
    const off = () => { if (held) { held = false; timer = setTimeout(() => lens.go(0), range ? 0 : 200); } };
    addEventListener('pointerup', off); addEventListener('pointercancel', off);
    if (!range) slide(inp, knob);
  }
  /* Switch: the thumb follows the finger, the track immediately takes the color of the side it is on (data-side). The value itself only changes on release */
  function slide(inp, knob) {
    const box = inp.parentElement; let from = null, moved = false, x = 0, lo, hi;
    const measure = () => { const g = parseFloat(getComputedStyle(box).getPropertyValue('--lg-gap')), dx = parseFloat(getComputedStyle(knob).getPropertyValue('--lg-dx')); lo = g - dx; hi = box.offsetWidth - knob.offsetWidth + dx - g; };
    const side = () => x > (lo + hi) / 2;
    inp.addEventListener('pointerdown', e => { if (e.button) return; from = e.clientX; moved = false; measure(); inp.setPointerCapture(e.pointerId); });
    inp.addEventListener('pointermove', e => {
      if (from === null || !(moved ||= Math.abs(e.clientX - from) > 4)) return;
      x = clamp((inp.checked ? hi : lo) + e.clientX - from, lo, hi); knob.dataset.drag = ''; knob.style.left = x + 'px'; box.dataset.side = side() ? 'on' : 'off';
    });
    const drop = take => {
      if (from === null) return;
      from = null; delete knob.dataset.drag; knob.style.left = '';
      if (take && moved && side() !== inp.checked) {
        inp.checked = !inp.checked; for (const t of ['input', 'change']) inp.dispatchEvent(new Event(t, { bubbles: true }));
      }
      delete box.dataset.side;
    };
    inp.addEventListener('pointerup', () => drop(true)); inp.addEventListener('pointercancel', () => drop(false));
    inp.addEventListener('click', e => { if (moved && e.detail) e.preventDefault(); moved = false; });   // dragging is not a second tap
  }

  /* ---- Menu: the glass body of the trigger BECOMES the menu. <button data-lg-menu="id"> + <div class="lg lg-menu" id="id" role="menu"> ----
     When opening, the trigger hands over its glass; the menu starts with exactly its rectangle, radius, fill and refraction and grows,
     while one corner stays on the trigger. Closing takes the same path back. */
  const itemsOf = m => [...m.querySelectorAll('[role^=menuitem]:not([aria-disabled=true], :disabled)')].filter(b => !b.closest('.lg-ghost'));
  /* Body of a control: the control itself, or the small glass group it lies in */
  const bodyOf = b => { const g = b.parentElement?.closest('.lg'); return !b.matches('.lg') && g && !g.matches('.lg-tabs, .lg-menu') && b.parentElement === g && g.offsetHeight < 80 ? g : b; };
  let open = null, eat = false;
  function placeMenu(o) {
    const { host, menu } = o, r = host.getBoundingClientRect(), k = host.offsetWidth / r.width, W = r.width * k, G = r.height * k;   // without the press scaling
    const x = r.x + (r.width - W) / 2, y = r.y + (r.height - G) / 2, vw = document.documentElement.clientWidth, vh = innerHeight, E = 8;
    menu.style.minWidth = W + 'px';
    const w = menu.offsetWidth, h = menu.offsetHeight;
    if (o.right === undefined) {                                // corner depending on space: from the right half to the left, no room below -> upward
      const toL = x + W - w >= E, toR = x + w <= vw - E; o.right = x + W / 2 > vw / 2 ? toL || !toR : !toR && toL;
      o.up = y + h > vh - E && (y + G - h >= E || y + G / 2 > vh / 2);
    }
    menu.style.left = menu.style.top = '0'; const z = menu.getBoundingClientRect();
    menu.style.left = (o.right ? x + W - w : x) - z.x + 'px'; menu.style.top = (o.up ? y + G - h : y) - z.y + 'px';
    const s = menu.style, dx = o.s ? 0 : (r.width - W) / 2, dy = o.s ? 0 : (r.height - G) / 2;   // starts pressed: so with the enlarged rectangle
    s.setProperty('--lg-t', (o.up ? h - G : 0) - dy + 'px'); s.setProperty('--lg-b', (o.up ? 0 : h - G) - dy + 'px');
    s.setProperty('--lg-l', (o.right ? w - W : 0) - dx + 'px'); s.setProperty('--lg-r', (o.right ? 0 : w - W) - dx + 'px');
  }
  async function openMenu(btn, menu) {
    if (open?.btn === btn) {
      if (!open.closing) return closeMenu();
      open.closing = false; delete menu.dataset.closing; btn.ariaExpanded = 'true'; Object.assign(open.s, { k: 230, c: 25, eps: .001, rest: null }).go(1);   // in the middle of closing: reverse
      return itemsOf(menu)[0]?.focus({ preventScroll: true });
    }
    if (open) finish(open);
    const host = bodyOf(btn), o = open = { btn, menu, host };
    btn.dispatchEvent(new CustomEvent('lg-menu', { detail: menu, bubbles: true }));            // last chance to fill in the content
    let far = false; for (let n = host; n && n !== document.body; n = n.parentElement) far ||= /fixed|sticky/.test(getComputedStyle(n).position);
    menu.style.position = far || host.closest('dialog') ? 'fixed' : 'absolute';
    (btn.closest('dialog') || document.body).append(menu); menu.dataset.lgReady = ''; menu.querySelector('.lg-ghost')?.remove();
    menu.querySelectorAll(':scope > button:not([role])').forEach(b => b.setAttribute('role', 'menuitem'));
    itemsOf(menu).forEach(b => b.tabIndex = -1);
    const cs = getComputedStyle(host), glass = host.matches('.lg'), v = (n, d) => glass ? cs.getPropertyValue(n) || d : d;
    if (menu.dataset.lgTone || glass) menu.dataset.tone = menu.dataset.lgTone || host.dataset.tone; else delete menu.dataset.tone;
    placeMenu(o); all.has(menu) ? tone() : init(menu); draw(menu);
    const st = state.get(menu), mine = st?.map, his = glass && state.get(host)?.map;
    for (const [n, x] of [['--lg-fill0', 'lgHue' in host.dataset ? hueOf(host) : glass ? v('--lg-fill') : cs.backgroundColor], ['--lg-blur0', v('--lg-blur', '0px')], ['--lg-sat0', v('--lg-sat', 1)], ['--lg-bright0', v('--lg-bright', 1)],
      ['--lg-shade0', v('--lg-shade', 0)], ['--lg-rad0', Math.min(host.offsetHeight / 2, parseFloat(cs.borderTopLeftRadius) || 0) + 'px'], ['--lg-glass0', +glass]]) menu.style.setProperty(n, x);
    /* Symbols of the trigger as a copy on top: they fade out while the body grows */
    const g = host.cloneNode(true); g.querySelector(':scope > .lg-mirror')?.remove(); g.classList.add('lg-ghost'); g.inert = true; g.setAttribute('aria-hidden', 'true');
    [g, ...g.querySelectorAll('*')].forEach(n => { n.removeAttribute('id'); n.removeAttribute('data-lg-menu'); n.removeAttribute('data-pressed'); n.removeAttribute('role'); });
    g.style.cssText += `;position:absolute;margin:0;width:${host.offsetWidth}px;height:${host.offsetHeight}px;inset:${o.up ? 'auto' : 0} ${o.right ? 0 : 'auto'} ${o.up ? 0 : 'auto'} ${o.right ? 'auto' : 0};color:${cs.color};font:${cs.font}`;
    menu.append(g);
    if (mine && st && refracts) {
      const steps = [{ map: mine, power: x => clamp(x, 0, 1) }]; if (his) steps.unshift({ map: his, power: x => clamp(1 - x, 0, 1) });
      st.power = 0; const f = makeFilter(steps); f.lgPower(0); await Promise.race([wear(menu, st, f, mine.ready), new Promise(r => setTimeout(r, 90))]);
    }
    if (open !== o) return;
    const show = x => {
      const s = menu.style, c = clamp(x, 0, 1); s.setProperty('--lg-m', x.toFixed(4)); s.setProperty('--lg-mix', (c * 100).toFixed(2) + '%');
      s.setProperty('--lg-in', clamp((x - .88) / .12, 0, 1).toFixed(3)); s.setProperty('--lg-out', clamp(1 - x / .3, 0, 1).toFixed(3)); if (refracts) power(menu, x); else if (mirrors && !o.full && x > .97) { o.full = true; draw(menu); }
    };
    o.s = spring(230, 25, show, 0, .001); show(0);
    menu.dataset.open = ''; host.dataset.lgGone = ''; btn.setAttribute('aria-haspopup', 'menu'); btn.ariaExpanded = 'true';
    itemsOf(menu)[0]?.focus({ preventScroll: true }); o.s.go(1);
  }
  function closeMenu(back = true) {
    const o = open; if (!o || o.closing) return;
    o.closing = true; o.btn.ariaExpanded = 'false';
    if (!o.s) return finish(o);
    if (back && o.menu.contains(document.activeElement)) o.btn.focus({ preventScroll: true });
    if (!o.host.isConnected) return finish(o);
    o.menu.dataset.closing = ''; o.s.k = 330; o.s.c = 35; o.s.eps = .004; o.s.rest = () => finish(o); o.s.go(0);
  }
  function finish(o) {
    moving.delete(o.s); delete o.host.dataset.lgGone; o.btn.ariaExpanded = 'false';
    delete o.menu.dataset.open; delete o.menu.dataset.closing; delete o.menu.dataset.lgReady; o.menu.style.left = o.menu.style.top = '0'; o.menu.querySelector('.lg-ghost')?.remove();
    if (open === o) open = null;
    const st = state.get(o.menu); if (st?.mirror) reflect(o.menu, 1, 1, st); if (st && !refracts) st.key = '';
  }
  const byTrigger = e => { const b = e.target.closest?.('[data-lg-menu]'), m = b && !b.closest('.lg-ghost') && document.getElementById(b.dataset.lgMenu); return m && [b, m]; };
  addEventListener('click', e => {
    if (eat) { eat = false; e.preventDefault(); e.stopPropagation(); return; }                  // tapping outside only closes
    if (open && !open.closing && open.menu.contains(e.target)) { if (e.target.closest('[role^=menuitem]:not([aria-disabled=true])')) closeMenu(); return; }
    const t = byTrigger(e); if (t) openMenu(...t);
  }, true);
  addEventListener('pointerdown', e => { eat = false; if (open && !open.closing && !open.menu.contains(e.target)) { eat = true; closeMenu(); } }, true);
  addEventListener('mousedown', e => { if (eat) e.preventDefault(); }, true);                  // focus stays on the trigger
  addEventListener('keydown', e => {
    eat = false;
    if (!open || open.closing) { const t = /^Arrow(Down|Up)$/.test(e.key) && byTrigger(e); if (t) { e.preventDefault(); openMenu(...t); } return; }
    const b = itemsOf(open.menu), i = b.indexOf(document.activeElement), to = { ArrowDown: i + 1, ArrowUp: i < 0 ? -1 : i - 1, Home: 0, End: -1 }[e.key];
    if (to !== undefined) b.at(to % b.length)?.focus(); else if (e.key === 'Escape' || e.key === 'Tab') closeMenu(); else return;
    e.preventDefault(); e.stopPropagation();
  }, true);
  const follow = () => { if (open?.s) { placeMenu(open); if (state.get(open.menu)?.mirror) draw(open.menu); } };
  addEventListener('scroll', follow, { passive: true, capture: true }); addEventListener('resize', follow);

  prove();
  function init(root = document) {
    const pick = s => [...(root.matches?.(s) ? [root] : []), ...root.querySelectorAll(s)];
    pick('.lg-tabs').forEach(n => n.lgSelect || tabs(n));
    pick('.lg-slider, .lg-switch').forEach(n => n.querySelector('.lg-knob') || knobbed(n));
    pick('[data-lg-menu]').forEach(n => { n.setAttribute('aria-haspopup', 'menu'); n.ariaExpanded ??= 'false'; });
    pick('.lg').forEach(n => { if (n.closest('.lg-ghost')) return; if (!all.has(n)) { all.add(n); ro.observe(n); }
      const shut = n.matches('.lg-menu:not([data-lg-ready])'); if (shut) n.dataset.lgReady = '';   // closed menu: measured briefly, only to prepare it
      draw(n); if (shut) delete n.dataset.lgReady; });
    tone();
  }
  /* Press: the body grows (small ones more than large ones), visible even on a short tap */
  const press = e => {
    const b = e.target.closest?.('button, a, .lg-btn'); if (!b || b.disabled || e.button || b.closest('.lg-tabs, .lg-menu')) return;
    const n = bodyOf(b), r = n.getBoundingClientRect(), t = performance.now();
    n.style.setProperty('--lg-x', e.clientX - r.x + 'px'); n.style.setProperty('--lg-y', e.clientY - r.y + 'px');
    n.style.setProperty('--lg-grow', clamp(1 + 7 / Math.max(r.width, r.height), 1.04, 1.08).toFixed(3)); n.dataset.pressed = '';
    const up = () => { setTimeout(() => delete n.dataset.pressed, Math.max(0, 110 - performance.now() + t)); removeEventListener('pointerup', up); removeEventListener('pointercancel', up); };
    addEventListener('pointerup', up); addEventListener('pointercancel', up);
  };
  addEventListener('pointerdown', press); addEventListener('scroll', refracts ? lazily : soon, { passive: true, capture: true }); addEventListener('resize', soon);
  night.addEventListener('change', () => { tone(true); all.forEach(draw); });
  const anew = () => all.forEach(n => { const s = state.get(n); if (s) s.key = ''; draw(n); });
  calm.addEventListener('change', anew); bold.addEventListener('change', anew);
  new MutationObserver(() => { const k = strength(document.documentElement); if (k !== was) { was = k; all.forEach(draw); } }).observe(document.documentElement, { attributes: true, attributeFilter: ['style', 'class'] });   // --lg-strength changed at runtime
  let was = strength(document.documentElement);
  const watch = () => matchMedia(`(resolution: ${devicePixelRatio}dppx)`).addEventListener('change', () => { cache.clear(); all.forEach(draw); watch(); }, { once: true }); watch();   // zoom, different screen
  window.LiquidGlass = { init, refresh: n => { if (n) draw(n); else { rebake(); all.forEach(draw); } soon(); }, openMenu, closeMenu, get menuOpen() { return !!open && !open.closing; }, optics, refracts, mirrors, get warps() { return warps; } };
  document.documentElement.dataset.lgRefracts = refracts;
  document.readyState === 'loading' ? addEventListener('DOMContentLoaded', () => init()) : init();
})();
