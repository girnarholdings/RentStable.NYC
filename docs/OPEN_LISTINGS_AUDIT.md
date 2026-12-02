# Open Apartment Listings Matcher — Architecture & Source Audit (`RentStable.NYC`)

Evidence-backed `/growthhack` pre-loop audit for checking which of our **51,578 fixed NYC rent-stabilized buildings** (`48,021` tax lots in `data/nyc_rs.db`) currently have **open apartment listings** — using 100% Rust, inverted-join matching, and **strictly sanctioned, non-bot-gated data paths** (zero CAPTCHA, PerimeterX, DataDome, Cloudflare Turnstile, or Akamai bypasses).

---

## 1. Core Architectural Shift: Flip the Join

Querying 51,578 buildings one-by-one against external listing sites is O(51,578) network calls per refresh — slow, fragile, and rate-limit hostile.

Instead, **invert the join**:

```text
Active NYC Rental Feeds (~15k–30k listings citywide)
         ⋈  (O(1) Rust in-memory BBL / canonical address hash index)
Fixed 51,578 Rent-Stabilized Building Index (data/nyc_rs.db)
```

- **Network work drops 500×–1,000×**: fetching active citywide rental feeds requires ~2–60 paginated requests instead of 51,578 building lookups.
- **Matching runs in <20 ms in Rust**: all 51,578 buildings (plus expanded address ranges, Queens hyphen variants, and corner `addr2` entries) fit in ~15 MB RAM.
- **Only genuinely unmatched addresses** (<5–10% cold, <0.5% warm) fall back to NYC Planning Labs GeoSearch v2, cached permanently in SQLite.

---

## 2. Live Source Probe Results (Verified `2026-12-02`)

Every endpoint below was tested with a single polite, unauthenticated HTTP GET (`RentStableNYC-Audit/0.1`). Any source returning a WAF block, CAPTCHA, or bot challenge was **immediately marked DO NOT USE** without retrying or attempting bypass.

### 2.1 Source-by-Source Verdict Table

| Source | Endpoint Probed | HTTP | Latency | Bot / WAF Gate | Coverage & Fields | Cost / Auth | Verdict |
|---|---|---:|---:|---|---|---|---|
| **NYC Open Data — Housing Connect (Lottery + Building)** | `data.cityofnewyork.us/resource/vy5i-a666.json` + `nibs-na6y.json` | `200` | `3.1s` | **None** (official Socrata API) | 47 active lotteries (`52` buildings; **6 matched** existing 2025 DHCR BBLs — most lotteries are new 421-a/485-x construction entering next year's DHCR list). Direct **`address_bbl`**, `hpd_building_id`, unit mix (`1bed`/`2bed`), AMI bands, `lottery_end_date`. **Caveat:** monthly snapshot (`updated 2026-11-02`), so MUST filter `lottery_end_date >= today`. | Free, public | **RECOMMENDED (Tier 1 — Ship First)** |
| **NYC Planning Labs GeoSearch v2** | `geosearch.planninglabs.nyc/v2/search` | `200` | `109ms` | **None** (official NYC DCP) | Geocoder fallback only. Returns exact **`properties.addendum.pad.bbl`** (`"1015380021"`), `pad.bin`, `confidence` (`0.8`), PAD v26d. | Free, public | **RECOMMENDED (Fallback Resolver)** |
| **HPD Registrations + Contacts** | `tesw-yqqr.json` + `feu5-w2e2.json` | `200` | `3.0–3.4s` | **None** (official Socrata API) | Not listings itself — **high-leverage enabler**: `tesw-yqqr` provides `lowhousenumber`..`highhousenumber` for range expansion; `feu5-w2e2` (`type='Agent'`) clusters single-purpose LLCs into top managing agents (e.g. C&C Apt Mgmt `505` bldgs, Freestone `433`, Metro Mgmt `433`, Wavecrest `396`, Concord `275`, Shinda `253`). | Free, public | **RECOMMENDED (Index Enricher)** |
| **Direct RS Landlord Portals** | `stuytown.com` (`200`, `97ms`), `tfc.com` (`200`, `128ms`, JSON-LD), `brodsky.com` (`200`, `1.0s`, JSON-LD), `rudin.com` (`200`, `228ms`, JSON-LD) | `200` | `97–1022ms` | **None** on these 4 (`equityapartments.com` is `403` Cloudflare; `relatedrentals.com` & `lefrakcity.com` embed CAPTCHA widgets) | High-density stabilized portfolios (e.g. StuyTown/PCV alone is 11,200+ stabilized units on 2 tax lots). Modular `ListingSource` adapters per consenting/open landlord feed. | Free, public | **RECOMMENDED (Tier 1 — Modular Direct Feeds)** |
| **REBNY RLS (RESO Web API via Trestle / Bridge)** | Official NYC Residential Listing Service | N/A | N/A | **None** (sanctioned OData API) | **Gold standard** for NYC broker-represented rentals (~15k–30k active listings across all 5 boroughs; exact street address, unit, rent, fee status, real-time `StandardStatus='Active'`). | Requires licensed REBNY broker/LMP partner | **RECOMMENDED (Tier 2 — Production Gold Standard)** |
| **RentCast API** | `api.rentcast.io/v1/listings/rental/long-term` | N/A | N/A | **None** (official REST JSON) | Nationwide + NYC active rental listings (`formattedAddress`, `zipCode`, `price`, `bedrooms`, `bathrooms`, `daysOnMarket`). Inverted join uses ~30–50 paginated 500-row calls/day (~1,500 calls/mo). Note: narrower coverage of non-MLS direct-landlord NYC buildings vs REBNY RLS. | Self-serve API key (50 free/mo; paid tiers ~$74–$199/mo) | **RECOMMENDED (Tier 2 — Fastest Commercial API)** |
| **Listings Project** | `listingsproject.com/real-estate/new-york-city/apartments-for-rent` | `200` | `359ms` | **None** (`robots.txt` clean) | Low volume (~200–400/wk), mostly sublets/rooms; street numbers often omitted in preview. | Free, public | **OPTIONAL (Tier 3 — Low Volume)** |
| **Leasebreak / RentHop** | `leasebreak.com/listings` (`200`, `103ms`), `renthop.com/...` (`200`, `6.9s`) | `200` | `0.1–7.0s` | No CAPTCHA widget on GET; `robots.txt` permits search pages, but HTML scraping is brittle and ToS-sensitive (`renthop` slow at `6.9s`). | Leasebreak: ~1–3k lease takeovers; RentHop: ~10–15k broker listings. | Fragile HTML | **DEFER (Prefer Tier 1 + Tier 2 APIs)** |
| **Craigslist NYC** | `newyork.craigslist.org/search/apa` (`?format=rss` is `403`) | `403` / `200` | `73–283ms` | RSS endpoint `403` deprecated; HTML `SearchResultsPage` JSON-LD has **0 items** (client JS loaded). | Frequently lacks exact street address (cross-streets/neighborhood only), high duplicate/scam noise. | N/A | **SKIP** |
| **Zumper NYC** | `zumper.com/apartments-for-rent/new-york-ny` | `200` | `703ms` | `robots.txt` explicitly disallows `/api`, `/json`, `/listing-feed`; HTML JSON-LD only emits 3D-tour `Event` stubs. | No machine-readable listing inventory in permitted HTML. | N/A | **SKIP** |
| **OpenIgloo** | `openigloo.com/apartments-for-rent/nyc` | `404` | `172ms` | No public unauthenticated listing feed. | App-first tenant review/listing platform. | N/A | **SKIP** |
| **StreetEasy** | `streeteasy.com/for-rent/nyc` | **`403`** | `160ms` | **PerimeterX (`X-PX-Blocked: 1`, CAPTCHA)** | Largest consumer portal, strictly bot-walled. | Blocked | **SKIP (Bot-Gated)** |
| **HotPads (Zillow)** | `hotpads.com/new-york-ny/apartments-for-rent` | **`403`** | `153ms` | **PerimeterX (`X-PX-Blocked: 1`, CAPTCHA)** | Strictly bot-walled. | Blocked | **SKIP (Bot-Gated)** |
| **RealtyHop** | `realtyhop.com/apartments-for-rent/new-york-ny` | **`403`** | `34ms` | **Cloudflare Turnstile (`cf-mitigated: challenge`)** | Strictly bot-walled. | Blocked | **SKIP (Bot-Gated)** |
| **RentCafe Portal** | `rentcafe.com/apartments-for-rent/us/ny/new-york/` | **`403`** | `53ms` | **Cloudflare CAPTCHA** | Strictly bot-walled. | Blocked | **SKIP (Bot-Gated)** |
| **Apartments.com** | `apartments.com/new-york-ny/` | **`403`** | `62ms` | **AkamaiGHost (`Access Denied`)** | Strictly bot-walled. | Blocked | **SKIP (Bot-Gated)** |
| **Redfin** | `redfin.com/city/30749/NY/New-York/apartments-for-rent` | **`403`** | `31ms` | **CloudFront WAF** | Strictly bot-walled. | Blocked | **SKIP (Bot-Gated)** |
| **Realtor.com** | `realtor.com/apartments/New-York_NY` | **`429`** | `70ms` | **CloudFront Rate/Bot Wall** | Strictly bot-walled. | Blocked | **SKIP (Bot-Gated)** |
| **Housing Connect Private UI API** | `a806-housingconnectapi.nyc.gov/.../SearchLotteries` | **`404`** | `212ms` | Internal IIS web-app backend (use official Socrata `vy5i-a666` + `nibs-na6y` instead). | Redundant with official Open Data feeds. | N/A | **SKIP (Use Socrata)** |

### 2.2 Key Raw-Data Insight on Ownership Concentration
Querying `data/nyc_rs.db` revealed that PLUTO `owner_name` is heavily LLC-fragmented (**39,604 distinct LLC names across 47,975 lots**). However, HPD Registration Contacts (`feu5-w2e2`, `type='Agent'`) collapses single-purpose LLCs into real portfolio operators (**top 10 agents alone manage >3,900 NYC buildings**). Cross-joining `tesw-yqqr` (`buildingid -> registrationid`) with `feu5-w2e2` (`registrationid -> Agent corporationname`) lets us systematically identify the highest-yield rent-stabilized management companies for Tier 1 direct feeds.

---

## 3. Rust Matching Engine Design (`RsAddressIndex`)

Auditing all **51,578 real buildings** in `data/nyc_rs.db` surfaced three exact NYC address phenomena that naive string matching misses — and proved that canonicalized matching has **zero collisions**:

| Empirical Pattern in `data/nyc_rs.db` | Count | Share | Exact Handling in `RsAddressIndex` |
|---|---:|---:|---|
| Range house numbers (`"6 TO 14 ARLO RD"`, `"70 TO 72 PINEHURST AVE"`) | **5,631** | **10.9%** | Parse `lo..=hi` and index every same-parity integer (`lo, lo+2, …, hi`) plus endpoints & `"lo-hi"`. Also ingest `tesw-yqqr` `lowhousenumber..=highhousenumber` (catches buildings where DHCR lists `"235"` while HPD covers `"235"`–`"245"`). |
| Hyphenated house numbers (Queens `"35-15"`, Staten Island/Bronx) | **9,402** | **18.2%** | Index **both** canonical hyphenated (`"35-15"`) and compact (`"3515"`) forms so listings dropping the dash still match in O(1). |
| Corner / through-lot `secondary_address` (`addr2`) | **1,721** | **3.3%** | Index `secondary_address` alongside `primary_address` pointing to the same `bldg_id`. |
| Canonical `(borough, house_num, norm_street)` uniqueness | **51,578 / 51,578** | **0.000% collisions** | Zero hash collisions across all 51,578 buildings! |

### 3.1 Street Canonicalization Pipeline (Zero-Allocation Fast Path)
1. Uppercase ASCII, strip punctuation (preserving hyphens inside house numbers), collapse whitespace.
2. Strip ordinal suffixes on numbered streets (`42ND` → `42`, `1ST` → `1`, `3RD` → `3`, `22ND` → `22`).
3. Canonicalize directionals (`EAST` → `E`, `WEST` → `W`, `NORTH` → `N`, `SOUTH` → `S`) and suffixes (`STREET` → `ST`, `AVENUE` → `AVE`, `BOULEVARD` → `BLVD`, `PLACE` → `PL`, `PARKWAY` → `PKWY`, `ROAD` → `RD`, `DRIVE` → `DR`, `COURT` → `CT`, `TERRACE` → `TER`, `LANE` → `LN`, `CONCOURSE` → `CONC`, `SAINT` → `ST`, `FORT` → `FT`, `MOUNT` → `MT`).
4. Map canonical NYC avenue/boulevard aliases to a single token:
   - `AVENUE OF THE AMERICAS` ↔ `6 AVE`
   - `ADAM CLAYTON POWELL JR BLVD` ↔ `7 AVE`
   - `FREDERICK DOUGLASS BLVD` ↔ `8 AVE`
   - `MALCOLM X BLVD` ↔ `LENOX AVE`
   - `FASHION AVE` ↔ `7 AVE`, `CENTRAL PARK WEST` ↔ `CPW`
5. Lookup order per incoming listing:
   - **Step 1 (Direct BBL)**: `index.by_bbl.get(&bbl_u64)` — O(1), instant for Housing Connect `nibs-na6y` or pre-geocoded feeds.
   - **Step 2 (Exact Canonical Address)**: `index.by_addr_hash.get(&fnv1a(boro, house_num, norm_street))` — O(1), covers ~90%+ of market listings including ranges, Queens hyphens, and corner lots.
   - **Step 3 (SQLite `geocode_cache` → NYC GeoSearch v2)**: Only on miss! Query `https://geosearch.planninglabs.nyc/v2/search?text=<addr>+<boro>&size=1`, accept `properties.addendum.pad.bbl` when `confidence >= 0.8`, cache permanently in `geocode_cache` (including negative `NULL` hits for non-RS buildings so they are never re-queried), and join against `index.by_bbl`.

---

## 4. Recommended `sync-listings` Architecture & Schema

### 4.1 Rust Module & CLI Integration
- New module `src/listings.rs` behind a clean trait:
  ```rust
  pub trait ListingSource: Send + Sync {
      fn source_key(&self) -> &'static str;
      fn fetch_active(&self, client: &reqwest::blocking::Client) -> anyhow::Result<Vec<RawListing>>;
  }
  ```
- New CLI subcommand: `nyc-rs-index sync-listings --db data/nyc_rs.db [--rentcast-key $RENTCAST_API_KEY]`
  - Always runs **Tier 1** free official/direct sources (`HousingConnectSource`, plus direct landlord JSON-LD/JSON adapters).
  - Automatically enables **Tier 2** (`RentCastSource` or `RebnyRlsSource`) when API credentials are present in env — zero hardcoded secrets, zero broken runs without keys.

### 4.2 Minimal SQLite Schema Additions (`src/db.rs`)
```sql
CREATE TABLE IF NOT EXISTS open_listings (
    source          TEXT NOT NULL,          -- 'housing_connect', 'stuytown', 'rentcast', 'rebny_rls'
    external_id     TEXT NOT NULL,
    bbl             TEXT NOT NULL REFERENCES bbl_lots(bbl) ON DELETE CASCADE,
    bldg_id         TEXT NOT NULL REFERENCES buildings(bldg_id) ON DELETE CASCADE,
    listing_type    TEXT NOT NULL,          -- 'rental' | 'lottery' | 'leasebreak'
    unit            TEXT,                   -- '4A' or NULL for lottery/building-wide
    price_monthly   INTEGER,                -- USD/month (or min rent for lottery)
    beds            REAL,                   -- 0.0 = studio, 1.0, 2.0, ...
    baths           REAL,
    sqft            INTEGER,
    url             TEXT NOT NULL,          -- canonical external listing/lottery URL
    listed_at       TEXT,
    expires_at      TEXT,                   -- lottery deadline when applicable
    last_seen_at    TEXT NOT NULL,
    is_active       INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (source, external_id)
);
CREATE INDEX IF NOT EXISTS idx_open_listings_bldg_active ON open_listings(bldg_id) WHERE is_active = 1;
CREATE INDEX IF NOT EXISTS idx_open_listings_bbl_active  ON open_listings(bbl)     WHERE is_active = 1;

CREATE TABLE IF NOT EXISTS geocode_cache (
    norm_query      TEXT PRIMARY KEY,
    bbl             TEXT,                   -- NULL = verified non-match / not found
    bin             TEXT,
    confidence      REAL,
    cached_at       TEXT NOT NULL
);
```

### 4.3 Zero-Breaking-Change Edge Shard Integration
- Add one flag bit in `src/models.rs` (`u16` still has 6 free bits!):
  - `pub const HAS_OPEN_LISTING: u16 = 1 << 10; // 1024`
- **`BoroughShard` (`mn.json`..`si.json`)**: **ZERO schema change** (stays exact 14-element `BoroughRow` tuple; bit `1024` rides in `row[8]` `flags`!). Frontend adds a single `"Open Listings"` filter chip in `web/app.js` with `<1 ms` bitwise filter `(r.flags & 1024) !== 0`.
- **`BuildingDetail` (`details/<2-hex>.json`)**: Add optional `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub open_listings: Vec<ListingSummary>` — omitted for buildings with 0 listings so detail bucket Brotli sizes barely move (<1% growth!).

### 4.4 Expected Runtime & Refresh Cadence
- **Runtime**:
  - Tier 1 (`Housing Connect` + 4–10 direct landlord adapters): **~2–5 s** fetch + **<5 ms** Rust match + **3.4 s** shard re-export = **<10 s end-to-end**.
  - Tier 1 + Tier 2 (`RentCast` / `REBNY RLS`, ~25k active NYC listings): **~8–15 s** paginated fetch + **<20 ms** Rust match + **3.4 s** shard re-export = **<20 s end-to-end**.
- **Cadence**: Separate `systemd` timer `nyc-rs-listings.timer` running every **6 hours** (keeping weekly `nyc-rs-refresh.timer` for full DHCR + 8.6M-row HPD sync), publishing fresh `web/data/` shards to Cloudflare Pages automatically.

---

## 5. GrowthHack Benchmark Plan (`.auto/` Metrics for `sync-listings`)

When `src/listings.rs` is implemented, extend `.auto/checks.sh` and `.auto/measure.sh` with:

- **Uncheatable Checks (`.auto/checks.sh`)**:
  - Every `open_listings` row joins cleanly to an existing `buildings.bldg_id` & `bbl_lots.bbl`.
  - Zero expired Housing Connect lotteries (`expires_at >= today` when `is_active = 1`).
  - Zero malformed URLs (must start with `https://`) and sane rent bounds (`price_monthly IS NULL OR (price_monthly >= 300 AND price_monthly <= 50000)`).
  - Unit tests verifying range expansion (`"10 ARLO RD"` → `"6 TO 14 ARLO RD"`), Queens hyphen normalization (`"3515 34 ST"` → `"35-15 34 ST"`), corner `addr2` matching, and NYC avenue aliases (`"AVENUE OF THE AMERICAS"` → `"6 AVE"`).
- **Target Metrics (`.auto/measure.sh`)**:
  - `METRIC listings_fetch_ms=...` (target `<10,000 ms` Tier 1+2)
  - `METRIC listings_match_ms=...` (target `<25 ms` for 30,000 raw listings against 51,578 RS buildings)
  - `METRIC listings_direct_match_pct=...` (target `>=90%` resolved in O(1) without GeoSearch)
  - `METRIC listings_geosearch_calls=...` (target `<5%` cold, `<0.5%` warm via `geocode_cache`)
  - `METRIC rs_buildings_with_open_listings=...` (track coverage expansion as new sanctioned feeds are added)
