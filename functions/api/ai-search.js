/**
 * Cloudflare Pages Function: POST /api/ai-search
 * Translates natural-language NYC apartment queries into structured RentStable.NYC filters
 * using free-tier Cloudflare Workers AI (@cf/meta/llama-3.2-3b-instruct) with strict validation.
 */

const MODEL_ID = '@cf/meta/llama-3.2-3b-instruct';

const VALID_BOROS = new Set(['all', 'mn', 'bk', 'bx', 'qn', 'si']);
const VALID_GRADES = new Set(['A', 'B', 'C', 'D', 'F']);
const VALID_SORTS = new Set(['best', 'worst', 'units', 'open_c', 'rent_asc', 'rent_desc', 'dist']);
const VALID_VIEWS = new Set(['list', 'map']);

const SUBWAY_LINES = [
  '1', '2', '3', '4', '5', '6', '7',
  'A', 'B', 'C', 'D', 'E', 'F', 'G',
  'J', 'L', 'M', 'N', 'Q', 'R', 'S', 'W', 'Z', 'SIR',
];
const SUBWAY_LINE_ORDER = new Map(SUBWAY_LINES.map((l, idx) => [l, idx]));

// Canonical landmark IDs matching web/app.js LANDMARKS exactly, plus common LLM/hyphen aliases.
const LANDMARK_META = {
  penn_station: { boro: 'mn', label: 'Penn Station' },
  port_authority: { boro: 'mn', label: 'Port Authority' },
  grand_central: { boro: 'mn', label: 'Grand Central' },
  times_square: { boro: 'mn', label: 'Times Square' },
  union_square: { boro: 'mn', label: 'Union Square' },
  w4th_st: { boro: 'mn', label: 'W 4th St' },
  wall_street: { boro: 'mn', label: 'Wall Street' },
  little_italy: { boro: 'mn', label: 'Little Italy' },
  central_park_south: { boro: 'mn', label: 'Central Park South' },
  columbia: { boro: 'mn', label: 'Columbia Univ.' },
  williamsburg: { boro: 'bk', label: 'Williamsburg' },
  downtown_bk: { boro: 'bk', label: 'Downtown BK / Barclays' },
  prospect_park: { boro: 'bk', label: 'Prospect Park' },
  astoria: { boro: 'qn', label: 'Astoria' },
  lic_court_sq: { boro: 'qn', label: 'LIC / Court Sq' },
  flushing: { boro: 'qn', label: 'Flushing' },
  yankee_stadium: { boro: 'bx', label: 'Yankee Stadium' },
  st_george_ferry: { boro: 'si', label: 'St. George Ferry' },
};

const LANDMARK_ALIASES = {
  'penn-station': 'penn_station',
  'penn': 'penn_station',
  'moynihan': 'penn_station',
  'port-authority': 'port_authority',
  'pabt': 'port_authority',
  'grand-central': 'grand_central',
  'gct': 'grand_central',
  'times-square': 'times_square',
  'union-square': 'union_square',
  'union-sq': 'union_square',
  'w-4th-st': 'w4th_st',
  'west-4th': 'w4th_st',
  'washington-square': 'w4th_st',
  'nyu': 'w4th_st',
  'wall-street': 'wall_street',
  'wall-st': 'wall_street',
  'little-italy': 'little_italy',
  'central-park': 'central_park_south',
  'central-park-south': 'central_park_south',
  'columbia-university': 'columbia',
  'bedford-ave': 'williamsburg',
  'barclays': 'downtown_bk',
  'barclays-center': 'downtown_bk',
  'downtown-brooklyn': 'downtown_bk',
  'dumbo': 'downtown_bk',
  'prospect-park': 'prospect_park',
  'lic': 'lic_court_sq',
  'court-sq': 'lic_court_sq',
  'court-square': 'lic_court_sq',
  'flushing-main-st': 'flushing',
  'yankee-stadium': 'yankee_stadium',
  'st-george': 'st_george_ferry',
  'st-george-ferry': 'st_george_ferry',
  'staten-island-ferry': 'st_george_ferry',
};

// Exact canonical neighborhood names per borough in web/data/{mn,bk,bx,qn,si}.json.
const NEIGHBORHOODS_BY_BORO = {
  mn: [
    'Central Harlem', 'Chelsea', 'Chinatown', 'East Harlem', 'East Village',
    'Financial District', 'Gramercy / Flatiron', 'Greenwich Village', 'Hamilton Heights',
    "Hell's Kitchen / Midtown West", 'Inwood', 'Little Italy / Nolita', 'Lower East Side',
    'Midtown East', 'Midtown East / Sutton Place', 'Midtown South / Penn Station',
    'Midtown West / Garment District', 'Morningside Heights', 'Murray Hill / Kips Bay',
    'Roosevelt Island', 'SoHo', 'StuyTown / Peter Cooper', 'TriBeCa',
    'Union Square / Gramercy', 'Upper East Side', 'Upper West Side',
    'Washington Heights', 'West Village',
  ],
  bk: [
    'Bath Beach / Bensonhurst', 'Bay Ridge', 'Bed-Stuy', 'Bensonhurst / Borough Park',
    'Brighton Beach / Sheepshead Bay', 'Brooklyn Heights', 'Brownsville / Canarsie',
    'Bushwick', 'Carroll Gardens / Cobble Hill', 'Coney Island', 'Crown Heights',
    'Downtown Brooklyn', 'Dyker Heights', 'East Flatbush', 'East New York / Cypress Hills',
    'Flatbush', 'Flatlands / Marine Park', 'Fort Greene / Clinton Hill',
    'Gravesend / Sheepshead Bay', 'Greenpoint', 'Kensington / Windsor Terrace',
    'Midwood / Flatbush', 'Park Slope / Boerum Hill', 'Prospect Heights / Clinton Hill',
    'Sunset Park', 'Williamsburg',
  ],
  bx: [
    'City Island / Pelham Bay', 'Concourse / Highbridge', 'Fordham / Belmont',
    'Hunts Point / Longwood', 'Mott Haven / Melrose', 'Norwood / Kingsbridge Heights',
    'Parkchester / West Farms', 'Pelham Bay / Throgs Neck', 'Riverdale / Kingsbridge',
    'Soundview / Castle Hill', 'University Heights / Morris Heights',
    'Williamsbridge / Baychester', 'Woodlawn / Wakefield',
  ],
  qn: [
    'Astoria', 'Bayside', 'College Point / Whitestone', 'Corona', 'East Elmhurst',
    'Elmhurst', 'Flushing', 'Forest Hills', 'Fresh Meadows / Kew Gardens Hills',
    'Jackson Heights', 'Jamaica / Briarwood', 'Kew Gardens / Richmond Hill',
    'Long Island City', 'Maspeth / Middle Village', 'Ozone Park / Howard Beach',
    'Rego Park', 'Ridgewood / Glendale', 'Rockaways', 'Sunnyside', 'Woodside',
  ],
  si: [
    'New Dorp', 'Port Richmond / Mariners Harbor', 'Rosebank / Arrochar',
    'South Shore', 'St. George / Grymes Hill', 'Stapleton',
    'West Brighton', 'Willowbrook / Bulls Head',
  ],
};

const NEIGHBORHOOD_INDEX = (() => {
  const map = new Map();
  for (const [boro, list] of Object.entries(NEIGHBORHOODS_BY_BORO)) {
    for (const canonical of list) {
      const norm = canonical.toLowerCase().replace(/[^a-z0-9]+/g, ' ').trim();
      map.set(norm, { canonical, boro });
      for (const part of canonical.split('/')) {
        const sub = part.toLowerCase().replace(/[^a-z0-9]+/g, ' ').trim();
        if (sub.length >= 4 && !map.has(sub)) {
          map.set(sub, { canonical, boro });
        }
      }
    }
  }
  const shorthand = {
    ues: ['Upper East Side', 'mn'],
    uws: ['Upper West Side', 'mn'],
    les: ['Lower East Side', 'mn'],
    fidi: ['Financial District', 'mn'],
    hk: ["Hell's Kitchen / Midtown West", 'mn'],
    'hells kitchen': ["Hell's Kitchen / Midtown West", 'mn'],
    nolita: ['Little Italy / Nolita', 'mn'],
    stuytown: ['StuyTown / Peter Cooper', 'mn'],
    'peter cooper': ['StuyTown / Peter Cooper', 'mn'],
    harlem: ['Central Harlem', 'mn'],
    'bed stuy': ['Bed-Stuy', 'bk'],
    'bedford stuyvesant': ['Bed-Stuy', 'bk'],
    'park slope': ['Park Slope / Boerum Hill', 'bk'],
    'boerum hill': ['Park Slope / Boerum Hill', 'bk'],
    'cobble hill': ['Carroll Gardens / Cobble Hill', 'bk'],
    'carroll gardens': ['Carroll Gardens / Cobble Hill', 'bk'],
    'fort greene': ['Fort Greene / Clinton Hill', 'bk'],
    'clinton hill': ['Fort Greene / Clinton Hill', 'bk'],
    'prospect heights': ['Prospect Heights / Clinton Hill', 'bk'],
    lic: ['Long Island City', 'qn'],
    ridgewood: ['Ridgewood / Glendale', 'qn'],
    riverdale: ['Riverdale / Kingsbridge', 'bx'],
    mott_haven: ['Mott Haven / Melrose', 'bx'],
  };
  for (const [k, [canonical, boro]] of Object.entries(shorthand)) {
    map.set(k.replace(/_/g, ' '), { canonical, boro });
  }
  return map;
})();

const BORO_NAMES = {
  all: 'All NYC',
  mn: 'Manhattan',
  bk: 'Brooklyn',
  bx: 'Bronx',
  qn: 'Queens',
  si: 'Staten Island',
};

const SYSTEM_PROMPT = `You convert NYC apartment search queries into a single JSON object for RentStable.NYC (NYC Rent-Stabilized Building Index).
Output ONLY valid raw JSON (no markdown fences, no commentary) with this exact schema:
{
  "boro": "all"|"mn"|"bk"|"bx"|"qn"|"si"|null,
  "neighborhood": string|null,
  "landmark": "penn_station"|"port_authority"|"grand_central"|"times_square"|"union_square"|"w4th_st"|"wall_street"|"little_italy"|"central_park_south"|"columbia"|"williamsburg"|"downtown_bk"|"prospect_park"|"astoria"|"lic_court_sq"|"flushing"|"yankee_stadium"|"st_george_ferry"|null,
  "radius_mi": 0.25|0.5|1.0|null,
  "subway_lines": ["1"|"2"|"3"|"4"|"5"|"6"|"7"|"A"|"B"|"C"|"D"|"E"|"F"|"G"|"J"|"L"|"M"|"N"|"Q"|"R"|"S"|"W"|"Z"|"SIR"]|null,
  "grades": ["A","B","C","D","F"]|null,
  "rent_min": number|null,
  "rent_max": number|null,
  "flags": {
    "open_listings": boolean,
    "no_heat": boolean,
    "no_pests": boolean,
    "no_open_c": boolean,
    "s421a": boolean,
    "j51": boolean
  },
  "sort": "best"|"worst"|"units"|"open_c"|"rent_asc"|"rent_desc"|"dist"|null,
  "view": "list"|"map"|null,
  "text_query": string|null,
  "summary": string
}
Rules:
- "clean", "good", "well maintained", "safe" => grades:["A","B"] and/or flags.no_open_c:true. "grade A" / "A only" => grades:["A"]. "worst" / "grade F" / "slumlord" => grades:["F"], sort:"worst".
- "no rats", "no mice", "no roaches", "pest free", "no bedbugs" => flags.no_pests:true.
- "good heat", "no heat issues", "warm", "hot water" => flags.no_heat:true.
- "available", "open listings", "for rent", "vacant", "apartments open now" => flags.open_listings:true.
- "under $3500", "max 3.5k", "<=3500" => rent_min:null, rent_max:3500 (NEVER set rent_min on an upper-bound query!). "over 2000" => rent_min:2000, rent_max:null. "2k-4k" => rent_min:2000, rent_max:4000.
- If user mentions NYC subway lines (e.g. "near the L train" => ["L"], "off the N/W" => ["N","W"], "1/2/3" => ["1","2","3"], "A C E" => ["A","C","E"], "7 train" => ["7"], "G line" => ["G"], "Staten Island Railway" => ["SIR"]), set subway_lines to those canonical line codes; otherwise null. Never confuse "Grade A" or "A/C" (air conditioning) or "W/D" (washer/dryer) with subway lines.
- If user names a famous landmark (Penn Station, Port Authority, Union Square, W 4th / NYU / Wash Sq, Wall St, Little Italy, Grand Central, Times Sq, Central Park, Columbia, Williamsburg Bedford, Barclays / Downtown BK / DUMBO, Prospect Park, Astoria, LIC / Court Sq, Flushing, Yankee Stadium, St George Ferry), set landmark and radius_mi (default 0.5; "steps/quarter mile" => 0.25; "within a mile" => 1.0). Prefer landmark over neighborhood when "near <landmark>" is asked.
- CRITICAL: text_query MUST be null UNLESS the user typed a specific street address (e.g. "235 E 92", "Broadway"), 5-digit NYC ZIP code ("10003"), or 10-digit BBL. Never put adjectives, subway lines, or neighborhood/landmark names in text_query.`;

function jsonResponse(payload, status = 200) {
  return new Response(JSON.stringify(payload), {
    status,
    headers: {
      'Content-Type': 'application/json; charset=utf-8',
      'Cache-Control': 'no-store',
    },
  });
}

function normalizeLandmark(raw) {
  if (typeof raw !== 'string' || !raw.trim()) return null;
  const slug = raw.trim().toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^_|_$/g, '');
  if (LANDMARK_META[slug]) return slug;
  const hyphen = slug.replace(/_/g, '-');
  if (LANDMARK_ALIASES[hyphen]) return LANDMARK_ALIASES[hyphen];
  for (const [alias, target] of Object.entries(LANDMARK_ALIASES)) {
    if (hyphen.includes(alias)) return target;
  }
  return null;
}

function normalizeNeighborhood(raw) {
  if (typeof raw !== 'string' || !raw.trim()) return null;
  const norm = raw.trim().toLowerCase().replace(/[^a-z0-9]+/g, ' ').trim();
  if (!norm) return null;
  if (NEIGHBORHOOD_INDEX.has(norm)) return NEIGHBORHOOD_INDEX.get(norm);
  for (const [key, entry] of NEIGHBORHOOD_INDEX.entries()) {
    if (key.length >= 5 && (norm.includes(key) || key.includes(norm))) {
      return entry;
    }
  }
  return null;
}

function normalizeRadius(raw, hasLandmark) {
  if (typeof raw === 'number' && Number.isFinite(raw)) {
    if (raw <= 0.35) return 0.25;
    if (raw <= 0.75) return 0.5;
    return 1.0;
  }
  return hasLandmark ? 0.5 : null;
}

function normalizeRent(raw) {
  if (raw === null || raw === undefined || raw === '') return null;
  let n = typeof raw === 'number' ? raw : parseFloat(String(raw).replace(/[$,\s]/g, ''));
  if (!Number.isFinite(n) || n <= 0) return null;
  if (n < 25) n *= 1000; // e.g. 3.5 -> 3500
  n = Math.round(n);
  if (n < 500 || n > 25000) return null;
  return n;
}

function sanitizeTextQuery(raw) {
  if (typeof raw !== 'string') return null;
  const s = raw.trim();
  if (!s || s.length > 80) return null;
  // Allow 5-digit ZIP, 10-digit BBL, house+street, or explicit street/avenue tokens
  if (/^\d{5}$/.test(s) || /^\d{10}$/.test(s)) return s;
  if (/^\d+[-\s]?\d*\s+[a-z0-9]/i.test(s)) return s;
  if (/\b(st|street|ave|avenue|blvd|boulevard|rd|road|pl|place|pkwy|broadway|bowery|dr|drive|ct|court|ln|lane|ter|terrace|concourse)\b/i.test(s)) {
    const filler = /\b(clean|apartment|apartments|under|near|with|no|rats|mice|pests|heat|cheap|best|worst|open|available|rent|stabilized|train|trains|subway|line|lines)\b/i;
    if (!filler.test(s)) return s;
  }
  return null;
}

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
  return SUBWAY_LINE_ORDER.has(tok) ? tok : null;
}

function normalizeSubwayLines(raw) {
  if (!raw) return null;
  const items = Array.isArray(raw)
    ? raw
    : typeof raw === 'string'
      ? raw.split(/[\s/,&-]+/)
      : [];
  const found = new Set();
  for (const item of items) {
    const canon = normalizeSubwayToken(item);
    if (canon) found.add(canon);
  }
  if (found.size === 0) return null;
  return Array.from(found).sort((a, b) => SUBWAY_LINE_ORDER.get(a) - SUBWAY_LINE_ORDER.get(b));
}

function extractSubwayLines(q) {
  const found = new Set();
  const addTokens = (str) => {
    for (const part of str.split(/[\s/,&-]+/)) {
      if (!part || /^(?:OR|AND|THE)$/i.test(part)) continue;
      const c = normalizeSubwayToken(part);
      if (c) found.add(c);
    }
  };

  if (/\bstaten\s+island\s+rail(?:way|road)\b|\bsir\b/i.test(q)) {
    found.add('SIR');
  }

  // 1. Canonical multi-line MTA trunk groups (space-separated, e.g. "A C E", "B D F M", "N Q R W", "1 2 3", "4 5 6", "J Z")
  const trunkRe = /\b(1\s+2\s+3|4\s+5\s+6|A\s+C\s+E|B\s+D\s+F\s+M|N\s+Q\s+R\s+W|N\s+Q\s+R|J\s+Z|N\s+W|F\s+G)\b/gi;
  for (const m of q.matchAll(trunkRe)) {
    addTokens(m[1]);
  }

  // 2. Slash-separated line groups: "N/W", "1/2/3", "A/C/E", "B/D/F/M", "4/5/6", "J/Z"
  //    Guard against "W/D" (washer/dryer), bare "A/C" (air conditioning), and "Grade A/B".
  const slashRe = /(?<!grades?\s)\b([1-7ABCDEFGJLMNQRSWZ](?:\s*\/\s*[1-7ABCDEFGJLMNQRSWZ])+)\b/gi;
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

  // 3. Explicit "<line(s)> train / line / subway": e.g. "L train", "7 train", "G line", "F or G train", "A, C, E subway"
  const suffixRe = /\b((?:[1-7ABCDEFGJLMNQRSWZ]|SIR)(?:\s*(?:[\/,&]|\bor\b|\band\b)\s*(?:[1-7ABCDEFGJLMNQRSWZ]|SIR))*)\s+(?:trains?|lines?|subways?)\b/gi;
  for (const m of q.matchAll(suffixRe)) {
    addTokens(m[1]);
  }

  // 4. Transit preposition phrases: "near the L", "off the N/W", "by the 6", "on the G", "along the F"
  //    Exclude street/landmark suffixes like "near the W 4th St" or "on the East Side".
  const prepRe = /\b(?:near|off|on|by|along|close\s+to|steps\s+from|walk\s+to)\s+the\s+((?:[1-7ABCDEFGJLMNQRSWZ]|SIR)(?:\s*(?:[\/,&]|\bor\b|\band\b)\s*(?:[1-7ABCDEFGJLMNQRSWZ]|SIR))*)\b(?!\s*(?:st|street|ave|avenue|blvd|rd|pl|dr|pk|park|sq|square|side|river|village|bronx|rockaways|\d+(?:st|nd|rd|th)))\b/gi;
  for (const m of q.matchAll(prepRe)) {
    addTokens(m[1]);
  }

  if (found.size === 0) return null;
  return Array.from(found).sort((a, b) => SUBWAY_LINE_ORDER.get(a) - SUBWAY_LINE_ORDER.get(b));
}

// Deterministic lexical extraction merged as a safety floor so obvious signals never drop.
function extractDeterministicSignals(q) {
  const lower = q.toLowerCase();
  const out = {
    boro: null,
    landmark: null,
    neighborhood: null,
    radius_mi: null,
    subway_lines: extractSubwayLines(q),
    grades: null,
    rent_min: null,
    rent_max: null,
    upper_bound_only: false,
    flags: {},
    sort: null,
    view: null,
  };

  if (/\bmanhattan\b/.test(lower)) out.boro = 'mn';
  else if (/\bbrooklyn\b/.test(lower)) out.boro = 'bk';
  else if (/\bbronx\b/.test(lower)) out.boro = 'bx';
  else if (/\bqueens\b/.test(lower)) out.boro = 'qn';
  else if (/\bstaten\s+island\b/.test(lower)) out.boro = 'si';

  const lmChecks = [
    [/\bpenn\s*station|\bmoynihan\b/, 'penn_station'],
    [/\bport\s*authority\b/, 'port_authority'],
    [/\bgrand\s*central\b/, 'grand_central'],
    [/\btimes\s*sq(uare)?\b/, 'times_square'],
    [/\bunion\s*sq(uare)?\b/, 'union_square'],
    [/\bw(est)?\s*4(th)?\s*st|\bwashington\s*sq(uare)?|\bnyu\b/, 'w4th_st'],
    [/\bwall\s*st(reet)?\b/, 'wall_street'],
    [/\blittle\s*italy\b/, 'little_italy'],
    [/\bcentral\s*park(\s*south)?\b/, 'central_park_south'],
    [/\bcolumbia(\s*univ(ersity)?)?\b/, 'columbia'],
    [/\bbedford\s*ave|\bwilliamsburg\b/, 'williamsburg'],
    [/\bbarclays|\bdowntown\s*bk|\bdowntown\s*brooklyn|\bdumbo\b/, 'downtown_bk'],
    [/\bprospect\s*park\b/, 'prospect_park'],
    [/\blic\b|\bcourt\s*sq(uare)?\b/, 'lic_court_sq'],
    [/\byankee\s*stadium\b/, 'yankee_stadium'],
    [/\bst\.?\s*george(\s*ferry)?\b/, 'st_george_ferry'],
  ];
  for (const [re, id] of lmChecks) {
    if (re.test(lower)) {
      // If user said "near williamsburg" -> landmark; plain "in williamsburg" works great either way
      out.landmark = id;
      break;
    }
  }

  if (!out.landmark) {
    const normQ = ` ${lower.replace(/[^a-z0-9]+/g, ' ').trim()} `;
    let bestKeyLen = 0;
    for (const [key, entry] of NEIGHBORHOOD_INDEX.entries()) {
      if (key.length >= 4 && key.length > bestKeyLen && normQ.includes(` ${key} `)) {
        out.neighborhood = entry.canonical;
        if (!out.boro) out.boro = entry.boro;
        bestKeyLen = key.length;
      }
    }
  }

  if (/\b0\.25\s*mi|\bquarter\s*mile|\b5\s*min(ute)?\s*walk|\bsteps\s*from\b/.test(lower)) {
    out.radius_mi = 0.25;
  } else if (/\b1(\.0)?\s*mi(le)?|\bwithin\s*a\s*mile|\b20\s*min(ute)?\s*walk\b/.test(lower)) {
    out.radius_mi = 1.0;
  } else if (/\b0\.5\s*mi|\bhalf\s*mile|\b10\s*min(ute)?\s*walk\b/.test(lower)) {
    out.radius_mi = 0.5;
  }

  const rangeMatch = lower.match(/\$?\s*(\d+(?:\.\d+)?)\s*(k)?\s*(?:to|-|–|and)\s*\$?\s*(\d+(?:\.\d+)?)\s*(k)?/);
  if (rangeMatch) {
    const a = parseFloat(rangeMatch[1]) * (rangeMatch[2] ? 1000 : 1);
    const b = parseFloat(rangeMatch[3]) * (rangeMatch[4] ? 1000 : 1);
    out.rent_min = normalizeRent(a);
    out.rent_max = normalizeRent(b);
  } else {
    const maxMatch = lower.match(/(?:under|below|max|up\s*to|less\s*than|<=?)\s*\$?\s*(\d+(?:,\d{3})*(?:\.\d+)?)\s*(k)?/);
    if (maxMatch) {
      const v = parseFloat(maxMatch[1].replace(/,/g, '')) * (maxMatch[2] ? 1000 : 1);
      out.rent_max = normalizeRent(v);
    }
    const minMatch = lower.match(/(?:over|above|min|at\s*least|>=?)\s*\$?\s*(\d+(?:,\d{3})*(?:\.\d+)?)\s*(k)?/);
    if (minMatch) {
      const v = parseFloat(minMatch[1].replace(/,/g, '')) * (minMatch[2] ? 1000 : 1);
      out.rent_min = normalizeRent(v);
    }
    if (maxMatch && !minMatch && !/\b(?:between|from|over|above|min|minimum|at\s*least)\b/.test(lower)) {
      out.upper_bound_only = true;
    }
  }

  if (/\b(no\s+(rats?|mice|roaches?|rodents?|pests?|vermin|bed\s*bugs?)|pest[-\s]*free|rat[-\s]*free|bedbug[-\s]*free)\b/.test(lower)) {
    out.flags.no_pests = true;
  }
  if (/\b(no\s+heat(\s+issues?|\s+problems?|\s+complaints?)?|good\s+heat|reliable\s+heat|working\s+heat)\b/.test(lower)) {
    out.flags.no_heat = true;
  }
  if (/\b(no\s+(open\s+)?class\s*c|zero\s+(open\s+)?class\s*c|no\s+hazards?)\b/.test(lower)) {
    out.flags.no_open_c = true;
  }
  if (/\b(open\s+listings?|available\s+now|has\s+listings?|vacant|apartments?\s+available|for\s+rent\s+now)\b/.test(lower)) {
    out.flags.open_listings = true;
  }
  if (/\b421[-\s]?a\b/.test(lower)) out.flags.s421a = true;
  if (/\bj[-\s]?51\b/.test(lower)) out.flags.j51 = true;

  if (/\bgrade\s*a\b|\ba[-\s]*rated\b/.test(lower)) out.grades = ['A'];
  else if (/\bgrade\s*f\b|\bworst\b|\bslumlord/.test(lower)) {
    out.grades = ['F'];
    out.sort = 'worst';
  } else if (/\b(clean|spotless|top[-\s]*rated|best|well[-\s]*maintained)\b/.test(lower)) {
    out.grades = ['A', 'B'];
  }

  if (/\b(cheapest|lowest\s+rent)\b/.test(lower)) out.sort = 'rent_asc';
  if (/\b(map\s*view|on\s+the\s+map|show\s+map)\b/.test(lower)) out.view = 'map';

  return out;
}

function extractJsonObject(raw) {
  if (raw && typeof raw === 'object' && !Array.isArray(raw)) {
    return raw;
  }
  if (typeof raw !== 'string') return null;
  const cleaned = raw.replace(/```(?:json)?/gi, '').replace(/```/g, '').trim();
  const start = cleaned.indexOf('{');
  const end = cleaned.lastIndexOf('}');
  if (start === -1 || end === -1 || end <= start) return null;
  try {
    const parsed = JSON.parse(cleaned.slice(start, end + 1));
    return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? parsed : null;
  } catch {
    return null;
  }
}

function buildSummary(filters) {
  const parts = [];
  if (filters.boro && BORO_NAMES[filters.boro]) {
    parts.push(BORO_NAMES[filters.boro]);
  }
  if (filters.landmark && LANDMARK_META[filters.landmark]) {
    const r = filters.radius_mi || 0.5;
    parts.push(`Near ${LANDMARK_META[filters.landmark].label} (${r} mi)`);
  } else if (filters.neighborhood) {
    parts.push(filters.neighborhood);
  }
  if (Array.isArray(filters.subway_lines) && filters.subway_lines.length > 0) {
    parts.push(`Subway: ${filters.subway_lines.join(', ')}`);
  }
  if (filters.rent_min && filters.rent_max) {
    parts.push(`$${filters.rent_min.toLocaleString()}–$${filters.rent_max.toLocaleString()}/mo`);
  } else if (filters.rent_max) {
    parts.push(`≤ $${filters.rent_max.toLocaleString()}/mo`);
  } else if (filters.rent_min) {
    parts.push(`≥ $${filters.rent_min.toLocaleString()}/mo`);
  }
  if (Array.isArray(filters.grades) && filters.grades.length > 0) {
    parts.push(`Grade ${filters.grades.join('/')}`);
  }
  const f = filters.flags || {};
  if (f.open_listings) parts.push('Open Listings');
  if (f.no_heat) parts.push('No Heat Issues');
  if (f.no_pests) parts.push('No Pests');
  if (f.no_open_c) parts.push('Zero Class C');
  if (f.s421a) parts.push('421-a');
  if (f.j51) parts.push('J-51');
  if (filters.text_query) parts.push(`"${filters.text_query}"`);
  if (filters.view === 'map') parts.push('Map View');
  return parts.length > 0 ? parts.join(' · ') : 'All Rent-Stabilized Buildings';
}

function sanitizeAndMerge(llmObj, det, currentBoro, rawQuery = '') {
  const src = llmObj && typeof llmObj === 'object' ? llmObj : {};

  let landmark = normalizeLandmark(src.landmark) || det.landmark || null;
  let nbhdEntry = normalizeNeighborhood(src.neighborhood || det.neighborhood);
  // If landmark is set, only keep neighborhood if user didn't ask for proximity around that landmark
  let neighborhood = landmark ? null : (nbhdEntry ? nbhdEntry.canonical : null);

  let subway_lines = normalizeSubwayLines([
    ...(normalizeSubwayLines(src.subway_lines) || []),
    ...(det.subway_lines || []),
  ]);

  let boro = typeof src.boro === 'string' && VALID_BOROS.has(src.boro.toLowerCase())
    ? src.boro.toLowerCase()
    : det.boro;
  if (landmark && LANDMARK_META[landmark]) {
    boro = LANDMARK_META[landmark].boro;
  } else if (nbhdEntry) {
    boro = nbhdEntry.boro;
  } else if (!boro && subway_lines && subway_lines.length === 1 && subway_lines[0] === 'SIR') {
    boro = 'si';
  } else if (!boro && subway_lines && subway_lines.length === 1 && subway_lines[0] === 'G' && currentBoro === 'mn') {
    boro = 'all';
  } else if (!boro && currentBoro && VALID_BOROS.has(currentBoro)) {
    boro = currentBoro;
  }

  const radius_mi = landmark
    ? normalizeRadius(src.radius_mi ?? det.radius_mi, true)
    : null;

  let grades = null;
  if (Array.isArray(src.grades)) {
    const g = src.grades
      .map((x) => String(x).trim().toUpperCase())
      .filter((x) => VALID_GRADES.has(x));
    if (g.length > 0 && g.length < 5) {
      grades = Array.from(new Set(g));
    }
  }
  if (!grades && det.grades) grades = det.grades;

  let rent_min = normalizeRent(src.rent_min) ?? det.rent_min ?? null;
  let rent_max = normalizeRent(src.rent_max) ?? det.rent_max ?? null;
  const hasUpperBoundCue = /\b(?:under|below|max|maximum|at\s*most|less\s*than|up\s*to)\b|<=\s*\$?\s*\d/i.test(rawQuery);
  const hasLowerOrRangeCue = /\b(?:between|from|over|above|min|minimum|at\s*least)\b|>=\s*\$?\s*\d|\$?\s*\d+(?:\.\d+)?\s*k?\s*(?:to|-|–)\s*\$?\s*\d/i.test(rawQuery);
  if (
    rent_max !== null &&
    (det.upper_bound_only || (hasUpperBoundCue && !hasLowerOrRangeCue))
  ) {
    // Guard against Llama 3.2 echoing rent_min === rent_max (or hallucinating rent_min) on "under $X" queries
    rent_min = null;
  } else if (rent_min !== null && rent_max !== null && rent_min > rent_max) {
    const tmp = rent_min;
    rent_min = rent_max;
    rent_max = tmp;
  }

  const rawFlags = src.flags && typeof src.flags === 'object' ? src.flags : {};
  const flags = {};
  for (const key of ['open_listings', 'no_heat', 'no_pests', 'no_open_c', 's421a', 'j51']) {
    if (rawFlags[key] === true || det.flags[key] === true) {
      flags[key] = true;
    }
  }

  let sort = typeof src.sort === 'string' && VALID_SORTS.has(src.sort.toLowerCase())
    ? src.sort.toLowerCase()
    : det.sort;
  if (!sort && landmark) sort = 'dist';

  const view = typeof src.view === 'string' && VALID_VIEWS.has(src.view.toLowerCase())
    ? src.view.toLowerCase()
    : det.view;

  const text_query = sanitizeTextQuery(src.text_query);

  const filters = {
    boro: boro || null,
    neighborhood,
    landmark,
    radius_mi,
    subway_lines: subway_lines || null,
    grades,
    rent_min,
    rent_max,
    flags,
    sort: sort || null,
    view: view || null,
    text_query,
  };

  const summary = buildSummary(filters);
  filters.summary = summary;
  return { filters, summary };
}

export async function onRequestOptions() {
  return new Response(null, {
    status: 204,
    headers: {
      Allow: 'POST, OPTIONS',
      'Cache-Control': 'no-store',
    },
  });
}

export async function onRequestPost(context) {
  const { request, env } = context;

  let body;
  try {
    body = await request.json();
  } catch {
    return jsonResponse({ ok: false, error: 'Invalid JSON request body' }, 400);
  }

  const rawQ = typeof body?.q === 'string' ? body.q.trim() : '';
  if (!rawQ) {
    return jsonResponse({ ok: false, error: 'Query "q" must be a non-empty string' }, 400);
  }
  const q = rawQ.slice(0, 200);
  const currentBoro = typeof body?.currentBoro === 'string'
    ? body.currentBoro.trim().toLowerCase()
    : null;

  const det = extractDeterministicSignals(q);
  let llmParsed = null;
  let usedAi = false;

  if (env && env.AI && typeof env.AI.run === 'function') {
    try {
      const aiRes = await env.AI.run(MODEL_ID, {
        messages: [
          { role: 'system', content: SYSTEM_PROMPT },
          {
            role: 'user',
            content: currentBoro
              ? `Current borough tab: ${currentBoro}\nUser query: ${q}`
              : `User query: ${q}`,
          },
        ],
        temperature: 0.0,
        max_tokens: 280,
      });
      const candidate = aiRes && typeof aiRes === 'object' && 'response' in aiRes
        ? aiRes.response
        : aiRes;
      llmParsed = extractJsonObject(candidate);
      usedAi = Boolean(llmParsed);
    } catch {
      // Graceful degradation to deterministic extraction if AI binding times out or hits quota
      llmParsed = null;
    }
  }

  const { filters, summary } = sanitizeAndMerge(llmParsed, det, currentBoro, q);
  return jsonResponse({
    ok: true,
    model: MODEL_ID,
    ai_used: usedAi,
    filters,
    summary,
  });
}
