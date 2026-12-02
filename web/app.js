/* ==========================================================================
   NYC Rent-Stabilized Livability Index — Client Application
   Zero-dependency ES2024 · <5ms search/filter · 60fps virtualized scrolling
   Contract: SCHEMA.md + src/models.rs
   ========================================================================== */

'use strict';

(() => {
  // ---- Canonical Constants (matched to src/models.rs) ----
  const BOROUGHS = {
    mn: { code: 'mn', id: 1, name: 'Manhattan', shard: 'mn.json' },
    bk: { code: 'bk', id: 3, name: 'Brooklyn', shard: 'bk.json' },
    bx: { code: 'bx', id: 2, name: 'Bronx', shard: 'bx.json' },
    qn: { code: 'qn', id: 4, name: 'Queens', shard: 'qn.json' },
    si: { code: 'si', id: 5, name: 'Staten Island', shard: 'si.json' },
  };
  const BORO_ORDER = ['mn', 'bk', 'bx', 'qn', 'si'];

  const FLAGS = {
    OPEN_C: 1 << 0,         // 1
    HEAT: 1 << 1,           // 2
    PESTS: 1 << 2,          // 4
    BEDBUGS: 1 << 3,        // 8
    MOLD_LEAD: 1 << 4,      // 16
    STATUS_421A: 1 << 5,    // 32
    STATUS_J51: 1 << 6,     // 64
    MULTI_BLDG_LOT: 1 << 7, // 128
    GARDEN_COMPLEX: 1 << 8,   // 256
    HOTEL_SRO: 1 << 9,        // 512
    HAS_OPEN_LISTING: 1 << 10, // 1024
  };

  // Consistent inline SVG icons (13px, 1.8px stroke — zero emoji)
  const ICONS = {
    heat: '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 2c1 3 4 5 4 9a4 4 0 1 1-8 0c0-2 1-4 2-5.5C10.5 7 12 7 12 2z"/></svg>',
    pest: '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M8 6h8M9 6V4a3 3 0 0 1 6 0v2"/><rect x="7" y="6" width="10" height="13" rx="5"/><path d="M4 10h3M17 10h3M4 15h3M17 15h3"/></svg>',
    crit: '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/><path d="M12 9v4M12 17h.01"/></svg>',
    clean: '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 6 9 17l-5-5"/></svg>',
    chevron: '<svg class="chevron-icon" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg>',
  };

  // ---- Formatters (native Intl) ----
  const fmtInt = new Intl.NumberFormat('en-US', { maximumFractionDigits: 0 });
  const fmtCurrency = new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD', maximumFractionDigits: 0 });
  const fmtScore = new Intl.NumberFormat('en-US', { minimumFractionDigits: 1, maximumFractionDigits: 1 });
  const fmtDate = new Intl.DateTimeFormat('en-US', { year: 'numeric', month: 'short', day: 'numeric' });

  const SOURCE_LABELS = {
    housing_connect: 'Housing Connect',
    stuytown: 'StuyTown',
    tfc: 'TF Cornerstone',
    brodsky: 'Brodsky',
    rudin: 'Rudin',
    rose: 'Rose Associates',
    related: 'Related',
    equity: 'Equity Residential',
    avalon: 'AvalonBay',
    glenwood: 'Glenwood',
  };

  function formatSourceLabel(raw) {
    if (!raw) return 'Direct Listing';
    const key = String(raw).trim().toLowerCase();
    if (SOURCE_LABELS[key]) return SOURCE_LABELS[key];
    return key
      .split(/[_-]+/)
      .filter(Boolean)
      .map((w) => w.charAt(0).toUpperCase() + w.slice(1))
      .join(' ');
  }

  function formatBeds(beds) {
    if (beds == null || Number.isNaN(Number(beds))) return null;
    const n = Number(beds);
    if (n === 0) return 'Studio';
    return Number.isInteger(n) ? `${n} BR` : `${n.toFixed(1)} BR`;
  }

  function safeExternalUrl(url) {
    if (typeof url !== 'string') return '#';
    const trimmed = url.trim();
    if (trimmed.startsWith('https://') || trimmed.startsWith('http://')) {
      return trimmed;
    }
    return '#';
  }

  // ---- Deterministic FNV-1a Detail Shard Selector (bit-identical to src/models.rs) ----
  function detailBucketHex(bbl) {
    let h = 0x811c9dc5;
    for (let i = 0; i < bbl.length; i++) {
      h ^= bbl.charCodeAt(i);
      h = Math.imul(h, 0x01000193);
    }
    const folded = (h ^ (h >>> 8) ^ (h >>> 16) ^ (h >>> 24)) & 0xff;
    return folded.toString(16).padStart(2, '0');
  }

  // ---- Utilities ----
  function escapeHtml(str) {
    if (str == null) return '';
    return String(str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function formatIsoDate(iso) {
    if (!iso) return 'Date unavailable';
    const d = new Date(iso.length === 10 ? iso + 'T12:00:00Z' : iso);
    if (Number.isNaN(d.getTime())) return iso;
    return fmtDate.format(d);
  }

  function gradeClass(grade) {
    switch ((grade || '').toUpperCase()) {
      case 'A': return 'grade-a';
      case 'B': return 'grade-b';
      case 'C': return 'grade-c';
      case 'D': return 'grade-d';
      default: return 'grade-f';
    }
  }

  function mobileQuery() {
    return window.matchMedia('(max-width: 767px)');
  }

  function getRowHeight() {
    return mobileQuery().matches ? 108 : 60;
  }

  // ---- Application State ----
  const state = {
    meta: null,
    boroughCache: new Map(),     // boroCode -> parsed Row[]
    boroughInFlight: new Map(),  // boroCode -> Promise<Row[]>
    detailCache: new Map(),      // 2-hex -> DetailShardMap
    detailInFlight: new Map(),   // 2-hex -> Promise<DetailShardMap>

    activeBoro: 'mn',
    loadToken: 0,
    sourcePool: [],              // active borough(s) sorted by sortBy
    sourceSortedBy: null,
    filteredRows: [],
    lastFilterMs: 0,

    query: '',
    grades: new Set(),
    toggles: {
      open_listings: false,
      no_heat: false,
      no_pests: false,
      zero_class_c: false,
      is_421a: false,
      is_j51: false,
      multi_bldg: false,
    },
    sortBy: 'score_desc',
    topRatedMode: false,
    savedBeforeTopRated: null,

    selectedId: null,
    renderVersion: 0,
    lastRangeKey: '',
    rafId: null,

    drawer: {
      bbl: null,
      bldgId: null,
      lotDetail: null,
      activeTab: 'violations',
      loadToken: 0,
    },
  };

  // ---- DOM References ----
  const dom = {
    headerFreshness: document.getElementById('header-freshness'),
    themeToggle: document.getElementById('theme-toggle'),
    boroughPills: document.getElementById('borough-pills'),
    searchInput: document.getElementById('search-input'),
    searchHint: document.getElementById('search-hint'),
    searchClear: document.getElementById('search-clear'),
    sortSelect: document.getElementById('sort-select'),
    clearFiltersBtn: document.getElementById('clear-filters-btn'),
    openListingsChipCount: document.getElementById('open-listings-chip-count'),

    almanacHeading: document.getElementById('almanac-heading'),
    almanacScopeBadge: document.getElementById('almanac-scope-badge'),
    almanacTakeaway: document.getElementById('almanac-takeaway'),
    topRatedBtn: document.getElementById('top-rated-btn'),
    topRatedLabel: document.getElementById('top-rated-label'),
    statBuildings: document.getElementById('stat-buildings'),
    statUnits: document.getElementById('stat-units'),
    statMedian: document.getElementById('stat-median'),
    statClassC: document.getElementById('stat-class-c'),
    gradeDistBar: document.getElementById('grade-dist-bar'),
    gradeDistLegend: document.getElementById('grade-dist-legend'),

    resultsMeta: document.getElementById('results-meta'),
    stateLoading: document.getElementById('state-loading'),
    stateEmpty: document.getElementById('state-empty'),
    emptyReason: document.getElementById('empty-reason'),
    emptyResetBtn: document.getElementById('empty-reset-btn'),
    stateError: document.getElementById('state-error'),
    errorMessage: document.getElementById('error-message'),
    errorRetryBtn: document.getElementById('error-retry-btn'),
    tableViewport: document.getElementById('table-viewport'),
    tableSpacer: document.getElementById('table-spacer'),
    tableRows: document.getElementById('table-rows'),

    drawerDialog: document.getElementById('inspector-dialog'),
    drawerCloseBtn: document.getElementById('drawer-close-btn'),
    drawerGradePill: document.getElementById('drawer-grade-pill'),
    drawerGradeLetter: document.getElementById('drawer-grade-letter'),
    drawerGradeScore: document.getElementById('drawer-grade-score'),
    drawerTitle: document.getElementById('inspector-title'),
    drawerSubtitle: document.getElementById('drawer-subtitle'),
    drawerProgramBadges: document.getElementById('drawer-program-badges'),
    drawerCopyBbl: document.getElementById('drawer-copy-bbl'),
    drawerCopyBblLabel: document.getElementById('drawer-copy-bbl-label'),
    drawerHpdLink: document.getElementById('drawer-hpd-link'),
    drawerLoading: document.getElementById('drawer-loading'),
    drawerError: document.getElementById('drawer-error'),
    drawerErrorMsg: document.getElementById('drawer-error-msg'),
    drawerRetryBtn: document.getElementById('drawer-retry-btn'),
    drawerContent: document.getElementById('drawer-content'),
    drawerListingsSection: document.getElementById('drawer-listings-section'),
    drawerListingsMeta: document.getElementById('drawer-listings-meta'),
    drawerListingsList: document.getElementById('drawer-listings-list'),
    drawerUnitSummary: document.getElementById('drawer-unit-summary'),
    drawerVerdict: document.getElementById('drawer-verdict'),
    drawerBreakdownList: document.getElementById('drawer-breakdown-list'),
    drawerLotSummary: document.getElementById('drawer-lot-summary'),
    drawerHierarchy: document.getElementById('drawer-hierarchy'),
    drawerRecordTabs: document.getElementById('drawer-record-tabs'),
    drawerRecordsList: document.getElementById('drawer-records-list'),
    tabCountViolations: document.getElementById('tab-count-violations'),
    tabCountComplaints: document.getElementById('tab-count-complaints'),
    tabCountBedbugs: document.getElementById('tab-count-bedbugs'),
  };

  // ---- Theme Toggle ----
  function syncThemeButton() {
    const isDark = document.documentElement.getAttribute('data-theme') === 'dark';
    dom.themeToggle.setAttribute('aria-pressed', String(isDark));
    dom.themeToggle.setAttribute('aria-label', isDark ? 'Switch to light mode' : 'Switch to dark mode');
  }

  function toggleTheme() {
    const isDark = document.documentElement.getAttribute('data-theme') === 'dark';
    const next = isDark ? 'light' : 'dark';
    document.documentElement.setAttribute('data-theme', next);
    try {
      localStorage.setItem('nyc-rs-theme', next);
    } catch (_) {}
    syncThemeButton();
  }

  // ---- Data Fetching & Caching ----
  async function fetchJson(url) {
    const resp = await fetch(url, { credentials: 'same-origin' });
    if (!resp.ok) {
      throw new Error(`HTTP ${resp.status} while loading ${url}`);
    }
    return resp.json();
  }

  async function loadMeta() {
    if (state.meta) return state.meta;
    const data = await fetchJson('./data/meta.json');
    state.meta = data;
    renderMetaCounts();
    return data;
  }

  function hydrateBoroughShard(boroCode, shard) {
    const boroInfo = BOROUGHS[boroCode];
    const boroName = boroInfo ? boroInfo.name : boroCode.toUpperCase();
    const rawRows = Array.isArray(shard.rows) ? shard.rows : [];
    const out = new Array(rawRows.length);

    for (let i = 0; i < rawRows.length; i++) {
      const r = rawRows[i];
      const id = r[0] || '';
      const bbl = r[1] || '';
      const addr = r[2] || '';
      const addr2 = r[3] || '';
      const zip = r[4] || '';
      const units = r[5] | 0;
      const score = Number(r[6]) || 0;
      const grade = r[7] || 'F';
      const flags = r[8] | 0;
      const openC = r[9] | 0;
      const heat = r[10] | 0;
      const pests = r[11] | 0;
      const bedbugs = r[12] | 0;
      const lotBldgs = r[13] | 0;

      // Precompute single lowercase search key once on load for <5ms search
      const searchStr = (addr + ' ' + addr2 + ' ' + zip + ' ' + bbl).toLowerCase();

      out[i] = {
        id,
        bbl,
        addr,
        addr2,
        zip,
        units,
        score,
        grade,
        flags,
        openC,
        heat,
        pests,
        bedbugs,
        lotBldgs,
        boro: boroCode,
        boroName,
        searchStr,
      };
    }
    return out;
  }

  async function loadBoroughShard(boroCode) {
    if (state.boroughCache.has(boroCode)) {
      return state.boroughCache.get(boroCode);
    }
    if (state.boroughInFlight.has(boroCode)) {
      return state.boroughInFlight.get(boroCode);
    }
    const info = BOROUGHS[boroCode];
    const shardName = (state.meta && state.meta.boroughs && state.meta.boroughs[boroCode] && state.meta.boroughs[boroCode].shard)
      || (info ? info.shard : `${boroCode}.json`);

    const promise = fetchJson(`./data/${shardName}`)
      .then((json) => {
        const rows = hydrateBoroughShard(boroCode, json);
        state.boroughCache.set(boroCode, rows);
        state.boroughInFlight.delete(boroCode);
        return rows;
      })
      .catch((err) => {
        state.boroughInFlight.delete(boroCode);
        throw err;
      });

    state.boroughInFlight.set(boroCode, promise);
    return promise;
  }

  async function loadDetailBucket(bbl) {
    const hex = detailBucketHex(bbl);
    if (state.detailCache.has(hex)) {
      return state.detailCache.get(hex);
    }
    if (state.detailInFlight.has(hex)) {
      return state.detailInFlight.get(hex);
    }
    const promise = fetchJson(`./data/details/${hex}.json`)
      .then((json) => {
        state.detailCache.set(hex, json);
        state.detailInFlight.delete(hex);
        return json;
      })
      .catch((err) => {
        state.detailInFlight.delete(hex);
        throw err;
      });

    state.detailInFlight.set(hex, promise);
    return promise;
  }

  // ---- Meta / Header Counts ----
  function renderMetaCounts() {
    if (!state.meta) return;
    const totals = state.meta.totals || {};
    const allCountEl = document.querySelector('[data-count-for="all"]');
    if (allCountEl && typeof totals.buildings === 'number') {
      allCountEl.textContent = fmtInt.format(totals.buildings);
    }

    for (const code of BORO_ORDER) {
      const b = state.meta.boroughs && state.meta.boroughs[code];
      const el = document.querySelector(`[data-count-for="${code}"]`);
      if (el) {
        el.textContent = b && typeof b.buildings === 'number' ? fmtInt.format(b.buildings) : '0';
      }
    }

    const dhcrYear = state.meta.dhcr_year || 2025;
    const genDate = state.meta.generated_at ? formatIsoDate(state.meta.generated_at) : '';
    dom.headerFreshness.textContent = genDate
      ? `DHCR ${dhcrYear} · Updated ${genDate}`
      : `DHCR ${dhcrYear} Index`;
  }

  // ---- Sorting (sorted once on source pool; filtering preserves sort order!) ----
  function cmpAscii(a, b) {
    return a < b ? -1 : (a > b ? 1 : 0);
  }

  function sortPool(rows, sortBy) {
    const copy = rows.slice();
    switch (sortBy) {
      case 'score_asc':
        copy.sort((a, b) => (a.score - b.score) || (b.openC - a.openC) || (b.units - a.units) || cmpAscii(a.addr, b.addr));
        break;
      case 'units_desc':
        copy.sort((a, b) => (b.units - a.units) || (b.score - a.score) || cmpAscii(a.addr, b.addr));
        break;
      case 'class_c_desc':
        copy.sort((a, b) => (b.openC - a.openC) || (a.score - b.score) || (b.units - a.units) || cmpAscii(a.addr, b.addr));
        break;
      case 'address_asc':
        copy.sort((a, b) => cmpAscii(a.addr, b.addr) || cmpAscii(a.bbl, b.bbl));
        break;
      case 'score_desc':
      default:
        copy.sort((a, b) => (b.score - a.score) || (a.openC - b.openC) || (b.units - a.units) || cmpAscii(a.addr, b.addr));
        break;
    }
    return copy;
  }

  function ensureSourceSorted() {
    if (state.sourceSortedBy !== state.sortBy) {
      state.sourcePool = sortPool(state.sourcePool, state.sortBy);
      state.sourceSortedBy = state.sortBy;
    }
  }

  // ---- Filtering (<5ms linear pass over pre-sorted sourcePool) ----
  function hasActiveFilters() {
    if (state.query.trim() !== '') return true;
    if (state.grades.size > 0) return true;
    if (state.topRatedMode) return true;
    for (const key in state.toggles) {
      if (state.toggles[key]) return true;
    }
    return false;
  }

  function applyFiltersAndRender(resetScroll = true) {
    const t0 = performance.now();
    ensureSourceSorted();

    const q = state.query.trim().toLowerCase();
    const tokens = q ? q.split(/\s+/) : null;
    const tokenLen = tokens ? tokens.length : 0;

    const grades = state.grades;
    const hasGrades = grades.size > 0;
    const fOpenListings = state.toggles.open_listings;
    const fNoHeat = state.toggles.no_heat;
    const fNoPests = state.toggles.no_pests;
    const fZeroC = state.toggles.zero_class_c;
    const f421a = state.toggles.is_421a;
    const fJ51 = state.toggles.is_j51;
    const fMulti = state.toggles.multi_bldg;
    const fTopRated = state.topRatedMode;

    const pool = state.sourcePool;
    const out = [];

    for (let i = 0; i < pool.length; i++) {
      const r = pool[i];

      if (fTopRated) {
        if (r.grade !== 'A' || r.openC > 0 || r.units < 6) continue;
      }
      if (fOpenListings && (r.flags & FLAGS.HAS_OPEN_LISTING) === 0) continue;
      if (hasGrades && !grades.has(r.grade)) continue;
      if (fNoHeat && ((r.flags & FLAGS.HEAT) !== 0 || r.heat > 0)) continue;
      if (fNoPests && ((r.flags & FLAGS.PESTS) !== 0 || r.pests > 0)) continue;
      if (fZeroC && ((r.flags & FLAGS.OPEN_C) !== 0 || r.openC > 0)) continue;
      if (f421a && (r.flags & FLAGS.STATUS_421A) === 0) continue;
      if (fJ51 && (r.flags & FLAGS.STATUS_J51) === 0) continue;
      if (fMulti && ((r.flags & FLAGS.MULTI_BLDG_LOT) === 0 && r.lotBldgs <= 1)) continue;

      if (tokens) {
        let matched = true;
        const hay = r.searchStr;
        for (let t = 0; t < tokenLen; t++) {
          if (hay.indexOf(tokens[t]) === -1) {
            matched = false;
            break;
          }
        }
        if (!matched) continue;
      }

      out.push(r);
    }

    // Fallback if Top Rated had 0 buildings with units >= 6 (e.g. narrow search)
    if (fTopRated && out.length === 0 && !tokens) {
      for (let i = 0; i < pool.length; i++) {
        const r = pool[i];
        if (r.grade === 'A' && r.openC === 0) out.push(r);
      }
    }

    state.filteredRows = out;
    state.lastFilterMs = performance.now() - t0;
    state.renderVersion++;

    syncFilterControlsUI();
    renderAlmanacStrip();
    renderResultsTable(resetScroll);
  }

  // ---- Borough Loading & Switching ----
  async function selectBorough(boroCode) {
    const token = ++state.loadToken;
    state.activeBoro = boroCode;
    updateBoroughPillsUI();

    const isAlreadyCached = boroCode === 'all'
      ? BORO_ORDER.every((c) => state.boroughCache.has(c))
      : state.boroughCache.has(boroCode);

    if (!isAlreadyCached) {
      showTableState('loading');
      updateAlmanacLoadingHeader();
    }

    try {
      await loadMeta();
      let combined;
      if (boroCode === 'all') {
        const arrays = await Promise.all(BORO_ORDER.map((c) => loadBoroughShard(c)));
        if (token !== state.loadToken) return;
        let totalLen = 0;
        for (const a of arrays) totalLen += a.length;
        combined = new Array(totalLen);
        let offset = 0;
        for (const a of arrays) {
          for (let i = 0; i < a.length; i++) combined[offset++] = a[i];
        }
      } else {
        const rows = await loadBoroughShard(boroCode);
        if (token !== state.loadToken) return;
        combined = rows;
      }

      state.sourcePool = combined;
      state.sourceSortedBy = null;
      applyFiltersAndRender(true);
    } catch (err) {
      if (token !== state.loadToken) return;
      dom.errorMessage.textContent = err && err.message
        ? err.message
        : 'Unable to load rent-stabilized building data.';
      showTableState('error');
    }
  }

  function getActiveBoroughDisplayName() {
    if (state.activeBoro === 'all') return 'All NYC';
    return (BOROUGHS[state.activeBoro] && BOROUGHS[state.activeBoro].name) || state.activeBoro;
  }

  function updateBoroughPillsUI() {
    const pills = dom.boroughPills.querySelectorAll('.boro-pill');
    for (const pill of pills) {
      pill.setAttribute('aria-pressed', String(pill.dataset.boro === state.activeBoro));
    }
  }

  function updateAlmanacLoadingHeader() {
    const name = getActiveBoroughDisplayName();
    dom.almanacHeading.textContent = `${name} Almanac`;
    dom.topRatedLabel.textContent = `Top Rated in ${name}`;
    dom.almanacTakeaway.textContent = `Loading ${name} rent-stabilized building records…`;
  }

  // ---- Almanac Strip Rendering (3-Beat Story) ----
  function computeStatsFromRows(rows) {
    const n = rows.length;
    const grades = { a: 0, b: 0, c: 0, d: 0, f: 0 };
    let units = 0;
    let openC = 0;
    const scores = new Float32Array(n);

    for (let i = 0; i < n; i++) {
      const r = rows[i];
      units += r.units;
      openC += r.openC;
      scores[i] = r.score;
      switch (r.grade) {
        case 'A': grades.a++; break;
        case 'B': grades.b++; break;
        case 'C': grades.c++; break;
        case 'D': grades.d++; break;
        default: grades.f++; break;
      }
    }

    let median = 0;
    if (n > 0) {
      scores.sort();
      const mid = n >> 1;
      median = (n & 1) ? scores[mid] : (scores[mid - 1] + scores[mid]) / 2;
    }

    return {
      buildings: n,
      estimated_units: units,
      median_score: median,
      open_c_total: openC,
      grades,
    };
  }

  function renderAlmanacStrip() {
    const name = getActiveBoroughDisplayName();
    const filtered = hasActiveFilters();

    dom.almanacHeading.textContent = `${name} Almanac`;
    dom.topRatedLabel.textContent = state.topRatedMode
      ? `Showing Top Rated in ${name}`
      : `Top Rated in ${name}`;
    dom.topRatedBtn.setAttribute('aria-pressed', String(state.topRatedMode));
    dom.almanacScopeBadge.hidden = !filtered;

    let stats;
    if (!filtered && state.meta) {
      stats = state.activeBoro === 'all'
        ? state.meta.totals
        : (state.meta.boroughs && state.meta.boroughs[state.activeBoro]);
    }
    if (!stats) {
      stats = computeStatsFromRows(state.filteredRows);
    }

    const total = stats.buildings || 0;
    const g = stats.grades || { a: 0, b: 0, c: 0, d: 0, f: 0 };

    // Live count of buildings with open listings in active borough scope
    if (dom.openListingsChipCount) {
      const metaScope = state.meta
        ? (state.activeBoro === 'all' ? state.meta.totals : (state.meta.boroughs && state.meta.boroughs[state.activeBoro]))
        : null;
      let openCount = 0;
      if (state.sourcePool.length > 0) {
        for (let i = 0; i < state.sourcePool.length; i++) {
          if ((state.sourcePool[i].flags & FLAGS.HAS_OPEN_LISTING) !== 0) openCount++;
        }
      } else if (metaScope && typeof metaScope.buildings_with_listings === 'number') {
        openCount = metaScope.buildings_with_listings;
      }
      dom.openListingsChipCount.textContent = fmtInt.format(openCount);
    }

    dom.statBuildings.textContent = fmtInt.format(total);
    dom.statUnits.textContent = fmtInt.format(stats.estimated_units || 0);
    dom.statMedian.textContent = total > 0 ? `${fmtScore.format(stats.median_score || 0)} / 100` : '–';
    dom.statClassC.textContent = fmtInt.format(stats.open_c_total || 0);

    // 3-Beat Plain-English Takeaway
    if (total === 0) {
      dom.almanacTakeaway.textContent = `No buildings in ${name} match your active filters. Reset filters or broaden your search to explore the full roster.`;
    } else if (state.topRatedMode) {
      dom.almanacTakeaway.textContent = `${fmtInt.format(total)} highest-rated Grade A buildings in ${name} with zero open Class C hazards — click any row to inspect unit and filing history.`;
    } else {
      const abPct = Math.round(((g.a + g.b) / total) * 100);
      const dfPct = Math.round(((g.d + g.f) / total) * 100);
      const scopePhrase = filtered ? 'Matching buildings in ' : '';
      dom.almanacTakeaway.textContent = `${scopePhrase}${name}: ${abPct}% earn A or B livability grades, while ${dfPct}% show elevated hazard or misery patterns (D/F). Click any grade segment or building row to inspect.`;
    }

    // Directly Labeled A–F Distribution Bar
    const gradeKeys = [
      ['A', g.a || 0],
      ['B', g.b || 0],
      ['C', g.c || 0],
      ['D', g.d || 0],
      ['F', g.f || 0],
    ];
    const hasGradeFilter = state.grades.size > 0;

    for (const [letter, count] of gradeKeys) {
      const pct = total > 0 ? (count / total) * 100 : 0;
      const pctRound = total > 0 ? Math.round(pct) : 0;
      const seg = dom.gradeDistBar.querySelector(`[data-grade="${letter}"]`);
      if (seg) {
        seg.style.flexGrow = String(count);
        seg.classList.toggle('is-empty', count === 0);
        seg.classList.toggle('is-dimmed', hasGradeFilter && !state.grades.has(letter));
        seg.setAttribute('aria-label', `Grade ${letter}: ${fmtInt.format(count)} buildings (${pctRound}%). Activate to filter.`);
        const lbl = seg.querySelector('.dist-seg-label');
        if (lbl) {
          lbl.textContent = pct >= 9 ? `${letter} ${pctRound}%` : (pct >= 4 ? letter : '');
        }
      }

      const legendItem = dom.gradeDistLegend.querySelector(`[data-legend-grade="${letter}"] strong`);
      if (legendItem) {
        legendItem.textContent = `${pctRound}% (${fmtInt.format(count)})`;
      }
    }
  }

  // ---- Filter Controls UI Sync ----
  function syncFilterControlsUI() {
    const q = state.query;
    dom.searchClear.hidden = q.length === 0;
    dom.searchHint.hidden = q.length > 0;

    document.querySelectorAll('.chip[data-grade]').forEach((btn) => {
      btn.setAttribute('aria-pressed', String(state.grades.has(btn.dataset.grade)));
    });

    document.querySelectorAll('.chip[data-filter]').forEach((btn) => {
      const key = btn.dataset.filter;
      btn.setAttribute('aria-pressed', String(Boolean(state.toggles[key])));
    });

    dom.sortSelect.value = state.sortBy;
    dom.clearFiltersBtn.hidden = !hasActiveFilters();
  }

  // ---- Table State Visibility ----
  function showTableState(mode) {
    dom.stateLoading.hidden = mode !== 'loading';
    dom.stateEmpty.hidden = mode !== 'empty';
    dom.stateError.hidden = mode !== 'error';
    dom.tableViewport.hidden = mode !== 'rows';
  }

  // ---- 60fps Virtualized Table Renderer ----
  function renderResultsTable(resetScroll) {
    const totalPool = state.sourcePool.length;
    const count = state.filteredRows.length;
    const ms = state.lastFilterMs < 0.1 ? '<0.1' : state.lastFilterMs.toFixed(1);

    dom.resultsMeta.textContent = `${fmtInt.format(count)} of ${fmtInt.format(totalPool)} buildings · ${ms} ms`;

    if (count === 0) {
      dom.emptyReason.textContent = state.query.trim()
        ? `No rent-stabilized buildings in ${getActiveBoroughDisplayName()} matched "${state.query.trim()}". Try All NYC or clear active filters.`
        : `No buildings in ${getActiveBoroughDisplayName()} match this combination of filters.`;
      showTableState('empty');
      return;
    }

    showTableState('rows');
    const rowH = getRowHeight();
    dom.tableSpacer.style.height = `${count * rowH}px`;

    if (resetScroll) {
      dom.tableViewport.scrollTop = 0;
    }

    state.lastRangeKey = '';
    paintVisibleRows();
  }

  function renderSignalPills(r) {
    let html = '';
    if (r.openC > 0) {
      html += `<span class="sig-pill sig-crit" title="${r.openC} open Class C immediately hazardous violations">${ICONS.crit}<span>${r.openC} C</span></span>`;
    }
    if (r.heat > 0) {
      html += `<span class="sig-pill sig-heat" title="${r.heat} recent heat/hot-water complaints">${ICONS.heat}<span>${r.heat} Heat</span></span>`;
    }
    if (r.pests > 0) {
      html += `<span class="sig-pill sig-pest" title="${r.pests} recent rat/mice/pest complaints">${ICONS.pest}<span>${r.pests} Pests</span></span>`;
    }
    if (r.bedbugs > 0) {
      html += `<span class="sig-pill sig-bug" title="${r.bedbugs} bedbug-infested units reported"><span>${r.bedbugs} Bedbug</span></span>`;
    }
    if (!html) {
      html = `<span class="sig-pill sig-clean">${ICONS.clean}<span>No major signals</span></span>`;
    }
    return html;
  }

  function renderProgramPills(flags) {
    let html = '';
    if (flags & FLAGS.STATUS_421A) {
      html += '<span class="prog-pill is-program">421-a</span>';
    }
    if (flags & FLAGS.STATUS_J51) {
      html += '<span class="prog-pill is-program">J-51</span>';
    }
    if (!html) {
      if (flags & FLAGS.GARDEN_COMPLEX) {
        html = '<span class="prog-pill">Garden</span>';
      } else if (flags & FLAGS.HOTEL_SRO) {
        html = '<span class="prog-pill">SRO/Hotel</span>';
      } else {
        html = '<span class="prog-pill">Stabilized</span>';
      }
    }
    return html;
  }

  function paintVisibleRows() {
    const rows = state.filteredRows;
    const total = rows.length;
    if (total === 0) return;

    const rowH = getRowHeight();
    const scrollTop = dom.tableViewport.scrollTop;
    const viewportH = dom.tableViewport.clientHeight || 600;
    const overscan = mobileQuery().matches ? 2 : 4;

    const start = Math.max(0, Math.floor(scrollTop / rowH) - overscan);
    const end = Math.min(total, Math.ceil((scrollTop + viewportH) / rowH) + overscan);
    const rangeKey = `${start}:${end}:${rowH}:${state.selectedId || ''}:${state.renderVersion}`;

    if (rangeKey === state.lastRangeKey) return;
    state.lastRangeKey = rangeKey;

    const chunks = [];
    for (let i = start; i < end; i++) {
      const r = rows[i];
      const y = i * rowH;
      const gCls = gradeClass(r.grade);
      const selCls = r.id === state.selectedId ? ' is-selected' : '';
      const multiBadge = r.lotBldgs > 1
        ? `<span class="multi-pill" title="Tax lot has ${r.lotBldgs} rent-stabilized buildings">${r.lotBldgs} bldgs</span>`
        : '';
      const openBadge = (r.flags & FLAGS.HAS_OPEN_LISTING) !== 0
        ? '<span class="open-badge" title="Active open apartment listing or housing lottery">Open</span>'
        : '';
      const unitsText = r.units > 0 ? fmtInt.format(r.units) : '–';
      const zipText = r.zip || '—';

      chunks.push(
        `<button type="button" class="bldg-row${selCls}" role="listitem" data-id="${escapeHtml(r.id)}" data-bbl="${escapeHtml(r.bbl)}" style="transform:translateY(${y}px)">` +
          `<div class="col-grade"><span class="grade-badge ${gCls}"><span>${escapeHtml(r.grade)}</span><span class="grade-score-num">${fmtScore.format(r.score)}</span></span></div>` +
          `<div class="cell-address">` +
            `<div class="addr-line"><span class="addr-primary">${escapeHtml(r.addr)}</span>${openBadge}${multiBadge}</div>` +
            `<span class="addr-bbl">BBL ${escapeHtml(r.bbl)}${r.addr2 ? ' · ' + escapeHtml(r.addr2) : ''}</span>` +
          `</div>` +
          `<div class="cell-boro"><span class="boro-label">${escapeHtml(r.boroName)}</span><span class="zip-label">${escapeHtml(zipText)}</span></div>` +
          `<div class="cell-units">${unitsText}</div>` +
          `<div class="cell-signals">${renderSignalPills(r)}</div>` +
          `<div class="cell-status">${renderProgramPills(r.flags)}</div>` +
        `</button>`
      );
    }

    dom.tableRows.innerHTML = chunks.join('');
  }

  function scheduleVirtualPaint() {
    if (state.rafId !== null) return;
    state.rafId = window.requestAnimationFrame(() => {
      state.rafId = null;
      paintVisibleRows();
    });
  }

  // ---- Building & Unit Hierarchy Inspector Drawer ----
  function findRowInPool(bldgId) {
    for (let i = 0; i < state.filteredRows.length; i++) {
      if (state.filteredRows[i].id === bldgId) return state.filteredRows[i];
    }
    for (let i = 0; i < state.sourcePool.length; i++) {
      if (state.sourcePool[i].id === bldgId) return state.sourcePool[i];
    }
    return null;
  }

  async function openInspector(bldgId, bbl) {
    const row = findRowInPool(bldgId);
    const token = ++state.drawer.loadToken;
    state.selectedId = bldgId;
    state.drawer.bbl = bbl;
    state.drawer.bldgId = bldgId;
    state.drawer.lotDetail = null;
    state.drawer.activeTab = 'violations';

    paintVisibleRows();

    // Populate immediate optimistic header from row
    if (row) {
      populateDrawerHeader({
        addr: row.addr,
        grade: row.grade,
        score: row.score,
        boroName: row.boroName,
        zip: row.zip,
        bbl: row.bbl,
        flags: row.flags,
        hpdUrl: 'https://hpdonline.nyc.gov/hpdonline/provide-address',
      });
    }

    dom.drawerLoading.hidden = false;
    dom.drawerError.hidden = true;
    dom.drawerContent.hidden = true;

    if (!dom.drawerDialog.open) {
      dom.drawerDialog.showModal();
    }

    try {
      const bucket = await loadDetailBucket(bbl);
      if (token !== state.drawer.loadToken) return;

      const lotDetail = bucket && bucket[bbl];
      if (!lotDetail || !Array.isArray(lotDetail.buildings) || lotDetail.buildings.length === 0) {
        throw new Error(`No detailed HPD record found for tax lot ${bbl}.`);
      }

      state.drawer.lotDetail = lotDetail;
      renderDrawerDetails(lotDetail, bldgId);
      dom.drawerLoading.hidden = true;
      dom.drawerError.hidden = true;
      dom.drawerContent.hidden = false;
    } catch (err) {
      if (token !== state.drawer.loadToken) return;
      dom.drawerLoading.hidden = true;
      dom.drawerContent.hidden = true;
      dom.drawerError.hidden = false;
      dom.drawerErrorMsg.textContent = err && err.message
        ? err.message
        : 'Unable to load detailed building records.';
    }
  }

  function populateDrawerHeader({ addr, grade, score, boroName, zip, bbl, flags, hpdUrl, statuses }) {
    dom.drawerGradePill.className = `drawer-grade-badge ${gradeClass(grade)}`;
    dom.drawerGradeLetter.textContent = grade;
    dom.drawerGradeScore.textContent = fmtScore.format(score);
    dom.drawerTitle.textContent = addr || `Tax Lot ${bbl}`;
    dom.drawerSubtitle.textContent = `${boroName} · ZIP ${zip || '—'} · BBL ${bbl}`;
    dom.drawerHpdLink.href = hpdUrl || 'https://hpdonline.nyc.gov/hpdonline/provide-address';
    dom.drawerCopyBblLabel.textContent = 'Copy BBL';

    const badges = [];
    if (flags & FLAGS.STATUS_421A) badges.push('<span class="prog-pill is-program">421-a</span>');
    if (flags & FLAGS.STATUS_J51) badges.push('<span class="prog-pill is-program">J-51</span>');
    if (flags & FLAGS.MULTI_BLDG_LOT) badges.push('<span class="prog-pill">Multi-Building Lot</span>');
    if (flags & FLAGS.GARDEN_COMPLEX) badges.push('<span class="prog-pill">Garden Complex</span>');
    if (flags & FLAGS.HOTEL_SRO) badges.push('<span class="prog-pill">Hotel / SRO</span>');
    if (badges.length === 0) {
      const label = (statuses && statuses[0]) ? statuses[0] : 'Rent Stabilized';
      badges.push(`<span class="prog-pill">${escapeHtml(label)}</span>`);
    }
    dom.drawerProgramBadges.innerHTML = badges.join('');
  }

  function buildVerdict(bldg) {
    const c = bldg.counts || {};
    const parts = [];
    if (c.open_c > 0) parts.push(`${c.open_c} open Class C hazard${c.open_c === 1 ? '' : 's'}`);
    if (c.heat_recent > 0) parts.push(`${c.heat_recent} recent heat/hot-water complaint${c.heat_recent === 1 ? '' : 's'}`);
    if (c.pests_recent > 0 || c.mold_recent > 0) {
      const pm = (c.pests_recent || 0) + (c.mold_recent || 0);
      parts.push(`${pm} pest/mold filing${pm === 1 ? '' : 's'}`);
    }
    if (c.bedbug_infested_units > 0) {
      parts.push(`${c.bedbug_infested_units} bedbug-infested unit${c.bedbug_infested_units === 1 ? '' : 's'}`);
    }

    if (parts.length === 0) {
      return `Grade ${bldg.grade} (${fmtScore.format(bldg.score)}/100): Clean recent HPD record with zero open Class C hazards, heat outages, or pest spikes across ${bldg.units > 0 ? fmtInt.format(bldg.units) + ' registered units' : 'this building'}.`;
    }

    const totalDeducted = Math.max(0, 100 - bldg.score);
    return `Grade ${bldg.grade} (${fmtScore.format(bldg.score)}/100, −${fmtScore.format(totalDeducted)} pts): Driven by ${parts.join(', ')}.`;
  }

  function renderDrawerListings(bldg) {
    const listings = Array.isArray(bldg.open_listings) ? bldg.open_listings : [];
    if (listings.length === 0) {
      dom.drawerListingsSection.hidden = true;
      dom.drawerListingsList.innerHTML = '';
      return;
    }

    dom.drawerListingsSection.hidden = false;
    dom.drawerListingsMeta.textContent = `${fmtInt.format(listings.length)} active listing${listings.length === 1 ? '' : 's'}`;

    const renderCard = (item) => {
      const sourceLabel = formatSourceLabel(item.source);
      const isLottery = (item.kind || '').toLowerCase() === 'lottery';
      const kindLabel = isLottery ? 'Lottery' : 'Rental';

      const headlineParts = [];
      if (item.unit) headlineParts.push(`Apt ${item.unit}`);
      const bedsStr = formatBeds(item.beds);
      if (bedsStr) headlineParts.push(bedsStr);
      if (item.rent != null && Number(item.rent) > 0) {
        headlineParts.push(`${fmtCurrency.format(Number(item.rent))}/mo`);
      }
      const headline = headlineParts.length > 0
        ? headlineParts.join(' · ')
        : (isLottery ? 'Housing Connect Affordable Lottery' : 'Available Apartment');

      const summaryHtml = item.summary
        ? `<p class="listing-summary">${escapeHtml(item.summary)}</p>`
        : '';
      const deadlineHtml = item.deadline
        ? `<span class="listing-deadline">Deadline: ${escapeHtml(formatIsoDate(item.deadline))}</span>`
        : '';
      const href = safeExternalUrl(item.url);

      return (
        `<article class="listing-card">` +
          `<div class="listing-main">` +
            `<div class="listing-badges">` +
              `<span class="listing-source-pill">${escapeHtml(sourceLabel)}</span>` +
              `<span class="listing-kind-pill">${escapeHtml(kindLabel)}</span>` +
            `</div>` +
            `<div class="listing-headline">${escapeHtml(headline)}</div>` +
            summaryHtml +
            deadlineHtml +
          `</div>` +
          `<a class="primary-btn listing-cta" href="${escapeHtml(href)}" target="_blank" rel="noopener noreferrer">` +
            `<span>View Listing</span>` +
            `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M7 17 17 7M7 7h10v10"/></svg>` +
          `</a>` +
        `</article>`
      );
    };

    if (listings.length <= 4) {
      dom.drawerListingsList.innerHTML = listings.map(renderCard).join('');
    } else {
      const topHtml = listings.slice(0, 3).map(renderCard).join('');
      const restHtml = listings.slice(3).map(renderCard).join('');
      const moreCount = listings.length - 3;
      dom.drawerListingsList.innerHTML =
        topHtml +
        `<details class="more-listings-disclosure">` +
          `<summary class="more-listings-summary"><span>Show ${fmtInt.format(moreCount)} more open listing${moreCount === 1 ? '' : 's'}</span>${ICONS.chevron}</summary>` +
          `<div class="listings-list more-listings-body">${restHtml}</div>` +
        `</details>`;
    }
  }

  function renderDrawerDetails(lot, activeBldgId) {
    const bldg = lot.buildings.find((b) => b.id === activeBldgId) || lot.buildings[0];
    state.drawer.bldgId = bldg.id;

    const boroName = (BOROUGHS[lot.boro] && BOROUGHS[lot.boro].name) || lot.city || lot.boro;
    populateDrawerHeader({
      addr: bldg.addr,
      grade: bldg.grade,
      score: bldg.score,
      boroName,
      zip: bldg.zip || lot.zip,
      bbl: lot.bbl,
      flags: bldg.flags,
      hpdUrl: bldg.hpd_url,
      statuses: bldg.statuses,
    });

    // Active Open Listings Banner (top of drawer when present)
    renderDrawerListings(bldg);

    // Unit & rank meta summary
    const unitMetaParts = [];
    unitMetaParts.push(bldg.units > 0 ? `${fmtInt.format(bldg.units)} units` : 'Units unlisted');
    if (bldg.stories) unitMetaParts.push(`${bldg.stories} fl`);
    if (lot.year_built) unitMetaParts.push(`Built ${lot.year_built}`);
    if (bldg.borough_rank) unitMetaParts.push(`#${fmtInt.format(bldg.borough_rank)} in ${boroName}`);
    dom.drawerUnitSummary.textContent = unitMetaParts.join(' · ');

    // Verdict
    dom.drawerVerdict.textContent = buildVerdict(bldg);

    // 4-Pillar Score Breakdown Bars
    const bd = bldg.breakdown || { heat: 0, pests: 0, hazards: 0, persistence: 0 };
    const ct = bldg.counts || {};
    const pillars = [
      {
        name: 'Heat & Hot Water',
        penalty: Number(bd.heat) || 0,
        max: 30,
        detail: ct.heat_recent > 0 ? `${fmtInt.format(ct.heat_recent)} recent complaints` : 'No recent complaints',
      },
      {
        name: 'Pests, Rats, Bedbugs & Mold',
        penalty: Number(bd.pests) || 0,
        max: 30,
        detail: [
          ct.pests_recent > 0 ? `${fmtInt.format(ct.pests_recent)} pest` : null,
          ct.mold_recent > 0 ? `${fmtInt.format(ct.mold_recent)} mold` : null,
          ct.bedbug_infested_units > 0 ? `${fmtInt.format(ct.bedbug_infested_units)} bedbug units` : null,
        ].filter(Boolean).join(', ') || 'No recent pest or bedbug filings',
      },
      {
        name: 'Open Hazards (Class C & B)',
        penalty: Number(bd.hazards) || 0,
        max: 25,
        detail: `${fmtInt.format(ct.open_c || 0)} open Class C · ${fmtInt.format(ct.open_b || 0)} open Class B · ${fmtInt.format(ct.open_a || 0)} open Class A`,
      },
      {
        name: 'Persistence & Resolution Drag',
        penalty: Number(bd.persistence) || 0,
        max: 15,
        detail: `${fmtInt.format(ct.total_violations || 0)} violations · ${fmtInt.format(ct.total_complaints || 0)} complaints logged`,
      },
    ];

    dom.drawerBreakdownList.innerHTML = pillars.map((p) => {
      const pctOfCap = p.max > 0 ? p.penalty / p.max : 0;
      const ratio = p.penalty <= 0 ? 0.02 : Math.min(1, Math.max(0.05, pctOfCap));
      const fillCls = p.penalty <= 0.1 ? 'fill-good' : (pctOfCap < 0.35 ? 'fill-warn' : 'fill-bad');
      const ptsLabel = p.penalty <= 0.05 ? `0.0 / ${p.max} pts` : `−${fmtScore.format(p.penalty)} / ${p.max} pts`;
      return (
        `<div class="breakdown-item">` +
          `<div class="breakdown-row-head">` +
            `<span class="breakdown-name">${escapeHtml(p.name)}</span>` +
            `<span class="breakdown-value">${ptsLabel} · ${escapeHtml(p.detail)}</span>` +
          `</div>` +
          `<div class="breakdown-track" role="img" aria-label="${escapeHtml(p.name)}: ${ptsLabel}, ${escapeHtml(p.detail)}">` +
            `<div class="breakdown-fill ${fillCls}" style="--fill-ratio:${ratio.toFixed(3)}"></div>` +
          `</div>` +
        `</div>`
      );
    }).join('');

    // Parent BBL -> Sub-parent Buildings -> Units Hierarchy Tree
    const totalLotBldgs = lot.buildings.length;
    const totalLotUnits = lot.lot_units_res || lot.buildings.reduce((s, x) => s + (x.units || 0), 0);
    dom.drawerLotSummary.textContent = `${totalLotBldgs} building${totalLotBldgs === 1 ? '' : 's'} · ${totalLotUnits > 0 ? fmtInt.format(totalLotUnits) + ' lot units' : 'Lot units unlisted'}`;

    const ownerLine = lot.owner ? ` · Owner: ${escapeHtml(lot.owner)}` : '';
    const subHtml = lot.buildings.map((sub) => {
      const isCur = sub.id === bldg.id;
      const apts = Array.isArray(sub.apartments) ? sub.apartments : [];
      const aptBody = apts.length > 0
        ? `<div class="unit-grid">` + apts.map((a) => {
            const flagsMeta = [];
            if (a.class_c > 0) flagsMeta.push(`${a.class_c}C`);
            if (a.open_v > 0) flagsMeta.push(`${a.open_v} open`);
            if (a.total_v > 0) flagsMeta.push(`${a.total_v} viol`);
            if (a.complaints > 0) flagsMeta.push(`${a.complaints} comp`);
            return (
              `<div class="unit-chip">` +
                `<span class="unit-name">Apt ${escapeHtml(a.unit)}${a.story ? ` <small>(Fl ${escapeHtml(a.story)})</small>` : ''}</span>` +
                `<span class="unit-counts">${flagsMeta.join(' · ') || 'Logged'}</span>` +
              `</div>`
            );
          }).join('') + `</div>`
        : `<p class="unit-empty-note">No apartment-specific HPD filings logged (filings may be building-wide or clean).</p>`;

      const switchBtn = !isCur
        ? `<button type="button" class="sibling-inspect-btn" data-inspect-bldg="${escapeHtml(sub.id)}">Inspect</button>`
        : `<span class="current-tag">Viewing</span>`;

      const subHasOpen = ((sub.flags & FLAGS.HAS_OPEN_LISTING) !== 0) || (Array.isArray(sub.open_listings) && sub.open_listings.length > 0);
      const subOpenBadge = subHasOpen ? '<span class="open-badge">Open</span>' : '';

      return (
        `<details class="sub-bldg-details"${isCur ? ' open' : ''}>` +
          `<summary class="sub-bldg-summary${isCur ? ' is-current' : ''}">` +
            `<span class="sub-bldg-title">` +
              `${ICONS.chevron}` +
              `<span class="grade-badge ${gradeClass(sub.grade)}" style="min-width:52px;padding:0.12rem 0.38rem;font-size:0.75rem;">${escapeHtml(sub.grade)} ${fmtScore.format(sub.score)}</span>` +
              `<span>${escapeHtml(sub.addr)}</span>` +
              subOpenBadge +
            `</span>` +
            `<span class="sub-bldg-meta">` +
              `${sub.units > 0 ? fmtInt.format(sub.units) + ' u · ' : ''}${apts.length} apt${apts.length === 1 ? '' : 's'} ${switchBtn}` +
            `</span>` +
          `</summary>` +
          aptBody +
        `</details>`
      );
    }).join('');

    dom.drawerHierarchy.innerHTML =
      `<div class="lot-card">` +
        `<div class="lot-card-header">` +
          `<span class="lot-bbl-tag">Parent Tax Lot BBL ${escapeHtml(lot.bbl)} (Block ${lot.block}, Lot ${lot.lot})</span>` +
          `<span class="drawer-section-meta">${escapeHtml(boroName)}${ownerLine}</span>` +
        `</div>` +
        `<div class="lot-sub-list">${subHtml}</div>` +
      `</div>`;

    // HPD Record Tabs
    const vList = Array.isArray(bldg.recent_violations) ? bldg.recent_violations : [];
    const cList = Array.isArray(bldg.recent_complaints) ? bldg.recent_complaints : [];
    const bList = Array.isArray(bldg.bedbug_filings) ? bldg.bedbug_filings : [];

    dom.tabCountViolations.textContent = String(vList.length);
    dom.tabCountComplaints.textContent = String(cList.length);
    dom.tabCountBedbugs.textContent = String(bList.length);

    renderDrawerRecordsTab(bldg, state.drawer.activeTab);
  }

  function renderDrawerRecordsTab(bldg, tabName) {
    state.drawer.activeTab = tabName;
    dom.drawerRecordTabs.querySelectorAll('.record-tab').forEach((btn) => {
      btn.setAttribute('aria-selected', String(btn.dataset.tab === tabName));
    });

    if (tabName === 'violations') {
      const list = Array.isArray(bldg.recent_violations) ? bldg.recent_violations : [];
      if (list.length === 0) {
        dom.drawerRecordsList.innerHTML = '<p class="record-empty">No recent or open HPD violations logged for this building.</p>';
        return;
      }
      dom.drawerRecordsList.innerHTML = list.map((v) => {
        const cls = (v.class || '').toUpperCase();
        const clsStyle = cls === 'C' ? 'rec-class-c' : (cls === 'B' ? 'rec-class-b' : 'rec-class-a');
        const isOpen = (v.status || '').toLowerCase() === 'open';
        const statusStyle = isOpen ? 'rec-open' : 'rec-closed';
        const aptBadge = v.apt ? `<span class="rec-badge rec-neutral">Apt ${escapeHtml(v.apt)}</span>` : '';
        return (
          `<article class="record-card">` +
            `<div class="record-card-top">` +
              `<div class="record-badges">` +
                `<span class="rec-badge ${clsStyle}">Class ${escapeHtml(cls || '—')}</span>` +
                `<span class="rec-badge ${statusStyle}">${escapeHtml(v.status || 'Unknown')}</span>` +
                aptBadge +
              `</div>` +
              `<span class="record-date">${escapeHtml(formatIsoDate(v.date))}</span>` +
            `</div>` +
            `<p class="record-desc">${escapeHtml(v.desc || 'No violation description provided.')}</p>` +
          `</article>`
        );
      }).join('');
      return;
    }

    if (tabName === 'complaints') {
      const list = Array.isArray(bldg.recent_complaints) ? bldg.recent_complaints : [];
      if (list.length === 0) {
        dom.drawerRecordsList.innerHTML = '<p class="record-empty">No recent HPD complaints logged for this building.</p>';
        return;
      }
      dom.drawerRecordsList.innerHTML = list.map((c) => {
        const isOpen = (c.status || '').toUpperCase() === 'OPEN';
        const statusStyle = isOpen ? 'rec-open' : 'rec-closed';
        const aptBadge = c.apt ? `<span class="rec-badge rec-neutral">Apt ${escapeHtml(c.apt)}</span>` : '';
        return (
          `<article class="record-card">` +
            `<div class="record-card-top">` +
              `<div class="record-badges">` +
                `<span class="rec-badge ${statusStyle}">${escapeHtml(c.status || 'Logged')}</span>` +
                aptBadge +
              `</div>` +
              `<span class="record-date">${escapeHtml(formatIsoDate(c.date))}</span>` +
            `</div>` +
            `<p class="record-desc"><strong>${escapeHtml(c.category || 'Complaint')}</strong>${c.code ? ` — ${escapeHtml(c.code)}` : ''}</p>` +
          `</article>`
        );
      }).join('');
      return;
    }

    // Bedbugs tab
    const list = Array.isArray(bldg.bedbug_filings) ? bldg.bedbug_filings : [];
    if (list.length === 0) {
      dom.drawerRecordsList.innerHTML = '<p class="record-empty">No HPD bedbug annual filings recorded for this building.</p>';
      return;
    }
    dom.drawerRecordsList.innerHTML = list.map((f) => {
      const hasInfest = (f.infested || 0) > 0 || (f.reinfested || 0) > 0;
      const badgeCls = hasInfest ? 'rec-open' : 'rec-closed';
      const badgeTxt = hasInfest ? `${f.infested} Infested` : '0 Infested';
      const period = `${formatIsoDate(f.period_start)}${f.period_end ? ' – ' + formatIsoDate(f.period_end) : ''}`;
      return (
        `<article class="record-card">` +
          `<div class="record-card-top">` +
            `<div class="record-badges"><span class="rec-badge ${badgeCls}">${escapeHtml(badgeTxt)}</span></div>` +
            `<span class="record-date">${escapeHtml(period)}</span>` +
          `</div>` +
          `<p class="record-desc">Infested units: <strong>${fmtInt.format(f.infested || 0)}</strong> · Eradicated: <strong>${fmtInt.format(f.eradicated || 0)}</strong> · Re-infested: <strong>${fmtInt.format(f.reinfested || 0)}</strong></p>` +
        `</article>`
      );
    }).join('');
  }

  function closeInspector() {
    if (dom.drawerDialog.open) {
      dom.drawerDialog.close();
    }
  }

  // ---- Reset All Filters ----
  function resetAllFilters() {
    state.query = '';
    dom.searchInput.value = '';
    state.grades.clear();
    for (const k in state.toggles) state.toggles[k] = false;
    state.topRatedMode = false;
    state.savedBeforeTopRated = null;
    applyFiltersAndRender(true);
  }

  // ---- Top Rated Leaderboard Toggle ----
  function toggleTopRated() {
    if (!state.topRatedMode) {
      state.savedBeforeTopRated = {
        sortBy: state.sortBy,
        grades: new Set(state.grades),
      };
      state.topRatedMode = true;
      state.grades.clear();
      state.sortBy = 'score_desc';
    } else {
      state.topRatedMode = false;
      if (state.savedBeforeTopRated) {
        state.sortBy = state.savedBeforeTopRated.sortBy;
        state.grades = new Set(state.savedBeforeTopRated.grades);
        state.savedBeforeTopRated = null;
      }
    }
    applyFiltersAndRender(true);
  }

  // ---- Event Binding ----
  function bindEvents() {
    dom.themeToggle.addEventListener('click', toggleTheme);

    // Borough switcher
    dom.boroughPills.addEventListener('click', (e) => {
      const btn = e.target.closest('.boro-pill');
      if (!btn || !btn.dataset.boro) return;
      if (btn.dataset.boro === state.activeBoro && state.sourcePool.length > 0) return;
      selectBorough(btn.dataset.boro);
    });

    // Search input (instant <5ms filter)
    dom.searchInput.addEventListener('input', (e) => {
      state.query = e.target.value;
      applyFiltersAndRender(true);
    });

    dom.searchClear.addEventListener('click', () => {
      state.query = '';
      dom.searchInput.value = '';
      dom.searchInput.focus();
      applyFiltersAndRender(true);
    });

    // Sort select
    dom.sortSelect.addEventListener('change', (e) => {
      state.sortBy = e.target.value;
      applyFiltersAndRender(true);
    });

    // Grade chips & Distribution bar segments
    function toggleGradeFilter(grade) {
      state.topRatedMode = false;
      if (state.grades.has(grade)) {
        state.grades.delete(grade);
      } else {
        state.grades.add(grade);
      }
      applyFiltersAndRender(true);
    }

    document.querySelectorAll('.chip[data-grade]').forEach((btn) => {
      btn.addEventListener('click', () => toggleGradeFilter(btn.dataset.grade));
    });

    dom.gradeDistBar.addEventListener('click', (e) => {
      const seg = e.target.closest('.dist-seg');
      if (!seg || !seg.dataset.grade) return;
      toggleGradeFilter(seg.dataset.grade);
    });

    // Condition & Program filter chips
    document.querySelectorAll('.chip[data-filter]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const key = btn.dataset.filter;
        state.topRatedMode = false;
        state.toggles[key] = !state.toggles[key];
        applyFiltersAndRender(true);
      });
    });

    dom.clearFiltersBtn.addEventListener('click', resetAllFilters);
    dom.emptyResetBtn.addEventListener('click', resetAllFilters);
    dom.topRatedBtn.addEventListener('click', toggleTopRated);
    dom.errorRetryBtn.addEventListener('click', () => selectBorough(state.activeBoro));

    // Virtualized Table scroll & resize
    dom.tableViewport.addEventListener('scroll', scheduleVirtualPaint, { passive: true });
    window.addEventListener('resize', () => {
      if (state.filteredRows.length > 0) {
        dom.tableSpacer.style.height = `${state.filteredRows.length * getRowHeight()}px`;
        state.lastRangeKey = '';
        scheduleVirtualPaint();
      }
    }, { passive: true });

    // Row click delegation -> Inspector Drawer
    dom.tableRows.addEventListener('click', (e) => {
      const rowBtn = e.target.closest('.bldg-row');
      if (!rowBtn) return;
      openInspector(rowBtn.dataset.id, rowBtn.dataset.bbl);
    });

    // Inspector Drawer controls
    dom.drawerCloseBtn.addEventListener('click', closeInspector);
    dom.drawerDialog.addEventListener('click', (e) => {
      if (e.target === dom.drawerDialog) closeInspector();
    });
    dom.drawerDialog.addEventListener('close', () => {
      state.selectedId = null;
      paintVisibleRows();
    });

    dom.drawerRetryBtn.addEventListener('click', () => {
      if (state.drawer.bldgId && state.drawer.bbl) {
        openInspector(state.drawer.bldgId, state.drawer.bbl);
      }
    });

    dom.drawerCopyBbl.addEventListener('click', async () => {
      if (!state.drawer.bbl) return;
      try {
        await navigator.clipboard.writeText(state.drawer.bbl);
        dom.drawerCopyBblLabel.textContent = 'Copied!';
        window.setTimeout(() => {
          dom.drawerCopyBblLabel.textContent = 'Copy BBL';
        }, 1600);
      } catch (_) {
        dom.drawerCopyBblLabel.textContent = state.drawer.bbl;
      }
    });

    dom.drawerHierarchy.addEventListener('click', (e) => {
      const btn = e.target.closest('[data-inspect-bldg]');
      if (!btn || !state.drawer.lotDetail) return;
      e.preventDefault();
      e.stopPropagation();
      const targetId = btn.dataset.inspectBldg;
      state.selectedId = targetId;
      paintVisibleRows();
      renderDrawerDetails(state.drawer.lotDetail, targetId);
    });

    dom.drawerRecordTabs.addEventListener('click', (e) => {
      const tab = e.target.closest('.record-tab');
      if (!tab || !state.drawer.lotDetail) return;
      const bldg = state.drawer.lotDetail.buildings.find((b) => b.id === state.drawer.bldgId)
        || state.drawer.lotDetail.buildings[0];
      if (bldg) renderDrawerRecordsTab(bldg, tab.dataset.tab);
    });

    // Global keyboard shortcut: '/' focuses search; Escape clears search if focused
    document.addEventListener('keydown', (e) => {
      if (dom.drawerDialog.open) return;
      const tag = document.activeElement ? document.activeElement.tagName : '';
      if (e.key === '/' && tag !== 'INPUT' && tag !== 'TEXTAREA' && tag !== 'SELECT') {
        e.preventDefault();
        dom.searchInput.focus();
        dom.searchInput.select();
      } else if (e.key === 'Escape' && document.activeElement === dom.searchInput && state.query) {
        e.preventDefault();
        state.query = '';
        dom.searchInput.value = '';
        applyFiltersAndRender(true);
      }
    });
  }

  // ---- Init ----
  function resolveInitialBorough() {
    try {
      const params = new URLSearchParams(window.location.search);
      const b = (params.get('boro') || '').toLowerCase();
      if (b === 'all' || Object.prototype.hasOwnProperty.call(BOROUGHS, b)) {
        return b;
      }
    } catch (_) {}
    return 'mn';
  }

  function init() {
    syncThemeButton();
    bindEvents();
    try {
      const params = new URLSearchParams(window.location.search);
      if ((params.get('filter') || '').toLowerCase() === 'open_listings') {
        state.toggles.open_listings = true;
      }
    } catch (_) {}
    selectBorough(resolveInitialBorough());
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();
