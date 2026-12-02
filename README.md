# RentStable.NYC

**The NYC Rent-Stabilized Building Livability Index — 51,578 buildings across all 5 boroughs graded `A`–`F` (`0`–`100`) on how it actually feels to live there, with live rent-stabilized apartment availability matching.**

[![Cloudflare Pages](https://img.shields.io/badge/Live%20Edge-nyc--rs--index.pages.dev-0f766e?style=flat-square&logo=cloudflare)](https://nyc-rs-index.pages.dev)
[![GitHub Pages](https://img.shields.io/badge/Mirror-girnarholdings.github.io%2FRentStable.NYC-1e293b?style=flat-square&logo=github)](https://girnarholdings.github.io/RentStable.NYC/)
[![CI](https://img.shields.io/github/actions/workflow/status/girnarholdings/RentStable.NYC/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/girnarholdings/RentStable.NYC/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-100%25%20Edition%202024-b45309?style=flat-square&logo=rust)](Cargo.toml)
[![SQLite](https://img.shields.io/badge/Store-SQLite%20WAL-1d4ed8?style=flat-square&logo=sqlite)](SCHEMA.md)
[![License: MIT](https://img.shields.io/badge/License-MIT-334155?style=flat-square)](LICENSE)

[![RentStable.NYC — 51,578 NYC Rent-Stabilized Buildings Graded A–F](web/og-card.svg)](https://nyc-rs-index.pages.dev)

- **Primary Live Dashboard (Cloudflare Pages):** **[https://nyc-rs-index.pages.dev](https://nyc-rs-index.pages.dev/)**
- **GitHub Pages Live Mirror:** **[https://girnarholdings.github.io/RentStable.NYC/](https://girnarholdings.github.io/RentStable.NYC/)**

RentStable.NYC ingests the official NYS Homes & Community Renewal (DHCR) Rent-Stabilized Building Lists directly from PDF in pure Rust ([`firecrawl/pdf-inspector`](https://github.com/firecrawl/pdf-inspector)), cross-links **8.1M+ official NYC HPD violations, 311 housing complaints, bedbug filings, and PLUTO tax-lot records** plus **live Tier 1 rent-stabilized apartment listings** into a normalized SQLite WAL database, computes a transparent per-unit Livability Score, and exports ultra-compact Brotli-friendly JSON shards served instantaneously with zero frontend framework bloat.

---

## 5-Borough Real Data Coverage (2025 DHCR + HPD)

| Borough | Tax Lots (`BBL`) | Buildings | Est. Units | Reported Apts | HPD Violations | HPD Complaints | Bedbug Filings | Median Score | Grade Spread (`A` / `B` / `C` / `D` / `F`) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---|
| **Manhattan** | 13,793 | 14,556 | 564,263 | 126,620 | 872,144 | 937,124 | 95,025 | **75.1** | `4,983` / `2,313` / `2,046` / `2,031` / `3,183` |
| **Brooklyn** | 17,273 | 17,941 | 405,946 | 147,159 | 1,276,834 | 1,031,795 | 97,948 | **67.4** | `5,281` / `2,335` / `2,524` / `2,685` / `5,116` |
| **Bronx** | 7,759 | 8,213 | 311,898 | 152,761 | 1,436,690 | 1,413,151 | 49,741 | **46.3** | `1,170` / `852` / `1,028` / `1,423` / `3,740` |
| **Queens** | 8,950 | 10,421 | 279,955 | 63,972 | 411,437 | 389,122 | 58,418 | **84.5** | `4,730` / `1,530` / `1,457` / `1,218` / `1,486` |
| **Staten Island** | 246 | 447 | 10,147 | 3,220 | 19,757 | 19,738 | 3,057 | **81.1** | `192` / `55` / `62` / `61` / `77` |
| **All NYC** | **48,021** | **51,578** | **1,572,209** | **493,732** | **4,016,862** | **3,790,930** | **304,189** | **70.3** | **`16,356` / `7,085` / `7,117` / `7,418` / `13,602`** |

*Includes **1,259 multi-building tax lots** (garden complexes, multi-address corner structures, and campus developments) modeled cleanly through a three-tier `Parent BBL -> Sub-Parent Building -> Child Apartment` hierarchy.*

---

## Live Open Listings Matcher (`sync-listings` — v0.2)

Instead of querying 51,578 buildings one-by-one, [`src/listings.rs`](src/listings.rs) **inverts the join** in pure Rust (`Active Public NYC Feeds ⋈ 51,578 RS Address/BBL Index`) using strictly sanctioned, non-bot-gated endpoints:

- **`O(1)` In-Memory NYC Address Index (`200 ms` build)**: Indexes `79,241` canonicalized address keys across `48,021` tax lots — handling `"X TO Y"` house-number ranges (`5,631` buildings), Queens hyphenated + compact forms (`9,402` buildings), corner `secondary_address` lots (`1,721` buildings), street ordinals, and NYC avenue aliases (`AVENUE OF THE AMERICAS` ↔ `6 AVE`, `CPW`, etc.) with **NYC Planning GeoSearch v2** fallback cached permanently in SQLite `geocode_cache`.
- **Tier 1 Live Connectors**: Official NYC Open Data Housing Connect active lotteries (`vy5i-a666` ⋈ `nibs-na6y`) plus direct rent-stabilized portfolio feeds (Beam Living / StuyTown / Peter Cooper Village / 8 Spruce / Parker Towers, Brodsky Organization, etc.) — currently matching **198 active open listings across 80 rent-stabilized buildings** in **`7.05 s`** without distorting livability grades.
- **Instant UI Filtering**: Rides inside bit `10` (`HAS_OPEN_LISTING = 1024`) of the compact `u16` `BoroughRow` bitmask for `<1 ms` client filtering (`?filter=open_listings`) with unit, bedroom, rent, deadline, and direct `View Listing ↗` links inside the Inspector Drawer. Full source audit in **[`docs/OPEN_LISTINGS_AUDIT.md`](docs/OPEN_LISTINGS_AUDIT.md)**.

---

## How the `0`–`100` Livability Score Works

Every building starts at **`100.0`** and loses points across four saturating (`1 - e^(-x)`), **per-unit normalized** misery pillars in [`src/scoring.rs`](src/scoring.rs):

| Pillar | Max Penalty | Signals Measured |
|---|---:|---|
| **1. Heat & Hot Water** | `30 pts` | Emergency `HEAT/HOT WATER` complaints + Class C heat/boiler violations, amplified up to `1.60×` when outages recur across multiple distinct winter months. |
| **2. Pests, Rats, Bedbugs & Mold** | `30 pts` | Rodent/roach/vermin & mold complaints, Class C pest/mold/lead-paint violations, and infested dwelling units reported in annual HPD bedbug filings. |
| **3. Open Hazard Load** | `25 pts` | Unresolved open HPD violations weighted by statutory severity: immediately hazardous **Class C** (`3.0×` + `0.8×` rent-impairing), hazardous **Class B** (`0.8×`), and **Class A** (`0.2×`). |
| **4. Persistence & Resolution Drag** | `15 pts` | Unresolved violation ratio, prolonged open hazard duration, and repeat complaints within the same category. |

- **Recency Decay**: Events within the last `24 months` carry `1.00×` weight; `24–60 months` decay to `0.45×`; `> 60 months` decay to `0.15×`. **Still-open violations always carry `1.00×` weight** regardless of age.
- **Per-Unit Normalization**: Raw hazard loads are divided by `effective_units` (resolved from HPD registered Class A+B units → bedbug filing dwelling count → PLUTO residential lot share → observed apartment count, with a conservative `6`-unit floor when unknown), ensuring a 200-unit building with 2 isolated issues scores higher than a 6-unit walkup with 2 building-wide failures.
- **Grade Bands**: **`A`** (`88.0–100`), **`B`** (`75.0–87.9`), **`C`** (`60.0–74.9`), **`D`** (`42.0–59.9`), **`F`** (`< 42.0`).

---

## Architecture & Performance

```mermaid
flowchart LR
    PDF["DHCR 5-Borough PDFs<br/>(pdf-inspector X-coord parser)"] --> DB[("SQLite WAL Store<br/>48k BBLs · 51.5k Bldgs · 494k Apts<br/>8.1M HPD · Open Listings")]
    HPD["NYC Open Data Socrata CSVs<br/>(kj4p-ruqc · 64uk-42ks · wvxf-dwi5<br/>ygpa-z7cr · wz6d-d3jb)"] --> DB
    LIST["Tier 1 Public Listing Feeds<br/>(Housing Connect + RS Portals<br/>+ GeoSearch Cache)"] --> DB
    DB --> SCORE["Parallel Rayon Scorer<br/>(src/scoring.rs)"]
    SCORE --> DB
    DB --> EXPORT["Edge Shard Exporter<br/>(src/export.rs · 3.38s)"]
    EXPORT --> SHARDS["Cloudflare Pages + GitHub Pages<br/>meta.json + 5 Borough Tuples<br/>+ 256 FNV-1a Detail Buckets"]
    SHARDS --> UI["Zero-Dependency Web Almanac<br/>60fps Virtual Table · 1-6ms Search"]
```

### GrowthHack Benchmark Highlights (`.auto/measure.sh`, release build)

- **`#!forbid(unsafe_code)` 100% Rust** — zero Python, zero `pdftotext`/Poppler wrappers, zero runtime JS dependencies.
- **5-Borough PDF Extraction (`sync-dhcr`)**: **`3.17 s`** across all 5 DHCR PDFs using `pdf_inspector::extract_text_with_positions` + `rayon` with SHA-256 change detection.
- **Live Open Listings Sync (`sync-listings`)**: **`7.05 s`** end-to-end (`200 ms` `O(1)` address index over 51,578 buildings + concurrent Tier 1 feed ingestion).
- **Shard Generation (`export`)**: **`3.38 s`** for `meta.json` + 5 positional-tuple borough shards + 256 FNV-1a detail buckets.
- **Edge Wire Footprint (Brotli)**: **`834 KB`** for *all 5 boroughs combined* (largest shard `bk.json` = **`287 KB`**), **`5.9 KB`** `meta.json`, and **`~67 KB`** average (`86 KB` max) per 2-hex detail bucket.
- **Client Interactivity**: **`0.2–6 ms`** search/filter across 51,578 buildings, 60fps virtualized scrolling, and **`46–128 ms`** warm TTFB from Cloudflare Pages.

Full SQLite DDL, raw Socrata column mappings, bitmask constants, and JSON shard contracts are documented in **[`SCHEMA.md`](SCHEMA.md)**.

---

## Quickstart CLI

Requires Rust `1.88+` (Edition 2024).

```bash
# Build optimized release binary
cargo build --release

# 1. Auto-discover, download, and parse the 5 DHCR borough PDFs into SQLite
./target/release/nyc-rs-index sync-dhcr

# 2. Stream & cross-link NYC Open Data HPD buildings, PLUTO, violations, complaints & bedbugs
#    (Optional: set NYC_OPEN_DATA_APP_TOKEN for higher Socrata rate limits)
./target/release/nyc-rs-index sync-hpd --since-year 2020

# 3. Match active Tier 1 NYC rental & Housing Connect listings against rent-stabilized BBLs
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
- **`nyc-rs-refresh.{service,timer}`**: Weekly Sunday `05:30` full DHCR + HPD + listings + score + shard refresh.
- **`nyc-rs-listings.{service,timer}`**: Every 6 hours lightweight `sync-listings` + `score` + `export` update (<15s runtime).

---

## Roadmap

- [x] **v0.1 — Canonical 5-Borough DHCR + HPD Pipeline & Edge Almanac**: 100% Rust PDF + Socrata ingestion, `BBL -> Building -> Unit` hierarchy, `0–100` Livability Index, and Cloudflare Pages deployment.
- [x] **v0.2 — Tier 1 Live Open Listings Matcher & Dual Edge Deploy**: Inverted-join `O(1)` Rust address/BBL matcher (`sync-listings`), Housing Connect + direct RS landlord availability connectors, `Open Listings` filter chip & Inspector Drawer cards, and subpath-clean dual deployment on Cloudflare Pages & GitHub Pages.
- [ ] **v0.3 — Tier 2 Broad Market Connectors (`REBNY RLS` / `RentCast`)**: Optional API-key connectors extending availability coverage across broker-listed rent-stabilized buildings citywide (architecture in [`docs/OPEN_LISTINGS_AUDIT.md`](docs/OPEN_LISTINGS_AUDIT.md)).

---

## Data Sources & Attribution

All records derive strictly from official public municipal & state disclosures and public first-party availability feeds (never fabricated or synthetic):
- **NYS Homes & Community Renewal (DHCR) / NYC Rent Guidelines Board**: Rent-Stabilized Building Lists (`2025` filings across Manhattan, Bronx, Brooklyn, Queens, and Staten Island).
- **NYC Department of Housing Preservation & Development (HPD) via NYC Open Data**: Buildings (`kj4p-ruqc`), Housing Maintenance Code Violations (`wvxf-dwi5`), Complaints & Problems (`ygpa-z7cr`), Bedbug Reporting (`wz6d-d3jb`), and Housing Connect Lotteries (`vy5i-a666` / `nibs-na6y`).
- **NYC Department of City Planning**: MapPLUTO (`64uk-42ks`) and NYC GeoSearch v2 (`geosearch.planninglabs.nyc`).

## License

Released under the [MIT License](LICENSE).
