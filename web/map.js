/* ==========================================================================
   RentStable.NYC — Zero-Dependency 60fps Slippy Tile Map (v0.4)
   CartoDB Positron / Dark Matter raster tiles + Canvas density dots +
   Collision-culled progressive-zoom green (Active) & grey (Est. Rent) cards
   ========================================================================== */

'use strict';

(() => {
  const TILE_SIZE = 256;
  const MIN_ZOOM = 10.5;
  const MAX_ZOOM = 18.5;
  const FLAG_OPEN_LISTING = 1 << 10; // 1024
  const SUBDOMAINS = ['a', 'b', 'c', 'd'];

  const BORO_VIEWS = {
    all: { lat: 40.728, lon: -73.955, zoom: 11.4 },
    mn:  { lat: 40.778, lon: -73.968, zoom: 12.6 },
    bk:  { lat: 40.655, lon: -73.950, zoom: 12.2 },
    bx:  { lat: 40.848, lon: -73.882, zoom: 12.5 },
    qn:  { lat: 40.735, lon: -73.845, zoom: 12.0 },
    si:  { lat: 40.585, lon: -74.140, zoom: 12.2 },
  };

  const fmtUsd = new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD', maximumFractionDigits: 0 });
  const fmtInt = new Intl.NumberFormat('en-US', { maximumFractionDigits: 0 });

  function escapeHtml(str) {
    if (str == null) return '';
    return String(str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function formatCompactRent(rentMin, rentMax, exact) {
    const val = rentMin > 0 ? rentMin : rentMax;
    if (!val) return '';
    if (exact) return fmtUsd.format(val);
    if (val >= 1000) {
      return `$${(val / 1000).toFixed(1)}k`;
    }
    return `$${val}`;
  }

  function formatBedsMask(mask) {
    const m = mask & 15;
    if (!m) return '';
    const labels = ['Stu', '1BR', '2BR', '3BR+'];
    let lo = -1;
    let hi = -1;
    for (let i = 0; i < 4; i++) {
      if (m & (1 << i)) {
        if (lo === -1) lo = i;
        hi = i;
      }
    }
    if (lo === hi) return labels[lo];
    if (lo === 0) return `Stu–${labels[hi]}`;
    return `${lo}–${labels[hi]}`;
  }

  // ---- Web Mercator Projection (EPSG:3857) ----
  function clampLat(lat) {
    return Math.max(-85.0511, Math.min(85.0511, lat));
  }

  function latLonToWorld(lat, lon, zoom) {
    const scale = TILE_SIZE * Math.pow(2, zoom);
    const x = ((lon + 180) / 360) * scale;
    const sinLat = Math.sin((clampLat(lat) * Math.PI) / 180);
    const y = (0.5 - Math.log((1 + sinLat) / (1 - sinLat)) / (4 * Math.PI)) * scale;
    return { x, y };
  }

  function worldToLatLon(wx, wy, zoom) {
    const scale = TILE_SIZE * Math.pow(2, zoom);
    const lon = (wx / scale) * 360 - 180;
    const n = Math.PI - (2 * Math.PI * wy) / scale;
    const lat = (180 / Math.PI) * Math.atan(0.5 * (Math.exp(n) - Math.exp(-n)));
    return { lat, lon };
  }

  function metersPerPixel(lat, zoom) {
    return (156543.03392 * Math.cos((lat * Math.PI) / 180)) / Math.pow(2, zoom);
  }

  class ApartmentMap {
    constructor(opts) {
      this.stage = opts.stage;
      this.tileLayer = opts.tileLayer;
      this.dotCanvas = opts.dotCanvas;
      this.overlayLayer = opts.overlayLayer;
      this.cardLayer = opts.cardLayer;
      this.tooltipEl = opts.tooltipEl;
      this.legendStatsEl = opts.legendStatsEl;
      this.legendHintEl = opts.legendHintEl;
      this.onSelectBuilding = opts.onSelectBuilding;

      this.centerLat = BORO_VIEWS.mn.lat;
      this.centerLon = BORO_VIEWS.mn.lon;
      this.zoom = BORO_VIEWS.mn.zoom;

      this.rows = [];
      this.activeBoro = 'mn';
      this.landmark = null;
      this.radiusMi = 0.5;
      this.selectedId = null;
      this.visible = false;

      this.tileNodes = new Map();
      this.lastTheme = this.isDark() ? 'dark' : 'light';
      this.rafId = null;
      this.needsRender = false;

      // Pointer pan & touch pinch state
      this.pointers = new Map();
      this.isDragging = false;
      this.dragMoved = false;
      this.dragStartX = 0;
      this.dragStartY = 0;
      this.dragOriginWorld = null;
      this.pinchStartDist = 0;
      this.pinchStartZoom = 0;

      this.bindEvents();
    }

    isDark() {
      return document.documentElement.getAttribute('data-theme') === 'dark';
    }

    getTileUrl(z, x, y) {
      // Esri World Street Map (free public CDN, zero API key, z=0..19, clean building footprints + street names)
      return `https://server.arcgisonline.com/ArcGIS/rest/services/World_Street_Map/MapServer/tile/${z}/${y}/${x}`;
    }

    setVisible(isVis) {
      this.visible = isVis;
      if (isVis) {
        this.resizeCanvas();
        this.scheduleRender();
      }
    }

    setThemeChanged() {
      const next = this.isDark() ? 'dark' : 'light';
      if (next !== this.lastTheme) {
        this.lastTheme = next;
        if (this.visible) this.scheduleRender();
      }
    }

    setSelectedId(id) {
      this.selectedId = id;
      if (this.visible) this.scheduleRender();
    }

    setData({ rows, boro, landmark, radiusMi, shouldFit }) {
      this.rows = Array.isArray(rows) ? rows : [];
      this.activeBoro = boro || 'mn';
      this.landmark = landmark || null;
      this.radiusMi = Number(radiusMi) || 0.5;

      if (shouldFit) {
        this.fitToScope();
      }
      if (this.visible) {
        this.scheduleRender();
      }
    }

    fitToScope() {
      if (this.landmark) {
        this.centerLat = this.landmark.lat;
        this.centerLon = this.landmark.lon;
        this.zoom = this.radiusMi <= 0.25 ? 15.8 : (this.radiusMi <= 0.5 ? 14.8 : 13.8);
        return;
      }

      // If filtered to a compact subset (<= 1,500 buildings), fit exact bounding box!
      const rows = this.rows;
      if (rows.length > 0 && rows.length <= 1500) {
        let minLat = 90, maxLat = -90, minLon = 180, maxLon = -180, valid = 0;
        for (let i = 0; i < rows.length; i++) {
          const r = rows[i];
          if (r.lat === 0 || r.lon === 0) continue;
          if (r.lat < minLat) minLat = r.lat;
          if (r.lat > maxLat) maxLat = r.lat;
          if (r.lon < minLon) minLon = r.lon;
          if (r.lon > maxLon) maxLon = r.lon;
          valid++;
        }
        if (valid > 0) {
          this.centerLat = (minLat + maxLat) / 2;
          this.centerLon = (minLon + maxLon) / 2;
          const spanLat = Math.max(0.0025, maxLat - minLat);
          const spanLon = Math.max(0.0035, maxLon - minLon);
          const w = this.stage.clientWidth || 900;
          const h = this.stage.clientHeight || 560;
          const zLon = Math.log2((360 * w * 0.72) / (TILE_SIZE * spanLon));
          const zLat = Math.log2((180 * h * 0.72) / (TILE_SIZE * spanLat));
          this.zoom = Math.max(11.2, Math.min(16.4, Math.min(zLon, zLat)));
          return;
        }
      }

      const preset = BORO_VIEWS[this.activeBoro] || BORO_VIEWS.mn;
      this.centerLat = preset.lat;
      this.centerLon = preset.lon;
      this.zoom = preset.zoom;
    }

    zoomBy(delta, anchorX, anchorY) {
      const rect = this.stage.getBoundingClientRect();
      const w = rect.width || 800;
      const h = rect.height || 540;
      const ax = anchorX != null ? anchorX : w / 2;
      const ay = anchorY != null ? anchorY : h / 2;

      const oldZ = this.zoom;
      const newZ = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, oldZ + delta));
      if (Math.abs(newZ - oldZ) < 0.001) return;

      // Preserve world point under cursor
      const centerW = latLonToWorld(this.centerLat, this.centerLon, oldZ);
      const cursorW = {
        x: centerW.x + (ax - w / 2),
        y: centerW.y + (ay - h / 2),
      };
      const cursorLL = worldToLatLon(cursorW.x, cursorW.y, oldZ);

      const newCursorW = latLonToWorld(cursorLL.lat, cursorLL.lon, newZ);
      const newCenterW = {
        x: newCursorW.x - (ax - w / 2),
        y: newCursorW.y - (ay - h / 2),
      };
      const newCenterLL = worldToLatLon(newCenterW.x, newCenterW.y, newZ);

      this.zoom = newZ;
      this.centerLat = clampLat(newCenterLL.lat);
      this.centerLon = newCenterLL.lon;
      this.scheduleRender();
    }

    resetView() {
      this.fitToScope();
      this.scheduleRender();
    }

    resizeCanvas() {
      const w = this.stage.clientWidth || 1;
      const h = this.stage.clientHeight || 1;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      if (this.dotCanvas.width !== Math.round(w * dpr) || this.dotCanvas.height !== Math.round(h * dpr)) {
        this.dotCanvas.width = Math.round(w * dpr);
        this.dotCanvas.height = Math.round(h * dpr);
      }
    }

    scheduleRender() {
      this.needsRender = true;
      if (this.rafId !== null) return;
      this.rafId = window.requestAnimationFrame(() => {
        this.rafId = null;
        if (!this.visible || !this.needsRender) return;
        this.needsRender = false;
        this.render();
      });
    }

    render() {
      const w = this.stage.clientWidth;
      const h = this.stage.clientHeight;
      if (w < 10 || h < 10) return;

      this.resizeCanvas();
      this.renderTiles(w, h);
      this.renderLandmarkOverlay(w, h);
      this.renderBuildings(w, h);
    }

    renderTiles(w, h) {
      const zInt = Math.max(10, Math.min(18, Math.round(this.zoom)));
      const scaleFactor = Math.pow(2, this.zoom - zInt);
      const tilePx = TILE_SIZE * scaleFactor;
      const centerW = latLonToWorld(this.centerLat, this.centerLon, zInt);
      const maxTile = 1 << zInt;

      const halfW = (w / 2) / scaleFactor;
      const halfH = (h / 2) / scaleFactor;

      const minTx = Math.floor((centerW.x - halfW) / TILE_SIZE) - 1;
      const maxTx = Math.floor((centerW.x + halfW) / TILE_SIZE) + 1;
      const minTy = Math.max(0, Math.floor((centerW.y - halfH) / TILE_SIZE) - 1);
      const maxTy = Math.min(maxTile - 1, Math.floor((centerW.y + halfH) / TILE_SIZE) + 1);

      const needed = new Set();

      for (let tx = minTx; tx <= maxTx; tx++) {
        const wrappedX = ((tx % maxTile) + maxTile) % maxTile;
        for (let ty = minTy; ty <= maxTy; ty++) {
          const key = `${zInt}/${wrappedX}/${ty}`;
          needed.add(key);

          let img = this.tileNodes.get(key);
          if (!img) {
            img = document.createElement('img');
            img.className = 'map-tile';
            img.alt = '';
            img.decoding = 'async';
            img.draggable = false;
            img.src = this.getTileUrl(zInt, wrappedX, ty);
            this.tileLayer.appendChild(img);
            this.tileNodes.set(key, img);
          }

          const sx = (tx * TILE_SIZE - centerW.x) * scaleFactor + w / 2;
          const sy = (ty * TILE_SIZE - centerW.y) * scaleFactor + h / 2;
          const sizePx = Math.ceil(tilePx) + 1;
          img.style.width = `${sizePx}px`;
          img.style.height = `${sizePx}px`;
          img.style.transform = `translate3d(${Math.floor(sx)}px, ${Math.floor(sy)}px, 0)`;
        }
      }

      for (const [key, img] of this.tileNodes.entries()) {
        if (!needed.has(key)) {
          img.remove();
          this.tileNodes.delete(key);
        }
      }
    }

    renderLandmarkOverlay(w, h) {
      const lm = this.landmark;
      if (!lm) {
        this.overlayLayer.innerHTML = '';
        return;
      }
      const centerW = latLonToWorld(this.centerLat, this.centerLon, this.zoom);
      const lmW = latLonToWorld(lm.lat, lm.lon, this.zoom);
      const sx = lmW.x - centerW.x + w / 2;
      const sy = lmW.y - centerW.y + h / 2;

      const radiusMeters = this.radiusMi * 1609.344;
      const radiusPx = radiusMeters / metersPerPixel(lm.lat, this.zoom);

      this.overlayLayer.innerHTML =
        `<svg class="map-overlay-svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" aria-hidden="true">` +
          `<circle class="map-radius-circle" cx="${sx.toFixed(1)}" cy="${sy.toFixed(1)}" r="${radiusPx.toFixed(1)}"/>` +
        `</svg>` +
        `<div class="map-landmark-pin" style="transform:translate3d(${sx.toFixed(1)}px, ${sy.toFixed(1)}px, 0)">` +
          `<span class="map-landmark-dot" aria-hidden="true"></span>` +
          `<span class="map-landmark-label">${escapeHtml(lm.name)}</span>` +
        `</div>`;
    }

    renderBuildings(w, h) {
      const z = this.zoom;
      const centerW = latLonToWorld(this.centerLat, this.centerLon, z);
      const scale = TILE_SIZE * Math.pow(2, z);
      const halfW = w / 2;
      const halfH = h / 2;
      const pad = 44;

      // Project visible rows into screen coordinates, separating Active Green vs Grey
      const activeInView = [];
      const greyInView = [];
      const rows = this.rows;

      for (let i = 0; i < rows.length; i++) {
        const r = rows[i];
        if (r.lat === 0 || r.lon === 0) continue;

        const wx = ((r.lon + 180) / 360) * scale;
        const sx = wx - centerW.x + halfW;
        if (sx < -pad || sx > w + pad) continue;

        const sinLat = Math.sin((r.lat * Math.PI) / 180);
        const wy = (0.5 - Math.log((1 + sinLat) / (1 - sinLat)) / (4 * Math.PI)) * scale;
        const sy = wy - centerW.y + halfH;
        if (sy < -pad || sy > h + pad) continue;

        const item = { r, sx, sy };
        if ((r.flags & FLAG_OPEN_LISTING) !== 0) {
          activeInView.push(item);
        } else {
          greyInView.push(item);
        }
      }

      const totalInView = activeInView.length + greyInView.length;

      // Progressive zoom tier:
      // 0 (z < 14): compact price pill ($3.4k)
      // 1 (14 <= z < 16): price + beds ($3.4k · 1–2BR)
      // 2 (z >= 16): exact price + beds + grade ($3,450 · 1–2BR · A)
      const tier = z >= 16 ? 2 : (z >= 14 ? 1 : 0);

      // Draw crisp Canvas density dots for ALL grey buildings in viewport (<1.2ms)
      const ctx = this.dotCanvas.getContext('2d');
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, w, h);

      const isDark = this.isDark();
      const dotR = z >= 15 ? 3.2 : (z >= 13 ? 2.5 : 2.0);
      ctx.fillStyle = isDark ? 'rgba(148, 163, 184, 0.55)' : 'rgba(71, 85, 105, 0.42)';
      ctx.beginPath();
      for (let i = 0; i < greyInView.length; i++) {
        const pt = greyInView[i];
        ctx.moveTo(pt.sx + dotR, pt.sy);
        ctx.arc(pt.sx, pt.sy, dotR, 0, Math.PI * 2);
      }
      ctx.fill();

      // 2D Bounding-Box Collision Culling (Green active cards ALWAYS placed first!)
      const placedBoxes = [];
      const cardChunks = [];
      const cardHeight = tier === 2 ? 28 : 24;
      const charW = 6.9;

      const tryPlace = (pt, isActive, margin) => {
        const r = pt.r;
        const price = formatCompactRent(r.rentMin, r.rentMax, tier === 2) || r.grade;
        const beds = tier >= 1 ? formatBedsMask(r.bedsMask || 0) : '';
        const gradeSuffix = tier === 2 ? r.grade : '';

        let labelText = price;
        if (beds) labelText += ` · ${beds}`;
        if (gradeSuffix) labelText += ` · ${gradeSuffix}`;

        const estW = Math.max(44, Math.ceil(labelText.length * charW + (isActive ? 18 : 16)));
        const left = pt.sx - estW / 2;
        const right = pt.sx + estW / 2;
        const top = pt.sy - cardHeight / 2;
        const bottom = pt.sy + cardHeight / 2;

        // Keep fully inside stage bounds
        if (left < 4 || right > w - 4 || top < 44 || bottom > h - 24) return false;

        for (let j = 0; j < placedBoxes.length; j++) {
          const b = placedBoxes[j];
          if (left - margin < b.r && right + margin > b.l && top - margin < b.b && bottom + margin > b.t) {
            return false;
          }
        }

        placedBoxes.push({ l: left, r: right, t: top, b: bottom });

        const cls = isActive ? 'map-card map-card-active' : 'map-card map-card-est';
        const sel = r.id === this.selectedId ? ' is-selected' : '';
        const gradeSpan = gradeSuffix
          ? `<span class="mc-grade mc-grade-${r.grade.toLowerCase()}">${escapeHtml(gradeSuffix)}</span>`
          : '';
        const bedsSpan = beds ? `<span class="mc-beds">${escapeHtml(beds)}</span>` : '';
        const titleAttr = `${r.addr} (${r.nbhd || r.boroName}) · Grade ${r.grade} (${r.score.toFixed(1)}/100)`;
        const seUrl = typeof window.buildExternalSearchLinks === 'function'
          ? window.buildExternalSearchLinks(r.addr, r.boro, r.zip).streeteasy
          : `https://streeteasy.com/search?utf8=%E2%9C%93&search=${encodeURIComponent(r.addr + ', ' + r.boroName + ', NY ' + (r.zip || ''))}`;

        cardChunks.push(
          `<button type="button" class="${cls}${sel}" data-id="${escapeHtml(r.id)}" data-bbl="${escapeHtml(r.bbl)}" ` +
          `data-tip="${escapeHtml(titleAttr)}" data-se="${escapeHtml(seUrl)}" title="${escapeHtml(titleAttr)}" ` +
          `style="transform:translate3d(${Math.round(pt.sx)}px, ${Math.round(pt.sy)}px, 0) translate(-50%, -50%)">` +
            `<span class="mc-price">${escapeHtml(price)}</span>` +
            bedsSpan +
            gradeSpan +
          `</button>`
        );
        return true;
      };

      // 1. Place GREEN active listing cards first (tighter 4px margin so active deals shine)
      let placedActive = 0;
      const maxActive = 95;
      for (let i = 0; i < activeInView.length && placedActive < maxActive; i++) {
        if (tryPlace(activeInView[i], true, 4)) placedActive++;
      }

      // If any green active listings were collision-culled at low zoom, draw bright emerald dots on canvas!
      if (activeInView.length > placedActive) {
        ctx.fillStyle = isDark ? '#3fb950' : '#15803d';
        ctx.beginPath();
        for (let i = 0; i < activeInView.length; i++) {
          const pt = activeInView[i];
          ctx.moveTo(pt.sx + 4.5, pt.sy);
          ctx.arc(pt.sx, pt.sy, 4.5, 0, Math.PI * 2);
        }
        ctx.fill();
      }

      // 2. Place GREY est. rent cards in remaining collision-free space (generous 8px margin)
      const maxGrey = tier === 2 ? 70 : (tier === 1 ? 52 : 38);
      let placedGrey = 0;
      for (let i = 0; i < greyInView.length && placedGrey < maxGrey; i++) {
        if (tryPlace(greyInView[i], false, 8)) placedGrey++;
      }

      this.cardLayer.innerHTML = cardChunks.join('');

      // Update floating map legend stats
      if (this.legendStatsEl) {
        const activeStr = activeInView.length > 0 ? `${fmtInt.format(activeInView.length)} active · ` : '';
        this.legendStatsEl.textContent = `${activeStr}${fmtInt.format(totalInView)} in view`;
      }
      if (this.legendHintEl) {
        this.legendHintEl.textContent = tier === 0
          ? 'Zoom in for beds & grade'
          : (tier === 1 ? 'Zoom in for exact rent & grade' : 'Block detail');
      }
    }

    // ---- Interaction Events (Pan, Wheel Zoom, Pinch, Click, Hover Tooltip) ----
    bindEvents() {
      const stage = this.stage;

      stage.addEventListener('pointerdown', (e) => {
        if (e.target.closest('.map-controls') || e.target.closest('.map-legend') || e.target.closest('.map-card') || e.target.closest('.map-tooltip')) {
          return;
        }
        stage.setPointerCapture(e.pointerId);
        this.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });

        if (this.pointers.size === 1) {
          this.isDragging = true;
          this.dragMoved = false;
          this.dragStartX = e.clientX;
          this.dragStartY = e.clientY;
          this.dragOriginWorld = latLonToWorld(this.centerLat, this.centerLon, this.zoom);
          stage.classList.add('is-panning');
        } else if (this.pointers.size === 2) {
          this.isDragging = false;
          const pts = Array.from(this.pointers.values());
          this.pinchStartDist = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y) || 1;
          this.pinchStartZoom = this.zoom;
        }
      });

      stage.addEventListener('pointermove', (e) => {
        if (!this.pointers.has(e.pointerId)) return;
        this.pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });

        if (this.pointers.size === 2 && this.pinchStartDist > 0) {
          const pts = Array.from(this.pointers.values());
          const dist = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y);
          const targetZ = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, this.pinchStartZoom + Math.log2(dist / this.pinchStartDist)));
          const rect = stage.getBoundingClientRect();
          const midX = (pts[0].x + pts[1].x) / 2 - rect.left;
          const midY = (pts[0].y + pts[1].y) / 2 - rect.top;
          this.zoomBy(targetZ - this.zoom, midX, midY);
          return;
        }

        if (this.isDragging && this.dragOriginWorld) {
          const dx = e.clientX - this.dragStartX;
          const dy = e.clientY - this.dragStartY;
          if (Math.abs(dx) > 4 || Math.abs(dy) > 4) this.dragMoved = true;
          const nextLL = worldToLatLon(this.dragOriginWorld.x - dx, this.dragOriginWorld.y - dy, this.zoom);
          this.centerLat = clampLat(nextLL.lat);
          this.centerLon = nextLL.lon;
          this.scheduleRender();
        }
      });

      const endPointer = (e) => {
        this.pointers.delete(e.pointerId);
        if (this.pointers.size === 0) {
          this.isDragging = false;
          this.dragOriginWorld = null;
          stage.classList.remove('is-panning');
        }
      };

      stage.addEventListener('pointerup', endPointer);
      stage.addEventListener('pointercancel', endPointer);

      stage.addEventListener('wheel', (e) => {
        e.preventDefault();
        const rect = stage.getBoundingClientRect();
        const delta = e.deltaY < 0 ? 0.65 : -0.65;
        this.zoomBy(delta, e.clientX - rect.left, e.clientY - rect.top);
      }, { passive: false });

      // Double-click to zoom in smoothly
      stage.addEventListener('dblclick', (e) => {
        if (e.target.closest('.map-card') || e.target.closest('.map-controls')) return;
        const rect = stage.getBoundingClientRect();
        this.zoomBy(1.2, e.clientX - rect.left, e.clientY - rect.top);
      });

      // Card click -> pin preview bar with StreetEasy quick-link + open Inspector Drawer
      this.cardLayer.addEventListener('click', (e) => {
        const btn = e.target.closest('.map-card');
        if (!btn) return;
        e.stopPropagation();
        this.showTooltipForCard(btn);
        if (this.onSelectBuilding) {
          this.onSelectBuilding(btn.dataset.id, btn.dataset.bbl);
        }
      });

      // Hover preview bar with direct StreetEasy quick-link (stops propagation cleanly)
      this.cardLayer.addEventListener('pointerover', (e) => {
        const btn = e.target.closest('.map-card');
        if (!btn) return;
        this.showTooltipForCard(btn);
      });

      if (this.tooltipEl) {
        this.tooltipEl.addEventListener('click', (e) => {
          if (e.target.closest('.map-tip-link')) {
            e.stopPropagation();
          }
        });
      }

      window.addEventListener('resize', () => {
        if (this.visible) this.scheduleRender();
      }, { passive: true });
    }

    showTooltipForCard(btn) {
      if (!this.tooltipEl || !btn) return;
      const tip = btn.dataset.tip || '';
      const se = btn.dataset.se || '';
      const linkHtml = se
        ? `<a class="map-tip-link" href="${escapeHtml(se)}" target="_blank" rel="noopener noreferrer">StreetEasy ↗</a>`
        : '';
      this.tooltipEl.innerHTML = `<span class="map-tip-text">${escapeHtml(tip)}</span>${linkHtml}`;
      this.tooltipEl.hidden = false;
    }
  }

  window.RentStableMap = {
    create(opts) {
      return new ApartmentMap(opts);
    },
  };
})();
