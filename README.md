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

## Key Capabilities (v1.0)

### 1. Natural-Language Edge AI Search (`POST /api/ai-search`)
- **Free Cloudflare Workers AI (`@cf/meta/llama-3.2-3b-instruct`)**: [`functions/api/ai-search.js`](functions/api/ai-search.js) parses natural-language renter queries (e.g. `"clean apartment near the L train under 3500"` or `"off the N/W in Astoria"`) into validated structured filters (borough, canonical neighborhood or landmark + walking radius, NYC MTA `subway_lines`, rent range, grades, hazard/pest/heat flags, sort, and Map/List view) while keeping `<1 ms` instant local keystroke search for streets, ZIPs, and 10-digit BBLs.
- **Zero-Lock-In Client Fallback**: Includes a deterministic client-side parser so natural-language and subway queries continue working seamlessly on static-only mirrors (GitHub Pages) and offline `nyc-rs-index serve`.

### 2. Map-First Full-Screen Layout, Collapsible Filters & Closest NYC Subway Lines (`web/map.js`, `sync-subway`)
- **Full-Screen Map by Default (`Map | List` toggle, `?view=list`)**: Slim single-row top bar (`RentStable.NYC`, Search + `Ask AI`, Borough pills, unambiguous **`Available Now`** green pill, collapsible **`Filters`** tray, `Map | List`, Theme) leaves `>93%` of desktop viewports and `>80%` of iPhone screens for the interactive map.
- **Closest NYC Subway Lines (`496` Official MTA Stations, `100%` of Geo-Coded Lots)**: Pure-Rust Haversine join (`nyc-rs-index sync-subway` via `data.ny.gov/resource/39hk-dx4f.json`) encodes nearby subway lines into a compact 24-bit `subway_mask` (`row[21]`) for `<1 ms` multi-line filtering via authentic NYC MTA trunk-colored circular bullets (`1 2 3`, `4 5 6`, `7`, `A C E`, `B D F M`, `G`, `J Z`, `L`, `N Q R W`, `S`, `SIR`), plus closest station + walking-time readouts in the Building Inspector Drawer and map preview tooltip.
- **Locally Vendored Leaflet 1.9.4 + Zero-Drift `<canvas>` & Card Engine**: Inertial drag-pan, smooth trackpad/wheel zoom, iPhone 2-finger pinch-zoom, geodesic `L.circle` landmark walking-radius overlay, deterministic superblock lot dispersion, and automatic viewport fit over **Esri World Street Map** (`server.arcgisonline.com`, zero API key, strict `'self'` CSP).
- **Anti-Crowding Price + Beds Cards (`row[20] = beds_mask`, 0 overlaps)**:
  - **Green cards** (`#15803d`, prioritized first) highlight buildings with **active open listings**; **grey/slate cards** show estimated rent for surrounding rent-stabilized buildings alongside a synchronized `<canvas>` density layer.
  - **Progressive Zoom Detail** with strict 2D bounding-box + UI-chrome collision culling: compact rent (`$3.7k`) at `z < 14`, rent + bedroom mix (`$5.3k · Stu–1BR` / `$4.7k · 1–2BR`) at `z = 14–15`, and exact rent + beds + livability grade (`$4,731 · 1–2BR · A`) + address tooltip at `z >= 16`. Clicking any card opens the Building Inspector Drawer without drag misfires.
- **Single-Line Filter Rail & Dual-Range Est. Rent Slider (`0.7 ms` filter)**: `$1,000`–`$8,000+` (`$100` steps) filtering overlap against `rent_min`/`rent_max` instantaneously across both List and Map views.

### 3. Live Open Listings Matcher, 1-Call/Day RentCast Delta Sync & 100% Rent Estimates (`sync-listings`)
- **Inverted-Join `O(1)` Rust Matcher (`200 ms` build)**: Indexes `79,241` canonicalized address keys across `48,021` tax lots — handling `"X TO Y"` ranges, Queens hyphenated + compact house numbers, corner `secondary_address` lots, street ordinals, and NYC avenue aliases, with **NYC Planning GeoSearch v2** fallback cached permanently in SQLite `geocode_cache`.
- **736 Active Open Listings Across 329 Rent-Stabilized Buildings (`600` MN / `273` bldgs, `85` QN / `25` bldgs, `51` BK / `31` bldgs)**:
  - **6 Sanctioned Free Tier 1 Connectors (`322` active / `104` bldgs)**: Official NYC Open Data Housing Connect lotteries (`vy5i-a666` ⋈ `nibs-na6y`) plus direct public availability feeds from Beam Living (`stuytown`), Related Rentals (`related`), Stonehenge NYC (`stonehenge`), Rockrose (`rockrose`), and Brodsky Organization (`brodsky`).
  - **1-Call/Day `RentCastSource` Delta + 14-Day Rolling TTL (`414` active / `231` bldgs on $0 Developer Tier)**: Queries a single 16-mile NYC radius delta (`latitude=40.7306&longitude=-73.9352&radius=16&status=Active&daysOld=*:1&limit=500`, filtering `state == "NY"` + NYC 5-borough ZIPs in Rust) using `RENTCAST_API_KEY` or `~/.config/girnar/RentCast_API` (`chmod 600`). Defaults to **`RENTCAST_MAX_CALLS=1` (`1 call/day = 30 calls/mo`, 100% inside the 50-call $0 Developer tier, with a compile-time `HARD_MAX_RENTCAST_CALLS = 25` clamp)** and accumulates active listings in SQLite across a rolling 14-day TTL window (`upsert_open_listings_rolling_ttl`).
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
- **Tier 1 + RentCast Listings & ZORI Rent Sync (`sync-listings`)**: **`5.80 s`** concurrent listing fetch (**`736` matched across `329` buildings** via 6 Tier 1 feeds + 1-call/day NYC-radius `RentCastSource` rolling 14-day delta) + **`0.62 s`** ZORI benchmark ingest.
- **Parallel Scoring & Shard Generation (`score` + `export`)**: **`6.10 s`** scoring + **`3.35 s`** shard export for `meta.json` + 5 21-element tuple borough shards + 256 FNV-1a detail buckets.
- **Edge Wire Footprint (Brotli)**: **`1.03 MB`** for *all 5 boroughs combined* including coordinates, neighborhoods, rent ranges, and bedroom bitmasks (`mn.json` `287 KB`, `bk.json` `357 KB`, `qn.json` `192 KB`, `bx.json` `185 KB`, `si.json` `10 KB`), and **`90 KB`** max per detail bucket.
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

# 3. Sync Tier 1 NYC open listings, 1-call/day RentCast NYC-radius delta, & Zillow ZORI ZIP benchmarks
#    (Optional $0 Developer tier: place key in ~/.config/girnar/RentCast_API [chmod 600]; defaults to RENTCAST_DAYS_OLD=1 RENTCAST_MAX_CALLS=1 = 30 calls/mo, hard-clamped <= 25)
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

### Automated `systemd` Refresh & Cloudflare Pages Publish Timers

User-level unit templates in [`deploy/`](deploy/) keep `https://rentstable.nyc/` updated automatically with zero manual intervention:
- **`nyc-rs-listings.{service,timer}`**: Daily `03:15 AM` lightweight `sync-listings` (`RENTCAST_DAYS_OLD=1 RENTCAST_MAX_CALLS=1` = **30 calls/mo** inside the $0 RentCast Developer tier) → `score` → `export` (`drops.xml`, `rankings.json`, shards) → `deploy/publish-pages.sh` (`flock`-guarded Cloudflare Pages deploy + zone cache purge).
- **`nyc-rs-refresh.{service,timer}`**: Weekly Sunday `04:00 AM` full `sync-dhcr` → `sync-hpd` → `sync-subway` → `score` → `export` → `deploy/publish-pages.sh`.

---

## Roadmap

- [x] **v0.1 — Canonical 5-Borough DHCR + HPD Pipeline & Edge Almanac**: 100% Rust PDF + Socrata ingestion, `BBL -> Building -> Unit` hierarchy, `0–100` Livability Index, and Cloudflare Pages deployment.
- [x] **v0.2 — Tier 1 Live Open Listings Matcher & Dual Edge Deploy**: Inverted-join `O(1)` Rust address/BBL matcher (`sync-listings`), Housing Connect + direct RS landlord availability connectors, and dual deployment on Cloudflare Pages & GitHub Pages.
- [x] **v0.3 — Civic Broadsheet Redesign, `0–10` Health Meters, 100% Rent Estimates & Landmark Proximity**: Positive `0–10` pillar health meters, 5 Tier 1 connectors (`269` live listings / `103` buildings), Zillow ZORI + historical rent benchmarks, `98` NYC neighborhoods, and `18` famous NYC landmark walking-radius filters.
- [x] **v0.4 — Est. Rent Dual-Range Filter & Zero-Dependency 60fps Apartment Map**: Sub-millisecond rent range slider + interactive slippy map (`List | Map`) with green active-listing cards, grey est-rent cards, `beds_mask` progressive zoom detail, and 2D collision culling.
- [x] **v0.5 — Production `rentstable.nyc` Domain, Cloudflare Workers AI Search & iPhone Polish**: Custom `rentstable.nyc` edge deployment, `POST /api/ai-search` (`@cf/meta/llama-3.2-3b-instruct` + deterministic fallback), and safe-area / 16px-input iPhone UX polish.
- [x] **v0.6 — Smart External Deep-Links**: Normalized one-click **StreetEasy**, **Zillow**, and **RentHop** search links on every building across Map View and the Inspector Drawer.
- [x] **v0.7 — Vendored Leaflet 1.9.4 Map Overhaul & Zero-404 Outbound Links**: Locally vendored Leaflet 1.9.4 with real wheel/pinch/button zoom, zero-overlap progressive zoom cards, superblock lot dispersion, and verified zero-404 canonical building redirects + StuyTown `?unitSpk=` fixes.
- [x] **v0.8 — 1-Call/Day RentCast Delta Sync (`736` Live Listings / `329` Buildings), Related Rentals & Design Craft Polish**: Single-call NYC-radius `RentCastSource` (`1 call/day = 30 calls/mo` on $0 Developer tier + 14-day rolling SQLite TTL, hard-clamped `<= 25`), Related Rentals Tier 1 connector, dynamic `?v=generated_at` shard cache-busting, and single-line desktop/iPhone visual polish.
- [x] **v0.9 — Map-First Full-Screen Layout & Collapsible Filters**: Full-screen Map View by default (`>93%` desktop / `>80%` mobile viewport), slim single-row top bar, collapsible Filters tray, and unambiguous `Available Now` vs `All Buildings` UX.
- [x] **v1.0 — Closest NYC Subway Lines & Authentic MTA Transit Filter**: Pure-Rust Haversine join across `496` official NY State Open Data MTA stations (`39hk-dx4f.json`, `100%` of geo-coded lots), 24-bit `subway_mask` (`row[21]`), authentic MTA trunk-colored circular line bullets in Filters, Map preview tooltip, and Building Inspector Drawer (station + walking time), plus Workers AI `subway_lines` query support.
- [x] **v1.1 — Shareable `/b/<bbl>` OG Report Cards, Separated Ask AI Sheet, NYS HCR Rent History, Starter Presets, `/rankings` & Overnight Edge Automation**: Dynamic `HTMLRewriter` Open Graph `/b/<bbl>` cards + `/api/og/<bbl>` SVG previews, instant Address/Neighborhood/Landmark autocomplete separated from the dedicated `Ask AI` dialog, official NYS HCR Rent History deep-link, 4 one-click starter presets, daily Grade A/B RSS feed (`/drops.xml`), Borough Rankings page (`/rankings`), and armed user-level `systemd` overnight deploy timers (`deploy/publish-pages.sh`).
- [ ] **Future Branch — Companion Chrome Extension**: Overlay RentStable.NYC `A`–`F` livability badges, `0–10` health meters, and HPD violation summaries inline while browsing external NYC rental portals (tabled for a dedicated feature branch).

---

## Data Sources & Attribution

All records derive strictly from official public disclosures, research indices, and public first-party availability feeds (never fabricated or synthetic):
- **NYS Homes & Community Renewal (DHCR) / NYC Rent Guidelines Board**: Rent-Stabilized Building Lists (`2025` filings across Manhattan, Bronx, Brooklyn, Queens, and Staten Island).
- **NYC Department of Housing Preservation & Development (HPD) via NYC Open Data**: Buildings (`kj4p-ruqc`), Housing Maintenance Code Violations (`wvxf-dwi5`), Complaints & Problems (`ygpa-z7cr`), Bedbug Reporting (`wz6d-d3jb`), and Housing Connect Lotteries (`vy5i-a666` / `nibs-na6y`).
- **NYC Department of City Planning**: MapPLUTO (`64uk-42ks`) and NYC GeoSearch v2 (`geosearch.planninglabs.nyc`).
- **NY State Open Data / MTA**: MTA Subway Stations (`39hk-dx4f`, 496 stations across all 24 lines).
- **Zillow Research**: Zillow Observed Rent Index (ZORI) public ZIP-level rent series.

## License

Released under the [MIT License](LICENSE).
