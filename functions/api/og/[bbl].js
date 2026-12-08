/**
 * Cloudflare Pages Function: GET /api/og/:bbl
 * Generates a crisp 1200x630 civic-broadsheet SVG social preview card for any NYC rent-stabilized BBL.
 */

const BORO_NAMES = {
  mn: 'Manhattan',
  bk: 'Brooklyn',
  bx: 'Bronx',
  qn: 'Queens',
  si: 'Staten Island',
};

const GRADE_THEME = {
  A: { bg: '#ecfdf5', border: '#10b981', ink: '#065f46', accent: '#15803d', label: 'EXCELLENT RECORD' },
  B: { bg: '#f0fdfa', border: '#14b8a6', ink: '#115e59', accent: '#0f766e', label: 'SOLID RECORD' },
  C: { bg: '#fffbeb', border: '#f59e0b', ink: '#92400e', accent: '#b45309', label: 'MIXED RECORD' },
  D: { bg: '#fff7ed', border: '#f97316', ink: '#9a3412', accent: '#c2410c', label: 'ELEVATED ISSUES' },
  F: { bg: '#fef2f2', border: '#ef4444', ink: '#991b1b', accent: '#b91c1c', label: 'SEVERE HAZARDS' },
};

const MTA_COLORS = {
  '1': { bg: '#EE352E', fg: '#ffffff' },
  '2': { bg: '#EE352E', fg: '#ffffff' },
  '3': { bg: '#EE352E', fg: '#ffffff' },
  '4': { bg: '#00933C', fg: '#ffffff' },
  '5': { bg: '#00933C', fg: '#ffffff' },
  '6': { bg: '#00933C', fg: '#ffffff' },
  '7': { bg: '#B933AD', fg: '#ffffff' },
  'A': { bg: '#0039A6', fg: '#ffffff' },
  'C': { bg: '#0039A6', fg: '#ffffff' },
  'E': { bg: '#0039A6', fg: '#ffffff' },
  'B': { bg: '#FF6319', fg: '#ffffff' },
  'D': { bg: '#FF6319', fg: '#ffffff' },
  'F': { bg: '#FF6319', fg: '#ffffff' },
  'M': { bg: '#FF6319', fg: '#ffffff' },
  'G': { bg: '#6CBE45', fg: '#ffffff' },
  'J': { bg: '#996633', fg: '#ffffff' },
  'Z': { bg: '#996633', fg: '#ffffff' },
  'L': { bg: '#A7A9AC', fg: '#ffffff' },
  'N': { bg: '#FCCC0A', fg: '#111827' },
  'Q': { bg: '#FCCC0A', fg: '#111827' },
  'R': { bg: '#FCCC0A', fg: '#111827' },
  'W': { bg: '#FCCC0A', fg: '#111827' },
  'S': { bg: '#808183', fg: '#ffffff' },
  'SIR': { bg: '#0039A6', fg: '#ffffff' },
};

function detailBucketHex(bbl) {
  let h = 0x811c9dc5;
  for (let i = 0; i < bbl.length; i++) {
    h ^= bbl.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  const folded = (h ^ (h >>> 8) ^ (h >>> 16) ^ (h >>> 24)) & 0xff;
  return folded.toString(16).padStart(2, '0');
}

function escXml(str) {
  return String(str ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;');
}

function truncate(str, maxLen) {
  const s = String(str ?? '').trim();
  return s.length > maxLen ? `${s.slice(0, maxLen - 1)}…` : s;
}

function formatRentRange(re) {
  if (!re || (!re.min && !re.max)) return 'Rent-Stabilized';
  const lo = re.min || re.max;
  const hi = re.max || re.min;
  const fmt = (n) => `$${Math.round(Number(n) || 0).toLocaleString('en-US')}`;
  const prefix = re.source === 'live' ? 'Live ' : re.source === 'last_seen' ? 'Last ' : 'Est. ';
  return lo === hi ? `${prefix}${fmt(lo)}/mo` : `${prefix}${fmt(lo)}–${fmt(hi)}/mo`;
}

function barColor(score10) {
  if (score10 >= 8.5) return '#15803d';
  if (score10 >= 7.0) return '#0f766e';
  if (score10 >= 5.0) return '#d97706';
  return '#dc2626';
}

function renderCardSvg(bbl, lot, bldg) {
  const grade = (bldg && bldg.grade) || 'B';
  const theme = GRADE_THEME[grade] || GRADE_THEME.B;
  const score = Number(bldg?.score ?? 80).toFixed(1);
  const addr = truncate(bldg?.addr || `Tax Lot ${bbl}`, 34);
  const boroName = BORO_NAMES[lot?.boro] || 'New York City';
  const subParts = [lot?.neighborhood, boroName, bldg?.zip || lot?.zip, `BBL ${bbl}`].filter(Boolean);
  const subtitle = truncate(subParts.join(' · '), 64);

  const bd = bldg?.breakdown || {};
  const pillars = [
    ['Heat & Hot Water', Math.max(0, Math.min(10, Number(bd.heat_score ?? 10)))],
    ['Pests & Sanitation', Math.max(0, Math.min(10, Number(bd.pest_score ?? 10)))],
    ['Building Safety', Math.max(0, Math.min(10, Number(bd.hazard_score ?? 10)))],
    ['Repair Speed', Math.max(0, Math.min(10, Number(bd.responsiveness_score ?? 10)))],
  ];

  const barsSvg = pillars
    .map(([label, val], i) => {
      const y = 312 + i * 54;
      const fillW = Math.max(8, Math.round((val / 10) * 380));
      const color = barColor(val);
      return `
    <g transform="translate(64, ${y})">
      <text x="0" y="18" font-family="system-ui, -apple-system, Segoe UI, sans-serif" font-size="19" font-weight="600" fill="#1e293b">${escXml(label)}</text>
      <rect x="210" y="3" width="380" height="18" rx="9" fill="#e2e8f0"/>
      <rect x="210" y="3" width="${fillW}" height="18" rx="9" fill="${color}"/>
      <text x="610" y="19" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="19" font-weight="700" fill="#0f172a">${escXml(val.toFixed(1))}/10</text>
    </g>`;
    })
    .join('');

  const rentStr = formatRentRange(bldg?.rent_estimate);
  const openCount = Array.isArray(bldg?.open_listings) ? bldg.open_listings.length : 0;
  const unitsStr = bldg?.units ? `${Number(bldg.units).toLocaleString('en-US')} Units` : 'DHCR Registered';

  const openBadgeSvg = openCount > 0
    ? `<g transform="translate(804, 312)">
        <rect x="0" y="0" width="332" height="54" rx="12" fill="#15803d"/>
        <circle cx="28" cy="27" r="6" fill="#bbf7d0"/>
        <text x="48" y="34" font-family="system-ui, -apple-system, Segoe UI, sans-serif" font-size="21" font-weight="700" fill="#ffffff">${escXml(`${openCount} Unit${openCount === 1 ? '' : 's'} Available Now`)}</text>
      </g>`
    : `<g transform="translate(804, 312)">
        <rect x="0" y="0" width="332" height="54" rx="12" fill="#f1f5f9" stroke="#cbd5e1" stroke-width="1.5"/>
        <text x="24" y="34" font-family="system-ui, -apple-system, Segoe UI, sans-serif" font-size="20" font-weight="600" fill="#334155">${escXml(`${unitsStr} · DHCR Stabilized`)}</text>
      </g>`;

  const cs = lot?.closest_subway;
  let subwaySvg = '';
  if (cs && cs.station) {
    const lines = Array.isArray(cs.lines) ? cs.lines.slice(0, 6) : [];
    const bullets = lines
      .map((line, idx) => {
        const c = MTA_COLORS[line] || { bg: '#334155', fg: '#ffffff' };
        const cx = 16 + idx * 34;
        const fSize = line.length > 1 ? 11 : 16;
        return `<circle cx="${cx}" cy="16" r="14" fill="${c.bg}"/>` +
          `<text x="${cx}" y="${16 + Math.round(fSize * 0.36)}" text-anchor="middle" font-family="system-ui, -apple-system, sans-serif" font-size="${fSize}" font-weight="800" fill="${c.fg}">${escXml(line)}</text>`;
      })
      .join('');
    const textX = lines.length > 0 ? lines.length * 34 + 8 : 0;
    const stText = truncate(`${cs.station} (${cs.walk_min || 1}m walk)`, 28);
    subwaySvg = `
    <g transform="translate(804, 462)">
      <text x="0" y="0" font-family="system-ui, -apple-system, Segoe UI, sans-serif" font-size="14" font-weight="700" letter-spacing="1.2" fill="#64748b">CLOSEST SUBWAY</text>
      <g transform="translate(0, 14)">
        ${bullets}
        <text x="${textX}" y="22" font-family="system-ui, -apple-system, Segoe UI, sans-serif" font-size="19" font-weight="600" fill="#0f172a">${escXml(stText)}</text>
      </g>
    </g>`;
  }

  return `<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="630" viewBox="0 0 1200 630" role="img" aria-label="${escXml(`${addr} — Grade ${grade} (${score}/100)`)}">
  <rect width="1200" height="630" fill="#f8fafc"/>
  <rect x="24" y="24" width="1152" height="582" rx="20" fill="#ffffff" stroke="#cbd5e1" stroke-width="2"/>
  <rect x="24" y="24" width="1152" height="10" rx="4" fill="${theme.accent}"/>

  <!-- Header Brand -->
  <text x="64" y="84" font-family="Georgia, 'Times New Roman', serif" font-size="26" font-weight="700" fill="#0f766e">RentStable.NYC</text>
  <text x="272" y="83" font-family="system-ui, -apple-system, Segoe UI, sans-serif" font-size="17" font-weight="600" letter-spacing="1.4" fill="#64748b">NYC RENT-STABILIZED BUILDING REPORT CARD</text>

  <!-- Building Address & Subtitle -->
  <text x="64" y="162" font-family="Georgia, 'Times New Roman', serif" font-size="48" font-weight="700" fill="#0f172a">${escXml(addr)}</text>
  <text x="64" y="206" font-family="system-ui, -apple-system, Segoe UI, sans-serif" font-size="23" font-weight="500" fill="#475569">${escXml(subtitle)}</text>
  <line x1="64" y1="246" x2="756" y2="246" stroke="#e2e8f0" stroke-width="2"/>

  <!-- Section Heading -->
  <text x="64" y="286" font-family="system-ui, -apple-system, Segoe UI, sans-serif" font-size="15" font-weight="700" letter-spacing="1.4" fill="#64748b">OFFICIAL HPD LIVABILITY HEALTH METERS (0–10)</text>
  ${barsSvg}

  <!-- Right Column Grade Badge -->
  <g transform="translate(804, 84)">
    <rect x="0" y="0" width="332" height="204" rx="18" fill="${theme.bg}" stroke="${theme.border}" stroke-width="2.5"/>
    <text x="32" y="46" font-family="system-ui, -apple-system, Segoe UI, sans-serif" font-size="15" font-weight="800" letter-spacing="1.5" fill="${theme.accent}">${escXml(theme.label)}</text>
    <text x="32" y="146" font-family="Georgia, 'Times New Roman', serif" font-size="104" font-weight="700" fill="${theme.ink}">${escXml(grade)}</text>
    <text x="148" y="116" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="44" font-weight="800" fill="${theme.ink}">${escXml(score)}</text>
    <text x="148" y="148" font-family="system-ui, -apple-system, Segoe UI, sans-serif" font-size="20" font-weight="600" fill="#475569">out of 100</text>
  </g>

  ${openBadgeSvg}

  <!-- Rent Pill -->
  <g transform="translate(804, 382)">
    <rect x="0" y="0" width="332" height="54" rx="12" fill="#f8fafc" stroke="#cbd5e1" stroke-width="1.5"/>
    <text x="24" y="34" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="22" font-weight="700" fill="#0f172a">${escXml(rentStr)}</text>
  </g>

  ${subwaySvg}

  <!-- Footer -->
  <line x1="64" y1="546" x2="1136" y2="546" stroke="#e2e8f0" stroke-width="1.5"/>
  <text x="64" y="580" font-family="system-ui, -apple-system, Segoe UI, sans-serif" font-size="17" font-weight="500" fill="#64748b">Source: NYS DHCR 2025 Rent-Stabilized Filings · NYC HPD Violations, Complaints &amp; Bedbug Disclosures</text>
  <text x="1136" y="580" text-anchor="end" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="18" font-weight="700" fill="#0f766e">${escXml(`rentstable.nyc/b/${bbl}`)}</text>
</svg>`;
}

export async function onRequestGet(context) {
  const { request, env, params } = context;
  const rawBbl = String(params?.bbl || '').trim().replace(/\.svg$/i, '');

  if (!/^[1-5]\d{9}$/.test(rawBbl)) {
    return new Response('Invalid 10-digit NYC BBL', { status: 400 });
  }

  const origin = new URL(request.url).origin;
  const hex = detailBucketHex(rawBbl);
  let lot = null;
  let bldg = null;

  try {
    const bucketRes = await env.ASSETS.fetch(new URL(`/data/details/${hex}.json`, origin));
    if (bucketRes && bucketRes.ok) {
      const bucket = await bucketRes.json();
      lot = bucket && bucket[rawBbl];
      bldg = lot && Array.isArray(lot.buildings) && lot.buildings.length > 0 ? lot.buildings[0] : null;
    }
  } catch {
    lot = null;
    bldg = null;
  }

  const svg = renderCardSvg(rawBbl, lot, bldg);
  return new Response(svg, {
    status: 200,
    headers: {
      'Content-Type': 'image/svg+xml; charset=utf-8',
      'Cache-Control': 'public, max-age=3600',
    },
  });
}
