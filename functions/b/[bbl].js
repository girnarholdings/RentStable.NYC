/**
 * Cloudflare Pages Function: GET /b/:bbl
 * Serves index.html rewritten via HTMLRewriter with dynamic Open Graph / Twitter Card
 * metadata, <base href="/">, and <meta name="rs-initial-bbl" content="..."> (zero inline JS,
 * keeping strict CSP 100% intact) so any NYC rent-stabilized building has a shareable report card URL.
 */

const BORO_NAMES = {
  mn: 'Manhattan',
  bk: 'Brooklyn',
  bx: 'Bronx',
  qn: 'Queens',
  si: 'Staten Island',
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

function formatUsd(n) {
  return `$${Math.round(Number(n) || 0).toLocaleString('en-US')}`;
}

function formatRentRange(re) {
  if (!re || (!re.min && !re.max)) return '';
  const lo = re.min || re.max;
  const hi = re.max || re.min;
  if (lo === hi) return `${formatUsd(lo)}/mo`;
  return `${formatUsd(lo)}–${formatUsd(hi)}/mo`;
}

function buildReportMeta(bbl, lot, bldg) {
  const boroName = BORO_NAMES[lot.boro] || 'NYC';
  const locShort = lot.neighborhood || boroName;
  const scoreStr = Number(bldg.score || 0).toFixed(1);
  const title = `${bldg.addr}, ${locShort} — Grade ${bldg.grade} (${scoreStr}/100) · RentStable.NYC`;

  const bd = bldg.breakdown || {};
  const heat = Number(bd.heat_score ?? 10).toFixed(1);
  const pest = Number(bd.pest_score ?? 10).toFixed(1);
  const safety = Number(bd.hazard_score ?? 10).toFixed(1);

  const descParts = [
    'Rent-Stabilized',
    `Heat ${heat}/10`,
    `Pests ${pest}/10`,
    `Safety ${safety}/10`,
  ];

  const openCount = Array.isArray(bldg.open_listings) ? bldg.open_listings.length : 0;
  if (openCount > 0) {
    descParts.push(`${openCount} Open Unit${openCount === 1 ? '' : 's'}`);
  }

  const rentStr = formatRentRange(bldg.rent_estimate);
  if (rentStr) {
    descParts.push(rentStr);
  }

  const cs = lot.closest_subway;
  if (cs && cs.station) {
    const linesStr = Array.isArray(cs.lines) && cs.lines.length > 0
      ? `${cs.lines.slice(0, 4).join('/')} · `
      : '';
    descParts.push(`Closest: ${cs.station} (${linesStr}${cs.walk_min || 1}m walk)`);
  }

  const description = descParts.join(' · ');
  const canonicalUrl = `https://rentstable.nyc/b/${bbl}`;
  const ogImageUrl = `https://rentstable.nyc/api/og/${bbl}`;
  const imageAlt = `${title} — ${description}`;

  return { title, description, canonicalUrl, ogImageUrl, imageAlt };
}

export async function onRequestGet(context) {
  const { request, env, params } = context;
  const rawBbl = String(params?.bbl || '').trim().replace(/\.html$/i, '');

  if (!/^[1-5]\d{9}$/.test(rawBbl)) {
    return Response.redirect(new URL('/', request.url).toString(), 302);
  }

  const origin = new URL(request.url).origin;
  const hex = detailBucketHex(rawBbl);

  const [indexRes, bucketRes] = await Promise.all([
    env.ASSETS.fetch(new URL('/index.html', origin)),
    env.ASSETS.fetch(new URL(`/data/details/${hex}.json`, origin)),
  ]);

  if (!indexRes.ok) {
    return indexRes;
  }

  let lot = null;
  let bldg = null;
  if (bucketRes && bucketRes.ok) {
    try {
      const bucket = await bucketRes.json();
      lot = bucket && bucket[rawBbl];
      bldg = lot && Array.isArray(lot.buildings) && lot.buildings.length > 0 ? lot.buildings[0] : null;
    } catch {
      lot = null;
      bldg = null;
    }
  }

  let rewriter = new HTMLRewriter().on('head', {
    element(el) {
      el.prepend('<base href="/">', { html: true });
      el.append(`<meta name="rs-initial-bbl" content="${rawBbl}">`, { html: true });
    },
  });

  if (lot && bldg) {
    const meta = buildReportMeta(rawBbl, lot, bldg);
    rewriter = rewriter
      .on('title', {
        element(el) {
          el.setInnerContent(meta.title);
        },
      })
      .on('link[rel="canonical"]', {
        element(el) {
          el.setAttribute('href', meta.canonicalUrl);
        },
      })
      .on('meta[name="description"]', {
        element(el) {
          el.setAttribute('content', meta.description);
        },
      })
      .on('meta[property="og:url"]', {
        element(el) {
          el.setAttribute('content', meta.canonicalUrl);
        },
      })
      .on('meta[property="og:title"]', {
        element(el) {
          el.setAttribute('content', meta.title);
        },
      })
      .on('meta[property="og:description"]', {
        element(el) {
          el.setAttribute('content', meta.description);
        },
      })
      .on('meta[property="og:image"]', {
        element(el) {
          el.setAttribute('content', meta.ogImageUrl);
        },
      })
      .on('meta[property="og:image:alt"]', {
        element(el) {
          el.setAttribute('content', meta.imageAlt);
        },
      })
      .on('meta[name="twitter:title"]', {
        element(el) {
          el.setAttribute('content', meta.title);
        },
      })
      .on('meta[name="twitter:description"]', {
        element(el) {
          el.setAttribute('content', meta.description);
        },
      })
      .on('meta[name="twitter:image"]', {
        element(el) {
          el.setAttribute('content', meta.ogImageUrl);
        },
      })
      .on('meta[name="twitter:image:alt"]', {
        element(el) {
          el.setAttribute('content', meta.imageAlt);
        },
      });
  }

  const transformed = rewriter.transform(indexRes);
  const headers = new Headers(transformed.headers);
  headers.set('Content-Type', 'text/html; charset=utf-8');
  headers.set('Cache-Control', 'public, max-age=300, must-revalidate');

  return new Response(transformed.body, {
    status: 200,
    headers,
  });
}
