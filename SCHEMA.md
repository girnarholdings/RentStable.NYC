# NYC Rent-Stabilized Livability Index — Canonical Schema & Data Contract

Single source of truth for `@ingester`, `@scorer`, `@frontend`, and `@verifier`.
All shared Rust domain types, serde shard structs, bitmask constants, and ID/BBL helpers live in [`src/models.rs`](src/models.rs) and [`src/db.rs`](src/db.rs).

---

## 1. Verified Live Raw Data Sources

### 1.1 NYC Rent Guidelines Board / DHCR 2025 PDF Building Lists
- **Discovery index page**: `https://rentguidelinesboard.cityofnewyork.us/resources/rent-stabilized-building-lists/`
  - Note: The RGB page links both the 5 current **2025** PDFs and an older `2022-DHCR-Staten-Island.pdf` historical link. Filter discovered URLs to the latest year (`2025-DHCR-Bldg-File-*.pdf`), falling back to `Borough::default_dhcr_pdf_url`:
    1. Manhattan (`1` / `mn`): `https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2026/11/2025-DHCR-Bldg-File-Manhattan.pdf` (HTTP 200)
    2. Bronx (`2` / `bx`): `https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2026/11/2025-DHCR-Bldg-File-Bronx.pdf` (HTTP 200)
    3. Brooklyn (`3` / `bk`): `https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2026/11/2025-DHCR-Bldg-File-Brooklyn.pdf` (HTTP 200)
    4. Queens (`4` / `qn`): `https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2026/11/2025-DHCR-Bldg-File-Queens.pdf` (HTTP 200)
    5. Staten Island (`5` / `si`): `https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2026/11/2025-DHCR-Bldg-File-Staten-Island.pdf` (HTTP 200, already downloaded to `data/raw/pdfs/2025-DHCR-Bldg-File-Staten-Island.pdf`)

### 1.2 `pdf-inspector` v1.27.1 Extraction Contract (CRITICAL)
- **DO NOT** use `pdf_inspector::process_pdf()` markdown output on DHCR PDFs — its table detector collapses vertical columns (`|ZIP 10301 10301...|`).
- **USE** `pdf_inspector::extract_text_with_positions(path)` (or `pdf_inspector::extract_text_with_positions_mem(&bytes)`), which returns `Result<Vec<pdf_inspector::TextItem>, pdf_inspector::PdfError>`.
- Every `TextItem` has `{ text: String, x: f32, y: f32, width: f32, height: f32, page: u32, .. }` (`page` is 1-indexed; `y` grows upward from bottom of page; rows sit ~`10.64 pt` apart vertically, so grouping items per page within `|y_a - y_b| < 3.5` cleanly isolates every single horizontal row).
- **Verified 14 Column Left-Edge X-Coordinates** (from `2025-DHCR-Bldg-File-Staten-Island.pdf`, landscape 792pt wide):

| Col # | Header | Exact `x` (pt) | Suggested X-Band `[min_x, max_x)` | Example Value |
|---:|---|---:|---|---|
| 0 | `ZIP` | `20.5` | `[0.0, 40.0)` | `"10301"` |
| 1 | `BLDGNO1` | `47.1` | `[40.0, 92.0)` | `"6 TO 14"`, `"235"`, `"35-15"` |
| 2 | `STREET1` | `98.8` | `[92.0, 166.0)` | `"ARLO"`, `"PORT RICHMOND"` |
| 3 | `STSUFX1` | `172.5` | `[166.0, 210.0)` | `"RD"`, `"AVE"`, `"ST"`, `"PL"` |
| 4 | `BLDGNO2` | `216.6` | `[210.0, 258.0)` | `"351"`, `"81 TO 85"` (optional) |
| 5 | `STREET2` | `264.5` | `[258.0, 307.0)` | `"WOODSTOCK"` (optional) |
| 6 | `STSUFX2` | `313.1` | `[307.0, 350.0)` | `"AVE"` (optional) |
| 7 | `CITY` | `357.2` | `[350.0, 403.0)` | `"STATEN ISLAND"`, `"FLUSHING"` |
| 8 | `COUNTY` | `409.6` | `[403.0, 446.0)` | `"60"`=BX, `"61"`=BK, `"62"`=MN, `"63"`=QN, `"64"`=SI |
| 9 | `STATUS1` | `453.0` | `[446.0, 522.0)` | `"MULTIPLE DWELLING A"`, `"MULTIPLE DWELLING B"` |
| 10 | `STATUS2` | `529.0` | `[522.0, 613.0)` | `"421-A (1-15)"`, `"J-51"`, `"GAR DEN COMPL EX"` (optional) |
| 11 | `STATUS3` | `620.2` | `[613.0, 698.0)` | `"ROOMING HOUSE"`, `"COOP/CONDO PLAN FILE"` (optional) |
| 12 | `BLOCK` | `705.3` | `[698.0, 738.0)` | `"595"`, `"1538"` |
| 13 | `LOT` | `744.8` | `[738.0, 800.0)` | `"15"`, `"21"` |

- **Verified PDF Gotchas to Handle in `src/dhcr.rs`**:
  1. Skip page title (`y > 574`, `"List of ... Buildings Containing Stabilized Units"`), column header row (`ZIP` / `BLDGNO1`), and page footer (`"Source: NYS Homes and Community Renewal..."` / `"Page X of Y"` / URL; valid data rows always have a 5-digit `ZIP` and numeric `BLOCK` > 0 & `LOT` > 0).
  2. **Proportional font kerning gaps**: e.g. `"GAR DEN COMPL EX"` -> normalize known status strings and call `models::parse_dhcr_status_flags(status1, status2, status3)` (which strips whitespace before matching).
  3. **Parent -> Sub-Parent Grouping**:
     - Multiple DHCR rows frequently share ONE `(borough, block, lot)` (e.g. Staten Island `BBL = 5005950015` has 25+ separate buildings `6 TO 14 ARLO RD`, `14 ARLO RD`, `22 ARLO RD`, ...).
     - Deduplicate rows per `bbl` by normalized `primary_address` (`"{BLDGNO1} {STREET1} {STSUFX1}"` trimmed, collapsing whitespace), sort unique buildings on each `bbl` lexicographically by `primary_address`, and assign 1-based `bldg_id = models::make_bldg_id(&bbl, seq)` (`"{bbl}-01"`, `"{bbl}-02"`, ...).
     - Store `dhcr_building_count = unique_buildings_on_lot.len() as u32` on `bbl_lots`.
     - Populate `secondary_address` on `buildings` when `BLDGNO2` or `STREET2` is non-empty (`"{BLDGNO2} {STREET2} {STSUFX2}"`).

---

### 1.3 Verified NYC Open Data (Socrata) Datasets & Exact Field Names
Base endpoint: `https://data.cityofnewyork.us/resource/<id>.csv` (or `.json`). Always use `$select=...` to avoid transferring unused columns!

1. **HPD Buildings (`kj4p-ruqc`, ~383k rows)**:
   - **Gotcha**: Has **NO `bbl` field**! Compose BBL via `models::parse_or_compose_bbl(None, Some(boroid), Some(block), Some(lot))`. Filter `$where=recordstatus='Active' AND block > 0 AND lot > 0`.
   - Exact fields: `buildingid`, `boroid` (`"1"`..`"5"`), `housenumber`, `lowhousenumber`, `highhousenumber`, `streetname`, `zip`, `block`, `lot`, `bin`, `legalstories`, `legalclassa` (Class A units), `legalclassb` (Class B SRO/rooming units), `registrationid`, `recordstatus`.
   - `residential_units = legalclassa.unwrap_or(0) + legalclassb.unwrap_or(0)` (when `> 0`).
2. **PLUTO (`64uk-42ks`, ~858k rows — lot-level enrichment for `yearbuilt`, `ownername`, `unitsres`)**:
   - **Gotcha**: Socrata formats PLUTO `bbl` with 8 decimal zeros (`"3061930039.00000000"`) and `numfloors` with decimals (`"3.0000000"`). `models::parse_or_compose_bbl(Some(bbl), ...)` strips `.00000000` automatically!
   - Exact fields: `bbl`, `unitsres`, `unitstotal`, `numfloors`, `yearbuilt`, `ownername`.
3. **HPD Violations (`wvxf-dwi5`, ~11.5M total; ~6.89M open or `inspectiondate >= '2020-01-01'`)**:
   - **Gotcha**: `bbl` is populated on 99.95% of recent/open rows, and `boroid`, `block`, `lot` are populated on 100%. Querying `bbl in (...)` batches (~200–250 BBLs per request concurrently across threads/tasks with `$where=(violationstatus='Open' OR inspectiondate>='2020-01-01') AND bbl in (...)`) fetches ONLY our ~45k rent-stabilized lots in ~180 compact CSV requests instead of scanning 11.5M citywide rows!
   - Exact fields: `violationid`, `buildingid`, `boroid`, `block`, `lot`, `bbl`, `housenumber`, `streetname`, `apartment`, `story`, `class` (`"A"`, `"B"`, `"C"`, `"I"`), `inspectiondate`, `approveddate`, `novissueddate`, `originalcorrectbydate`, `violationstatus` (`"Open"` / `"Close"`), `currentstatus`, `currentstatusdate`, `rentimpairing` (`"Y"` / `"N"`), `novdescription`.
4. **HPD Complaints & Problems (`ygpa-z7cr`, ~16.5M total; ~5.17M open or `received_date >= '2020-01-01'`)**:
   - **Gotcha**: Primary key per row is `problem_id` (`unique_key` is absent on 2026 rows; `complaint_id` groups multiple problems in one call). Has `bbl`, `borough`, `block`, `lot`. Same fast `bbl in (...)` batch CSV strategy works cleanly!
   - Exact fields: `problem_id`, `complaint_id`, `building_id`, `borough`, `house_number`, `street_name`, `post_code`, `block`, `lot`, `bbl`, `apartment`, `unit_type` (`"APARTMENT"`, `"BUILDING-WIDE"`, `"PUBLIC AREA"`), `type` (`"EMERGENCY"`, `"IMMEDIATE EMERGENCY"`, `"NON EMERGENCY"`), `major_category` (e.g. `"HEAT/HOT WATER"`, `"UNSANITARY CONDITION"`, `"WATER LEAK"`, `"PLUMBING"`, `"PAINT/PLASTER"`, `"ELECTRIC"`), `minor_category` (e.g. `"PESTS"`, `"MOLD"`, `"ENTIRE BUILDING"`), `problem_code` (e.g. `"NO HEAT"`, `"MICE"`, `"ROACHES"`), `received_date`, `complaint_status`, `problem_status` (`"OPEN"` / `"CLOSE"`), `problem_status_date`, `status_description`.
5. **HPD Bedbug Reporting (`wz6d-d3jb`, ~727k rows)**:
   - **CRITICAL TYPO IN NYC OPEN DATA**: Start date is `filing_period_start_date` (single `l`), end date is **`filling_period_end_date`** (**DOUBLE `l`**)!
   - Exact fields: `building_id`, `registration_id`, `borough`, `house_number`, `street_name`, `postcode`, `of_dwelling_units`, `infested_dwelling_unit_count`, `eradicated_unit_count`, `re_infested_dwelling_unit`, `filing_date`, `filing_period_start_date`, `filling_period_end_date`, `bin`, `bbl`.
6. **NY State Open Data MTA Subway Stations (`https://data.ny.gov/resource/39hk-dx4f.json?$limit=1000`, ~496 stations)**:
   - Exact fields: `stop_name`, `daytime_routes`, `gtfs_latitude`, `gtfs_longitude`.
   - Joined via Haversine distance (`sync-subway`) into `bbl_lots` (`subway_mask INTEGER DEFAULT 0`, `subway_station TEXT`, `subway_dist_mi REAL`): `subway_mask` unions all lines at stations within `0.5 mi` (~10 min walk), always including the closest station's lines even when `> 0.5 mi`.

---

## 2. Canonical IDs, Hierarchy & SQLite Schema (`data/nyc_rs.db`)

- **10-digit BBL**: `[1-5][0-9]{5}[0-9]{4}` (`1`=Manhattan, `2`=Bronx, `3`=Brooklyn, `4`=Queens, `5`=Staten Island + zero-padded 5-digit `block` + zero-padded 4-digit `lot`).
- **Hierarchy**:
  1. **Parent (`bbl_lots`)**: 1 row per unique 10-digit `bbl`.
  2. **Sub-Parent (`buildings`)**: `bldg_id = "{bbl}-{seq:02}"` (`"1015380021-01"`). Single-building lots have 1 row (`-01`); multi-building lots/complexes have `-01`, `-02`, ... matched to HPD `building_id` by normalized street + house number (falling back to the lot's sole building when `dhcr_building_count == 1`, or distributing/attaching lot-level events cleanly).
  3. **Child (`units`)**: `(bldg_id, unit_number)` rolled up from HPD violations & complaints where `apartment` is a real apartment token (exclude empty, `"BLDG"`, `"BUILDING"`, `"ALL"`, `"PUBLIC"`, `"BASEMENT"`, `"CELLAR"`, `"HALL"`, `"LOBBY"`, `"ROOF"`, `"SUPT"`).

All 11 tables (`bbl_lots` [including `lat`, `lon`, `neighborhood`], `buildings`, `units`, `hpd_violations`, `hpd_complaints`, `hpd_bedbugs`, `building_scores`, `scrape_runs`, `open_listings`, `geocode_cache`, `zip_rent_benchmarks`) and safe `ALTER TABLE` online migrations + WAL/index setup are implemented in [`src/db.rs`](src/db.rs).

### Module Entry Points (called by `src/main.rs`)
- `@ingester`:
  - `nyc_rs_index::dhcr::sync_dhcr(db_path: &Path, pdf_dir: &Path, force: bool) -> anyhow::Result<()>`
  - `nyc_rs_index::hpd::sync_hpd(db_path: &Path, since_year: u16, force: bool) -> anyhow::Result<()>`
  - `nyc_rs_index::listings::sync_listings(db_path: &Path, force: bool) -> anyhow::Result<()>`
- `@scorer`:
  - `nyc_rs_index::scoring::score_all(db_path: &Path) -> anyhow::Result<()>`
  - `nyc_rs_index::export::export_all(db_path: &Path, out_dir: &Path) -> anyhow::Result<()>`
  - `nyc_rs_index::server::serve(web_dir: &Path, host: &str, port: u16) -> anyhow::Result<()>`

---

## 3. Unified Filter & Signal Bitmask (`u16` `flags`)

Defined in `nyc_rs_index::models::flags` and stored in `building_scores.flags` and `BoroughRow.8`:

| Bit | Value | Constant | Meaning |
|---:|---:|---|---|
| `0` | `1` | `OPEN_C` | `open_c >= 1` (at least one open Class C immediately hazardous violation) |
| `1` | `2` | `HEAT` | Recent heat / hot-water issue |
| `2` | `4` | `PESTS` | Recent rats / mice / roaches / vermin issue |
| `3` | `8` | `BEDBUGS` | Recent bedbug infested units (`bedbug_infested_units >= 1`) |
| `4` | `16` | `MOLD_LEAD` | Recent mold or lead hazard issue |
| `5` | `32` | `STATUS_421A` | DHCR 421-a tax abatement |
| `6` | `64` | `STATUS_J51` | DHCR J-51 tax abatement |
| `7` | `128` | `MULTI_BLDG_LOT` | Parent BBL has `> 1` rent-stabilized buildings (`lot_bldgs > 1`) |
| `8` | `256` | `GARDEN_COMPLEX` | DHCR Garden Complex |
| `9` | `512` | `HOTEL_SRO` | DHCR Multiple Dwelling B / Hotel / Rooming House / SRO |
| `10` | `1024` | `HAS_OPEN_LISTING` | Building has `>= 1` active apartment/lottery listing in `open_listings` |

**Grade Bands** (`models::score_to_grade`):
- `A`: `88.0 ..= 100.0`
- `B`: `75.0 ..  88.0`
- `C`: `60.0 ..  75.0`
- `D`: `42.0 ..  60.0`
- `F`: ` 0.0 ..  42.0`

**Canonical 24-Bit Subway Line Bitmask** (`models::subway::SUBWAY_LINES`, `u32`, stored at `BoroughRow.21`):
- Ordered array (`bit i = 1u32 << i`):
  `0:"1"`, `1:"2"`, `2:"3"`, `3:"4"`, `4:"5"`, `5:"6"`, `6:"7"`, `7:"A"`, `8:"B"`, `9:"C"`, `10:"D"`, `11:"E"`, `12:"F"`, `13:"G"`, `14:"J"`, `15:"L"`, `16:"M"`, `17:"N"`, `18:"Q"`, `19:"R"`, `20:"S"`, `21:"W"`, `22:"Z"`, `23:"SIR"`.
- Shuttle normalization (`subway::line_to_bit`): `"GS"`, `"FS"`, `"H"`, `"SR"` -> `"S"`; `"SI"`, `"SIR"` -> `"SIR"`.

---

## 4. Edge JSON Shard Contract (`web/data/`)

All serde structs live in `src/models.rs` (`MetaFile`, `BoroughShard`, `BoroughRow`, `DetailShardMap` / `LotDetail`).

### 4.1 `web/data/meta.json` (`models::MetaFile`)
```json
{
  "generated_at": "2026-12-02T22:30:00Z",
  "dhcr_year": 2025,
  "totals": {
    "buildings": 46210,
    "lots": 43850,
    "estimated_units": 985400,
    "median_score": 81.4,
    "mean_score": 76.2,
    "grades": { "a": 18200, "b": 12400, "c": 8100, "d": 4900, "f": 2610 },
    "open_c_total": 68420,
    "heat_buildings": 9410,
    "pest_buildings": 11230,
    "bedbug_buildings": 2180,
    "open_listings_count": 64,
    "buildings_with_listings": 28
  },
  "boroughs": {
    "mn": {
      "code": "mn",
      "id": 1,
      "name": "Manhattan",
      "shard": "mn.json",
      "buildings": 13400,
      "lots": 12950,
      "estimated_units": 312000,
      "median_score": 82.5,
      "mean_score": 78.1,
      "grades": { "a": 5600, "b": 3800, "c": 2200, "d": 1200, "f": 600 },
      "open_c_total": 14200,
      "heat_buildings": 2300,
      "pest_buildings": 2900,
      "bedbug_buildings": 540,
      "open_listings_count": 32,
      "buildings_with_listings": 14,
      "top_buildings": [
        { "id": "1015380021-01", "bbl": "1015380021", "addr": "235 EAST 92 ST", "zip": "10128", "boro": "mn", "units": 48, "score": 100.0, "grade": "A", "open_c": 0, "flags": 0 }
      ],
      "worst_buildings": []
    }
  }
}
```
Keys in `boroughs` are `"mn"`, `"bx"`, `"bk"`, `"qn"`, `"si"`. `top_buildings` has up to 20 highest-scoring buildings in that borough (preferring buildings with known registered units >= 6 so real multi-family buildings headline the leaderboard); `worst_buildings` has up to 20 lowest-scoring buildings.

### 4.2 `web/data/<boro>.json` (`mn.json`, `bx.json`, `bk.json`, `qn.json`, `si.json` — `models::BoroughShard`)
Compact 22-element positional tuple rows (`BoroughRow`) + deduplicated `neighborhoods` lookup table for `<10ms` `JSON.parse`, `<2ms` landmark/subway filtering, and compact Brotli shards:
```json
{
  "boro": "mn",
  "boro_id": 1,
  "columns": [
    "id", "bbl", "addr", "addr2", "zip", "units", "score", "grade", "flags",
    "open_c", "heat", "pests", "bedbugs", "lot_bldgs",
    "rent_min", "rent_max", "rent_source", "nbhd_idx", "lat_e4", "lon_e4", "beds_mask", "subway_mask"
  ],
  "neighborhoods": ["", "Chelsea", "East Village", "Upper East Side", "Upper West Side"],
  "rows": [
    ["1015380021-01", "1015380021", "235 EAST 92 ST", "", "10128", 48, 88.5, "A", 0, 0, 0, 0, 0, 1, 2950, 3680, 3, 3, 407821, -739514, 6, 262200]
  ]
}
```
**Neighborhood Lookup Convention**:
- `neighborhoods[0]` is ALWAYS `""` (Unknown / unmapped).
- `neighborhoods[1..]` are the sorted unique neighborhood names in that borough (`shard.neighborhoods[row[17]]`).

**Exact Positional Indices (`row[0..21]`)**:
- `row[0]`: `id` (`string`, e.g. `"1015380021-01"`)
- `row[1]`: `bbl` (`string`, 10-digit BBL)
- `row[2]`: `addr` (`string`, primary street address)
- `row[3]`: `addr2` (`string`, secondary/corner street address, `""` if none)
- `row[4]`: `zip` (`string`, 5-digit ZIP)
- `row[5]`: `units` (`number`, registered residential units, `0` if unknown)
- `row[6]`: `score` (`number`, `0.0..=100.0` rounded to 1 decimal place)
- `row[7]`: `grade` (`string`, `"A" | "B" | "C" | "D" | "F"`)
- `row[8]`: `flags` (`number`, `u16` bitmask per Section 3)
- `row[9]`: `open_c` (`number`, currently open Class C violations)
- `row[10]`: `heat` (`number`, recent heat/hot-water complaints)
- `row[11]`: `pests` (`number`, recent pest/rats/mice/roaches complaints)
- `row[12]`: `bedbugs` (`number`, recent bedbug infested dwelling units)
- `row[13]`: `lot_bldgs` (`number`, total rent-stabilized sub-buildings on parent BBL)
- `row[14]`: `rent_min` (`number`, monthly USD min rent estimate; `0` when `rent_source === 0`)
- `row[15]`: `rent_max` (`number`, monthly USD max rent estimate; `0` when `rent_source === 0`)
- `row[16]`: `rent_source` (`number`, `models::rent_source`: `0`=none, `1`=live_listing, `2`=last_seen_listing, `3`=zip_benchmark)
- `row[17]`: `nbhd_idx` (`number`, `u16` index into `shard.neighborhoods`; `0` = Unknown/`""`)
- `row[18]`: `lat_e4` (`number`, `Math.round(lat * 10000)` e.g. `407821` = `40.7821°N`, ~11m precision; `0` if missing)
- `row[19]`: `lon_e4` (`number`, `Math.round(lon * 10000)` e.g. `-739514` = `-73.9514°W`, ~8m precision; `0` if missing)
- `row[20]`: `beds_mask` (`number`, `u8` bitmask `models::beds_mask`: `1`=Studio, `2`=1BR, `4`=2BR, `8`=3BR+; `6`=`1–2BR` ZIP benchmark; `0`=unknown)
- `row[21]`: `subway_mask` (`number`, 24-bit `u32` bitmask `models::subway`: bit `i = 1 << i` into `["1","2","3","4","5","6","7","A","B","C","D","E","F","G","J","L","M","N","Q","R","S","W","Z","SIR"]`; `0` if unmapped)

### 4.3 `web/data/details/<2-hex-prefix>.json` (`00.json`..`ff.json` — `models::DetailShardMap`)
256 bucket files keyed by 10-digit parent `bbl` so clicking any building loads its entire parent BBL, all sibling sub-buildings on the lot, reported apartment/unit breakdown, and recent violations/complaints in one tiny (~15–40 KB Brotli) cacheable request.

**Exact Bucket Selector (Bit-Identical in Rust & Vanilla JS)**:
- Rust: `nyc_rs_index::models::detail_bucket_hex(bbl)`
- JavaScript (`web/app.js`):
```js
function detailBucketHex(bbl) {
  let h = 0x811c9dc5;
  for (let i = 0; i < bbl.length; i++) {
    h ^= bbl.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  const folded = (h ^ (h >>> 8) ^ (h >>> 16) ^ (h >>> 24)) & 0xff;
  return folded.toString(16).padStart(2, '0');
}
```
- **Verified Test Vectors**:
  - `detailBucketHex("1015380021") === "51"` -> `web/data/details/51.json`
  - `detailBucketHex("5005950015") === "d6"` -> `web/data/details/d6.json`
  - `detailBucketHex("3013610043") === "cc"` -> `web/data/details/cc.json`

**Document Shape of `web/data/details/<prefix>.json`**:
```json
{
  "1015380021": {
    "bbl": "1015380021",
    "boro": "mn",
    "boro_id": 1,
    "block": 1538,
    "lot": 21,
    "zip": "10128",
    "city": "MANHATTAN",
    "neighborhood": "Upper East Side",
    "lat": 40.7821,
    "lon": -73.9514,
    "year_built": 1928,
    "owner": "235 E 92 LLC",
    "lot_units_res": 48,
    "closest_subway": {
      "station": "96 St",
      "lines": ["4", "5", "6", "Q"],
      "dist_mi": 0.24,
      "walk_min": 5
    },
    "buildings": [
      {
        "id": "1015380021-01",
        "addr": "235 EAST 92 ST",
        "zip": "10128",
        "hpd_building_id": 1065,
        "bin": "1089874",
        "hpd_url": "https://hpdonline.nyc.gov/hpdonline/building/1065/overview",
        "units": 48,
        "effective_units": 48,
        "stories": 6,
        "statuses": ["MULTIPLE DWELLING A"],
        "score": 88.5,
        "grade": "A",
        "borough_rank": 1420,
        "city_rank": 4812,
        "flags": 0,
        "breakdown": {
          "heat_score": 8.8,
          "pest_score": 8.7,
          "hazard_score": 9.0,
          "responsiveness_score": 9.0
        },
        "counts": {
          "open_a": 1,
          "open_b": 1,
          "open_c": 0,
          "total_violations": 6,
          "total_complaints": 4,
          "heat_recent": 1,
          "pests_recent": 1,
          "mold_recent": 0,
          "bedbug_infested_units": 0
        },
        "rent_estimate": {
          "min": 2950,
          "max": 3680,
          "source": "zip_est",
          "label": "HUD FY2025 SAFMR · ZIP 10128 (1–2 BR)"
        },
        "open_listings": [
          {
            "id": "hc-4210",
            "source": "housing_connect",
            "kind": "lottery",
            "unit": "235 East 92nd Apartments",
            "beds": 1.0,
            "rent": 1650,
            "summary": "Studio–2 BR · 60–130% AMI",
            "url": "https://housingconnect.nyc.gov/PublicWeb/details/4210",
            "deadline": "2027-01-15"
          }
        ],
        "apartments": [
          {
            "unit": "4A",
            "story": "4",
            "open_v": 1,
            "class_c": 0,
            "total_v": 2,
            "complaints": 2,
            "heat": 1,
            "pests": 1,
            "last_date": "2026-10-14",
            "flags": 6
          }
        ],
        "recent_violations": [
          {
            "id": 19501940,
            "class": "B",
            "status": "Open",
            "date": "2026-11-12",
            "apt": "4A",
            "desc": "REPAIR THE LEAKY AND/OR DEFECTIVE FAUCETS AT SINK IN THE KITCHEN"
          }
        ],
        "recent_complaints": [
          {
            "id": 29580699,
            "status": "OPEN",
            "date": "2026-11-28",
            "apt": "4A",
            "category": "UNSANITARY CONDITION / PESTS",
            "code": "ROACHES"
          }
        ],
        "bedbug_filings": [
          {
            "period_start": "2023-11-01",
            "period_end": "2024-10-31",
            "infested": 0,
            "eradicated": 0,
            "reinfested": 0
          }
        ]
      }
    ]
  }
}
```
*(Note: Optional `Option<T>` fields with `None` are omitted in JSON via `#[serde(skip_serializing_if = "Option::is_none")]`; cap `apartments` to top ~50 by severity, `recent_violations` to top ~15 prioritizing Open Class C -> Open B -> newest, and `recent_complaints` to top ~15 newest so every bucket stays ~10–40 KB Brotli.)*
