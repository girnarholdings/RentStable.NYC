/* ==========================================================================
   RentStable.NYC — Geospatial Apartment Map (v0.6, Vendored Leaflet 1.9.4)
   Esri World Street Map + Synchronized <canvas> density dots + Native L.circle
   walking radius + Priority 2D collision-culled green/grey rent pills
   ========================================================================== */

'use strict';

(() => {
  const MIN_ZOOM = 10;
  const MAX_ZOOM = 19;
  const FLAG_OPEN_LISTING = 1 << 10; // 1024
  const ESRI_TILE_URL = 'https://server.arcgisonline.com/ArcGIS/rest/services/World_Street_Map/MapServer/tile/{z}/{y}/{x}';

  // Bounds generously framing all 5 boroughs + NJ/LI context while preventing ocean/upstate drift
  const NYC_MAX_BOUNDS = [
    [40.35, -74.55],
    [41.12, -73.45],
  ];

  const BORO_VIEWS = {
    all: { lat: 40.725, lon: -73.945, zoomDesktop: 11, zoomMobile: 11 },
    mn:  { lat: 40.768, lon: -73.972, zoomDesktop: 13, zoomMobile: 12 },
    bk:  { lat: 40.655, lon: -73.950, zoomDesktop: 12, zoomMobile: 12 },
    bx:  { lat: 40.848, lon: -73.882, zoomDesktop: 12, zoomMobile: 12 },
    qn:  { lat: 40.732, lon: -73.845, zoomDesktop: 12, zoomMobile: 11 },
    si:  { lat: 40.582, lon: -74.142, zoomDesktop: 12, zoomMobile: 11 },
  };

  const fmtUsd = new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD', maximumFractionDigits: 0 });
  const fmtInt = new Intl.NumberFormat('en-US', { maximumFractionDigits: 0 });

  // Offscreen canvas context for exact monospace pill width measurement (<0.08ms/frame)
  const measureCanvas = document.createElement('canvas');
  const measureCtx = measureCanvas.getContext('2d');
  if (measureCtx) {
    measureCtx.font = '700 12px ui-monospace, SFMono-Regular, "Liberation Mono", Menlo, Consolas, monospace';
  }

  function measureMonoWidth(text) {
    if (!text) return 0;
    if (!measureCtx) return text.length * 7.4;
    return measureCtx.measureText(text).width;
  }

  function prefersReducedMotion() {
    return Boolean(window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches);
  }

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

  class ApartmentMap {
    constructor(opts) {
      this.stage = opts.stage;
      this.tileHost = opts.tileLayer;
      this.legacyDotCanvas = opts.dotCanvas;
      this.legacyOverlayLayer = opts.overlayLayer;
      this.legacyCardLayer = opts.cardLayer;
      this.tooltipEl = opts.tooltipEl;
      this.legendStatsEl = opts.legendStatsEl;
      this.legendHintEl = opts.legendHintEl;
      this.onSelectBuilding = opts.onSelectBuilding;

      this.rows = [];
      this.rowLats = new Float64Array(0);
      this.rowLons = new Float64Array(0);
      this.rowById = new Map();

      this.activeBoro = 'mn';
      this.landmark = null;
      this.radiusMi = 0.5;
      this.selectedId = null;
      this.hoveredId = null;
      this.visible = false;
      this.pendingFit = false;
      this.isZoomAnimating = false;
      this.lastStageW = 0;
      this.lastStageH = 0;
      this.lastTheme = this.isDark() ? 'dark' : 'light';

      // Drag-vs-click guard state (prevents accidental drawer opens after panning/pinching)
      this.pointerDownPos = null;
      this.pointerMoved = false;
      this.lastGestureTs = 0;

      // Keyed DOM pool for collision-culled price cards
      this.cardDomMap = new Map();
      this.placedCardEntries = [];
      this.radiusCircle = null;
      this.landmarkMarker = null;

      // Canvas density dot state
      this.dotsCanvas = null;
      this.dotsTopLeftLatLng = null;
      this.dotsDrawnZoom = null;

      this.rafId = null;
      this.initLeaflet();
    }

    isDark() {
      return document.documentElement.getAttribute('data-theme') === 'dark';
    }

    isMobileViewport() {
      return (this.stage && this.stage.clientWidth > 0 && this.stage.clientWidth < 768)
        || window.innerWidth < 768;
    }

    initLeaflet() {
      const L = window.L;
      if (!L || !this.tileHost) return;

      // Hard inline guarantees so legacy sibling layers or stale CSS can NEVER block map input
      this.tileHost.style.pointerEvents = 'auto';
      this.tileHost.style.zIndex = '1';
      for (const legacyEl of [this.legacyDotCanvas, this.legacyOverlayLayer, this.legacyCardLayer]) {
        if (legacyEl) {
          legacyEl.style.pointerEvents = 'none';
          legacyEl.style.display = 'none';
        }
      }

      const reduced = prefersReducedMotion();
      this.lmap = L.map(this.tileHost, {
        center: [BORO_VIEWS.mn.lat, BORO_VIEWS.mn.lon],
        zoom: this.isMobileViewport() ? BORO_VIEWS.mn.zoomMobile : BORO_VIEWS.mn.zoomDesktop,
        minZoom: MIN_ZOOM,
        maxZoom: MAX_ZOOM,
        zoomSnap: 0.25,
        zoomDelta: 1,
        maxBounds: NYC_MAX_BOUNDS,
        maxBoundsViscosity: 0.85,
        zoomControl: false,
        attributionControl: false,
        inertia: !reduced,
        inertiaDeceleration: 3000,
        inertiaMaxSpeed: 1800,
        scrollWheelZoom: true,
        wheelPxPerZoomLevel: 60,
        wheelDebounceTime: 35,
        touchZoom: true,
        bounceAtZoomLimits: false,
        doubleClickZoom: true,
        boxZoom: true,
        keyboard: true,
        zoomAnimation: !reduced,
        fadeAnimation: !reduced,
        markerZoomAnimation: !reduced,
      });

      window.__rsMap = this.lmap;

      this.baseTiles = L.tileLayer(ESRI_TILE_URL, {
        minZoom: MIN_ZOOM,
        maxZoom: MAX_ZOOM,
        maxNativeZoom: 19,
        tileSize: 256,
        keepBuffer: 4,
        updateWhenIdle: false,
        updateWhenZooming: false,
      }).addTo(this.lmap);

      // Hide decorative internal Leaflet panes from screen readers; cardsPane holds accessible <button>s
      for (const paneName of ['tilePane', 'overlayPane', 'shadowPane', 'markerPane']) {
        const p = this.lmap.getPane(paneName);
        if (p) p.setAttribute('aria-hidden', 'true');
      }

      // Dedicated <canvas> density-dot pane (above L.circle, below HTML rent cards)
      this.dotsPane = this.lmap.createPane('dotsPane');
      this.dotsPane.style.zIndex = '420';
      this.dotsPane.style.pointerEvents = 'none';
      this.dotsPane.setAttribute('aria-hidden', 'true');

      this.dotsCanvas = document.createElement('canvas');
      this.dotsCanvas.className = 'map-leaflet-dots leaflet-zoom-animated';
      this.dotsCanvas.setAttribute('aria-hidden', 'true');
      this.dotsPane.appendChild(this.dotsCanvas);

      // Dedicated interactive price-card pane (container itself is pointer-events: none; only cards are auto)
      this.cardsPane = this.lmap.createPane('cardsPane');
      this.cardsPane.style.zIndex = '620';
      this.cardsPane.style.pointerEvents = 'none';

      this.bindEvents();
    }

    bindEvents() {
      const lmap = this.lmap;
      if (!lmap) return;

      const markGesture = () => {
        this.lastGestureTs = performance.now();
      };

      lmap.on('dragstart', () => {
        this.pointerMoved = true;
        markGesture();
      });
      lmap.on('drag', markGesture);
      lmap.on('dragend', markGesture);

      lmap.on('zoomstart', () => {
        this.isZoomAnimating = true;
        markGesture();
      });

      lmap.on('zoomanim', (ev) => {
        this.onZoomAnim(ev);
      });

      lmap.on('zoomend', () => {
        this.isZoomAnimating = false;
        markGesture();
        this.scheduleRender();
      });

      lmap.on('moveend viewreset', () => {
        if (!this.isZoomAnimating) {
          this.scheduleRender();
        }
      });

      // Clicking empty map space dismisses any non-selected hover preview cleanly
      lmap.on('click', () => {
        if (this.pointerMoved || performance.now() - this.lastGestureTs < 120) return;
        if (!this.selectedId) {
          this.hoveredId = null;
          this.hideTooltip();
        }
      });

      // Pointer travel guard on stage so dragging starting on a .map-card NEVER misfires click
      this.stage.addEventListener('pointerdown', (e) => {
        this.pointerDownPos = { x: e.clientX, y: e.clientY };
        this.pointerMoved = false;
      }, { passive: true });

      this.stage.addEventListener('pointermove', (e) => {
        if (!this.pointerDownPos || this.pointerMoved) return;
        const dx = e.clientX - this.pointerDownPos.x;
        const dy = e.clientY - this.pointerDownPos.y;
        if (dx * dx + dy * dy > 25) { // > 5px pointer travel = pan/pinch gesture, not click
          this.pointerMoved = true;
          this.lastGestureTs = performance.now();
        }
      }, { passive: true });

      const clearPointer = () => {
        this.pointerDownPos = null;
      };
      this.stage.addEventListener('pointerup', clearPointer, { passive: true });
      this.stage.addEventListener('pointercancel', clearPointer, { passive: true });

      // Card click -> suppress if drag/pinch occurred; otherwise open Inspector Drawer cleanly
      this.cardsPane.addEventListener('click', (e) => {
        const btn = e.target.closest('.map-card');
        if (!btn) return;
        e.stopPropagation();

        // Keyboard Enter/Space activation has e.detail === 0; pointer clicks check drag guard
        const isKeyboardActivate = e.detail === 0;
        if (!isKeyboardActivate && (this.pointerMoved || performance.now() - this.lastGestureTs < 120)) {
          e.preventDefault();
          return;
        }

        const id = btn.dataset.id;
        const bbl = btn.dataset.bbl;
        const row = this.rowById.get(id);
        if (row) this.showTooltipForRow(row);
        if (this.onSelectBuilding && id && bbl) {
          this.onSelectBuilding(id, bbl);
        }
      });

      // Prevent double-clicking a card from zooming map underneath the modal drawer
      this.cardsPane.addEventListener('dblclick', (e) => {
        if (e.target.closest('.map-card')) {
          e.stopPropagation();
        }
      });

      // Fine-pointer hover preview with live StreetEasy deep-link
      this.cardsPane.addEventListener('pointerover', (e) => {
        if (e.pointerType === 'touch' || this.pointerMoved) return;
        const btn = e.target.closest('.map-card');
        if (!btn) return;
        const row = this.rowById.get(btn.dataset.id);
        if (row) {
          this.hoveredId = row.id;
          this.showTooltipForRow(row);
        }
      });

      this.cardsPane.addEventListener('focusin', (e) => {
        const btn = e.target.closest('.map-card');
        if (!btn) return;
        const row = this.rowById.get(btn.dataset.id);
        if (row) this.showTooltipForRow(row);
      });

      if (this.tooltipEl) {
        this.tooltipEl.addEventListener('click', (e) => {
          e.stopPropagation();
        });
      }

      // Forward wheel scroll over HUD overlays (.map-controls / .map-tooltip) straight into Leaflet wheel zoom
      this.stage.addEventListener('wheel', (e) => {
        if (!this.tileHost.contains(e.target) && lmap.scrollWheelZoom && lmap.scrollWheelZoom._onWheelScroll) {
          lmap.scrollWheelZoom._onWheelScroll(e);
        }
      }, { passive: false });

      // Native macOS Safari trackpad two-finger pinch-to-zoom (WebKit GestureEvent)
      let gestureStartZoom = null;
      let gestureAnchor = null;
      this.stage.addEventListener('gesturestart', (e) => {
        e.preventDefault();
        this.pointerMoved = true;
        markGesture();
        lmap._stop();
        gestureStartZoom = lmap.getZoom();
        const rect = this.tileHost.getBoundingClientRect();
        gestureAnchor = window.L.point(
          (typeof e.clientX === 'number' ? e.clientX : rect.left + rect.width / 2) - rect.left,
          (typeof e.clientY === 'number' ? e.clientY : rect.top + rect.height / 2) - rect.top
        );
      }, { passive: false });

      this.stage.addEventListener('gesturechange', (e) => {
        if (gestureStartZoom === null) return;
        e.preventDefault();
        markGesture();
        const scale = Number(e.scale) || 1;
        const nextZ = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, gestureStartZoom + Math.log2(scale)));
        lmap.setZoomAround(gestureAnchor, nextZ, { animate: false });
      }, { passive: false });

      this.stage.addEventListener('gestureend', (e) => {
        e.preventDefault();
        gestureStartZoom = null;
        gestureAnchor = null;
        markGesture();
        this.scheduleRender();
      }, { passive: false });

      // Automatic invalidateSize on container resize (List <-> Map toggle, orientation flip, window resize)
      if (typeof window.ResizeObserver === 'function') {
        this.resizeObserver = new ResizeObserver(() => {
          if (!this.visible || !this.lmap) return;
          const cw = this.stage.clientWidth;
          const ch = this.stage.clientHeight;
          if (cw < 20 || ch < 20) return;
          if (cw === this.lastStageW && ch === this.lastStageH && !this.pendingFit) return;
          this.lastStageW = cw;
          this.lastStageH = ch;
          this.lmap.invalidateSize({ animate: false, pan: false });
          if (this.pendingFit) {
            this.fitToScope(false);
          }
          if (!this.isZoomAnimating) {
            this.renderScene();
          }
        });
        this.resizeObserver.observe(this.stage);
      } else {
        window.addEventListener('resize', () => {
          if (!this.visible || !this.lmap) return;
          this.lmap.invalidateSize({ animate: false, pan: false });
          if (!this.isZoomAnimating) {
            this.renderScene();
          }
        }, { passive: true });
      }
    }

    onZoomAnim(ev) {
      const lmap = this.lmap;
      const L = window.L;
      if (!lmap || !L) return;

      // 1. Scale & translate <canvas> density dots in exact lockstep with Esri tiles
      if (this.dotsCanvas && this.dotsTopLeftLatLng && this.dotsDrawnZoom !== null) {
        const scale = lmap.getZoomScale(ev.zoom, this.dotsDrawnZoom);
        const offset = lmap._latLngToNewLayerPoint(this.dotsTopLeftLatLng, ev.zoom, ev.center);
        L.DomUtil.setTransform(this.dotsCanvas, offset, scale);
      }

      // 2. Glide placed HTML price cards to new zoomed layerPoints without blurring card text
      for (let i = 0; i < this.placedCardEntries.length; i++) {
        const entry = this.placedCardEntries[i];
        const nextPos = lmap._latLngToNewLayerPoint(entry.latLng, ev.zoom, ev.center).round();
        L.DomUtil.setPosition(entry.el, nextPos);
      }
    }

    setVisible(isVis) {
      this.visible = Boolean(isVis);
      if (!this.lmap) return;
      if (this.visible) {
        this.lmap.invalidateSize({ animate: false, pan: false });
        if (this.pendingFit) {
          this.fitToScope(false);
        }
        this.scheduleRender();
      }
    }

    invalidateSize() {
      if (!this.lmap || !this.visible) return;
      this.lmap.invalidateSize({ animate: false, pan: false });
      if (!this.isZoomAnimating) {
        this.scheduleRender();
      }
    }

    setThemeChanged() {
      const next = this.isDark() ? 'dark' : 'light';
      if (next !== this.lastTheme) {
        this.lastTheme = next;
        this.syncLandmarkOverlay();
        if (this.visible) this.scheduleRender();
      }
    }

    setSelectedId(id) {
      this.selectedId = id || null;
      if (this.selectedId) {
        const row = this.rowById.get(this.selectedId);
        if (row) this.showTooltipForRow(row);
      } else if (!this.hoveredId) {
        this.hideTooltip();
      }
      if (this.visible) this.scheduleRender();
    }

    setData({ rows, boro, landmark, radiusMi, shouldFit }) {
      this.rows = Array.isArray(rows) ? rows : [];
      this.activeBoro = boro || 'mn';
      this.landmark = landmark || null;
      this.radiusMi = Number(radiusMi) || 0.5;

      this.prepareRowCoordinates();
      this.syncLandmarkOverlay();

      // Clear stale tooltip if previous building is no longer in filtered set
      const activeTipId = this.selectedId || this.hoveredId;
      if (activeTipId && !this.rowById.has(activeTipId)) {
        this.hoveredId = null;
        this.hideTooltip();
      } else if (activeTipId) {
        const row = this.rowById.get(activeTipId);
        if (row) this.showTooltipForRow(row);
      }

      if (shouldFit) {
        this.fitToScope(false);
      }
      if (this.visible) {
        this.scheduleRender();
      }
    }

    // Spread multi-building superblock campuses (e.g. StuyTown, PCV, Parkchester, Glen Oaks)
    // that share an identical 1e-4 PLUTO lot centroid across a compact golden-angle campus spiral
    // without mutating row.lat / row.lon owned by app.js.
    prepareRowCoordinates() {
      const rows = this.rows;
      const n = rows.length;
      this.rowLats = new Float64Array(n);
      this.rowLons = new Float64Array(n);
      this.rowById.clear();

      const coordCounts = new Map();
      for (let i = 0; i < n; i++) {
        const r = rows[i];
        this.rowById.set(r.id, r);
        if (r.lat === 0 || r.lon === 0) continue;
        const key = `${Math.round(r.lat * 10000)},${Math.round(r.lon * 10000)}`;
        coordCounts.set(key, (coordCounts.get(key) || 0) + 1);
      }

      const coordSeen = new Map();
      // Pass 1: active open listings claim center & inner spiral slots on shared campus lots
      // Pass 2: remaining buildings claim outer campus slots
      for (let pass = 0; pass < 2; pass++) {
        for (let i = 0; i < n; i++) {
          const r = rows[i];
          if (r.lat === 0 || r.lon === 0) continue;
          const isActive = (r.flags & FLAG_OPEN_LISTING) !== 0;
          if ((pass === 0) !== isActive) continue;

          const key = `${Math.round(r.lat * 10000)},${Math.round(r.lon * 10000)}`;
          const totalAtLot = coordCounts.get(key) || 1;
          if (totalAtLot <= 1) {
            this.rowLats[i] = r.lat;
            this.rowLons[i] = r.lon;
            continue;
          }

          const idx = coordSeen.get(key) || 0;
          coordSeen.set(key, idx + 1);
          if (idx === 0) {
            this.rowLats[i] = r.lat;
            this.rowLons[i] = r.lon;
          } else {
            const theta = idx * 2.399963229728653; // golden angle (rad)
            const distM = Math.min(115, 13.5 * Math.sqrt(idx));
            const dLat = (distM * Math.sin(theta)) / 111132;
            const dLon = (distM * Math.cos(theta)) / (111320 * Math.cos((r.lat * Math.PI) / 180));
            this.rowLats[i] = r.lat + dLat;
            this.rowLons[i] = r.lon + dLon;
          }
        }
      }
    }

    syncLandmarkOverlay() {
      const L = window.L;
      if (!this.lmap || !L) return;

      if (!this.landmark) {
        if (this.radiusCircle) {
          this.radiusCircle.remove();
          this.radiusCircle = null;
        }
        if (this.landmarkMarker) {
          this.landmarkMarker.remove();
          this.landmarkMarker = null;
        }
        return;
      }

      const lm = this.landmark;
      const radiusMeters = this.radiusMi * 1609.344;
      const isDark = this.isDark();
      const strokeColor = isDark ? '#58a6ff' : '#1849a9';
      const fillOpacity = isDark ? 0.12 : 0.08;

      if (!this.radiusCircle) {
        this.radiusCircle = L.circle([lm.lat, lm.lon], {
          radius: radiusMeters,
          color: strokeColor,
          weight: 1.75,
          dashArray: '6 4',
          fillColor: strokeColor,
          fillOpacity,
          interactive: false,
        }).addTo(this.lmap);
      } else {
        this.radiusCircle.setLatLng([lm.lat, lm.lon]);
        this.radiusCircle.setRadius(radiusMeters);
        this.radiusCircle.setStyle({
          color: strokeColor,
          fillColor: strokeColor,
          fillOpacity,
        });
      }

      const pinHtml =
        `<div class="map-landmark-pin">` +
          `<span class="map-landmark-dot" aria-hidden="true"></span>` +
          `<span class="map-landmark-label">${escapeHtml(lm.name)}</span>` +
        `</div>`;

      const icon = L.divIcon({
        className: 'map-landmark-marker',
        iconSize: [0, 0],
        iconAnchor: [0, 0],
        html: pinHtml,
      });

      if (!this.landmarkMarker) {
        this.landmarkMarker = L.marker([lm.lat, lm.lon], {
          icon,
          interactive: false,
          keyboard: false,
        }).addTo(this.lmap);
      } else {
        this.landmarkMarker.setLatLng([lm.lat, lm.lon]);
        this.landmarkMarker.setIcon(icon);
      }
    }

    fitToScope(animate = false) {
      if (!this.lmap || !this.stage) return;
      if (this.stage.clientWidth < 20 || this.stage.clientHeight < 20) {
        this.pendingFit = true;
        return;
      }

      this.pendingFit = false;
      this.lmap.invalidateSize({ animate: false, pan: false });

      const useAnim = Boolean(animate) && !prefersReducedMotion();
      const isMob = this.isMobileViewport();
      const padTL = isMob ? [18, 66] : [28, 56];
      const padBR = isMob ? [58, 56] : [68, 42];

      // 1. Landmark walking-radius fit
      if (this.landmark) {
        const lm = this.landmark;
        const rMeters = this.radiusMi * 1609.344;
        const dLat = rMeters / 111132;
        const dLon = rMeters / (111320 * Math.cos((lm.lat * Math.PI) / 180));
        this.lmap.fitBounds(
          [
            [lm.lat - dLat, lm.lon - dLon],
            [lm.lat + dLat, lm.lon + dLon],
          ],
          { paddingTopLeft: padTL, paddingBottomRight: padBR, maxZoom: 16, animate: useAnim }
        );
        return;
      }

      // 2. Filtered subset bounding-box fit (neighborhood, search query, open listings, etc.)
      const rows = this.rows;
      const isUnfilteredStatenIsland = this.activeBoro === 'si' && rows.length >= 440;
      if (rows.length > 0 && rows.length <= 2500 && !isUnfilteredStatenIsland) {
        let minLat = 90;
        let maxLat = -90;
        let minLon = 180;
        let maxLon = -180;
        let valid = 0;

        for (let i = 0; i < rows.length; i++) {
          const lat = this.rowLats[i];
          const lon = this.rowLons[i];
          if (lat === 0 || lon === 0) continue;
          if (lat < minLat) minLat = lat;
          if (lat > maxLat) maxLat = lat;
          if (lon < minLon) minLon = lon;
          if (lon > maxLon) maxLon = lon;
          valid++;
        }

        if (valid === 1) {
          this.lmap.setView([minLat, minLon], 17, { animate: useAnim });
          return;
        }
        if (valid > 1) {
          this.lmap.fitBounds(
            [
              [minLat, minLon],
              [maxLat, maxLon],
            ],
            { paddingTopLeft: padTL, paddingBottomRight: padBR, maxZoom: 16, animate: useAnim }
          );
          return;
        }
      }

      // 3. Default borough view
      const preset = BORO_VIEWS[this.activeBoro] || BORO_VIEWS.mn;
      const z = isMob ? preset.zoomMobile : preset.zoomDesktop;
      this.lmap.setView([preset.lat, preset.lon], z, { animate: useAnim });
    }

    zoomBy(delta) {
      if (!this.lmap || !delta) return;
      const base = (this.lmap._animatingZoom && typeof this.lmap._animateToZoom === 'number')
        ? this.lmap._animateToZoom
        : this.lmap.getZoom();
      if (this.lmap._animatingZoom && typeof this.lmap._onZoomTransitionEnd === 'function') {
        this.lmap._onZoomTransitionEnd();
      }
      this.lmap._stop();
      this.isZoomAnimating = false;
      const rawTarget = delta > 0
        ? Math.floor(base + 0.05) + Math.max(1, Math.round(delta))
        : Math.ceil(base - 0.05) - Math.max(1, Math.round(-delta));
      const target = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, rawTarget));
      if (Math.abs(target - this.lmap.getZoom()) < 0.01) return;
      this.lmap.setZoom(target, { animate: !prefersReducedMotion() });
    }

    getZoom() {
      return this.lmap ? this.lmap.getZoom() : 0;
    }

    getCenter() {
      return this.lmap ? this.lmap.getCenter() : { lat: 0, lng: 0 };
    }

    resetView() {
      this.fitToScope(true);
    }

    scheduleRender() {
      if (this.rafId !== null) return;
      this.rafId = window.requestAnimationFrame(() => {
        this.rafId = null;
        if (!this.visible || !this.lmap || this.isZoomAnimating) return;
        this.renderScene();
      });
    }

    collectChromeBoxes(w, h) {
      const boxes = [];
      const stageRect = this.stage.getBoundingClientRect();
      if (stageRect.width <= 0 || stageRect.height <= 0) return boxes;

      const selectors = ['.map-legend', '.map-controls', '.map-attribution', '.map-landmark-pin'];
      for (const sel of selectors) {
        const el = this.stage.querySelector(sel);
        if (!el || el.hidden) continue;
        const r = el.getBoundingClientRect();
        if (r.width <= 0 || r.height <= 0) continue;
        boxes.push({
          l: r.left - stageRect.left - 6,
          r: r.right - stageRect.left + 6,
          t: r.top - stageRect.top - 6,
          b: r.bottom - stageRect.top + 6,
        });
      }

      // Reserve bottom preview tooltip band so hovering a card never covers any placed card
      if (w < 768) {
        boxes.push({ l: 0, r: w, t: h - 70, b: h });
      } else {
        boxes.push({ l: 0, r: Math.min(596, w - 150), t: h - 46, b: h });
      }

      return boxes;
    }

    renderScene() {
      const L = window.L;
      const lmap = this.lmap;
      if (!L || !lmap) return;

      const size = lmap.getSize();
      const w = size.x;
      const h = size.y;
      if (w < 20 || h < 20) return;

      const zoom = lmap.getZoom();
      // Progressive zoom detail tiers:
      // 0 (z < 14): compact rent ($3.7k)
      // 1 (14 <= z <= 15): rent + beds ($5.3k · Stu–1BR)
      // 2 (z >= 16): exact rent + beds + grade ($4,731 · 1–2BR · A)
      const tier = zoom >= 16 ? 2 : (zoom >= 14 ? 1 : 0);

      // Padded canvas bounds (25% overscan so pan drags show dots immediately without blank edges)
      const padX = Math.round(w * 0.25);
      const padY = Math.round(h * 0.25);
      const canvasW = w + padX * 2;
      const canvasH = h + padY * 2;

      const topLeftContainer = L.point(-padX, -padY);
      const topLeftLayer = lmap.containerPointToLayerPoint(topLeftContainer);
      this.dotsTopLeftLatLng = lmap.layerPointToLatLng(topLeftLayer);
      this.dotsDrawnZoom = zoom;
      L.DomUtil.setPosition(this.dotsCanvas, topLeftLayer);

      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const targetPxW = Math.round(canvasW * dpr);
      const targetPxH = Math.round(canvasH * dpr);
      if (this.dotsCanvas.width !== targetPxW || this.dotsCanvas.height !== targetPxH) {
        this.dotsCanvas.width = targetPxW;
        this.dotsCanvas.height = targetPxH;
        this.dotsCanvas.style.width = `${canvasW}px`;
        this.dotsCanvas.style.height = `${canvasH}px`;
      }

      // Fast integer-exact EPSG:3857 projection matching L.Map.prototype.latLngToLayerPoint
      const boundsPad = lmap.getBounds().pad(0.3);
      const minLat = boundsPad.getSouth();
      const maxLat = boundsPad.getNorth();
      const minLon = boundsPad.getWest();
      const maxLon = boundsPad.getEast();

      const scale = 256 * Math.pow(2, zoom);
      const pixelOrigin = lmap.getPixelOrigin();
      const panePos = lmap._getMapPanePos();
      const degToRad = Math.PI / 180;
      const fourPi = 4 * Math.PI;

      const rows = this.rows;
      const rowLats = this.rowLats;
      const rowLons = this.rowLons;

      const activeInView = [];
      const greyInView = [];
      const activeDotsPad = [];
      const greyDotsPad = [];
      let selectedCandidate = null;

      for (let i = 0; i < rows.length; i++) {
        const lat = rowLats[i];
        if (lat < minLat || lat > maxLat) continue;
        const lon = rowLons[i];
        if (lon < minLon || lon > maxLon) continue;

        const wx = Math.round(((lon + 180) / 360) * scale);
        const sinLat = Math.sin(lat * degToRad);
        const wy = Math.round((0.5 - Math.log((1 + sinLat) / (1 - sinLat)) / fourPi) * scale);

        const lx = wx - pixelOrigin.x;
        const ly = wy - pixelOrigin.y;
        const cx = lx + panePos.x;
        const cy = ly + panePos.y;

        if (cx < -padX || cx > w + padX || cy < -padY || cy > h + padY) continue;

        const r = rows[i];
        const isActive = (r.flags & FLAG_OPEN_LISTING) !== 0;
        const pt = { r, lat, lon, lx, ly, cx, cy, isActive };

        if (isActive) {
          activeDotsPad.push(pt);
        } else {
          greyDotsPad.push(pt);
        }

        if (cx >= 0 && cx <= w && cy >= 0 && cy <= h) {
          if (r.id === this.selectedId) {
            selectedCandidate = pt;
          }
          if (isActive) {
            activeInView.push(pt);
          } else {
            greyInView.push(pt);
          }
        }
      }

      const totalInView = activeInView.length + greyInView.length;

      // Seed 2D collision boxes with exact UI chrome rectangles (.map-legend, .map-controls, etc.)
      const chromeBoxes = this.collectChromeBoxes(w, h);
      const placedBoxes = chromeBoxes.slice();
      const chosen = [];
      const chosenIds = new Set();

      const cardH = tier === 2 ? 28 : 26;
      const isMob = w < 768;

      const tryCandidate = (pt, margin) => {
        const r = pt.r;
        if (chosenIds.has(r.id)) return false;

        const price = formatCompactRent(r.rentMin, r.rentMax, tier === 2) || r.grade;
        const beds = tier >= 1 ? formatBedsMask(r.bedsMask || 0) : '';
        const gradeSuffix = tier === 2 ? r.grade : '';

        // Exact width estimate from measured monospace glyphs + padding + gaps + grade chip
        let estW = 22 + measureMonoWidth(price);
        if (beds) {
          estW += 8 + measureMonoWidth('·') + measureMonoWidth(beds);
        }
        if (gradeSuffix) {
          estW += 8 + measureMonoWidth('·') + 21;
        }
        estW = Math.max(46, Math.ceil(estW + 4));

        const left = pt.cx - estW / 2;
        const right = pt.cx + estW / 2;
        const top = pt.cy - cardH / 2;
        const bottom = pt.cy + cardH / 2;

        if (left < 14 || right > w - 14 || top < 14 || bottom > h - 14) return false;

        for (let j = 0; j < placedBoxes.length; j++) {
          const b = placedBoxes[j];
          if (left - margin < b.r && right + margin > b.l && top - margin < b.b && bottom + margin > b.t) {
            return false;
          }
        }

        placedBoxes.push({ l: left, r: right, t: top, b: bottom });
        chosenIds.add(r.id);
        chosen.push({ pt, price, beds, gradeSuffix, cardH });
        return true;
      };

      // 0. Always prioritize currently selected building if inside viewport
      if (selectedCandidate) {
        tryCandidate(selectedCandidate, 4);
      }

      // 1. Place GREEN active listing cards first
      const maxActive = isMob ? 36 : 95;
      let placedActive = selectedCandidate && selectedCandidate.isActive && chosenIds.has(selectedCandidate.r.id) ? 1 : 0;
      for (let i = 0; i < activeInView.length && placedActive < maxActive; i++) {
        if (tryCandidate(activeInView[i], 5)) placedActive++;
      }

      // 2. Place GREY est-rent cards in remaining collision-free space
      const maxGrey = isMob
        ? (tier === 2 ? 24 : (tier === 1 ? 18 : 14))
        : (tier === 2 ? 72 : (tier === 1 ? 54 : 40));
      let placedGrey = selectedCandidate && !selectedCandidate.isActive && chosenIds.has(selectedCandidate.r.id) ? 1 : 0;
      for (let i = 0; i < greyInView.length && placedGrey < maxGrey; i++) {
        if (tryCandidate(greyInView[i], 8)) placedGrey++;
      }

      // Mount / update keyed DOM buttons in cardsPane
      const nextIds = new Set();
      for (let i = 0; i < chosen.length; i++) {
        const item = chosen[i];
        const r = item.pt.r;
        nextIds.add(r.id);

        let btn = this.cardDomMap.get(r.id);
        const isSel = r.id === this.selectedId;
        const cls = `map-card leaflet-zoom-animated ${item.pt.isActive ? 'map-card-active' : 'map-card-est'}${tier === 2 ? ' map-card-t2' : ''}${isSel ? ' is-selected' : ''}`;
        const renderKey = `${tier}|${item.price}|${item.beds}|${item.gradeSuffix}|${isSel ? 1 : 0}|${item.pt.isActive ? 1 : 0}`;

        if (!btn) {
          btn = document.createElement('button');
          btn.type = 'button';
          btn.style.pointerEvents = 'auto';
          btn.dataset.id = r.id;
          btn.dataset.bbl = r.bbl;
          this.cardsPane.appendChild(btn);
          this.cardDomMap.set(r.id, btn);
        }

        if (btn.dataset.rk !== renderKey) {
          btn.className = cls;
          btn.dataset.rk = renderKey;
          const titleText = `${r.addr} (${r.nbhd || r.boroName}) · Grade ${r.grade} (${r.score.toFixed(1)}/100)`;
          btn.setAttribute('aria-label', `${titleText} · ${item.price}`);

          const bedsHtml = item.beds
            ? `<span class="mc-sep" aria-hidden="true"> · </span><span class="mc-beds">${escapeHtml(item.beds)}</span>`
            : '';
          const gradeHtml = item.gradeSuffix
            ? `<span class="mc-sep" aria-hidden="true"> · </span><span class="mc-grade mc-grade-${r.grade.toLowerCase()}">${escapeHtml(item.gradeSuffix)}</span>`
            : '';
          btn.innerHTML = `<span class="mc-price">${escapeHtml(item.price)}</span>${bedsHtml}${gradeHtml}`;
        }

        L.DomUtil.setPosition(btn, L.point(item.pt.lx, item.pt.ly));
        item.el = btn;
      }

      // Remove stale DOM cards no longer in view
      for (const [id, btn] of this.cardDomMap.entries()) {
        if (!nextIds.has(id)) {
          btn.remove();
          this.cardDomMap.delete(id);
        }
      }

      // Single-pass post-layout centering & strict 0-overlap verification against actual DOM boxes
      const verifiedBoxes = chromeBoxes.slice();
      const finalEntries = [];
      const finalCardIds = new Set();

      for (let i = 0; i < chosen.length; i++) {
        const item = chosen[i];
        const btn = item.el;
        const actualW = btn.offsetWidth || 54;
        const actualH = btn.offsetHeight || item.cardH;
        const halfW = Math.round(actualW / 2);
        const halfH = Math.round(actualH / 2);

        const left = item.pt.cx - halfW;
        const right = left + actualW;
        const top = item.pt.cy - halfH;
        const bottom = top + actualH;

        let collides = left < 12 || right > w - 12 || top < 12 || bottom > h - 12;
        if (!collides) {
          for (let j = 0; j < verifiedBoxes.length; j++) {
            const b = verifiedBoxes[j];
            if (left - 2 < b.r && right + 2 > b.l && top - 2 < b.b && bottom + 2 > b.t) {
              collides = true;
              break;
            }
          }
        }

        if (collides) {
          btn.remove();
          this.cardDomMap.delete(item.pt.r.id);
          continue;
        }

        btn.style.marginLeft = `${-halfW}px`;
        btn.style.marginTop = `${-halfH}px`;
        verifiedBoxes.push({ l: left, r: right, t: top, b: bottom });
        finalCardIds.add(item.pt.r.id);
        finalEntries.push({
          el: btn,
          latLng: L.latLng(item.pt.lat, item.pt.lon),
        });
      }

      this.placedCardEntries = finalEntries;

      // Draw crisp <canvas> dots for all culled grey & unplaced active buildings
      const ctx = this.dotsCanvas.getContext('2d');
      if (ctx) {
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
        ctx.clearRect(0, 0, canvasW, canvasH);

        const isDark = this.isDark();
        const dotR = zoom >= 15 ? 3.2 : (zoom >= 13 ? 2.4 : 1.9);
        ctx.fillStyle = isDark ? 'rgba(148, 163, 184, 0.52)' : 'rgba(71, 85, 105, 0.40)';
        ctx.beginPath();
        for (let i = 0; i < greyDotsPad.length; i++) {
          const pt = greyDotsPad[i];
          if (finalCardIds.has(pt.r.id)) continue;
          const dx = pt.cx + padX;
          const dy = pt.cy + padY;
          ctx.moveTo(dx + dotR, dy);
          ctx.arc(dx, dy, dotR, 0, Math.PI * 2);
        }
        ctx.fill();

        // Crisp emerald dots with white/dark keyline ring for culled active open listings
        const actR = zoom >= 14 ? 4.8 : 4.2;
        let hasCulledActive = false;
        ctx.beginPath();
        for (let i = 0; i < activeDotsPad.length; i++) {
          const pt = activeDotsPad[i];
          if (finalCardIds.has(pt.r.id)) continue;
          hasCulledActive = true;
          const dx = pt.cx + padX;
          const dy = pt.cy + padY;
          ctx.moveTo(dx + actR, dy);
          ctx.arc(dx, dy, actR, 0, Math.PI * 2);
        }
        if (hasCulledActive) {
          ctx.fillStyle = isDark ? '#22c55e' : '#15803d';
          ctx.strokeStyle = isDark ? '#0d1117' : '#ffffff';
          ctx.lineWidth = 1.5;
          ctx.fill();
          ctx.stroke();
        }
      }

      // Update floating map legend stats & progressive zoom hint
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

    showTooltipForRow(r) {
      if (!this.tooltipEl || !r) return;
      const tip = `${r.addr} (${r.nbhd || r.boroName}) · Grade ${r.grade} (${r.score.toFixed(1)}/100)`;
      const subwayHtml = (r.subwayMask && typeof window.renderSubwayBulletsHtml === 'function')
        ? `<span class="map-tip-subway" aria-label="Nearby subway lines">${window.renderSubwayBulletsHtml(r.subwayMask, 5, 'mta-bullet-xs')}</span>`
        : '';
      const seUrl = typeof window.buildExternalSearchLinks === 'function'
        ? window.buildExternalSearchLinks(r.addr, r.boro, r.zip, r.lat, r.lon).streeteasy
        : 'https://streeteasy.com/';
      const linkHtml = seUrl
        ? `<a class="map-tip-link" href="${escapeHtml(seUrl)}" target="_blank" rel="noopener noreferrer">StreetEasy ↗</a>`
        : '';
      this.tooltipEl.innerHTML = `${subwayHtml}<span class="map-tip-text">${escapeHtml(tip)}</span>${linkHtml}`;
      this.tooltipEl.hidden = false;
    }

    hideTooltip() {
      if (this.tooltipEl) {
        this.tooltipEl.hidden = true;
      }
    }
  }

  window.RentStableMap = {
    instance: null,
    create(opts) {
      const inst = new ApartmentMap(opts);
      window.RentStableMap.instance = inst;
      return inst;
    },
  };
})();
