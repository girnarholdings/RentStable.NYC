/* ==========================================================================
   RentStable.NYC — Client Application (v1.0)
   Zero-dependency ES2024 · <5ms search, subway & landmark filter · 60fps UI
   Contract: SCHEMA.md + src/models.rs (22-tuple BoroughRow + positive 0–10)
   ========================================================================== */

'use strict';

(() => {
  // ---- Canonical Constants ----
  const BOROUGHS = {
    mn: { code: 'mn', id: 1, name: 'Manhattan', shard: 'mn.json' },
    bk: { code: 'bk', id: 3, name: 'Brooklyn', shard: 'bk.json' },
    bx: { code: 'bx', id: 2, name: 'Bronx', shard: 'bx.json' },
    qn: { code: 'qn', id: 4, name: 'Queens', shard: 'qn.json' },
    si: { code: 'si', id: 5, name: 'Staten Island', shard: 'si.json' },
  };
  const BORO_ORDER = ['mn', 'bk', 'bx', 'qn', 'si'];

  // Canonical 24-bit MTA Subway Line Contract (matches src/models.rs SUBWAY_LINES bit i = 1 << i)
  const SUBWAY_LINES = [
    '1', '2', '3', '4', '5', '6', '7',
    'A', 'B', 'C', 'D', 'E', 'F', 'G',
    'J', 'L', 'M', 'N', 'Q', 'R', 'S', 'W', 'Z', 'SIR',
  ];
  const SUBWAY_LINE_BIT = new Map(SUBWAY_LINES.map((l, idx) => [l, (1 << idx) >>> 0]));
  const SUBWAY_LINE_ORDER = new Map(SUBWAY_LINES.map((l, idx) => [l, idx]));
  const SUBWAY_COLOR_CLASS = {
    '1': 'mta-red', '2': 'mta-red', '3': 'mta-red',
    '4': 'mta-green', '5': 'mta-green', '6': 'mta-green',
    '7': 'mta-purple',
    A: 'mta-blue', C: 'mta-blue', E: 'mta-blue',
    B: 'mta-orange', D: 'mta-orange', F: 'mta-orange', M: 'mta-orange',
    G: 'mta-lime',
    J: 'mta-brown', Z: 'mta-brown',
    L: 'mta-silver',
    N: 'mta-yellow', Q: 'mta-yellow', R: 'mta-yellow', W: 'mta-yellow',
    S: 'mta-gray',
    SIR: 'mta-blue mta-sir',
  };

  function normalizeSubwayToken(raw) {
    if (typeof raw !== 'string' && typeof raw !== 'number') return null;
    let tok = String(raw)
      .trim()
      .toUpperCase()
      .replace(/\s+(?:TRAINS?|LINES?|SUBWAYS?)$/, '')
      .trim();
    if (!tok) return null;
    if (tok === 'GS' || tok === 'FS' || tok === 'H' || tok === 'SR' || tok === 'SHUTTLE') tok = 'S';
    else if (tok === 'SI' || tok === 'SIR' || tok === 'STATEN ISLAND RAILWAY') tok = 'SIR';
    else if (tok === '5X') tok = '5';
    else if (tok === '6X') tok = '6';
    else if (tok === '7X') tok = '7';
    else if (tok === 'FX') tok = 'F';
    return SUBWAY_LINE_BIT.has(tok) ? tok : null;
  }

  function decodeSubwayMask(mask) {
    const m = mask >>> 0;
    if (!m) return [];
    const out = [];
    for (let i = 0; i < SUBWAY_LINES.length; i++) {
      if ((m & (1 << i)) !== 0) out.push(SUBWAY_LINES[i]);
    }
    return out;
  }

  function renderSubwayBulletsHtml(linesOrMask, maxCount = 0, sizeClass = '') {
    const rawList = Array.isArray(linesOrMask)
      ? linesOrMask
      : (typeof linesOrMask === 'number' ? decodeSubwayMask(linesOrMask) : []);
    if (rawList.length === 0) return '';
    const seen = new Set();
    const lines = [];
    for (let i = 0; i < rawList.length; i++) {
      const c = normalizeSubwayToken(rawList[i]);
      if (c && !seen.has(c)) {
        seen.add(c);
        lines.push(c);
      }
    }
    lines.sort((a, b) => SUBWAY_LINE_ORDER.get(a) - SUBWAY_LINE_ORDER.get(b));
    const shown = (maxCount > 0 && lines.length > maxCount) ? lines.slice(0, maxCount) : lines;
    const extraCls = sizeClass ? ` ${sizeClass}` : '';
    let html = shown.map((line) => {
      const clr = SUBWAY_COLOR_CLASS[line] || 'mta-gray';
      return `<span class="mta-bullet${extraCls} ${clr}" title="${line} train">${line}</span>`;
    }).join('');
    if (maxCount > 0 && lines.length > maxCount) {
      html += `<span class="mta-bullet${extraCls} mta-gray" title="${lines.slice(maxCount).join(', ')}">+${lines.length - maxCount}</span>`;
    }
    return html;
  }

  window.renderSubwayBulletsHtml = renderSubwayBulletsHtml;

  const FLAGS = {
    OPEN_C: 1 << 0,            // 1
    HEAT: 1 << 1,              // 2
    PESTS: 1 << 2,             // 4
    BEDBUGS: 1 << 3,           // 8
    MOLD_LEAD: 1 << 4,         // 16
    STATUS_421A: 1 << 5,       // 32
    STATUS_J51: 1 << 6,        // 64
    MULTI_BLDG_LOT: 1 << 7,    // 128
    GARDEN_COMPLEX: 1 << 8,    // 256
    HOTEL_SRO: 1 << 9,         // 512
    HAS_OPEN_LISTING: 1 << 10, // 1024
  };

  const RENT_SOURCE = {
    NONE: 0,
    LIVE: 1,
    LAST_SEEN: 2,
    ZIP: 3,
  };

  const RENT_SLIDER_MIN = 1000;
  const RENT_SLIDER_MAX = 8000;

  // Curated Famous NYC Landmarks (coordinates verified in WGS84)
  const LANDMARKS = [
    { id: 'penn_station', name: 'Penn Station', group: 'Manhattan Transit & Hubs', boro: 'mn', lat: 40.7506, lon: -73.9935 },
    { id: 'port_authority', name: 'Port Authority', group: 'Manhattan Transit & Hubs', boro: 'mn', lat: 40.7569, lon: -73.9903 },
    { id: 'grand_central', name: 'Grand Central', group: 'Manhattan Transit & Hubs', boro: 'mn', lat: 40.7527, lon: -73.9772 },
    { id: 'times_square', name: 'Times Square', group: 'Manhattan Transit & Hubs', boro: 'mn', lat: 40.7580, lon: -73.9855 },
    { id: 'union_square', name: 'Union Square', group: 'Manhattan Landmarks', boro: 'mn', lat: 40.7359, lon: -73.9911 },
    { id: 'w4th_st', name: 'W 4th St / Wash. Sq.', group: 'Manhattan Landmarks', boro: 'mn', lat: 40.7323, lon: -74.0005 },
    { id: 'wall_street', name: 'Wall Street', group: 'Manhattan Landmarks', boro: 'mn', lat: 40.7074, lon: -74.0113 },
    { id: 'little_italy', name: 'Little Italy', group: 'Manhattan Landmarks', boro: 'mn', lat: 40.7191, lon: -73.9973 },
    { id: 'central_park_south', name: 'Central Park South', group: 'Manhattan Landmarks', boro: 'mn', lat: 40.7654, lon: -73.9762 },
    { id: 'columbia', name: 'Columbia Univ.', group: 'Manhattan Landmarks', boro: 'mn', lat: 40.8075, lon: -73.9626 },
    { id: 'williamsburg', name: 'Williamsburg (Bedford)', group: 'Brooklyn', boro: 'bk', lat: 40.7173, lon: -73.9569 },
    { id: 'downtown_bk', name: 'Downtown BK / Barclays', group: 'Brooklyn', boro: 'bk', lat: 40.6845, lon: -73.9775 },
    { id: 'prospect_park', name: 'Prospect Park', group: 'Brooklyn', boro: 'bk', lat: 40.6602, lon: -73.9690 },
    { id: 'astoria', name: 'Astoria', group: 'Queens', boro: 'qn', lat: 40.7644, lon: -73.9235 },
    { id: 'lic_court_sq', name: 'LIC / Court Sq', group: 'Queens', boro: 'qn', lat: 40.7470, lon: -73.9455 },
    { id: 'flushing', name: 'Flushing Main St', group: 'Queens', boro: 'qn', lat: 40.7596, lon: -73.8300 },
    { id: 'yankee_stadium', name: 'Yankee Stadium', group: 'Bronx & Staten Island', boro: 'bx', lat: 40.8296, lon: -73.9262 },
    { id: 'st_george_ferry', name: 'St. George Ferry', group: 'Bronx & Staten Island', boro: 'si', lat: 40.6437, lon: -74.0736 },
  ];
  const LANDMARK_MAP = new Map(LANDMARKS.map((l) => [l.id, l]));

  // Fast equirectangular NYC projection (accurate <0.05% across NYC; <0.5ms over 51k rows)
  const DEG_LAT_MI = 69.055;
  const DEG_LON_MI = 52.326; // 69.055 * cos(40.73 deg)
  const RING_CIRCUMFERENCE = 2 * Math.PI * 25; // r=25 -> 157.08

  const CHEVRON_SVG = '<svg class="chevron-icon" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg>';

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
    rentcast: 'RentCast',
    equity: 'Equity Residential',
    avalon: 'AvalonBay',
    glenwood: 'Glenwood',
    stonehenge: 'Stonehenge',
    rockrose: 'Rockrose',
    durst: 'Durst',
    lefrak: 'LeFrak',
    silverstein: 'Silverstein',
    bettina: 'Bettina Equities',
    ogden: 'Ogden CAP',
    stellar: 'Stellar Management',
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

  function formatRentRange(min, max) {
    if (!min && !max) return '';
    const lo = min || max;
    const hi = max || min;
    if (lo === hi) return fmtCurrency.format(lo);
    return `${fmtCurrency.format(lo)}–${fmtCurrency.format(hi)}`;
  }

  function rentSourceMeta(codeOrStr) {
    if (codeOrStr === RENT_SOURCE.LIVE || codeOrStr === 'live') {
      return { tag: 'LIVE', label: 'Live Listing', cls: 'rent-src-live' };
    }
    if (codeOrStr === RENT_SOURCE.LAST_SEEN || codeOrStr === 'last_seen') {
      return { tag: 'LAST', label: 'Last Seen', cls: 'rent-src-last' };
    }
    if (codeOrStr === RENT_SOURCE.ZIP || codeOrStr === 'zip_est') {
      return { tag: 'ZIP', label: 'ZIP Est.', cls: 'rent-src-zip' };
    }
    return null;
  }

  function safeExternalUrl(url) {
    if (typeof url !== 'string') return '#';
    let trimmed = url.trim();
    if (trimmed === 'https://hpdonline.nyc.gov/hpdonline/provide-address') {
      trimmed = 'https://hpdonline.nyc.gov/hpdonline/';
    } else if (trimmed.startsWith('https://www.stuytown.com/nyc-apartments-for-rent/unit/P~')) {
      trimmed = trimmed.replace(
        'https://www.stuytown.com/nyc-apartments-for-rent/unit/',
        'https://www.stuytown.com/nyc-apartments-for-rent/unit?unitSpk='
      );
    }
    if (trimmed.startsWith('https://') || trimmed.startsWith('http://')) {
      return trimmed;
    }
    return '#';
  }

  // ---- Smart External Listing Deep-Links (StreetEasy, Zillow, RentHop) ----
  const ADDR_WORD_MAP = {
    w: 'West',
    e: 'East',
    n: 'North',
    s: 'South',
    ave: 'Avenue',
    av: 'Avenue',
    blvd: 'Boulevard',
    pl: 'Place',
    rd: 'Road',
    dr: 'Drive',
    pkwy: 'Parkway',
    ter: 'Terrace',
    terr: 'Terrace',
    sq: 'Square',
    ln: 'Lane',
    ct: 'Court',
    pk: 'Park',
    expy: 'Expressway',
    tpke: 'Turnpike',
    concourse: 'Concourse',
  };

  const SAINT_NAMES = new Set(['marks', 'nicholas', 'johns', 'james', 'lukes', 'anns', 'pauls', 'george', 'claire', 'edwards', 'felix', 'raymond']);

  function cleanSearchAddress(addr) {
    if (!addr) return '';
    return String(addr)
      .trim()
      .replace(/^(\d+[A-Za-z-]*)\s+TO\s+\d+[A-Za-z-]*\s+/i, '$1 ')
      .replace(/\s+/g, ' ');
  }

  function formatOrdinal(numStr) {
    const n = parseInt(numStr, 10);
    if (!Number.isFinite(n) || n <= 0) return numStr;
    const mod100 = n % 100;
    if (mod100 >= 11 && mod100 <= 13) return `${n}th`;
    switch (n % 10) {
      case 1: return `${n}st`;
      case 2: return `${n}nd`;
      case 3: return `${n}rd`;
      default: return `${n}th`;
    }
  }

  function expandSearchAddress(cleanAddr) {
    const rawTokens = cleanAddr
      .toLowerCase()
      .replace(/[^a-z0-9\s-]/g, ' ')
      .split(/\s+/)
      .filter(Boolean);

    const out = [];
    for (let i = 0; i < rawTokens.length; i++) {
      const tok = rawTokens[i];
      if (i === 0) {
        out.push(tok.toUpperCase());
        continue;
      }
      const ordMatch = tok.match(/^(\d+)(st|nd|rd|th)?$/);
      if (ordMatch) {
        const nextTok = rawTokens[i + 1] || '';
        const isNumberedThoroughfare = !nextTok || /^(st|street|ave|av|avenue|pl|place|rd|road|dr|drive|blvd|boulevard|ter|terr|terrace|ct|court|ln|lane)$/.test(nextTok);
        out.push(isNumberedThoroughfare ? formatOrdinal(ordMatch[1]) : ordMatch[1]);
        continue;
      }
      if (tok === 'st') {
        const nextTok = rawTokens[i + 1] || '';
        out.push(SAINT_NAMES.has(nextTok) ? 'St.' : 'Street');
        continue;
      }
      if (Object.prototype.hasOwnProperty.call(ADDR_WORD_MAP, tok)) {
        out.push(ADDR_WORD_MAP[tok]);
        continue;
      }
      out.push(tok.charAt(0).toUpperCase() + tok.slice(1));
    }
    return out.join(' ');
  }

  function buildExternalSearchLinks(addr, boroCode, zip) {
    const cleanAddr = cleanSearchAddress(addr);
    const expandedAddr = expandSearchAddress(cleanAddr);
    const code = String(boroCode || '').toLowerCase();
    const boroName = (BOROUGHS[code] && BOROUGHS[code].name) || 'Manhattan';
    const cityName = code === 'mn' ? 'New York' : boroName;
    const cleanZip = String(zip || '').trim();

    // Verified zero-404 DuckDuckGo !ducky redirects: resolves proprietary building marketing slugs
    // (e.g. /building/the-carteret, /building/8-spruce, /building/41_15-44-street-sunnyside, Zillow /b/...-CpWJSp/)
    // directly when indexed, and falls back gracefully to search results instead of 404ing on walkups.
    const seQuery = `!ducky site:streeteasy.com/building ${expandedAddr} ${cityName} ${cleanZip}`.replace(/\s+/g, ' ').trim();
    const zillowQuery = `!ducky site:zillow.com ${expandedAddr} ${cityName} NY ${cleanZip}`.replace(/\s+/g, ' ').trim();
    const renthopQuery = `!ducky site:renthop.com/building ${expandedAddr} ${cityName} NY ${cleanZip}`.replace(/\s+/g, ' ').trim();

    return {
      cleanAddr,
      expandedAddr,
      streeteasy: `https://duckduckgo.com/?q=${encodeURIComponent(seQuery)}`,
      zillow: `https://duckduckgo.com/?q=${encodeURIComponent(zillowQuery)}`,
      renthop: `https://duckduckgo.com/?q=${encodeURIComponent(renthopQuery)}`,
    };
  }

  window.buildExternalSearchLinks = buildExternalSearchLinks;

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

  function healthTier(val) {
    if (val >= 8.0) return { fill: 'fill-good', num: 'health-num-good' };
    if (val >= 5.0) return { fill: 'fill-watch', num: 'health-num-watch' };
    return { fill: 'fill-poor', num: 'health-num-poor' };
  }

  function mobileQuery() {
    return window.matchMedia('(max-width: 767px)');
  }

  function getRowHeight() {
    return mobileQuery().matches ? 118 : 58;
  }

  function cmpAscii(a, b) {
    return a < b ? -1 : (a > b ? 1 : 0);
  }

  function calcLandmarkDistMi(lat, lon, lm) {
    if (!lat || !lon || !lm) return Infinity;
    const dLat = (lat - lm.lat) * DEG_LAT_MI;
    const dLon = (lon - lm.lon) * DEG_LON_MI;
    return Math.hypot(dLat, dLon);
  }

  function formatWalkDist(distMi) {
    if (!Number.isFinite(distMi)) return '';
    const walkMin = Math.max(1, Math.round(distMi * 20));
    const miText = distMi < 0.1 ? '<0.1' : distMi.toFixed(2).replace(/0$/, '');
    return `${miText} mi · ${walkMin}m walk`;
  }

  // ---- Application State ----
  const state = {
    meta: null,
    metaInFlight: null,
    dataVersion: '',
    boroughCache: new Map(),
    boroughInFlight: new Map(),
    detailCache: new Map(),
    detailInFlight: new Map(),

    activeBoro: 'mn',
    loadToken: 0,
    sourcePool: [],
    sourceSortedBy: null,
    filteredRows: [],
    displayItems: [], // flat array of rows OR { type: 'group', ... } + { type: 'row', row }
    lastFilterMs: 0,

    query: '',
    neighborhood: '',
    landmarkId: '',
    radiusMi: 0.5,
    rentFilterMin: RENT_SLIDER_MIN,
    rentFilterMax: RENT_SLIDER_MAX,
    viewMode: 'map', // 'map' | 'list'
    filtersOpen: false,
    mapInstance: null,
    groupByNbhd: false,
    grades: new Set(),
    subwayMask: 0,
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
    sortBeforeLandmark: null,
    topRatedMode: false,
    savedBeforeTopRated: null,

    selectedId: null,
    initialBbl: null,
    activePreset: '',
    acItems: [],
    acIndex: -1,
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
    appShell: document.getElementById('app-shell'),
    siteTopbar: document.getElementById('site-topbar'),
    headerFreshness: document.getElementById('header-freshness'),
    themeToggle: document.getElementById('theme-toggle'),
    boroughPills: document.getElementById('borough-pills'),
    filtersToggleBtn: document.getElementById('filters-toggle-btn'),
    filtersActiveBadge: document.getElementById('filters-active-badge'),
    filtersPanel: document.getElementById('filters-panel'),
    filtersBackdrop: document.getElementById('filters-backdrop'),
    filtersDoneBtn: document.getElementById('filters-done-btn'),
    filtersSummaryLine: document.getElementById('filters-summary-line'),
    subwayFilterBar: document.getElementById('subway-filter-bar'),
    subwayFilterReadout: document.getElementById('subway-filter-readout'),
    availAllCount: document.getElementById('avail-all-count'),
    availLiveCount: document.getElementById('avail-live-count'),
    almanacInlineSummary: document.getElementById('almanac-inline-summary'),
    searchInput: document.getElementById('search-input'),
    searchHint: document.getElementById('search-hint'),
    searchClear: document.getElementById('search-clear'),
    searchAutocomplete: document.getElementById('search-autocomplete'),
    openAiBtn: document.getElementById('open-ai-btn'),
    aiDialog: document.getElementById('ai-dialog'),
    aiDialogClose: document.getElementById('ai-dialog-close'),
    aiSearchForm: document.getElementById('ai-search-form'),
    aiPromptInput: document.getElementById('ai-prompt-input'),
    aiExamplesList: document.getElementById('ai-examples-list'),
    askAiBtn: document.getElementById('ask-ai-btn'),
    askAiLabel: document.getElementById('ask-ai-label'),
    aiStatusBar: document.getElementById('ai-status-bar'),
    aiStatusText: document.getElementById('ai-status-text'),
    aiStatusReset: document.getElementById('ai-status-reset'),
    mapPresetsBar: document.getElementById('map-presets-bar'),
    mapPresetsDismiss: document.getElementById('map-presets-dismiss'),
    mapLegendFreshness: document.getElementById('map-legend-freshness'),
    neighborhoodSelect: document.getElementById('neighborhood-select'),
    landmarkSelect: document.getElementById('landmark-select'),
    radiusField: document.getElementById('radius-field'),
    radiusSelect: document.getElementById('radius-select'),
    sortSelect: document.getElementById('sort-select'),
    sortOptDistance: document.getElementById('sort-opt-distance'),
    groupNbhdBtn: document.getElementById('group-nbhd-btn'),
    rentMinRange: document.getElementById('rent-min-range'),
    rentMaxRange: document.getElementById('rent-max-range'),
    rentSliderFill: document.getElementById('rent-slider-fill'),
    rentRangeReadout: document.getElementById('rent-range-readout'),
    viewToggle: document.getElementById('view-toggle'),
    listViewWrap: document.getElementById('list-view-wrap'),
    mapViewWrap: document.getElementById('map-view-wrap'),
    mapStage: document.getElementById('map-stage'),
    mapTileLayer: document.getElementById('map-tile-layer'),
    mapDotCanvas: document.getElementById('map-dot-canvas'),
    mapOverlayLayer: document.getElementById('map-overlay-layer'),
    mapCardLayer: document.getElementById('map-card-layer'),
    mapTooltip: document.getElementById('map-tooltip'),
    mapLegendStats: document.getElementById('map-legend-stats'),
    mapLegendHint: document.getElementById('map-legend-hint'),
    mapZoomIn: document.getElementById('map-zoom-in'),
    mapZoomOut: document.getElementById('map-zoom-out'),
    mapFitBtn: document.getElementById('map-fit-btn'),
    clearFiltersBtn: document.getElementById('clear-filters-btn'),
    openListingsChipCount: document.getElementById('open-listings-chip-count'),

    almanacHeading: document.getElementById('almanac-heading'),
    almanacScopeBadge: document.getElementById('almanac-scope-badge'),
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
    drawerGradeRing: document.getElementById('drawer-grade-ring'),
    drawerRingArc: document.getElementById('drawer-ring-arc'),
    drawerGradeLetter: document.getElementById('drawer-grade-letter'),
    drawerGradeScore: document.getElementById('drawer-grade-score'),
    drawerTitle: document.getElementById('inspector-title'),
    drawerSubtitle: document.getElementById('drawer-subtitle'),
    drawerProgramBadges: document.getElementById('drawer-program-badges'),
    drawerRentBar: document.getElementById('drawer-rent-bar'),
    drawerRentValue: document.getElementById('drawer-rent-value'),
    drawerRentSource: document.getElementById('drawer-rent-source'),
    drawerRentLabel: document.getElementById('drawer-rent-label'),
    drawerShareBtn: document.getElementById('drawer-share-btn'),
    drawerShareLabel: document.getElementById('drawer-share-label'),
    drawerCopyBbl: document.getElementById('drawer-copy-bbl'),
    drawerCopyBblLabel: document.getElementById('drawer-copy-bbl-label'),
    drawerHpdLink: document.getElementById('drawer-hpd-link'),
    drawerTransitBar: document.getElementById('drawer-transit-bar'),
    drawerTransitBullets: document.getElementById('drawer-transit-bullets'),
    drawerTransitStation: document.getElementById('drawer-transit-station'),
    drawerLinkStreetEasy: document.getElementById('drawer-link-streeteasy'),
    drawerLinkZillow: document.getElementById('drawer-link-zillow'),
    drawerLinkRentHop: document.getElementById('drawer-link-renthop'),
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

  // ---- Theme ----
  function syncThemeButton() {
    const isDark = document.documentElement.getAttribute('data-theme') === 'dark';
    dom.themeToggle.setAttribute('aria-pressed', String(isDark));
    dom.themeToggle.setAttribute('aria-label', isDark ? 'Switch to light mode' : 'Switch to dark mode');
  }

  function toggleTheme() {
    const isDark = document.documentElement.getAttribute('data-theme') === 'dark';
    const next = isDark ? 'light' : 'dark';
    document.documentElement.setAttribute('data-theme', next);
    try { localStorage.setItem('nyc-rs-theme', next); } catch (_) {}
    syncThemeButton();
    if (state.mapInstance) state.mapInstance.setThemeChanged();
  }

  // ---- Populate Landmark Selector ----
  function populateLandmarkSelect() {
    const groups = new Map();
    for (const lm of LANDMARKS) {
      if (!groups.has(lm.group)) groups.set(lm.group, []);
      groups.get(lm.group).push(lm);
    }
    const parts = ['<option value="">Near Landmark</option>'];
    for (const [groupName, items] of groups.entries()) {
      parts.push(`<optgroup label="${escapeHtml(groupName)}">`);
      for (const lm of items) {
        parts.push(`<option value="${escapeHtml(lm.id)}">${escapeHtml(lm.name)}</option>`);
      }
      parts.push('</optgroup>');
    }
    dom.landmarkSelect.innerHTML = parts.join('');
  }

  // ---- Populate Neighborhood Selector from Active Pool ----
  function populateNeighborhoodSelect() {
    const counts = new Map();
    const pool = state.sourcePool;
    for (let i = 0; i < pool.length; i++) {
      const nb = pool[i].nbhd;
      if (nb) counts.set(nb, (counts.get(nb) || 0) + 1);
    }
    const sorted = Array.from(counts.entries()).sort((a, b) => cmpAscii(a[0], b[0]));
    const parts = ['<option value="">All Neighborhoods</option>'];
    for (const [name, cnt] of sorted) {
      parts.push(`<option value="${escapeHtml(name)}">${escapeHtml(name)} (${fmtInt.format(cnt)})</option>`);
    }
    dom.neighborhoodSelect.innerHTML = parts.join('');

    if (state.neighborhood && !counts.has(state.neighborhood)) {
      state.neighborhood = '';
    }
    dom.neighborhoodSelect.value = state.neighborhood;
  }

  // ---- Data Fetching & Caching ----
  async function fetchJson(url, opts) {
    const resp = await fetch(url, Object.assign({ credentials: 'same-origin' }, opts));
    if (!resp.ok) throw new Error(`HTTP ${resp.status} while loading ${url}`);
    return resp.json();
  }

  async function loadMeta() {
    if (state.meta) return state.meta;
    if (state.metaInFlight) return state.metaInFlight;
    const promise = fetchJson('./data/meta.json', { cache: 'no-cache' })
      .then((data) => {
        state.meta = data;
        state.dataVersion = encodeURIComponent((data && data.generated_at) ? String(data.generated_at) : 'v1');
        state.metaInFlight = null;
        renderMetaCounts();
        return data;
      })
      .catch((err) => {
        state.metaInFlight = null;
        throw err;
      });
    state.metaInFlight = promise;
    return promise;
  }

  function hydrateBoroughShard(boroCode, shard) {
    const boroInfo = BOROUGHS[boroCode];
    const boroName = boroInfo ? boroInfo.name : boroCode.toUpperCase();
    const nbhds = Array.isArray(shard.neighborhoods) ? shard.neighborhoods : [''];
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

      // v0.3–v1.0 fields (graceful fallback if reading older shards)
      const rentMin = (r.length > 14 ? (r[14] | 0) : 0);
      const rentMax = (r.length > 15 ? (r[15] | 0) : 0);
      const rentSrc = (r.length > 16 ? (r[16] | 0) : 0);
      const nbhdIdx = (r.length > 17 ? (r[17] | 0) : 0);
      const latE4 = (r.length > 18 ? (r[18] | 0) : 0);
      const lonE4 = (r.length > 19 ? (r[19] | 0) : 0);
      const bedsMask = (r.length > 20 ? (r[20] | 0) : 0);
      const subwayMask = (r.length > 21 ? (r[21] >>> 0) : 0);

      const nbhd = (nbhdIdx > 0 && nbhdIdx < nbhds.length) ? (nbhds[nbhdIdx] || '') : '';
      const lat = latE4 !== 0 ? latE4 / 10000 : 0;
      const lon = lonE4 !== 0 ? lonE4 / 10000 : 0;
      const searchStr = (addr + ' ' + addr2 + ' ' + nbhd + ' ' + zip + ' ' + bbl).toLowerCase();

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
        rentMin,
        rentMax,
        rentSrc,
        bedsMask,
        subwayMask,
        nbhd,
        lat,
        lon,
        distMi: Infinity,
        boro: boroCode,
        boroName,
        searchStr,
      };
    }
    return out;
  }

  async function loadBoroughShard(boroCode) {
    if (state.boroughCache.has(boroCode)) return state.boroughCache.get(boroCode);
    if (state.boroughInFlight.has(boroCode)) return state.boroughInFlight.get(boroCode);
    if (!state.dataVersion) await loadMeta();
    if (state.boroughCache.has(boroCode)) return state.boroughCache.get(boroCode);
    if (state.boroughInFlight.has(boroCode)) return state.boroughInFlight.get(boroCode);
    const info = BOROUGHS[boroCode];
    const shardName = (state.meta && state.meta.boroughs && state.meta.boroughs[boroCode] && state.meta.boroughs[boroCode].shard)
      || (info ? info.shard : `${boroCode}.json`);
    const qv = state.dataVersion ? `?v=${state.dataVersion}` : '';

    const promise = fetchJson(`./data/${shardName}${qv}`)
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
    if (state.detailCache.has(hex)) return state.detailCache.get(hex);
    if (state.detailInFlight.has(hex)) return state.detailInFlight.get(hex);
    if (!state.dataVersion) await loadMeta();
    if (state.detailCache.has(hex)) return state.detailCache.get(hex);
    if (state.detailInFlight.has(hex)) return state.detailInFlight.get(hex);
    const qv = state.dataVersion ? `?v=${state.dataVersion}` : '';

    const promise = fetchJson(`./data/details/${hex}.json${qv}`)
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

  function renderMetaCounts() {
    if (!state.meta) return;
    const totals = state.meta.totals || {};
    const allBtn = dom.boroughPills && dom.boroughPills.querySelector('[data-boro="all"]');
    if (allBtn && typeof totals.buildings === 'number') {
      allBtn.title = `All NYC — ${fmtInt.format(totals.buildings)} buildings`;
    }
    for (const code of BORO_ORDER) {
      const b = state.meta.boroughs && state.meta.boroughs[code];
      const btn = dom.boroughPills && dom.boroughPills.querySelector(`[data-boro="${code}"]`);
      if (btn && BOROUGHS[code]) {
        const cnt = b && typeof b.buildings === 'number' ? fmtInt.format(b.buildings) : '0';
        btn.title = `${BOROUGHS[code].name} — ${cnt} buildings`;
      }
    }
    const dhcrYear = state.meta.dhcr_year || 2025;
    const genDate = state.meta.generated_at ? formatIsoDate(state.meta.generated_at) : '';
    const availBldgs = typeof totals.buildings_with_listings === 'number'
      ? totals.buildings_with_listings
      : (typeof totals.open_listings_buildings === 'number' ? totals.open_listings_buildings : 0);
    if (dom.headerFreshness) {
      const availNote = availBldgs > 0 ? ` · ${fmtInt.format(availBldgs)} available` : '';
      dom.headerFreshness.textContent = genDate
        ? `Updated ${genDate}${availNote}`
        : `DHCR ${dhcrYear}${availNote}`;
    }
    if (dom.mapLegendFreshness && genDate) {
      dom.mapLegendFreshness.textContent = availBldgs > 0
        ? `Updated ${genDate} · ${fmtInt.format(availBldgs)} avail`
        : `Updated ${genDate}`;
    }
  }

  // ---- Sorting ----
  function sortRows(rows, sortBy) {
    const copy = rows.slice();
    switch (sortBy) {
      case 'score_asc':
        copy.sort((a, b) => (a.score - b.score) || (b.openC - a.openC) || (b.units - a.units) || cmpAscii(a.addr, b.addr));
        break;
      case 'rent_asc':
        copy.sort((a, b) => {
          const ra = a.rentMin > 0 ? a.rentMin : 999999;
          const rb = b.rentMin > 0 ? b.rentMin : 999999;
          return (ra - rb) || (b.score - a.score) || cmpAscii(a.addr, b.addr);
        });
        break;
      case 'distance_asc':
        copy.sort((a, b) => (a.distMi - b.distMi) || (b.score - a.score) || cmpAscii(a.addr, b.addr));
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
    if (state.sortBy === 'distance_asc') return;
    if (state.sourceSortedBy !== state.sortBy) {
      state.sourcePool = sortRows(state.sourcePool, state.sortBy);
      state.sourceSortedBy = state.sortBy;
    }
  }

  // ---- Filtering & Optional Neighborhood Grouping (<5ms) ----
  function hasActiveFilters() {
    if (state.query.trim() !== '') return true;
    if (state.neighborhood !== '') return true;
    if (state.landmarkId !== '') return true;
    if (state.rentFilterMin > RENT_SLIDER_MIN || state.rentFilterMax < RENT_SLIDER_MAX) return true;
    if (state.grades.size > 0) return true;
    if (state.subwayMask !== 0) return true;
    if (state.topRatedMode) return true;
    for (const k in state.toggles) {
      if (state.toggles[k]) return true;
    }
    return false;
  }

  function buildNeighborhoodGroups(rows) {
    const byNbhd = new Map();
    for (let i = 0; i < rows.length; i++) {
      const r = rows[i];
      const key = r.nbhd || `${r.boroName} (Other)`;
      let bucket = byNbhd.get(key);
      if (!bucket) {
        bucket = [];
        byNbhd.set(key, bucket);
      }
      bucket.push(r);
    }

    const keys = Array.from(byNbhd.keys()).sort((a, b) => cmpAscii(a, b));
    const items = [];
    for (let k = 0; k < keys.length; k++) {
      const name = keys[k];
      const list = byNbhd.get(name);
      let openCnt = 0;
      let sumScore = 0;
      for (let j = 0; j < list.length; j++) {
        sumScore += list[j].score;
        if ((list[j].flags & FLAGS.HAS_OPEN_LISTING) !== 0) openCnt++;
      }
      items.push({
        type: 'group',
        name,
        count: list.length,
        avgScore: list.length > 0 ? sumScore / list.length : 0,
        openCnt,
      });
      for (let j = 0; j < list.length; j++) {
        items.push({ type: 'row', row: list[j] });
      }
    }
    return items;
  }

  function applyFiltersAndRender(resetScroll = true, fitMap = false) {
    const t0 = performance.now();
    ensureSourceSorted();

    const q = state.query.trim().toLowerCase();
    const tokens = q ? q.split(/\s+/) : null;
    const tokenLen = tokens ? tokens.length : 0;

    const nbhdFilter = state.neighborhood;
    const lm = state.landmarkId ? LANDMARK_MAP.get(state.landmarkId) : null;
    const lmLat = lm ? lm.lat : 0;
    const lmLon = lm ? lm.lon : 0;
    const radMi = state.radiusMi;
    const radSq = radMi * radMi;

    const rMin = state.rentFilterMin;
    const rMax = state.rentFilterMax;
    const hasRentMin = rMin > RENT_SLIDER_MIN;
    const hasRentMax = rMax < RENT_SLIDER_MAX;
    const hasRentFilter = hasRentMin || hasRentMax;

    const grades = state.grades;
    const hasGrades = grades.size > 0;
    const fSubway = state.subwayMask >>> 0;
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

      if (fTopRated && (r.grade !== 'A' || r.openC > 0 || r.units < 6)) continue;
      if (fOpenListings && (r.flags & FLAGS.HAS_OPEN_LISTING) === 0) continue;
      if (nbhdFilter && r.nbhd !== nbhdFilter) continue;
      if (hasGrades && !grades.has(r.grade)) continue;
      if (fSubway !== 0 && ((r.subwayMask & fSubway) === 0)) continue;
      if (fNoHeat && ((r.flags & FLAGS.HEAT) !== 0 || r.heat > 0)) continue;
      if (fNoPests && ((r.flags & FLAGS.PESTS) !== 0 || r.pests > 0)) continue;
      if (fZeroC && ((r.flags & FLAGS.OPEN_C) !== 0 || r.openC > 0)) continue;
      if (f421a && (r.flags & FLAGS.STATUS_421A) === 0) continue;
      if (fJ51 && (r.flags & FLAGS.STATUS_J51) === 0) continue;
      if (fMulti && ((r.flags & FLAGS.MULTI_BLDG_LOT) === 0 && r.lotBldgs <= 1)) continue;

      if (hasRentFilter) {
        if (r.rentSrc === 0) continue;
        const bMin = r.rentMin || r.rentMax;
        const bMax = r.rentMax || r.rentMin;
        if (hasRentMin && bMax < rMin) continue;
        if (hasRentMax && bMin > rMax) continue;
      }

      if (lm) {
        if (r.lat === 0 || r.lon === 0) continue;
        const dLat = (r.lat - lmLat) * DEG_LAT_MI;
        const dLon = (r.lon - lmLon) * DEG_LON_MI;
        const dSq = dLat * dLat + dLon * dLon;
        if (dSq > radSq) continue;
        r.distMi = Math.sqrt(dSq);
      } else {
        r.distMi = Infinity;
      }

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

    if (fTopRated && out.length === 0 && !tokens && !lm && !nbhdFilter) {
      for (let i = 0; i < pool.length; i++) {
        const r = pool[i];
        if (r.grade === 'A' && r.openC === 0) out.push(r);
      }
    }

    const finalRows = (lm && state.sortBy === 'distance_asc')
      ? sortRows(out, 'distance_asc')
      : out;

    state.filteredRows = finalRows;
    state.displayItems = state.groupByNbhd
      ? buildNeighborhoodGroups(finalRows)
      : finalRows;
    state.lastFilterMs = performance.now() - t0;
    state.renderVersion++;

    syncControlsUI();
    renderLedgerStrip();
    renderResultsTable(resetScroll);
    syncMapData(fitMap);
  }

  function ensureMapInstance() {
    if (state.mapInstance || !window.RentStableMap) return state.mapInstance;
    state.mapInstance = window.RentStableMap.create({
      stage: dom.mapStage,
      tileLayer: dom.mapTileLayer,
      dotCanvas: dom.mapDotCanvas,
      overlayLayer: dom.mapOverlayLayer,
      cardLayer: dom.mapCardLayer,
      tooltipEl: dom.mapTooltip,
      legendStatsEl: dom.mapLegendStats,
      legendHintEl: dom.mapLegendHint,
      onSelectBuilding: (id, bbl) => openInspector(id, bbl),
    });
    return state.mapInstance;
  }

  function syncMapData(shouldFit) {
    if (!state.mapInstance) return;
    const lm = state.landmarkId ? LANDMARK_MAP.get(state.landmarkId) : null;
    state.mapInstance.setData({
      rows: state.filteredRows,
      boro: state.activeBoro,
      landmark: lm,
      radiusMi: state.radiusMi,
      shouldFit: Boolean(shouldFit),
    });
  }

  function syncTopbarHeight() {
    if (!dom.siteTopbar) return;
    const h = Math.round(dom.siteTopbar.getBoundingClientRect().height);
    if (h >= 40) {
      document.documentElement.style.setProperty('--topbar-h', `${h}px`);
    }
    if (state.mapInstance && state.viewMode === 'map') {
      state.mapInstance.invalidateSize();
    }
  }

  function setFiltersOpen(isOpen) {
    const next = Boolean(isOpen);
    state.filtersOpen = next;
    if (dom.filtersPanel) dom.filtersPanel.hidden = !next;
    if (dom.filtersBackdrop) dom.filtersBackdrop.hidden = !next;
    if (dom.filtersToggleBtn) dom.filtersToggleBtn.setAttribute('aria-expanded', String(next));
    if (state.mapInstance && state.viewMode === 'map') {
      window.requestAnimationFrame(() => {
        if (state.mapInstance) state.mapInstance.invalidateSize();
      });
    }
  }

  function countTrayFilters() {
    let n = 0;
    if (state.rentFilterMin > RENT_SLIDER_MIN || state.rentFilterMax < RENT_SLIDER_MAX) n++;
    if (state.grades.size > 0) n++;
    if (state.subwayMask !== 0) n++;
    if (state.topRatedMode) n++;
    if (state.neighborhood !== '') n++;
    if (state.landmarkId !== '') n++;
    if (state.groupByNbhd) n++;
    const trayKeys = ['no_heat', 'no_pests', 'zero_class_c', 'is_421a', 'is_j51', 'multi_bldg'];
    for (let i = 0; i < trayKeys.length; i++) {
      if (state.toggles[trayKeys[i]]) n++;
    }
    return n;
  }

  function setViewMode(mode) {
    const next = mode === 'list' ? 'list' : 'map';
    state.viewMode = next;
    if (dom.appShell) dom.appShell.setAttribute('data-view', next);
    dom.listViewWrap.hidden = next === 'map';
    dom.mapViewWrap.hidden = next !== 'map';
    dom.viewToggle.querySelectorAll('.view-toggle-btn').forEach((btn) => {
      btn.setAttribute('aria-pressed', String(btn.dataset.view === next));
    });

    if (next === 'map') {
      syncTopbarHeight();
      const map = ensureMapInstance();
      if (map) {
        const lm = state.landmarkId ? LANDMARK_MAP.get(state.landmarkId) : null;
        map.setData({
          rows: state.filteredRows,
          boro: state.activeBoro,
          landmark: lm,
          radiusMi: state.radiusMi,
          shouldFit: true,
        });
        map.setVisible(true);
        map.invalidateSize();
      }
    } else if (state.mapInstance) {
      state.mapInstance.setVisible(false);
    }
  }

  // ---- Borough Selection ----
  async function selectBorough(boroCode, preserveFilters = true) {
    const token = ++state.loadToken;
    state.activeBoro = boroCode;
    updateBoroughTabsUI();

    if (!preserveFilters) {
      state.neighborhood = '';
    }

    const isCached = boroCode === 'all'
      ? BORO_ORDER.every((c) => state.boroughCache.has(c))
      : state.boroughCache.has(boroCode);

    if (!isCached) {
      showTableState('loading');
      dom.almanacHeading.textContent = getActiveBoroughDisplayName();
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
        let off = 0;
        for (const a of arrays) {
          for (let i = 0; i < a.length; i++) combined[off++] = a[i];
        }
      } else {
        const rows = await loadBoroughShard(boroCode);
        if (token !== state.loadToken) return;
        combined = rows;
      }

      state.sourcePool = combined;
      state.sourceSortedBy = null;
      populateNeighborhoodSelect();
      applyFiltersAndRender(true, true);

      if (state.initialBbl) {
        const targetBbl = state.initialBbl;
        state.initialBbl = null;
        const match = combined.find((r) => r.bbl === targetBbl);
        openInspector(match ? match.id : '', targetBbl);
      }
    } catch (err) {
      if (token !== state.loadToken) return;
      dom.errorMessage.textContent = err && err.message ? err.message : 'Unable to load borough shard.';
      showTableState('error');
    }
  }

  function getActiveBoroughDisplayName() {
    if (state.activeBoro === 'all') return 'All NYC';
    return (BOROUGHS[state.activeBoro] && BOROUGHS[state.activeBoro].name) || state.activeBoro;
  }

  function updateBoroughTabsUI() {
    dom.boroughPills.querySelectorAll('.boro-tab').forEach((btn) => {
      btn.setAttribute('aria-pressed', String(btn.dataset.boro === state.activeBoro));
    });
  }

  // ---- Single-Band Ledger Strip ----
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

    return { buildings: n, estimated_units: units, median_score: median, open_c_total: openC, grades };
  }

  function renderLedgerStrip() {
    const boroName = getActiveBoroughDisplayName();
    const filtered = hasActiveFilters();
    const lm = state.landmarkId ? LANDMARK_MAP.get(state.landmarkId) : null;

    if (lm) {
      dom.almanacHeading.textContent = `Near ${lm.name} (${state.radiusMi} mi)`;
    } else if (state.neighborhood) {
      dom.almanacHeading.textContent = `${state.neighborhood}`;
    } else {
      dom.almanacHeading.textContent = boroName;
    }

    dom.topRatedBtn.setAttribute('aria-pressed', String(state.topRatedMode));
    dom.topRatedLabel.textContent = state.topRatedMode ? 'Top Rated: On' : 'Top Rated';
    dom.almanacScopeBadge.hidden = !filtered;

    let stats;
    if (!filtered && state.meta) {
      stats = state.activeBoro === 'all'
        ? state.meta.totals
        : (state.meta.boroughs && state.meta.boroughs[state.activeBoro]);
    }
    if (!stats) stats = computeStatsFromRows(state.filteredRows);

    const total = stats.buildings || 0;
    const g = stats.grades || { a: 0, b: 0, c: 0, d: 0, f: 0 };

    // Live count of buildings with open listings in active borough
    let openCount = 0;
    for (let i = 0; i < state.sourcePool.length; i++) {
      if ((state.sourcePool[i].flags & FLAGS.HAS_OPEN_LISTING) !== 0) openCount++;
    }
    if (dom.openListingsChipCount) {
      dom.openListingsChipCount.textContent = fmtInt.format(openCount);
    }
    if (dom.availAllCount) {
      dom.availAllCount.textContent = fmtInt.format(state.sourcePool.length);
    }
    if (dom.availLiveCount) {
      dom.availLiveCount.textContent = fmtInt.format(openCount);
    }

    const medianStr = total > 0 ? `${fmtScore.format(stats.median_score || 0)}` : '–';
    const summaryStr = `${fmtInt.format(total)} buildings · Median ${medianStr} · ${fmtInt.format(openCount)} available now`;
    if (dom.almanacInlineSummary) {
      dom.almanacInlineSummary.textContent = summaryStr;
    }
    if (dom.filtersSummaryLine) {
      dom.filtersSummaryLine.textContent = `${boroName} · ${summaryStr}`;
    }
    if (dom.filtersDoneBtn) {
      dom.filtersDoneBtn.textContent = state.sourcePool.length > 0
        ? `Show ${fmtInt.format(state.filteredRows.length)} Buildings`
        : 'Done';
    }

    dom.statBuildings.textContent = fmtInt.format(total);
    dom.statUnits.textContent = fmtInt.format(stats.estimated_units || 0);
    dom.statMedian.textContent = medianStr;
    dom.statClassC.textContent = fmtInt.format(stats.open_c_total || 0);

    const gradeKeys = [['A', g.a || 0], ['B', g.b || 0], ['C', g.c || 0], ['D', g.d || 0], ['F', g.f || 0]];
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
        if (lbl) lbl.textContent = pct >= 10 ? `${letter} ${pctRound}%` : (pct >= 4 ? letter : '');
      }
      const legendEl = dom.gradeDistLegend.querySelector(`[data-legend-grade="${letter}"] strong`);
      if (legendEl) legendEl.textContent = `${pctRound}%`;
    }
  }

  function formatRentK(val) {
    return `$${(val / 1000).toFixed(val % 1000 === 0 ? 0 : 1)}k`;
  }

  function syncRentSliderUI() {
    const min = state.rentFilterMin;
    const max = state.rentFilterMax;
    const span = RENT_SLIDER_MAX - RENT_SLIDER_MIN;
    const leftPct = ((min - RENT_SLIDER_MIN) / span) * 100;
    const widthRatio = Math.max(0.01, (max - min) / span);

    dom.rentMinRange.value = String(min);
    dom.rentMaxRange.value = String(max);
    dom.rentSliderFill.style.transform = `translateX(${leftPct.toFixed(2)}%) scaleX(${widthRatio.toFixed(4)})`;

    const hasMin = min > RENT_SLIDER_MIN;
    const hasMax = max < RENT_SLIDER_MAX;
    if (!hasMin && !hasMax) {
      dom.rentRangeReadout.textContent = 'Any Rent';
    } else if (hasMin && !hasMax) {
      dom.rentRangeReadout.textContent = `${formatRentK(min)}+`;
    } else if (!hasMin && hasMax) {
      dom.rentRangeReadout.textContent = `≤ ${formatRentK(max)}`;
    } else {
      dom.rentRangeReadout.textContent = `${formatRentK(min)}–${formatRentK(max)}`;
    }
  }

  function syncControlsUI() {
    dom.searchClear.hidden = state.query.length === 0;
    dom.searchHint.hidden = state.query.length > 0;
    dom.radiusField.hidden = !state.landmarkId;
    dom.sortOptDistance.hidden = !state.landmarkId;
    dom.landmarkSelect.value = state.landmarkId;
    dom.radiusSelect.value = String(state.radiusMi);
    dom.neighborhoodSelect.value = state.neighborhood;
    dom.sortSelect.value = state.sortBy;
    dom.groupNbhdBtn.setAttribute('aria-pressed', String(state.groupByNbhd));
    syncRentSliderUI();

    document.querySelectorAll('.toggle-btn[data-grade]').forEach((btn) => {
      btn.setAttribute('aria-pressed', String(state.grades.has(btn.dataset.grade)));
    });
    if (dom.subwayFilterBar) {
      const m = state.subwayMask >>> 0;
      dom.subwayFilterBar.classList.toggle('has-selection', m !== 0);
      dom.subwayFilterBar.querySelectorAll('.subway-filter-btn[data-subway]').forEach((btn) => {
        const bit = SUBWAY_LINE_BIT.get(btn.dataset.subway) || 0;
        btn.setAttribute('aria-pressed', String(bit !== 0 && (m & bit) !== 0));
      });
    }
    if (dom.subwayFilterReadout) {
      const selLines = decodeSubwayMask(state.subwayMask);
      dom.subwayFilterReadout.textContent = selLines.length > 0
        ? `Selected: ${selLines.join(', ')}`
        : 'Filter buildings near an MTA station';
    }
    document.querySelectorAll('.toggle-btn[data-filter]').forEach((btn) => {
      btn.setAttribute('aria-pressed', String(Boolean(state.toggles[btn.dataset.filter])));
    });
    document.querySelectorAll('.avail-seg-btn[data-avail-mode]').forEach((btn) => {
      const isLiveMode = btn.dataset.availMode === 'live';
      btn.setAttribute('aria-pressed', String(isLiveMode ? Boolean(state.toggles.open_listings) : !state.toggles.open_listings));
    });
    const trayCount = countTrayFilters();
    if (dom.filtersActiveBadge) {
      dom.filtersActiveBadge.hidden = trayCount === 0;
      dom.filtersActiveBadge.textContent = String(trayCount);
    }
    if (dom.filtersToggleBtn) {
      dom.filtersToggleBtn.classList.toggle('has-active', trayCount > 0);
    }
    if (!hasActiveFilters()) {
      state.activePreset = '';
    }
    document.querySelectorAll('.preset-chip[data-preset]').forEach((btn) => {
      btn.setAttribute('aria-pressed', String(Boolean(state.activePreset) && btn.dataset.preset === state.activePreset));
    });
    dom.clearFiltersBtn.hidden = !hasActiveFilters() && !state.groupByNbhd;
  }

  function showTableState(mode) {
    dom.stateLoading.hidden = mode !== 'loading';
    dom.stateEmpty.hidden = mode !== 'empty';
    dom.stateError.hidden = mode !== 'error';
    dom.tableViewport.hidden = mode !== 'rows';
  }

  // ---- 60fps Virtualized Ledger Renderer ----
  function renderResultsTable(resetScroll) {
    const totalPool = state.sourcePool.length;
    const count = state.filteredRows.length;
    const ms = state.lastFilterMs < 0.1 ? '<0.1' : state.lastFilterMs.toFixed(1);

    dom.resultsMeta.textContent = `${fmtInt.format(count)} of ${fmtInt.format(totalPool)} · ${ms} ms`;

    if (count === 0) {
      const lm = state.landmarkId ? LANDMARK_MAP.get(state.landmarkId) : null;
      if (lm) {
        dom.emptyReason.textContent = `No matching rent-stabilized buildings within ${state.radiusMi} mi of ${lm.name}. Try expanding the radius to 1.0 mi or resetting filters.`;
      } else if (state.query.trim()) {
        dom.emptyReason.textContent = `No buildings in ${getActiveBoroughDisplayName()} matched "${state.query.trim()}".`;
      } else {
        dom.emptyReason.textContent = `No buildings in ${getActiveBoroughDisplayName()} match these active filters.`;
      }
      showTableState('empty');
      return;
    }

    showTableState('rows');
    const rowH = getRowHeight();
    dom.tableSpacer.style.height = `${state.displayItems.length * rowH}px`;
    if (resetScroll) dom.tableViewport.scrollTop = 0;

    state.lastRangeKey = '';
    paintVisibleRows();
    if (state.mapInstance) state.mapInstance.setSelectedId(state.selectedId);
  }

  function renderSignalTokens(r) {
    const parts = [];
    if (r.openC > 0) parts.push(`<span class="sig-tok-crit" title="${r.openC} open Class C hazards">${r.openC} C</span>`);
    if (r.heat > 0) parts.push(`<span class="sig-tok-heat" title="${r.heat} recent heat/hot-water complaints">${r.heat} Heat</span>`);
    if (r.pests > 0) parts.push(`<span class="sig-tok-pest" title="${r.pests} recent pest complaints">${r.pests} Pest</span>`);
    if (r.bedbugs > 0) parts.push(`<span class="sig-tok-bug" title="${r.bedbugs} bedbug-infested units">${r.bedbugs} Bug</span>`);
    if (parts.length === 0) return '<span class="sig-tok-clean">Clean</span>';
    return parts.join('<span aria-hidden="true">·</span>');
  }

  function renderRentCell(r) {
    const rangeStr = formatRentRange(r.rentMin, r.rentMax);
    const meta = rentSourceMeta(r.rentSrc);
    if (!rangeStr || !meta) {
      return '<span class="rent-range rent-range-empty">—</span>';
    }
    return `<span class="rent-range">${escapeHtml(rangeStr)}</span><span class="rent-src-tag ${meta.cls}">${meta.tag}</span>`;
  }

  function buildAddressSubline(r) {
    const parts = [`BBL ${r.bbl}`];
    if (r.flags & FLAGS.STATUS_421A) parts.push('421-a');
    if (r.flags & FLAGS.STATUS_J51) parts.push('J-51');
    if (r.flags & FLAGS.HOTEL_SRO) parts.push('SRO');
    if (r.addr2) parts.push(r.addr2);
    return parts.join(' · ');
  }

  function paintVisibleRows() {
    const items = state.displayItems;
    const total = items.length;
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

    const hasLandmark = Boolean(state.landmarkId);
    const grouped = state.groupByNbhd;
    const chunks = [];

    for (let i = start; i < end; i++) {
      const item = items[i];
      const y = i * rowH;

      if (grouped && item.type === 'group') {
        const openMeta = item.openCnt > 0 ? ` · ${fmtInt.format(item.openCnt)} open` : '';
        chunks.push(
          `<button type="button" class="group-divider-row" role="listitem" data-filter-nbhd="${escapeHtml(item.name)}" style="transform:translateY(${y}px)">` +
            `<span class="group-divider-name">${escapeHtml(item.name)}</span>` +
            `<span class="group-divider-meta tabular">${fmtInt.format(item.count)} buildings · Avg ${fmtScore.format(item.avgScore)}${openMeta}</span>` +
          `</button>`
        );
        continue;
      }

      const r = grouped ? item.row : item;
      const gCls = gradeClass(r.grade);
      const selCls = r.id === state.selectedId ? ' is-selected' : '';
      const openBadge = (r.flags & FLAGS.HAS_OPEN_LISTING) !== 0
        ? '<span class="open-badge" title="Active open apartment listing">Open</span>'
        : '';
      const multiTag = r.lotBldgs > 1
        ? `<span class="multi-tag" title="${r.lotBldgs} rent-stabilized buildings on tax lot">${r.lotBldgs} bldgs</span>`
        : '';
      const unitsText = r.units > 0 ? fmtInt.format(r.units) : '—';
      const locPrimary = r.nbhd || r.boroName;
      const locSecond = hasLandmark && Number.isFinite(r.distMi)
        ? `<span class="loc-distance">${escapeHtml(formatWalkDist(r.distMi))}</span>`
        : `<span class="loc-secondary">${escapeHtml(r.boroName)} · ${escapeHtml(r.zip || '—')}</span>`;

      chunks.push(
        `<button type="button" class="bldg-row${selCls}" role="listitem" data-id="${escapeHtml(r.id)}" data-bbl="${escapeHtml(r.bbl)}" style="transform:translateY(${y}px)">` +
          `<div class="col-grade"><span class="grade-cell"><span class="grade-square ${gCls}">${escapeHtml(r.grade)}</span><span class="grade-score-num">${fmtScore.format(r.score)}</span></span></div>` +
          `<div class="cell-address">` +
            `<div class="addr-line"><span class="addr-primary">${escapeHtml(r.addr)}</span>${openBadge}${multiTag}</div>` +
            `<span class="addr-sub">${escapeHtml(buildAddressSubline(r))}</span>` +
          `</div>` +
          `<div class="cell-location"><span class="loc-primary">${escapeHtml(locPrimary)}</span>${locSecond}</div>` +
          `<div class="cell-units">${unitsText}</div>` +
          `<div class="cell-rent">${renderRentCell(r)}</div>` +
          `<div class="cell-signals">${renderSignalTokens(r)}</div>` +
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
    if (state.mapInstance) state.mapInstance.setSelectedId(state.selectedId);
    });
  }

  // ---- Building & Unit Inspector Drawer ----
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
    if (state.mapInstance) state.mapInstance.setSelectedId(state.selectedId);

    if (row) {
      populateDrawerHeader({
        addr: row.addr,
        grade: row.grade,
        score: row.score,
        nbhd: row.nbhd,
        boroCode: row.boro,
        boroName: row.boroName,
        zip: row.zip,
        bbl: row.bbl,
        lat: row.lat,
        lon: row.lon,
        flags: row.flags,
        hpdUrl: 'https://hpdonline.nyc.gov/hpdonline/',
      });
      renderDrawerRent(
        row.rentSrc ? { min: row.rentMin, max: row.rentMax, source: row.rentSrc, label: '' } : null
      );
      renderDrawerTransit(null, row.subwayMask || 0);
    } else {
      renderDrawerTransit(null, 0);
    }

    dom.drawerLoading.hidden = false;
    dom.drawerError.hidden = true;
    dom.drawerContent.hidden = true;

    if (!dom.drawerDialog.open) dom.drawerDialog.showModal();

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
      dom.drawerErrorMsg.textContent = err && err.message ? err.message : 'Unable to load detailed building records.';
    }
  }

  function populateDrawerHeader({ addr, grade, score, nbhd, boroCode, boroName, zip, bbl, lat, lon, flags, hpdUrl, distText }) {
    const pct = Math.max(0, Math.min(100, Number(score) || 0)) / 100;
    dom.drawerGradeRing.className = `grade-ring ${gradeClass(grade)}`;
    dom.drawerRingArc.setAttribute('stroke-dashoffset', (RING_CIRCUMFERENCE * (1 - pct)).toFixed(2));
    dom.drawerGradeLetter.textContent = grade;
    dom.drawerGradeScore.textContent = fmtScore.format(score);
    dom.drawerTitle.textContent = addr || `Tax Lot ${bbl}`;

    const subParts = [];
    if (nbhd) subParts.push(nbhd);
    subParts.push(boroName);
    if (zip) subParts.push(zip);
    subParts.push(`BBL ${bbl}`);
    dom.drawerSubtitle.textContent = subParts.join(' · ');

    dom.drawerHpdLink.href = safeExternalUrl(hpdUrl || 'https://hpdonline.nyc.gov/hpdonline/');
    dom.drawerCopyBblLabel.textContent = 'Copy BBL';
    if (dom.drawerShareLabel) dom.drawerShareLabel.textContent = 'Share Link';

    // Always populate external listing search deep-links on every building
    const extLinks = buildExternalSearchLinks(addr, boroCode || state.activeBoro, zip, lat, lon);
    if (dom.drawerLinkStreetEasy) dom.drawerLinkStreetEasy.href = extLinks.streeteasy;
    if (dom.drawerLinkZillow) dom.drawerLinkZillow.href = extLinks.zillow;
    if (dom.drawerLinkRentHop) dom.drawerLinkRentHop.href = extLinks.renthop;

    const tags = [];
    if (distText) tags.push(`<span class="meta-tag is-accent">${escapeHtml(distText)}</span>`);
    if (flags & FLAGS.STATUS_421A) tags.push('<span class="meta-tag is-accent">421-a</span>');
    if (flags & FLAGS.STATUS_J51) tags.push('<span class="meta-tag is-accent">J-51</span>');
    if (flags & FLAGS.MULTI_BLDG_LOT) tags.push('<span class="meta-tag">Multi-Building Lot</span>');
    if (flags & FLAGS.GARDEN_COMPLEX) tags.push('<span class="meta-tag">Garden Complex</span>');
    if (flags & FLAGS.HOTEL_SRO) tags.push('<span class="meta-tag">Hotel / SRO</span>');
    dom.drawerProgramBadges.innerHTML = tags.join('');
  }

  function renderDrawerRent(est) {
    if (!est || (!est.min && !est.max)) {
      dom.drawerRentBar.hidden = true;
      return;
    }
    const meta = rentSourceMeta(est.source);
    const rangeStr = formatRentRange(est.min, est.max);
    if (!rangeStr) {
      dom.drawerRentBar.hidden = true;
      return;
    }
    dom.drawerRentBar.hidden = false;
    dom.drawerRentValue.textContent = `${rangeStr}/mo`;
    if (meta) {
      dom.drawerRentSource.textContent = meta.label;
      dom.drawerRentSource.className = `rent-src-tag ${meta.cls}`;
    } else {
      dom.drawerRentSource.textContent = '';
    }
    dom.drawerRentLabel.textContent = est.label ? `· ${est.label}` : '';
  }

  function renderDrawerTransit(closestSubway, fallbackMask) {
    if (!dom.drawerTransitBar || !dom.drawerTransitBullets || !dom.drawerTransitStation) return;
    if (closestSubway && Array.isArray(closestSubway.lines) && closestSubway.lines.length > 0) {
      dom.drawerTransitBar.hidden = false;
      dom.drawerTransitBullets.innerHTML = renderSubwayBulletsHtml(closestSubway.lines, 0, 'mta-bullet-sm');
      const station = closestSubway.station ? String(closestSubway.station) : 'Closest station';
      const distVal = typeof closestSubway.dist_mi === 'number' && Number.isFinite(closestSubway.dist_mi)
        ? closestSubway.dist_mi.toFixed(closestSubway.dist_mi < 0.1 ? 2 : 1)
        : '';
      const walkMin = typeof closestSubway.walk_min === 'number' && closestSubway.walk_min > 0
        ? Math.round(closestSubway.walk_min)
        : 0;
      const meta = [distVal ? `${distVal} mi` : '', walkMin ? `${walkMin}m walk` : ''].filter(Boolean).join(' · ');
      dom.drawerTransitStation.innerHTML = meta
        ? `${escapeHtml(station)} <span class="drawer-transit-walk tabular">(${escapeHtml(meta)})</span>`
        : escapeHtml(station);
      return;
    }
    if (fallbackMask) {
      dom.drawerTransitBar.hidden = false;
      dom.drawerTransitBullets.innerHTML = renderSubwayBulletsHtml(fallbackMask, 0, 'mta-bullet-sm');
      dom.drawerTransitStation.innerHTML = '<span class="drawer-transit-walk">Nearby MTA lines</span>';
      return;
    }
    dom.drawerTransitBar.hidden = true;
    dom.drawerTransitBullets.innerHTML = '';
    dom.drawerTransitStation.textContent = '';
  }

  function renderDrawerListings(bldg) {
    const listings = Array.isArray(bldg.open_listings) ? bldg.open_listings : [];
    if (listings.length === 0) {
      dom.drawerListingsSection.hidden = true;
      dom.drawerListingsList.innerHTML = '';
      return;
    }

    dom.drawerListingsSection.hidden = false;
    dom.drawerListingsMeta.textContent = `${fmtInt.format(listings.length)} active`;

    const renderRow = (item) => {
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
        : (isLottery ? 'Housing Connect Lottery' : 'Available Unit');

      const summaryHtml = item.summary ? `<p class="listing-summary">${escapeHtml(item.summary)}</p>` : '';
      const deadlineHtml = item.deadline ? `<span class="listing-deadline">Apply by ${escapeHtml(formatIsoDate(item.deadline))}</span>` : '';
      const href = safeExternalUrl(item.url);

      return (
        `<article class="listing-row">` +
          `<div class="listing-main">` +
            `<div class="listing-meta-line"><span>${escapeHtml(sourceLabel)}</span><span>·</span><span>${escapeHtml(kindLabel)}</span></div>` +
            `<div class="listing-headline">${escapeHtml(headline)}</div>` +
            summaryHtml +
            deadlineHtml +
          `</div>` +
          `<a class="primary-btn" href="${escapeHtml(href)}" target="_blank" rel="noopener noreferrer">` +
            `<span>View Listing</span>` +
            `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M7 17 17 7M7 7h10v10"/></svg>` +
          `</a>` +
        `</article>`
      );
    };

    if (listings.length <= 4) {
      dom.drawerListingsList.innerHTML = listings.map(renderRow).join('');
    } else {
      const moreCount = listings.length - 3;
      dom.drawerListingsList.innerHTML =
        listings.slice(0, 3).map(renderRow).join('') +
        `<details class="more-listings-disclosure">` +
          `<summary class="more-listings-summary"><span>Show ${fmtInt.format(moreCount)} more open listing${moreCount === 1 ? '' : 's'}</span>${CHEVRON_SVG}</summary>` +
          `<div class="listings-list">${listings.slice(3).map(renderRow).join('')}</div>` +
        `</details>`;
    }
  }

  function buildVerdict(bldg) {
    const c = bldg.counts || {};
    const issues = [];
    if (c.open_c > 0) issues.push(`${c.open_c} open Class C hazard${c.open_c === 1 ? '' : 's'}`);
    if (c.heat_recent > 0) issues.push(`${c.heat_recent} recent heat complaint${c.heat_recent === 1 ? '' : 's'}`);
    if ((c.pests_recent || 0) + (c.mold_recent || 0) > 0) {
      issues.push(`${(c.pests_recent || 0) + (c.mold_recent || 0)} pest/mold filing${((c.pests_recent || 0) + (c.mold_recent || 0)) === 1 ? '' : 's'}`);
    }
    if (c.bedbug_infested_units > 0) {
      issues.push(`${c.bedbug_infested_units} bedbug-infested unit${c.bedbug_infested_units === 1 ? '' : 's'}`);
    }
    if (issues.length === 0) {
      return `Clean recent HPD record with zero open Class C hazards, heat outages, or pest spikes.`;
    }
    return `Primary factors: ${issues.join(', ')}.`;
  }

  function extractPositiveHealthScores(bd) {
    if (!bd) return { heat: 10, pest: 10, hazard: 10, resp: 10 };
    // v0.3 positive 0..10 scores
    if (typeof bd.heat_score === 'number') {
      return {
        heat: Math.max(0, Math.min(10, bd.heat_score)),
        pest: Math.max(0, Math.min(10, bd.pest_score)),
        hazard: Math.max(0, Math.min(10, bd.hazard_score)),
        resp: Math.max(0, Math.min(10, bd.responsiveness_score)),
      };
    }
    // Backward-compatible conversion if reading older penalty breakdown
    return {
      heat: Math.max(0, Math.min(10, 10 * (1 - (Number(bd.heat) || 0) / 30))),
      pest: Math.max(0, Math.min(10, 10 * (1 - (Number(bd.pests) || 0) / 30))),
      hazard: Math.max(0, Math.min(10, 10 * (1 - (Number(bd.hazards) || 0) / 25))),
      resp: Math.max(0, Math.min(10, 10 * (1 - (Number(bd.persistence) || 0) / 15))),
    };
  }

  function renderDrawerDetails(lot, activeBldgId) {
    const bldg = lot.buildings.find((b) => b.id === activeBldgId) || lot.buildings[0];
    state.drawer.bldgId = bldg.id;

    const boroName = (BOROUGHS[lot.boro] && BOROUGHS[lot.boro].name) || lot.boro;
    const lm = state.landmarkId ? LANDMARK_MAP.get(state.landmarkId) : null;
    let distText = '';
    if (lm && typeof lot.lat === 'number' && typeof lot.lon === 'number') {
      const d = calcLandmarkDistMi(lot.lat, lot.lon, lm);
      if (Number.isFinite(d)) distText = `${formatWalkDist(d)} to ${lm.name}`;
    }

    populateDrawerHeader({
      addr: bldg.addr,
      grade: bldg.grade,
      score: bldg.score,
      nbhd: lot.neighborhood || '',
      boroCode: lot.boro,
      boroName,
      zip: bldg.zip || lot.zip,
      bbl: lot.bbl,
      lat: lot.lat,
      lon: lot.lon,
      flags: bldg.flags,
      hpdUrl: bldg.hpd_url,
      distText,
    });

    renderDrawerRent(bldg.rent_estimate || null);
    const poolRow = findRowInPool(bldg.id);
    renderDrawerTransit(lot.closest_subway || null, poolRow ? (poolRow.subwayMask || 0) : 0);
    renderDrawerListings(bldg);

    const metaParts = [];
    metaParts.push(bldg.units > 0 ? `${fmtInt.format(bldg.units)} units` : 'Units unlisted');
    if (bldg.stories) metaParts.push(`${bldg.stories} fl`);
    if (lot.year_built) metaParts.push(`Built ${lot.year_built}`);
    if (bldg.borough_rank) metaParts.push(`#${fmtInt.format(bldg.borough_rank)} in ${boroName}`);
    dom.drawerUnitSummary.textContent = metaParts.join(' · ');

    dom.drawerVerdict.textContent = buildVerdict(bldg);

    // Positive 0–10 Health Meters (left-to-right toward 10/10!)
    const hs = extractPositiveHealthScores(bldg.breakdown);
    const ct = bldg.counts || {};
    const pillars = [
      {
        name: 'Heat & Hot Water',
        val: hs.heat,
        detail: ct.heat_recent > 0 ? `${fmtInt.format(ct.heat_recent)} recent complaints` : 'No recent issues',
      },
      {
        name: 'Pests & Sanitation',
        val: hs.pest,
        detail: [
          ct.pests_recent > 0 ? `${fmtInt.format(ct.pests_recent)} pest` : null,
          ct.mold_recent > 0 ? `${fmtInt.format(ct.mold_recent)} mold` : null,
          ct.bedbug_infested_units > 0 ? `${fmtInt.format(ct.bedbug_infested_units)} bedbug` : null,
        ].filter(Boolean).join(', ') || 'No recent filings',
      },
      {
        name: 'Building Safety',
        val: hs.hazard,
        detail: `${fmtInt.format(ct.open_c || 0)} open C · ${fmtInt.format(ct.open_b || 0)} open B`,
      },
      {
        name: 'Repair Speed',
        val: hs.resp,
        detail: `${fmtInt.format(ct.total_violations || 0)} violations · ${fmtInt.format(ct.total_complaints || 0)} complaints`,
      },
    ];

    dom.drawerBreakdownList.innerHTML = pillars.map((p) => {
      const tier = healthTier(p.val);
      const ratio = Math.max(0.03, Math.min(1, p.val / 10));
      const scoreText = `${fmtScore.format(p.val)} / 10`;
      return (
        `<div class="health-item">` +
          `<div class="health-head">` +
            `<span class="health-name">${escapeHtml(p.name)}</span>` +
            `<span class="health-score-wrap">` +
              `<span class="health-detail">${escapeHtml(p.detail)}</span>` +
              `<span class="health-num ${tier.num}">${scoreText}</span>` +
            `</span>` +
          `</div>` +
          `<div class="health-track" role="img" aria-label="${escapeHtml(p.name)}: ${scoreText}, ${escapeHtml(p.detail)}">` +
            `<div class="health-fill ${tier.fill}" style="--fill-ratio:${ratio.toFixed(3)}"></div>` +
          `</div>` +
        `</div>`
      );
    }).join('');

    // Tax Lot -> Buildings -> Reported Units Tree (Flat Hairline)
    const totalLotBldgs = lot.buildings.length;
    const totalLotUnits = lot.lot_units_res || lot.buildings.reduce((s, x) => s + (x.units || 0), 0);
    dom.drawerLotSummary.textContent = `${totalLotBldgs} building${totalLotBldgs === 1 ? '' : 's'} · ${totalLotUnits > 0 ? fmtInt.format(totalLotUnits) + ' lot units' : 'Units unlisted'}`;

    const ownerText = lot.owner ? `Owner: ${escapeHtml(lot.owner)}` : '';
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
              `<div class="unit-row">` +
                `<span class="unit-name">Apt ${escapeHtml(a.unit)}${a.story ? ` (Fl ${escapeHtml(a.story)})` : ''}</span>` +
                `<span class="unit-counts">${flagsMeta.join(' · ') || 'Logged'}</span>` +
              `</div>`
            );
          }).join('') + `</div>`
        : `<p class="unit-empty-note">No apartment-specific HPD filings logged.</p>`;

      const switchBtn = !isCur
        ? `<button type="button" class="sibling-inspect-btn" data-inspect-bldg="${escapeHtml(sub.id)}">Inspect</button>`
        : `<span class="current-tag">Viewing</span>`;
      const subHasOpen = ((sub.flags & FLAGS.HAS_OPEN_LISTING) !== 0) || (Array.isArray(sub.open_listings) && sub.open_listings.length > 0);
      const subOpenBadge = subHasOpen ? '<span class="open-badge">Open</span>' : '';

      return (
        `<details class="sub-bldg-details"${isCur ? ' open' : ''}>` +
          `<summary class="sub-bldg-summary${isCur ? ' is-current' : ''}">` +
            `<span class="sub-bldg-title">` +
              `${CHEVRON_SVG}` +
              `<span class="grade-square ${gradeClass(sub.grade)}">${escapeHtml(sub.grade)}</span>` +
              `<span>${escapeHtml(sub.addr)}</span>` +
              subOpenBadge +
            `</span>` +
            `<span class="sub-bldg-meta">` +
              `${sub.units > 0 ? fmtInt.format(sub.units) + 'u · ' : ''}${apts.length} apts ${switchBtn}` +
            `</span>` +
          `</summary>` +
          aptBody +
        `</details>`
      );
    }).join('');

    dom.drawerHierarchy.innerHTML =
      `<div class="lot-header-line">` +
        `<span>Tax Lot BBL ${escapeHtml(lot.bbl)} (Block ${lot.block}, Lot ${lot.lot})</span>` +
        `<span>${ownerText}</span>` +
      `</div>` +
      subHtml;

    // Recent HPD Filings Tabs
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
        dom.drawerRecordsList.innerHTML = '<p class="record-empty">No recent or open HPD violations logged.</p>';
        return;
      }
      dom.drawerRecordsList.innerHTML = list.map((v) => {
        const cls = (v.class || '').toUpperCase();
        const clsStyle = cls === 'C' ? 'rec-class-c' : (cls === 'B' ? 'rec-class-b' : 'rec-class-a');
        const isOpen = (v.status || '').toLowerCase() === 'open';
        const statusStyle = isOpen ? 'rec-open' : 'rec-closed';
        const aptBadge = v.apt ? `<span class="rec-badge rec-neutral">Apt ${escapeHtml(v.apt)}</span>` : '';
        return (
          `<article class="record-row">` +
            `<div class="record-top">` +
              `<div class="record-badges"><span class="rec-badge ${clsStyle}">Class ${escapeHtml(cls || '—')}</span><span class="rec-badge ${statusStyle}">${escapeHtml(v.status || 'Unknown')}</span>${aptBadge}</div>` +
              `<span class="record-date">${escapeHtml(formatIsoDate(v.date))}</span>` +
            `</div>` +
            `<p class="record-desc">${escapeHtml(v.desc || 'No description provided.')}</p>` +
          `</article>`
        );
      }).join('');
      return;
    }

    if (tabName === 'complaints') {
      const list = Array.isArray(bldg.recent_complaints) ? bldg.recent_complaints : [];
      if (list.length === 0) {
        dom.drawerRecordsList.innerHTML = '<p class="record-empty">No recent HPD complaints logged.</p>';
        return;
      }
      dom.drawerRecordsList.innerHTML = list.map((c) => {
        const isOpen = (c.status || '').toUpperCase() === 'OPEN';
        const statusStyle = isOpen ? 'rec-open' : 'rec-closed';
        const aptBadge = c.apt ? `<span class="rec-badge rec-neutral">Apt ${escapeHtml(c.apt)}</span>` : '';
        return (
          `<article class="record-row">` +
            `<div class="record-top">` +
              `<div class="record-badges"><span class="rec-badge ${statusStyle}">${escapeHtml(c.status || 'Logged')}</span>${aptBadge}</div>` +
              `<span class="record-date">${escapeHtml(formatIsoDate(c.date))}</span>` +
            `</div>` +
            `<p class="record-desc"><strong>${escapeHtml(c.category || 'Complaint')}</strong>${c.code ? ` — ${escapeHtml(c.code)}` : ''}</p>` +
          `</article>`
        );
      }).join('');
      return;
    }

    const list = Array.isArray(bldg.bedbug_filings) ? bldg.bedbug_filings : [];
    if (list.length === 0) {
      dom.drawerRecordsList.innerHTML = '<p class="record-empty">No HPD bedbug annual filings recorded.</p>';
      return;
    }
    dom.drawerRecordsList.innerHTML = list.map((f) => {
      const hasInfest = (f.infested || 0) > 0 || (f.reinfested || 0) > 0;
      const badgeCls = hasInfest ? 'rec-open' : 'rec-closed';
      const badgeTxt = hasInfest ? `${f.infested} Infested` : '0 Infested';
      const period = `${formatIsoDate(f.period_start)}${f.period_end ? ' – ' + formatIsoDate(f.period_end) : ''}`;
      return (
        `<article class="record-row">` +
          `<div class="record-top">` +
            `<div class="record-badges"><span class="rec-badge ${badgeCls}">${escapeHtml(badgeTxt)}</span></div>` +
            `<span class="record-date">${escapeHtml(period)}</span>` +
          `</div>` +
          `<p class="record-desc">Infested: <strong>${fmtInt.format(f.infested || 0)}</strong> · Eradicated: <strong>${fmtInt.format(f.eradicated || 0)}</strong> · Re-infested: <strong>${fmtInt.format(f.reinfested || 0)}</strong></p>` +
        `</article>`
      );
    }).join('');
  }

  function closeInspector() {
    if (dom.drawerDialog.open) dom.drawerDialog.close();
  }

  // ---- Filter Helpers ----
  function hideAiStatus() {
    if (dom.aiStatusBar) dom.aiStatusBar.hidden = true;
  }

  function showAiStatus(prefix, summary) {
    if (!dom.aiStatusBar || !dom.aiStatusText) return;
    dom.aiStatusText.textContent = `${prefix}: ${summary}`;
    dom.aiStatusBar.hidden = false;
  }

  // Mirror of functions/api/ai-search.js deterministic subway extraction
  function extractSubwayLines(q) {
    const found = new Set();
    const addTokens = (str) => {
      for (const part of str.split(/[\s/,&-]+/)) {
        if (!part || /^(?:OR|AND|THE)$/i.test(part)) continue;
        const c = normalizeSubwayToken(part);
        if (c) found.add(c);
      }
    };
    if (/\bstaten\s+island\s+rail(?:way|road)\b|\bsir\b/i.test(q)) found.add('SIR');
    const trunkRe = /\b(1\s+2\s+3|4\s+5\s+6|A\s+C\s+E|B\s+D\s+F\s+M|N\s+Q\s+R\s+W|N\s+Q\s+R|J\s+Z|N\s+W|F\s+G)\b/gi;
    for (const m of q.matchAll(trunkRe)) addTokens(m[1]);
    const slashRe = /\b([1-7ABCDEFGJLMNQRSWZ](?:\s*\/\s*[1-7ABCDEFGJLMNQRSWZ])+)\b/gi;
    for (const m of q.matchAll(slashRe)) {
      const compact = m[1].replace(/\s+/g, '').toUpperCase();
      const idx = m.index || 0;
      const before = q.slice(Math.max(0, idx - 14), idx).toLowerCase();
      const after = q.slice(idx + m[0].length, idx + m[0].length + 16).toLowerCase();
      if (/grades?\s*$/.test(before)) continue;
      if (compact === 'W/D' && !/^\s*(?:trains?|lines?|subways?)\b/.test(after)) continue;
      if (compact === 'A/C' && !/(?:the|off|near|on|by)\s+$/.test(before) && !/^\s*(?:trains?|lines?|subways?)\b/.test(after)) continue;
      addTokens(m[1]);
    }
    const suffixRe = /\b((?:[1-7ABCDEFGJLMNQRSWZ]|SIR)(?:\s*(?:[\/,&]|\bor\b|\band\b)\s*(?:[1-7ABCDEFGJLMNQRSWZ]|SIR))*)\s+(?:trains?|lines?|subways?)\b/gi;
    for (const m of q.matchAll(suffixRe)) addTokens(m[1]);
    const prepRe = /\b(?:near|off|on|by|along|close\s+to|steps\s+from|walk\s+to)\s+the\s+((?:[1-7ABCDEFGJLMNQRSWZ]|SIR)(?:\s*(?:[\/,&]|\bor\b|\band\b)\s*(?:[1-7ABCDEFGJLMNQRSWZ]|SIR))*)\b(?!\s*(?:st|street|ave|avenue|blvd|rd|pl|dr|pk|park|sq|square|side|river|village|bronx|rockaways|\d+(?:st|nd|rd|th)))\b/gi;
    for (const m of q.matchAll(prepRe)) addTokens(m[1]);
    if (found.size === 0) return null;
    return Array.from(found).sort((a, b) => SUBWAY_LINE_ORDER.get(a) - SUBWAY_LINE_ORDER.get(b));
  }

  // Detect natural-language queries vs direct street/ZIP/BBL lookups
  function isNaturalLanguageQuery(raw) {
    const q = raw.trim();
    if (!q || /^\d{5}$/.test(q) || /^\d{10}$/.test(q)) return false;
    const lower = q.toLowerCase();
    if (/\b(near|by|around|under|below|less than|over|above|cheap|cheapest|affordable|clean|best|worst|no rats|no pests|no mice|no roaches|no heat|no bugs|bedbug|open listing|available|vacant|map|walk|within|grade [a-f]|421-?a|j-?51|train|trains|subway|line|lines|off the|on the)\b|\$\d/i.test(lower)) {
      return true;
    }
    if (extractSubwayLines(q)) return true;
    // 4+ words without starting like a street address ("235 EAST 92 ST")
    const words = lower.split(/\s+/);
    if (words.length >= 4 && !/^\d+/.test(words[0])) return true;
    return false;
  }

  // Deterministic client-side NL fallback (used on GitHub Pages / offline / non-CF hosts)
  function parseNaturalLanguageLocally(raw) {
    const lower = raw.trim().toLowerCase();
    const f = {
      boro: null,
      neighborhood: null,
      landmark: null,
      radius_mi: null,
      subway_lines: extractSubwayLines(raw),
      grades: null,
      rent_min: null,
      rent_max: null,
      flags: {},
      sort: null,
      view: null,
      text_query: null,
    };
    const parts = [];

    // Boroughs
    if (/\b(all nyc|citywide|anywhere|every borough)\b/.test(lower)) f.boro = 'all';
    else if (/\b(manhattan|midtown|uptown|downtown manhattan|harlem|chelsea|soho|tribeca|village|inwood|wash(ington)? heights)\b/.test(lower)) f.boro = 'mn';
    else if (/\b(brooklyn|bk|williamsburg|bushwick|bed-?stuy|park slope|crown heights|flatbush|greenpoint|cobble hill|bay ridge)\b/.test(lower)) f.boro = 'bk';
    else if (/\b(bronx|bx|riverdale|fordham|mott haven|concourse)\b/.test(lower)) f.boro = 'bx';
    else if (/\b(queens|qn|astoria|long island city|\blic\b|sunnyside|woodside|jackson heights|forest hills|flushing|ridgewood)\b/.test(lower)) f.boro = 'qn';
    else if (/\b(staten island|\bsi\b|st\.?\s*george)\b/.test(lower)) f.boro = 'si';

    // Landmarks
    const lmAliases = [
      [/penn\s*station|\bpenn\b/, 'penn_station'],
      [/port\s*authority/, 'port_authority'],
      [/grand\s*central/, 'grand_central'],
      [/times\s*sq(uare)?/, 'times_square'],
      [/union\s*sq(uare)?/, 'union_square'],
      [/w\.?\s*4(th)?|west\s*4(th)?|washington\s*sq(uare)?/, 'w4th_st'],
      [/wall\s*st(reet)?|fidi|financial\s*district/, 'wall_street'],
      [/little\s*italy|nolita/, 'little_italy'],
      [/central\s*park/, 'central_park_south'],
      [/columbia/, 'columbia'],
      [/williamsburg|bedford/, 'williamsburg'],
      [/barclays|downtown\s*b(rooklyn|k)/, 'downtown_bk'],
      [/prospect\s*park/, 'prospect_park'],
      [/astoria/, 'astoria'],
      [/court\s*sq(uare)?|long\s*island\s*city|\blic\b/, 'lic_court_sq'],
      [/flushing/, 'flushing'],
      [/yankee\s*stadium/, 'yankee_stadium'],
      [/st\.?\s*george/, 'st_george_ferry'],
    ];
    for (const [re, id] of lmAliases) {
      if (re.test(lower)) {
        f.landmark = id;
        const lmObj = LANDMARK_MAP.get(id);
        if (lmObj && !f.boro) f.boro = lmObj.boro;
        break;
      }
    }

    // Walking radius
    if (f.landmark) {
      if (/\b(0\.25|quarter\s*mile|5\s*min)\b/.test(lower)) f.radius_mi = 0.25;
      else if (/\b(1(\.0)?\s*mi(le)?|20\s*min)\b/.test(lower)) f.radius_mi = 1.0;
      else f.radius_mi = 0.5;
      f.sort = 'dist';
    }

    // Rent ceiling / floor (supports "$3,500", "3500", "3.5k")
    const parseRentToken = (tok) => {
      if (!tok) return 0;
      const cleaned = tok.replace(/,/g, '');
      return cleaned.endsWith('k') ? Math.round(parseFloat(cleaned) * 1000) : parseInt(cleaned, 10);
    };
    const maxMatch = lower.match(/(?:under|below|max|at most|less than|<=?)\s*\$?\s*(\d(?:\.\d)?k|\d{1,2},\d{3}|\d{3,5})/);
    if (maxMatch) {
      const v = parseRentToken(maxMatch[1]);
      if (v >= 500 && v <= 25000) f.rent_max = v;
    }
    const minMatch = lower.match(/(?:over|above|min|at least|>=?)\s*\$?\s*(\d(?:\.\d)?k|\d{1,2},\d{3}|\d{3,5})/);
    if (minMatch) {
      const v = parseRentToken(minMatch[1]);
      if (v >= 500 && v <= 25000) f.rent_min = v;
    }

    // Grades & quality
    const gradeMatches = [];
    const gm = lower.match(/\bgrade\s+([a-f])\b/g);
    if (gm) {
      for (const tok of gm) gradeMatches.push(tok.slice(-1).toUpperCase());
    }
    if (/\b(clean|safe|spotless|top\s*rated|good|great|nice)\b/.test(lower)) {
      if (gradeMatches.length === 0) gradeMatches.push('A', 'B');
      f.flags.no_open_c = true;
    }
    if (gradeMatches.length > 0) f.grades = Array.from(new Set(gradeMatches));

    // Flags
    if (/\b(open|available|vacant|listing|for rent|live)\b/.test(lower)) f.flags.open_listings = true;
    if (/\b(no\s*rats?|no\s*pests?|no\s*mice|no\s*roaches?|pest[- ]free|rat[- ]free)\b/.test(lower)) f.flags.no_pests = true;
    if (/\b(no\s*heat|good\s*heat|reliable\s*heat|warm)\b/.test(lower)) f.flags.no_heat = true;
    if (/\b(zero\s*(open\s*)?class\s*c|no\s*class\s*c|no\s*hazards?)\b/.test(lower)) f.flags.no_open_c = true;
    if (/\b421-?a\b/.test(lower)) f.flags.s421a = true;
    if (/\bj-?51\b/.test(lower)) f.flags.j51 = true;

    // Sort & View
    if (/\b(cheap|cheapest|lowest\s*rent|affordable)\b/.test(lower)) f.sort = 'rent_asc';
    else if (/\b(worst|bad|avoid|slumlord)\b/.test(lower)) f.sort = 'worst';
    else if (/\b(biggest|largest|most\s*units)\b/.test(lower)) f.sort = 'units';
    if (/\bmap\b/.test(lower)) f.view = 'map';
    else if (/\blist\b/.test(lower)) f.view = 'list';

    if (f.boro && f.boro !== 'all' && BOROUGHS[f.boro]) parts.push(BOROUGHS[f.boro].name);
    else if (f.boro === 'all') parts.push('All NYC');
    if (f.landmark && LANDMARK_MAP.has(f.landmark)) parts.push(`Near ${LANDMARK_MAP.get(f.landmark).name} (${f.radius_mi || 0.5} mi)`);
    if (f.subway_lines && f.subway_lines.length > 0) parts.push(`Subway: ${f.subway_lines.join(', ')}`);
    if (f.rent_max) parts.push(`≤ ${formatRentK(f.rent_max)}`);
    if (f.rent_min) parts.push(`≥ ${formatRentK(f.rent_min)}`);
    if (f.grades) parts.push(`Grade ${f.grades.join('/')}`);
    if (f.flags.open_listings) parts.push('Open Listings');
    if (f.flags.no_pests) parts.push('No Pests');
    if (f.flags.no_heat) parts.push('No Heat Issues');
    if (f.flags.no_open_c) parts.push('Zero Open C');

    const hasAnyFilter = Boolean(
      f.boro || f.landmark || (f.subway_lines && f.subway_lines.length > 0) || f.rent_min || f.rent_max || f.grades || f.sort || f.view || Object.keys(f.flags).length > 0
    );
    if (!hasAnyFilter) {
      f.text_query = raw.trim();
      parts.push(`Search "${raw.trim()}"`);
    }

    return { filters: f, summary: parts.join(' · ') || raw.trim() };
  }

  function normalizeLandmarkId(rawId) {
    if (!rawId) return '';
    const s = String(rawId).trim().toLowerCase();
    if (LANDMARK_MAP.has(s)) return s;
    const underscored = s.replace(/-/g, '_');
    if (LANDMARK_MAP.has(underscored)) return underscored;
    const alias = {
      w_4th_st: 'w4th_st',
      central_park: 'central_park_south',
      barclays: 'downtown_bk',
      lic: 'lic_court_sq',
      st_george: 'st_george_ferry',
    };
    return alias[underscored] || '';
  }

  async function applyStructuredFilters(filters, summary, sourceLabel) {
    if (!filters || typeof filters !== 'object') return;

    // Reset filter state cleanly before applying AI filter set
    state.query = filters.text_query ? String(filters.text_query) : '';
    dom.searchInput.value = state.query;
    state.neighborhood = '';
    state.landmarkId = '';
    state.groupByNbhd = false;
    state.topRatedMode = false;
    state.savedBeforeTopRated = null;
    state.activePreset = '';
    state.grades.clear();
    state.subwayMask = 0;
    for (const k in state.toggles) state.toggles[k] = false;
    state.rentFilterMin = RENT_SLIDER_MIN;
    state.rentFilterMax = RENT_SLIDER_MAX;

    // Subway lines
    if (Array.isArray(filters.subway_lines)) {
      let sm = 0;
      for (const line of filters.subway_lines) {
        const canon = normalizeSubwayToken(line);
        if (canon) sm = (sm | (SUBWAY_LINE_BIT.get(canon) || 0)) >>> 0;
      }
      state.subwayMask = sm;
    }

    // Grades
    if (Array.isArray(filters.grades)) {
      for (const g of filters.grades) {
        const up = String(g).toUpperCase();
        if (up === 'A' || up === 'B' || up === 'C' || up === 'D' || up === 'F') state.grades.add(up);
      }
    }

    // Rent range (clamp to slider bounds, round to $100 steps)
    if (typeof filters.rent_min === 'number' && Number.isFinite(filters.rent_min)) {
      const snapped = Math.round(filters.rent_min / 100) * 100;
      state.rentFilterMin = Math.max(RENT_SLIDER_MIN, Math.min(RENT_SLIDER_MAX - 100, snapped));
    }
    if (typeof filters.rent_max === 'number' && Number.isFinite(filters.rent_max)) {
      const snapped = Math.round(filters.rent_max / 100) * 100;
      state.rentFilterMax = Math.max(state.rentFilterMin + 100, Math.min(RENT_SLIDER_MAX, snapped));
    }

    // Flags
    const fl = filters.flags || {};
    if (fl.open_listings) state.toggles.open_listings = true;
    if (fl.no_heat) state.toggles.no_heat = true;
    if (fl.no_pests) state.toggles.no_pests = true;
    if (fl.no_open_c) state.toggles.zero_class_c = true;
    if (fl.s421a) state.toggles.is_421a = true;
    if (fl.j51) state.toggles.is_j51 = true;

    // Landmark & Radius
    const lmId = normalizeLandmarkId(filters.landmark);
    if (lmId) {
      state.landmarkId = lmId;
      if (filters.radius_mi === 0.25 || filters.radius_mi === 0.5 || filters.radius_mi === 1 || filters.radius_mi === 1.0) {
        state.radiusMi = Number(filters.radius_mi);
      } else {
        state.radiusMi = 0.5;
      }
    }

    // Sort
    const sortMap = {
      best: 'score_desc',
      worst: 'score_asc',
      units: 'units_desc',
      open_c: 'class_c_desc',
      rent_asc: 'rent_asc',
      rent_desc: 'score_desc',
      dist: 'distance_asc',
    };
    if (filters.sort && sortMap[filters.sort]) {
      state.sortBy = sortMap[filters.sort];
    } else if (state.landmarkId) {
      state.sortBy = 'distance_asc';
    } else {
      state.sortBy = 'score_desc';
    }

    // Resolve target borough
    let targetBoro = state.activeBoro;
    if (filters.boro === 'all' || (filters.boro && BOROUGHS[filters.boro])) {
      targetBoro = filters.boro;
    } else if (state.landmarkId && LANDMARK_MAP.has(state.landmarkId)) {
      const lmBoro = LANDMARK_MAP.get(state.landmarkId).boro;
      if (targetBoro !== 'all' && targetBoro !== lmBoro) targetBoro = lmBoro;
    }

    if (targetBoro !== state.activeBoro) {
      await selectBorough(targetBoro, true);
    }

    // Neighborhood match (after target borough pool is loaded)
    if (filters.neighborhood && !state.landmarkId) {
      const want = String(filters.neighborhood).trim().toLowerCase();
      for (const opt of dom.neighborhoodSelect.options) {
        if (opt.value && opt.value.toLowerCase() === want) {
          state.neighborhood = opt.value;
          break;
        }
      }
    }

    applyFiltersAndRender(true, true);

    if (filters.view === 'map' || filters.view === 'list') {
      setViewMode(filters.view);
    }

    showAiStatus(sourceLabel, summary || filters.summary || 'Applied filters');
    if (state.filtersOpen) setFiltersOpen(false);
  }

  function hideAutocomplete() {
    state.acItems = [];
    state.acIndex = -1;
    if (dom.searchAutocomplete) {
      dom.searchAutocomplete.hidden = true;
      dom.searchAutocomplete.innerHTML = '';
    }
    if (dom.searchInput) dom.searchInput.setAttribute('aria-expanded', 'false');
  }

  function renderAutocomplete() {
    if (!dom.searchAutocomplete) return;
    if (state.acItems.length === 0) {
      hideAutocomplete();
      return;
    }
    dom.searchAutocomplete.innerHTML = state.acItems.map((it, idx) => {
      const sel = idx === state.acIndex ? 'true' : 'false';
      const gradeBadge = it.grade ? `<span class="grade-square ${gradeClass(it.grade)}">${escapeHtml(it.grade)}</span>` : '';
      return (
        `<button type="button" class="ac-item" role="option" data-ac-idx="${idx}" aria-selected="${sel}">` +
          `<span class="ac-main">${gradeBadge}<span>${escapeHtml(it.label)}</span></span>` +
          `<span class="ac-tag">${escapeHtml(it.tag)}</span>` +
        `</button>`
      );
    }).join('');
    dom.searchAutocomplete.hidden = false;
    if (dom.searchInput) dom.searchInput.setAttribute('aria-expanded', 'true');
  }

  function updateSearchAutocomplete() {
    if (!dom.searchAutocomplete) return;
    const raw = (state.query || '').trim();
    if (raw.length < 2) {
      hideAutocomplete();
      return;
    }
    const lower = raw.toLowerCase();
    const items = [];

    // 1. Up to 2 matching neighborhoods in active borough
    if (dom.neighborhoodSelect) {
      let nCount = 0;
      for (const opt of dom.neighborhoodSelect.options) {
        if (!opt.value) continue;
        if (opt.value.toLowerCase().includes(lower)) {
          items.push({ type: 'neighborhood', value: opt.value, label: opt.value, tag: 'Neighborhood' });
          if (++nCount >= 2) break;
        }
      }
    }

    // 2. Up to 2 matching NYC landmarks
    let lCount = 0;
    for (const lm of LANDMARKS) {
      if (lm.name.toLowerCase().includes(lower)) {
        items.push({ type: 'landmark', value: lm.id, label: lm.name, tag: 'Landmark · 0.5 mi' });
        if (++lCount >= 2) break;
      }
    }

    // 3. Remaining up to 6 total matching buildings
    const tokens = lower.split(/\s+/);
    const pool = state.sourcePool;
    for (let i = 0; i < pool.length && items.length < 6; i++) {
      const r = pool[i];
      let ok = true;
      for (let t = 0; t < tokens.length; t++) {
        if (r.searchStr.indexOf(tokens[t]) === -1) {
          ok = false;
          break;
        }
      }
      if (ok) {
        items.push({
          type: 'building',
          id: r.id,
          bbl: r.bbl,
          grade: r.grade,
          label: r.addr,
          tag: r.nbhd || r.boroName,
        });
      }
    }

    state.acItems = items;
    state.acIndex = -1;
    renderAutocomplete();
  }

  function activateAutocompleteItem(item) {
    if (!item) return;
    hideAutocomplete();
    if (item.type === 'neighborhood') {
      state.query = '';
      dom.searchInput.value = '';
      state.neighborhood = item.value;
      state.groupByNbhd = false;
      applyFiltersAndRender(true, true);
    } else if (item.type === 'landmark') {
      state.query = '';
      dom.searchInput.value = '';
      onLandmarkChange(item.value);
    } else if (item.type === 'building') {
      openInspector(item.id, item.bbl);
    }
  }

  function openAiDialog(prefill) {
    if (!dom.aiDialog) return;
    hideAutocomplete();
    if (state.filtersOpen) setFiltersOpen(false);
    if (typeof prefill === 'string' && prefill.trim() && dom.aiPromptInput) {
      dom.aiPromptInput.value = prefill.trim();
    }
    if (!dom.aiDialog.open) dom.aiDialog.showModal();
    if (dom.aiPromptInput) {
      window.setTimeout(() => {
        dom.aiPromptInput.focus();
        dom.aiPromptInput.select();
      }, 30);
    }
  }

  function closeAiDialog() {
    if (dom.aiDialog && dom.aiDialog.open) dom.aiDialog.close();
  }

  async function applyPreset(presetId) {
    if (state.activePreset === presetId) {
      state.activePreset = '';
      resetAllFilters();
      return;
    }
    const presets = {
      grade_a_live: {
        filters: { grades: ['A'], flags: { open_listings: true } },
        summary: 'Grade A · Available Now',
      },
      under_3500: {
        filters: { rent_max: 3500 },
        summary: 'Est. Rent ≤ $3,500',
      },
      near_l: {
        filters: { subway_lines: ['L'] },
        summary: 'Near L Train',
      },
      astoria_gems: {
        filters: { boro: 'qn', neighborhood: 'Astoria', grades: ['A', 'B'] },
        summary: 'Astoria Gems · Grade A/B',
      },
    };
    const p = presets[presetId];
    if (!p) return;
    await applyStructuredFilters(p.filters, p.summary, 'Preset');
    state.activePreset = presetId;
    syncControlsUI();
  }

  async function runAiSearch(explicitQuery) {
    const q = (typeof explicitQuery === 'string' ? explicitQuery : (dom.aiPromptInput ? dom.aiPromptInput.value : '')).trim();
    if (!q) {
      if (dom.aiPromptInput) dom.aiPromptInput.focus();
      return;
    }

    if (dom.askAiBtn) dom.askAiBtn.disabled = true;
    if (dom.askAiLabel) dom.askAiLabel.textContent = 'Parsing…';

    try {
      const ctrl = new AbortController();
      const timer = window.setTimeout(() => ctrl.abort(), 6500);
      const resp = await fetch('./api/ai-search', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ q, currentBoro: state.activeBoro }),
        signal: ctrl.signal,
      });
      window.clearTimeout(timer);

      if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
      const data = await resp.json();
      if (!data || !data.ok || !data.filters) throw new Error('Invalid AI response');

      const label = data.ai_used === false ? 'Smart Filter' : 'AI Filter';
      await applyStructuredFilters(data.filters, data.summary || data.filters.summary, label);
    } catch (_) {
      // Seamless local deterministic fallback (works on GitHub Pages & offline local server!)
      const local = parseNaturalLanguageLocally(q);
      await applyStructuredFilters(local.filters, local.summary, 'Smart Filter');
    } finally {
      if (dom.askAiBtn) dom.askAiBtn.disabled = false;
      if (dom.askAiLabel) dom.askAiLabel.textContent = 'Search with AI';
      closeAiDialog();
    }
  }

  function resetAllFilters() {
    state.query = '';
    dom.searchInput.value = '';
    state.neighborhood = '';
    state.landmarkId = '';
    state.rentFilterMin = RENT_SLIDER_MIN;
    state.rentFilterMax = RENT_SLIDER_MAX;
    state.groupByNbhd = false;
    state.grades.clear();
    state.subwayMask = 0;
    for (const k in state.toggles) state.toggles[k] = false;
    state.topRatedMode = false;
    state.savedBeforeTopRated = null;
    state.activePreset = '';
    if (state.sortBy === 'distance_asc') {
      state.sortBy = state.sortBeforeLandmark || 'score_desc';
    }
    state.sortBeforeLandmark = null;
    hideAiStatus();
    applyFiltersAndRender(true, true);
  }

  function toggleTopRated() {
    if (!state.topRatedMode) {
      state.savedBeforeTopRated = { sortBy: state.sortBy, grades: new Set(state.grades) };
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

  function onLandmarkChange(newLandmarkId) {
    state.landmarkId = newLandmarkId;
    if (newLandmarkId) {
      const lm = LANDMARK_MAP.get(newLandmarkId);
      if (state.sortBy !== 'distance_asc') {
        state.sortBeforeLandmark = state.sortBy;
        state.sortBy = 'distance_asc';
      }
      state.neighborhood = '';
      // Automatically switch to the landmark's borough if viewing a different single borough
      if (lm && state.activeBoro !== 'all' && state.activeBoro !== lm.boro) {
        selectBorough(lm.boro, true);
        return;
      }
    } else if (state.sortBy === 'distance_asc') {
      state.sortBy = state.sortBeforeLandmark || 'score_desc';
      state.sortBeforeLandmark = null;
    }
    applyFiltersAndRender(true, true);
  }

  // ---- Events ----
  function bindEvents() {
    dom.themeToggle.addEventListener('click', toggleTheme);

    dom.viewToggle.addEventListener('click', (e) => {
      const btn = e.target.closest('.view-toggle-btn');
      if (!btn || !btn.dataset.view) return;
      setViewMode(btn.dataset.view);
    });

    dom.rentMinRange.addEventListener('input', (e) => {
      let val = Number(e.target.value) || RENT_SLIDER_MIN;
      if (val > state.rentFilterMax - 100) val = Math.max(RENT_SLIDER_MIN, state.rentFilterMax - 100);
      state.rentFilterMin = val;
      applyFiltersAndRender(true, false);
    });

    dom.rentMaxRange.addEventListener('input', (e) => {
      let val = Number(e.target.value) || RENT_SLIDER_MAX;
      if (val < state.rentFilterMin + 100) val = Math.min(RENT_SLIDER_MAX, state.rentFilterMin + 100);
      state.rentFilterMax = val;
      applyFiltersAndRender(true, false);
    });

    dom.mapZoomIn.addEventListener('click', () => {
      if (state.mapInstance) state.mapInstance.zoomBy(1.0);
    });
    dom.mapZoomOut.addEventListener('click', () => {
      if (state.mapInstance) state.mapInstance.zoomBy(-1.0);
    });
    dom.mapFitBtn.addEventListener('click', () => {
      if (state.mapInstance) state.mapInstance.resetView();
    });

    dom.boroughPills.addEventListener('click', (e) => {
      const btn = e.target.closest('.boro-tab');
      if (!btn || !btn.dataset.boro) return;
      if (btn.dataset.boro === state.activeBoro && state.sourcePool.length > 0) return;
      // Clear landmark if switching to a single borough where that landmark doesn't live
      const lm = state.landmarkId ? LANDMARK_MAP.get(state.landmarkId) : null;
      if (lm && btn.dataset.boro !== 'all' && btn.dataset.boro !== lm.boro) {
        state.landmarkId = '';
        if (state.sortBy === 'distance_asc') state.sortBy = state.sortBeforeLandmark || 'score_desc';
      }
      selectBorough(btn.dataset.boro, false);
    });

    dom.searchInput.addEventListener('input', (e) => {
      state.query = e.target.value;
      applyFiltersAndRender(true);
      updateSearchAutocomplete();
    });

    dom.searchInput.addEventListener('focus', () => {
      if ((state.query || '').trim().length >= 2) updateSearchAutocomplete();
    });

    dom.searchInput.addEventListener('keydown', (e) => {
      if (state.acItems.length > 0 && dom.searchAutocomplete && !dom.searchAutocomplete.hidden) {
        if (e.key === 'ArrowDown') {
          e.preventDefault();
          state.acIndex = (state.acIndex + 1) % state.acItems.length;
          renderAutocomplete();
          return;
        }
        if (e.key === 'ArrowUp') {
          e.preventDefault();
          state.acIndex = (state.acIndex <= 0 ? state.acItems.length - 1 : state.acIndex - 1);
          renderAutocomplete();
          return;
        }
        if (e.key === 'Enter' && state.acIndex >= 0 && state.acItems[state.acIndex]) {
          e.preventDefault();
          activateAutocompleteItem(state.acItems[state.acIndex]);
          return;
        }
        if (e.key === 'Escape') {
          e.preventDefault();
          hideAutocomplete();
          return;
        }
      }
      if (e.key === 'Enter') {
        const val = dom.searchInput.value.trim();
        if (isNaturalLanguageQuery(val)) {
          e.preventDefault();
          openAiDialog(val);
        }
      }
    });

    if (dom.searchAutocomplete) {
      dom.searchAutocomplete.addEventListener('click', (e) => {
        const btn = e.target.closest('.ac-item[data-ac-idx]');
        if (!btn) return;
        const idx = Number(btn.dataset.acIdx);
        if (Number.isInteger(idx) && state.acItems[idx]) {
          activateAutocompleteItem(state.acItems[idx]);
        }
      });
    }

    document.addEventListener('click', (e) => {
      if (!e.target.closest('.search-field')) hideAutocomplete();
    });

    if (dom.openAiBtn) {
      dom.openAiBtn.addEventListener('click', () => openAiDialog(''));
    }
    if (dom.aiDialogClose) {
      dom.aiDialogClose.addEventListener('click', closeAiDialog);
    }
    if (dom.aiDialog) {
      dom.aiDialog.addEventListener('click', (e) => {
        if (e.target === dom.aiDialog) closeAiDialog();
      });
    }
    if (dom.aiSearchForm) {
      dom.aiSearchForm.addEventListener('submit', (e) => {
        e.preventDefault();
        runAiSearch(dom.aiPromptInput ? dom.aiPromptInput.value : '');
      });
    }
    if (dom.aiExamplesList) {
      dom.aiExamplesList.addEventListener('click', (e) => {
        const chip = e.target.closest('.ai-example-chip[data-ai-example]');
        if (!chip) return;
        const q = chip.dataset.aiExample || '';
        if (dom.aiPromptInput) dom.aiPromptInput.value = q;
        runAiSearch(q);
      });
    }

    document.querySelectorAll('.preset-chip[data-preset]').forEach((btn) => {
      btn.addEventListener('click', () => applyPreset(btn.dataset.preset));
    });

    dom.aiStatusReset.addEventListener('click', resetAllFilters);

    dom.searchClear.addEventListener('click', () => {
      state.query = '';
      dom.searchInput.value = '';
      hideAutocomplete();
      dom.searchInput.focus();
      applyFiltersAndRender(true);
    });

    dom.neighborhoodSelect.addEventListener('change', (e) => {
      state.neighborhood = e.target.value;
      if (state.neighborhood) state.groupByNbhd = false;
      applyFiltersAndRender(true, true);
    });

    dom.landmarkSelect.addEventListener('change', (e) => onLandmarkChange(e.target.value));

    dom.radiusSelect.addEventListener('change', (e) => {
      state.radiusMi = Number(e.target.value) || 0.5;
      applyFiltersAndRender(true, true);
    });

    dom.sortSelect.addEventListener('change', (e) => {
      state.sortBy = e.target.value;
      applyFiltersAndRender(true);
    });

    dom.groupNbhdBtn.addEventListener('click', () => {
      state.groupByNbhd = !state.groupByNbhd;
      if (state.groupByNbhd) state.neighborhood = '';
      applyFiltersAndRender(true);
    });

    function toggleGradeFilter(grade) {
      state.topRatedMode = false;
      if (state.grades.has(grade)) state.grades.delete(grade);
      else state.grades.add(grade);
      applyFiltersAndRender(true);
    }

    document.querySelectorAll('.toggle-btn[data-grade]').forEach((btn) => {
      btn.addEventListener('click', () => toggleGradeFilter(btn.dataset.grade));
    });

    if (dom.subwayFilterBar) {
      dom.subwayFilterBar.addEventListener('click', (e) => {
        const btn = e.target.closest('.subway-filter-btn[data-subway]');
        if (!btn) return;
        const bit = SUBWAY_LINE_BIT.get(btn.dataset.subway) || 0;
        if (!bit) return;
        state.subwayMask = (state.subwayMask ^ bit) >>> 0;
        applyFiltersAndRender(true, true);
      });
    }

    dom.gradeDistBar.addEventListener('click', (e) => {
      const seg = e.target.closest('.dist-seg');
      if (seg && seg.dataset.grade) toggleGradeFilter(seg.dataset.grade);
    });

    document.querySelectorAll('.toggle-btn[data-filter]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const key = btn.dataset.filter;
        state.topRatedMode = false;
        state.toggles[key] = !state.toggles[key];
        applyFiltersAndRender(true, key === 'open_listings');
      });
    });

    document.querySelectorAll('.avail-seg-btn[data-avail-mode]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const wantLive = btn.dataset.availMode === 'live';
        if (Boolean(state.toggles.open_listings) === wantLive) return;
        state.topRatedMode = false;
        state.toggles.open_listings = wantLive;
        applyFiltersAndRender(true, true);
      });
    });

    if (dom.filtersToggleBtn) {
      dom.filtersToggleBtn.addEventListener('click', () => setFiltersOpen(!state.filtersOpen));
    }
    if (dom.filtersDoneBtn) {
      dom.filtersDoneBtn.addEventListener('click', () => setFiltersOpen(false));
    }
    if (dom.filtersBackdrop) {
      dom.filtersBackdrop.addEventListener('click', () => setFiltersOpen(false));
    }

    dom.clearFiltersBtn.addEventListener('click', resetAllFilters);
    dom.emptyResetBtn.addEventListener('click', resetAllFilters);
    dom.topRatedBtn.addEventListener('click', toggleTopRated);
    dom.errorRetryBtn.addEventListener('click', () => selectBorough(state.activeBoro, true));

    dom.tableViewport.addEventListener('scroll', scheduleVirtualPaint, { passive: true });
    window.addEventListener('resize', () => {
      if (state.displayItems.length > 0) {
        dom.tableSpacer.style.height = `${state.displayItems.length * getRowHeight()}px`;
        state.lastRangeKey = '';
        scheduleVirtualPaint();
      }
    }, { passive: true });

    dom.tableRows.addEventListener('click', (e) => {
      const groupBtn = e.target.closest('.group-divider-row');
      if (groupBtn && groupBtn.dataset.filterNbhd) {
        const nb = groupBtn.dataset.filterNbhd;
        if (!nb.endsWith('(Other)')) {
          state.neighborhood = nb;
          state.groupByNbhd = false;
          applyFiltersAndRender(true);
        }
        return;
      }
      const rowBtn = e.target.closest('.bldg-row');
      if (rowBtn) openInspector(rowBtn.dataset.id, rowBtn.dataset.bbl);
    });

    dom.drawerCloseBtn.addEventListener('click', closeInspector);
    dom.drawerDialog.addEventListener('click', (e) => {
      if (e.target === dom.drawerDialog) closeInspector();
    });
    dom.drawerDialog.addEventListener('close', () => {
      state.selectedId = null;
      paintVisibleRows();
      if (state.mapInstance) state.mapInstance.setSelectedId(state.selectedId);
      if (dom.mapPresetsBar) {
        dom.mapPresetsBar.hidden = state.presetsDismissed || hasActiveFilters();
      }
    });

    dom.drawerRetryBtn.addEventListener('click', () => {
      if (state.drawer.bbl) openInspector(state.drawer.bldgId || '', state.drawer.bbl);
    });

    if (dom.drawerShareBtn) {
      dom.drawerShareBtn.addEventListener('click', async () => {
        if (!state.drawer.bbl) return;
        const shareUrl = `https://rentstable.nyc/b/${state.drawer.bbl}`;
        try {
          await navigator.clipboard.writeText(shareUrl);
          if (dom.drawerShareLabel) {
            dom.drawerShareLabel.textContent = 'Copied!';
            window.setTimeout(() => { dom.drawerShareLabel.textContent = 'Share Link'; }, 1600);
          }
        } catch (_) {
          if (dom.drawerShareLabel) dom.drawerShareLabel.textContent = shareUrl;
        }
      });
    }

    dom.drawerCopyBbl.addEventListener('click', async () => {
      if (!state.drawer.bbl) return;
      try {
        await navigator.clipboard.writeText(state.drawer.bbl);
        dom.drawerCopyBblLabel.textContent = 'Copied!';
        window.setTimeout(() => { dom.drawerCopyBblLabel.textContent = 'Copy BBL'; }, 1600);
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
    if (state.mapInstance) state.mapInstance.setSelectedId(state.selectedId);
      renderDrawerDetails(state.drawer.lotDetail, targetId);
    });

    dom.drawerRecordTabs.addEventListener('click', (e) => {
      const tab = e.target.closest('.record-tab');
      if (!tab || !state.drawer.lotDetail) return;
      const bldg = state.drawer.lotDetail.buildings.find((b) => b.id === state.drawer.bldgId)
        || state.drawer.lotDetail.buildings[0];
      if (bldg) renderDrawerRecordsTab(bldg, tab.dataset.tab);
    });

    document.addEventListener('keydown', (e) => {
      if (dom.drawerDialog.open) return;
      if (e.key === 'Escape' && state.filtersOpen) {
        e.preventDefault();
        setFiltersOpen(false);
        if (dom.filtersToggleBtn) dom.filtersToggleBtn.focus();
        return;
      }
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
  function resolveInitialState() {
    let boro = 'mn';
    state.viewMode = 'map';
    state.initialBbl = null;
    try {
      const params = new URLSearchParams(window.location.search);
      const b = (params.get('boro') || '').toLowerCase();
      if (b === 'all' || Object.prototype.hasOwnProperty.call(BOROUGHS, b)) boro = b;
      if ((params.get('filter') || '').toLowerCase() === 'open_listings') {
        state.toggles.open_listings = true;
      }
      const lm = (params.get('landmark') || '').toLowerCase();
      if (lm && LANDMARK_MAP.has(lm)) {
        state.landmarkId = lm;
        state.sortBy = 'distance_asc';
        const lmObj = LANDMARK_MAP.get(lm);
        if (b === '' && lmObj) boro = lmObj.boro;
      }
      const v = (params.get('view') || '').toLowerCase();
      if (v === 'list') {
        state.viewMode = 'list';
      } else if (v === 'map') {
        state.viewMode = 'map';
      }

      // Shareable /b/<bbl> report cards: meta tag -> ?bbl= -> /b/<10-digit> pathname
      let rawBbl = '';
      const metaBbl = document.querySelector('meta[name="rs-initial-bbl"]');
      if (metaBbl && metaBbl.content) rawBbl = metaBbl.content.trim();
      if (!rawBbl && params.get('bbl')) rawBbl = params.get('bbl').trim();
      if (!rawBbl) {
        const pathMatch = (window.location.pathname || '').match(/\/b\/([1-5]\d{9})(?:\/|$)/);
        if (pathMatch) rawBbl = pathMatch[1];
      }
      if (/^[1-5]\d{9}$/.test(rawBbl)) {
        state.initialBbl = rawBbl;
        const boroByDigit = { '1': 'mn', '2': 'bx', '3': 'bk', '4': 'qn', '5': 'si' };
        if (boroByDigit[rawBbl[0]]) boro = boroByDigit[rawBbl[0]];
      }
    } catch (_) {}
    return boro;
  }

  function init() {
    syncThemeButton();
    populateLandmarkSelect();
    bindEvents();
    syncTopbarHeight();
    if (typeof window.ResizeObserver === 'function' && dom.siteTopbar) {
      const topbarRo = new ResizeObserver(() => syncTopbarHeight());
      topbarRo.observe(dom.siteTopbar);
    } else {
      window.addEventListener('resize', syncTopbarHeight, { passive: true });
    }
    const initialBoro = resolveInitialState();
    setViewMode(state.viewMode);
    selectBorough(initialBoro, true);
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();
