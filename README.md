# RentStable.NYC

**The NYC Rent-Stabilized Building Livability Index — 51,578 buildings across all 5 boroughs graded `A`–`F` (`0`–`100`) on real livability, with natural-language AI search, `0–10` pillar health scores, 100% rent range estimates, 60fps interactive apartment map, neighborhood grouping, famous NYC landmark walking filters, and live apartment availability.**

[![RentStable.NYC](https://img.shields.io/badge/Live-rentstable.nyc-0f766e?style=flat-square&logo=cloudflare)](https://rentstable.nyc)
[![GitHub Pages](https://img.shields.io/badge/Mirror-girnarholdings.github.io%2FRentStable.NYC-1e293b?style=flat-square&logo=github)](https://girnarholdings.github.io/RentStable.NYC/)
[![CI](https://img.shields.io/github/actions/workflow/status/girnarholdings/RentStable.NYC/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/girnarholdings/RentStable.NYC/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-100%25%20Edition%202024-b45309?style=flat-square&logo=rust)](Cargo.toml)
[![Workers AI](https://img.shields.io/badge/Edge%20AI-Llama%203.2%203B-f97316?style=flat-square&logo=cloudflare)](functions/api/ai-search.js)
[![SQLite](https://img.shields.io/badge/Store-SQLite%20WAL-1d4ed8?style=flat-square&logo=sqlite)](SCHEMA.md)
[![License: MIT](https://img.shields.io/badge/License-MIT-334155?style=flat-square)](LICENSE)

[![RentStable.NYC — 51,578 NYC Rent-Stabilized Buildings Graded A–F](web/og-card.svg)](https://rentstable.nyc)

- **Primary Production Site (Cloudflare Pages + Workers AI):** **[https://rentstable.nyc](https://rentstable.nyc/)** *(edge alias: [https://nyc-rs-index.pages.dev](https://nyc-rs-index.pages.dev/))*
- **GitHub Pages Live Mirror:** **[https://girnarholdings.github.io/RentStable.NYC/](https://girnarholdings.github.io/RentStable.NYC/)**

RentStable.NYC ingests the official NYS Homes & Community Renewal (DHCR) Rent-Stabilized Building Lists directly from PDF in pure Rust ([`firecrawl/pdf-inspector`](https://github.com/firecrawl/pdf-inspector)), cross-links **8.1M+ official NYC HPD violations, 311 housing complaints, bedbug filings, PLUTO coordinates, Zillow ZORI rent benchmarks, and live Tier 1 rent-stabilized apartment listings** into a normalized SQLite WAL database, and exports ultra-compact Brotli shards powering a crisp civic-broadsheet web ledger with zero frontend framework bloat.

---

## 5-Borough Real Data Coverage (2025 DHCR + HPD)

| Borough | Tax Lots (`BBL`) | Buildings | Neighborhoods | Est. Units | Reported Apts | HPD Violations | HPD Complaints | Bedbug Filings | Median Score | Grade Spread (`A` / `B` / `C` / `D` / `F`) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| **Manhattan** | 13,793 | 14,556 | 30 | 564,263 | 126,620 | 872,144 | 937,124 | 95,025 | **75.1** | `4,983` / `2,313` / `2,046` / `2,031` / `3,183` |
| **Brooklyn** | 17,273 | 17,941 | 27 | 405,946 | 147,159 | 1,276,834 | 1,031,795 | 97,948 | **67.4** | `5,281` / `2,335` / `2,524` / `2,685` / `5,116` |
| **Bronx** | 7,759 | 8,213 | 13 | 311,898 | 152,761 | 1,436,690 | 1,413,151 | 49,741 | **46.3** | `1,170` / `852` / `1,028` / `1,423` / `3,740` |
| **Queens** | 8,950 | 10,421 | 21 | 279,955 | 63,972 | 411,437 | 389,122 | 58,418 | **84.5** | `4,730` / `1,530` / `1,457` / `1,218` / `1,486` |
| **Staten Island** | 246 | 447 | 8 | 10,147 | 3,220 | 19,757 | 19,738 | 3,057 | **81.1** | `192` / `55` / `62` / `61` / `77` |
| **All NYC** | **48,021** | **51,578** | **98** | **1,572,209** | **493,732** | **4,016,862** | **3,790,930** | **304,189** | **70.3** | **`16,356` / `7,085` / `7,117` / `7,418` / `13,602`** |

*Includes **1,259 multi-building tax lots** (garden complexes, multi-address corner structures, and campus developments) modeled cleanly through a three-tier `Parent BBL -> Sub-Parent Building -> Child Apartment` hierarchy.*

---

## Key Capabilities (v0.8)

### 1. Natural-Language Edge AI Search (`POST /api/ai-search`)
- **Free Cloudflare Workers AI (`@cf/meta/llama-3.2-3b-instruct`)**: [`functions/api/ai-search.js`](functions/api/ai-search.js) parses natural-language renter queries (e.g. `"clean apartment near union square under 3500 no rats map"`) into validated structured filters (borough, canonical neighborhood or landmark + walking radius, rent range, grades, hazard/pest/heat flags, sort, and List/Map view) while keeping `<1 ms` instant local keystroke search for streets, ZIPs, and 10-digit BBLs.
- **Zero-Lock-In Client Fallback**: Includes a deterministic client-side parser so natural-language queries continue working seamlessly on static-only mirrors (GitHub Pages) and offline `nyc-rs-index serve`.

### 2. Interactive 60fps Apartment Map & Est. Rent Range Filter (`web/map.js`)
- **Locally Vendored Leaflet 1.9.4 + Zero-Drift `<canvas>` & Card Engine (`List | Map` toggle, `?view=map`)**: Inertial drag-pan, smooth trackpad/wheel zoom, iPhone 2-finger pinch-zoom, geodesic `L.circle` landmark walking-radius overlay, deterministic superblock lot dispersion, and automatic viewport fit over **Esri World Street Map** (`server.arcgisonline.com`, zero API key, strict `'self'` CSP).
- **Anti-Crowding Price + Beds Cards (`row[20] = beds_mask`, 0 overlaps)**:
  - **Green cards** (`#15803d`, prioritized first) highlight buildings with **active open listings**; **grey/slate cards** show estimated rent for surrounding rent-stabilized buildings alongside a synchronized `<canvas>` density layer.
  - **Progressive Zoom Detail** with strict 2D bounding-box + UI-chrome collision culling: compact rent (`$3.7k`) at `z < 14`, rent + bedroom mix (`$5.3k · Stu–1BR` / `$4.7k · 1–2BR`) at `z = 14–15`, and exact rent + beds + livability grade (`$4,731 · 1–2BR · A`) + address tooltip at `z >= 16`. Clicking any card opens the Building Inspector Drawer without drag misfires.
- **Single-Line Filter Rail & Dual-Range Est. Rent Slider (`0.7 ms` filter)**: `$1,000`–`$8,000+` (`$100` steps) filtering overlap against `rent_min`/`rent_max` instantaneously across both List and Map views.

### 3. Live Open Listings Matcher, RentCast Inverted Join & 100% Rent Estimates (`sync-listings`)
- **Inverted-Join `O(1)` Rust Matcher (`200 ms` build)**: Indexes `79,241` canonicalized address keys across `48,021` tax lots — handling `"X TO Y"` ranges, Queens hyphenated + compact house numbers, corner `secondary_address` lots, street ordinals, and NYC avenue aliases, with **NYC Planning GeoSearch v2** fallback cached permanently in SQLite `geocode_cache`.
- **6 Sanctioned Free Tier 1 Connectors**: Official NYC Open Data Housing Connect lotteries (`vy5i-a666` ⋈ `nibs-na6y`) plus direct public availability feeds from Beam Living (`stuytown`), Related Rentals (`related`), Stonehenge NYC (`stonehenge`), Rockrose (`rockrose`), and Brodsky Organization (`brodsky`) — matching **322 active open listings across 104 rent-stabilized buildings** (`277` Manhattan / `96` bldgs, `45` Queens / `8` bldgs).
- **5-Borough `RentCastSource` Inverted-Join Connector (`api.rentcast.io/v1/listings/rental/long-term`)**: Optional API-key connector auto-loaded from `RENTCAST_API_KEY`, `~/.config/girnar/RentCast_API` (`chmod 600`), or `~/.config/girnar/rentcast.env`. Paginates round-robin across all 5 NYC boroughs (`New York`, `Brooklyn`, `Bronx`, `Queens`, `Staten Island`, `limit=500`, `RENTCAST_MAX_CALLS=45` default quota cap) and joins active broker/MLS rentals straight against `RsAddressIndex`.
  - *Strict anti-bot policy*: StreetEasy (`streeteasy.com/for-rent/nyc`, `api-v6.streeteasy.com`, and `streeteasy.com/blog/data-dashboard/`) returns HTTP `403` PerimeterX (`X-Px-Blocked: 1`) to unauthenticated requests and is intentionally never scraped or bypassed (see [`docs/OPEN_LISTINGS_AUDIT.md`](docs/OPEN_LISTINGS_AUDIT.md)).
- **3-Tier Transparent Rent Range (`100.0%` building coverage)**:
  1. **`LIVE`** — exact min–max monthly rent from active `open_listings` in that building;
  2. **`LAST`** — preserved historical rent from the most recently deactivated listing in that building;
  3. **`ZIP`** — official Zillow Research Observed Rent Index (**ZORI**) NYC ZIP benchmark (`435` NY ZIPs).

### 4. Neighborhood Grouping, Landmark Proximity & Zero-404 External Deep-Links
- **98 NYC Neighborhoods (`100%` coverage)** & **PLUTO Coordinates (`99.88%` coverage)**: Filter or group buildings dynamically by neighborhood (`Little Italy / Nolita`, `West Village`, `East Village`, `Chelsea`, `Hell's Kitchen`, `Union Square / Gramercy`, `Financial District`, `Upper West Side`, `Williamsburg`, `Astoria`, `LIC`, etc.).
- **18 Famous NYC Landmarks (`<2 ms` walking-radius filter)**: One-click `0.25 mi` / `0.5 mi` / `1.0 mi` proximity filter and walking-time readout (`0.2 mi · 4m walk`) around **Penn Station**, **Port Authority**, **Union Square**, **W 4th St**, **Wall Street**, **Little Italy**, **Grand Central**, **Times Square**, **Central Park South**, **Columbia Univ.**, **Williamsburg**, **Downtown BK / Barclays**, **Prospect Park**, **Astoria**, **LIC / Court Sq**, **Flushing**, **Yankee Stadium**, and **St. George Ferry**.
- **Verified Zero-404 Portal Deep-Links (`StreetEasy ↗`, `Zillow ↗`, `RentHop ↗`, `HPD Online ↗`)**: Expanded-address + ordinal canonical building redirects resolve proprietary marketing/neighborhood slugs across all 5 boroughs with graceful search fallback on walkups, paired with verified direct unit links across all Tier 1 feeds.

---

## How the `0`–`100` Livability Score & `0`–`10` Pillar Health Meters Work

Every building starts at **`100.0`** and is evaluated across four saturating (`1 - e^(-x)`), **per-unit normalized** pillars in [`src/scoring.rs`](src/scoring.rs). In the Inspector Drawer, each pillar is displayed on an intuitive **`0.0`–`10.0` Health Scale** (`10.0 / 10` = spotless, `0.0 / 10` = severe misery) whose weighted sum equals the `0`–`100` composite score (`3.0×Heat + 3.0×Pests + 2.5×Safety + 1.5×Repair Speed`):

| Health Meter (`0–10`) | Composite Weight | Signals Measured |
|---|---:|---|
| **1. Heat & Hot Water** | `30%` (`30 pts`) | Emergency `HEAT/HOT WATER` complaints + Class C heat/boiler violations, amplified up to `1.60×` when outages recur across multiple distinct winter months. |
| **2. Pests & Sanitation** | `30%` (`30 pts`) | Rodent/roach/vermin & mold complaints, Class C pest/mold/lead-paint violations, and infested dwelling units reported in annual HPD bedbug filings. |
| **3. Building Safety** | `25%` (`25 pts`) | Unresolved open HPD violations weighted by statutory severity: immediately hazardous **Class C** (`3.0×` + `0.8×` rent-impairing), hazardous **Class B** (`0.8×`), and **Class A** (`0.2×`). |
| **4. Repair Speed** | `15%` (`15 pts`) | Unresolved violation ratio, prolonged open hazard duration, and repeat complaints within the same category. |

- **Recency Decay**: Events within the last `24 months` carry `1.00×` weight; `24–60 months` decay to `0.45×`; `> 60 months` decay to `0.15×`. **Still-open violations always carry `1.00×` weight** regardless of age.
- **Per-Unit Normalization**: Raw hazard loads are divided by `effective_units` (HPD registered Class A+B units → bedbug filing dwelling count → PLUTO residential lot share → observed apartment count, floored at `6` when unknown).
- **Grade Bands**: **`A`** (`88.0–100`), **`B`** (`75.0–87.9`), **`C`** (`60.0–74.9`), **`D`** (`42.0–59.9`), **`F`** (`< 42.0`).

---

## Architecture & Performance

```mermaid
flowchart LR
    PDF["DHCR 5-Borough PDFs<br/>(pdf-inspector X-coord parser)"] --> DB[("SQLite WAL Store<br/>48k BBLs · 51.5k Bldgs · 494k Apts<br/>8.1M HPD · Coordinates · Rents")]
    HPD["NYC Open Data Socrata + PLUTO<br/>(kj4p-ruqc · 64uk-42ks · wvxf-dwi5<br/>ygpa-z7cr · wz6d-d3jb)"] --> DB
    LIST["Tier 1 + RentCast + Zillow ZORI<br/>(Housing Connect · Beam · Related · Stonehenge<br/>Rockrose · Brodsky · RentCast · GeoSearch)"] --> DB
    DB --> SCORE["Parallel Rayon Scorer<br/>(src/scoring.rs · 1.97s)"]
    SCORE --> DB
    DB --> EXPORT["Edge Shard Exporter<br/>(src/export.rs · 3.49s)"]
    EXPORT --> SHARDS["Cloudflare Pages + GitHub Pages<br/>meta.json + 5 21-Tuple Shards<br/>+ 256 FNV-1a Detail Buckets"]
    SHARDS --> UI["Civic Broadsheet List & Leaflet 1.9.4 Map<br/>Collision-Culled Cards · <2ms Search"]
```

### GrowthHack Benchmark Highlights (`.auto/measure.sh`, release build)

- **`#!forbid(unsafe_code)` 100% Rust Pipeline** — zero Python, zero `pdftotext`/Poppler wrappers, zero framework bloat (vanilla JS + locally vendored Leaflet 1.9.4).
- **5-Borough PDF Extraction (`sync-dhcr`)**: **`3.17 s`** across all 5 DHCR PDFs using `pdf_inspector::extract_text_with_positions` + `rayon` with SHA-256 change detection.
- **Tier 1 + RentCast Listings & ZORI Rent Sync (`sync-listings`)**: **`2.22 s`** concurrent listing fetch (`322` matched across `104` buildings + optional 5-borough `RentCastSource` sweep) + **`0.62 s`** ZORI benchmark ingest.
- **Parallel Scoring & Shard Generation (`score` + `export`)**: **`1.97 s`** scoring + **`3.49 s`** shard export for `meta.json` + 5 21-element tuple borough shards + 256 FNV-1a detail buckets.
- **Edge Wire Footprint (Brotli)**: **`1.03 MB`** for *all 5 boroughs combined* including coordinates, neighborhoods, rent ranges, and bedroom bitmasks (`mn.json` `285 KB`, `bk.json` `357 KB`, `qn.json` `192 KB`, `bx.json` `185 KB`, `si.json` `10 KB`), and **`90 KB`** max per detail bucket.
- **Client Interactivity**: **`0.5–2.6 ms`** search, rent range, landmark radius, and availability filtering across 51,578 buildings with 60fps virtualized table & collision-culled map rendering.

Full SQLite DDL, raw Socrata column mappings, bitmask constants, and 21-tuple JSON shard contracts are documented in **[`SCHEMA.md`](SCHEMA.md)**.

---

## Quickstart CLI

Requires Rust `1.88+` (Edition 2024).

```bash
# Build optimized release binary
cargo build --release

# 1. Auto-discover, download, and parse the 5 DHCR borough PDFs into SQLite
./target/release/nyc-rs-index sync-dhcr

# 2. Stream & cross-link NYC Open Data HPD buildings, PLUTO coords/neighborhoods, violations, complaints & bedbugs
#    (Optional: set NYC_OPEN_DATA_APP_TOKEN for higher Socrata rate limits)
./target/release/nyc-rs-index sync-hpd --since-year 2020

# 3. Sync Tier 1 NYC open listings, optional 5-borough RentCast inverted join, & Zillow ZORI ZIP benchmarks
#    (Optional: place key in ~/.config/girnar/RentCast_API [chmod 600] or set RENTCAST_API_KEY; cap via RENTCAST_MAX_CALLS=45)
./target/release/nyc-rs-index sync-listings

# 4. Compute 0-100 Livability Scores, A-F grades, bitmask flags, and rankings
./target/release/nyc-rs-index score

# 5. Export compact JSON shards into web/data/
./target/release/nyc-rs-index export

# Or run the entire end-to-end pipeline in one command:
./target/release/nyc-rs-index refresh

# Preview locally at http://127.0.0.1:18421 (with automatic Brotli/gzip support)
./target/release/nyc-rs-index serve --port 18421
```

### Automated `systemd` Refresh Timers

Unit templates in [`deploy/`](deploy/):
- **`nyc-rs-refresh.{service,timer}`**: Weekly Sunday `05:30` full DHCR + HPD + PLUTO + listings + score + shard refresh.
- **`nyc-rs-listings.{service,timer}`**: Every 6 hours lightweight `sync-listings` + `score` + `export` update (<15s runtime).

---

## Roadmap

- [x] **v0.1 — Canonical 5-Borough DHCR + HPD Pipeline & Edge Almanac**: 100% Rust PDF + Socrata ingestion, `BBL -> Building -> Unit` hierarchy, `0–100` Livability Index, and Cloudflare Pages deployment.
- [x] **v0.2 — Tier 1 Live Open Listings Matcher & Dual Edge Deploy**: Inverted-join `O(1)` Rust address/BBL matcher (`sync-listings`), Housing Connect + direct RS landlord availability connectors, and dual deployment on Cloudflare Pages & GitHub Pages.
- [x] **v0.3 — Civic Broadsheet Redesign, `0–10` Health Meters, 100% Rent Estimates & Landmark Proximity**: Positive `0–10` pillar health meters, 5 Tier 1 connectors (`269` live listings / `103` buildings), Zillow ZORI + historical rent benchmarks, `98` NYC neighborhoods, and `18` famous NYC landmark walking-radius filters.
- [x] **v0.4 — Est. Rent Dual-Range Filter & Zero-Dependency 60fps Apartment Map**: Sub-millisecond rent range slider + interactive slippy map (`List | Map`) with green active-listing cards, grey est-rent cards, `beds_mask` progressive zoom detail, and 2D collision culling.
- [x] **v0.5 — Production `rentstable.nyc` Domain, Cloudflare Workers AI Search & iPhone Polish**: Custom `rentstable.nyc` edge deployment, `POST /api/ai-search` (`@cf/meta/llama-3.2-3b-instruct` + deterministic fallback), and safe-area / 16px-input iPhone UX polish.
- [x] **v0.6 — Smart External Deep-Links**: Normalized one-click **StreetEasy**, **Zillow**, and **RentHop** search links on every building across Map View and the Inspector Drawer.
- [x] **v0.7 — Vendored Leaflet 1.9.4 Map Overhaul & Zero-404 Outbound Links**: Locally vendored Leaflet 1.9.4 with real wheel/pinch/button zoom, zero-overlap progressive zoom cards, superblock lot dispersion, and verified zero-404 canonical building redirects + StuyTown `?unitSpk=` fixes.
- [x] **v0.8 — RentCast 5-Borough Inverted-Join Connector, Related Rentals (`322` Live Listings) & Design Craft Polish**: Quota-safe round-robin 5-borough `RentCastSource` (`~/.config/girnar/RentCast_API`), Related Rentals Tier 1 connector (`322` active listings across `104` RS buildings), and single-line desktop/iPhone visual polish.
- [ ] **Future Branch — Companion Chrome Extension**: Overlay RentStable.NYC `A`–`F` livability badges, `0–10` health meters, and HPD violation summaries inline while browsing external NYC rental portals (tabled for a dedicated feature branch).

---

## Data Sources & Attribution

All records derive strictly from official public disclosures, research indices, and public first-party availability feeds (never fabricated or synthetic):
- **NYS Homes & Community Renewal (DHCR) / NYC Rent Guidelines Board**: Rent-Stabilized Building Lists (`2025` filings across Manhattan, Bronx, Brooklyn, Queens, and Staten Island).
- **NYC Department of Housing Preservation & Development (HPD) via NYC Open Data**: Buildings (`kj4p-ruqc`), Housing Maintenance Code Violations (`wvxf-dwi5`), Complaints & Problems (`ygpa-z7cr`), Bedbug Reporting (`wz6d-d3jb`), and Housing Connect Lotteries (`vy5i-a666` / `nibs-na6y`).
- **NYC Department of City Planning**: MapPLUTO (`64uk-42ks`) and NYC GeoSearch v2 (`geosearch.planninglabs.nyc`).
- **Zillow Research**: Zillow Observed Rent Index (ZORI) public ZIP-level rent series.

## License

Released under the [MIT License](LICENSE).
