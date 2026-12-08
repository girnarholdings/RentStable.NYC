/* ==========================================================================
   RentStable.NYC — Borough Rankings Page (v1.1)
   Best Maintained Gems · Best Available Right Now · Worst Offenders
   ========================================================================== */

'use strict';

(() => {
  const BORO_NAMES = {
    all: 'All NYC',
    mn: 'Manhattan',
    bk: 'Brooklyn',
    bx: 'Bronx',
    qn: 'Queens',
    si: 'Staten Island',
  };

  const BOARD_META = {
    best_gems: {
      title: 'Best Maintained Gems (20+ Units)',
      desc: 'Highest-scoring rent-stabilized buildings with 20+ units, clean heat/pest records, and zero open Class C hazards.',
    },
    best_available: {
      title: 'Best Available Right Now',
      desc: 'Top-scoring rent-stabilized buildings with verified active open apartment listings right now.',
    },
    worst_offenders: {
      title: 'Worst Offenders (Open Class C / Heat / Pests)',
      desc: 'Lowest-scoring rent-stabilized buildings with active unresolved Class C hazards, heat outages, or pest complaints.',
    },
  };

  const SUBWAY_LINES = [
    '1', '2', '3', '4', '5', '6', '7',
    'A', 'B', 'C', 'D', 'E', 'F', 'G',
    'J', 'L', 'M', 'N', 'Q', 'R', 'S', 'W', 'Z', 'SIR',
  ];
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

  const fmtInt = new Intl.NumberFormat('en-US');
  const fmtScore = new Intl.NumberFormat('en-US', { minimumFractionDigits: 1, maximumFractionDigits: 1 });
  const fmtCurrency = new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD', maximumFractionDigits: 0 });

  const state = {
    boro: 'all',
    board: 'best_gems',
    data: null,
  };

  const dom = {
    themeToggle: document.getElementById('theme-toggle'),
    freshness: document.getElementById('rankings-freshness'),
    boroPills: document.getElementById('rankings-boro-pills'),
    boardTabs: document.getElementById('rankings-board-tabs'),
    countBestAvail: document.getElementById('count-best-avail'),
    loading: document.getElementById('rankings-loading'),
    error: document.getElementById('rankings-error'),
    errorMsg: document.getElementById('rankings-error-msg'),
    retryBtn: document.getElementById('rankings-retry-btn'),
    listWrap: document.getElementById('rankings-list-wrap'),
    heading: document.getElementById('rankings-active-heading'),
    desc: document.getElementById('rankings-active-desc'),
    rows: document.getElementById('rankings-rows'),
  };

  function escapeHtml(s) {
    if (s == null) return '';
    return String(s)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function formatIsoDate(iso) {
    if (!iso) return '';
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return String(iso).slice(0, 10);
    return d.toLocaleDateString('en-US', { month: 'short', day: 'numeric', year: 'numeric' });
  }

  function buildingHref(bbl) {
    const host = (window.location.hostname || '').toLowerCase();
    const isCfEdge = host === 'rentstable.nyc' || host.endsWith('.rentstable.nyc') || host.endsWith('.pages.dev');
    return isCfEdge ? `/b/${encodeURIComponent(bbl)}` : `./?bbl=${encodeURIComponent(bbl)}`;
  }

  function gradeClass(g) {
    switch (g) {
      case 'A': return 'grade-a';
      case 'B': return 'grade-b';
      case 'C': return 'grade-c';
      case 'D': return 'grade-d';
      default: return 'grade-f';
    }
  }

  function renderSubwayMask(mask, maxCount = 4) {
    const m = (mask >>> 0);
    if (!m) return '';
    const lines = [];
    for (let i = 0; i < SUBWAY_LINES.length; i++) {
      if ((m & (1 << i)) !== 0) lines.push(SUBWAY_LINES[i]);
    }
    if (lines.length === 0) return '';
    const shown = lines.slice(0, maxCount);
    let html = shown.map((l) => `<span class="mta-bullet mta-bullet-xs ${SUBWAY_COLOR_CLASS[l] || 'mta-gray'}">${l}</span>`).join('');
    if (lines.length > maxCount) {
      html += `<span class="mta-bullet mta-bullet-xs mta-gray">+${lines.length - maxCount}</span>`;
    }
    return `<span class="rank-subway-row" aria-label="Nearby subway lines ${lines.join(', ')}">${html}</span>`;
  }

  function formatRent(min, max, src) {
    if (!src || (!min && !max)) {
      return '<span class="rent-range rent-range-empty">–</span>';
    }
    const range = (min && max && min !== max)
      ? `${fmtCurrency.format(min)}–${fmtCurrency.format(max)}`
      : fmtCurrency.format(min || max);
    const meta = src === 1
      ? { label: 'LIVE', cls: 'rent-src-live' }
      : (src === 2 ? { label: 'LAST', cls: 'rent-src-last' } : { label: 'ZIP', cls: 'rent-src-zip' });
    return `<span class="rent-range">${range}</span><span class="rent-src-tag ${meta.cls}">${meta.label}</span>`;
  }

  function formatSignals(item) {
    const toks = [];
    if (item.open_c > 0) toks.push(`<span class="sig-tok-crit">${fmtInt.format(item.open_c)}C</span>`);
    if (item.heat > 0) toks.push(`<span class="sig-tok-heat">${fmtInt.format(item.heat)}H</span>`);
    if (item.pests > 0) toks.push(`<span class="sig-tok-pest">${fmtInt.format(item.pests)}P</span>`);
    if (item.bedbugs > 0) toks.push(`<span class="sig-tok-bug">${fmtInt.format(item.bedbugs)}B</span>`);
    return toks.length > 0 ? toks.join('') : '<span class="sig-tok-clean">Clean</span>';
  }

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
  }

  function render() {
    if (!state.data || !state.data.boroughs) return;
    const boroData = state.data.boroughs[state.boro] || state.data.boroughs.all || {};
    const items = Array.isArray(boroData[state.board]) ? boroData[state.board] : [];
    const availCount = Array.isArray(boroData.best_available) ? boroData.best_available.length : 0;

    if (dom.countBestAvail) dom.countBestAvail.textContent = `${fmtInt.format(availCount)} listed`;

    dom.boroPills.querySelectorAll('.rankings-boro-btn').forEach((btn) => {
      btn.setAttribute('aria-pressed', String(btn.dataset.boro === state.boro));
    });
    dom.boardTabs.querySelectorAll('.rankings-cat-tab').forEach((btn) => {
      btn.setAttribute('aria-selected', String(btn.dataset.board === state.board));
    });

    const meta = BOARD_META[state.board] || BOARD_META.best_gems;
    const boroLabel = BORO_NAMES[state.boro] || state.boro;
    dom.heading.textContent = `${boroLabel} — ${meta.title}`;
    dom.desc.textContent = meta.desc;

    if (items.length === 0) {
      dom.rows.innerHTML = `<div class="table-state"><p>No ranked buildings currently in ${escapeHtml(boroLabel)} for this category.</p></div>`;
      return;
    }

    dom.rows.innerHTML = items.map((item, idx) => {
      const rankNum = idx + 1;
      const href = buildingHref(item.bbl);
      const boroDisplay = BORO_NAMES[item.boro] || (item.boro || '').toUpperCase();
      const openBadge = item.open_count > 0
        ? `<span class="open-badge">${item.open_count} Open</span>`
        : '';
      const subHtml = renderSubwayMask(item.subway_mask, 4);
      return (
        `<a class="rankings-row" role="listitem" href="${escapeHtml(href)}">` +
          `<div class="rank-num tabular">#${rankNum}</div>` +
          `<div class="col-grade grade-cell">` +
            `<span class="grade-square ${gradeClass(item.grade)}">${escapeHtml(item.grade)}</span>` +
            `<span class="grade-score-num tabular">${fmtScore.format(item.score || 0)}</span>` +
          `</div>` +
          `<div class="cell-address">` +
            `<div class="addr-line"><span class="addr-primary">${escapeHtml(item.addr)}</span>${openBadge}</div>` +
            `<div class="addr-sub tabular">BBL ${escapeHtml(item.bbl)}${item.zip ? ` · ${escapeHtml(item.zip)}` : ''}</div>` +
          `</div>` +
          `<div class="cell-location">` +
            `<div class="loc-primary">${escapeHtml(item.nbhd || boroDisplay)}</div>` +
            `<div class="loc-secondary">${escapeHtml(boroDisplay)} ${subHtml}</div>` +
          `</div>` +
          `<div class="cell-units tabular">${item.units > 0 ? fmtInt.format(item.units) : '–'}</div>` +
          `<div class="cell-rent">${formatRent(item.rent_min, item.rent_max, item.rent_source)}</div>` +
          `<div class="cell-signals">${formatSignals(item)}</div>` +
        `</a>`
      );
    }).join('');
  }

  async function loadRankings() {
    dom.loading.hidden = false;
    dom.error.hidden = true;
    dom.listWrap.hidden = true;

    try {
      let version = 'v1';
      try {
        const metaResp = await fetch('./data/meta.json', { cache: 'no-cache', credentials: 'same-origin' });
        if (metaResp.ok) {
          const meta = await metaResp.json();
          if (meta && meta.generated_at) version = encodeURIComponent(String(meta.generated_at));
        }
      } catch (_) {}

      const resp = await fetch(`./data/rankings.json?v=${version}`, { credentials: 'same-origin' });
      if (!resp.ok) throw new Error(`HTTP ${resp.status} loading rankings.json`);
      const json = await resp.json();
      state.data = json;
      if (dom.freshness && json.generated_at) {
        dom.freshness.textContent = `Updated ${formatIsoDate(json.generated_at)}`;
      }
      dom.loading.hidden = true;
      dom.listWrap.hidden = false;
      render();
    } catch (err) {
      dom.loading.hidden = true;
      dom.error.hidden = false;
      dom.errorMsg.textContent = err && err.message ? err.message : 'Unable to load rankings.';
    }
  }

  function init() {
    syncThemeButton();
    dom.themeToggle.addEventListener('click', toggleTheme);
    dom.retryBtn.addEventListener('click', loadRankings);

    try {
      const params = new URLSearchParams(window.location.search);
      const b = (params.get('boro') || '').toLowerCase();
      if (Object.prototype.hasOwnProperty.call(BORO_NAMES, b)) state.boro = b;
      const cat = (params.get('board') || '').toLowerCase();
      if (Object.prototype.hasOwnProperty.call(BOARD_META, cat)) state.board = cat;
    } catch (_) {}

    dom.boroPills.addEventListener('click', (e) => {
      const btn = e.target.closest('.rankings-boro-btn');
      if (!btn || !btn.dataset.boro) return;
      state.boro = btn.dataset.boro;
      render();
    });

    dom.boardTabs.addEventListener('click', (e) => {
      const btn = e.target.closest('.rankings-cat-tab');
      if (!btn || !btn.dataset.board) return;
      state.board = btn.dataset.board;
      render();
    });

    loadRankings();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();
