use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Canonical NYC Borough codes (BBL leading digit `1..=5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum Borough {
    Manhattan = 1,
    Bronx = 2,
    Brooklyn = 3,
    Queens = 4,
    StatenIsland = 5,
}

impl Borough {
    pub const ALL: [Borough; 5] = [
        Borough::Manhattan,
        Borough::Bronx,
        Borough::Brooklyn,
        Borough::Queens,
        Borough::StatenIsland,
    ];

    pub fn id(self) -> u8 {
        self as u8
    }

    pub fn code(self) -> &'static str {
        match self {
            Borough::Manhattan => "mn",
            Borough::Bronx => "bx",
            Borough::Brooklyn => "bk",
            Borough::Queens => "qn",
            Borough::StatenIsland => "si",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Borough::Manhattan => "Manhattan",
            Borough::Bronx => "Bronx",
            Borough::Brooklyn => "Brooklyn",
            Borough::Queens => "Queens",
            Borough::StatenIsland => "Staten Island",
        }
    }

    pub fn shard_filename(self) -> &'static str {
        match self {
            Borough::Manhattan => "mn.json",
            Borough::Bronx => "bx.json",
            Borough::Brooklyn => "bk.json",
            Borough::Queens => "qn.json",
            Borough::StatenIsland => "si.json",
        }
    }

    pub fn default_dhcr_pdf_url(self) -> &'static str {
        match self {
            Borough::Manhattan => {
                "https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2026/11/2025-DHCR-Bldg-File-Manhattan.pdf"
            }
            Borough::Bronx => {
                "https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2026/11/2025-DHCR-Bldg-File-Bronx.pdf"
            }
            Borough::Brooklyn => {
                "https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2026/11/2025-DHCR-Bldg-File-Brooklyn.pdf"
            }
            Borough::Queens => {
                "https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2026/11/2025-DHCR-Bldg-File-Queens.pdf"
            }
            Borough::StatenIsland => {
                "https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2026/11/2025-DHCR-Bldg-File-Staten-Island.pdf"
            }
        }
    }

    pub fn from_id(id: u8) -> Option<Self> {
        match id {
            1 => Some(Borough::Manhattan),
            2 => Some(Borough::Bronx),
            3 => Some(Borough::Brooklyn),
            4 => Some(Borough::Queens),
            5 => Some(Borough::StatenIsland),
            _ => None,
        }
    }

    /// Parses borough from Socrata names, 2-letter codes, digit strings, or DHCR county codes.
    pub fn parse_str(raw: &str) -> Option<Self> {
        let s = raw.trim().to_ascii_uppercase();
        match s.as_str() {
            "1" | "MN" | "MANHATTAN" | "NEW YORK" | "62" => Some(Borough::Manhattan),
            "2" | "BX" | "BRONX" | "THE BRONX" | "60" => Some(Borough::Bronx),
            "3" | "BK" | "BROOKLYN" | "KINGS" | "61" => Some(Borough::Brooklyn),
            "4" | "QN" | "QUEENS" | "63" => Some(Borough::Queens),
            "5" | "SI" | "STATEN ISLAND" | "RICHMOND" | "64" => Some(Borough::StatenIsland),
            _ => None,
        }
    }
}

/// Unified filter & badge bitmask (`u16`) shared across SQLite `building_scores.flags`,
/// compact borough shard `row[8]`, and frontend JS filter chips.
pub mod flags {
    /// Building has >= 1 currently open Class C (immediately hazardous) violation.
    pub const OPEN_C: u16 = 1 << 0; // 1
    /// Building has recent heat or hot-water complaints/violations.
    pub const HEAT: u16 = 1 << 1; // 2
    /// Building has recent rats, mice, roaches, or vermin complaints/violations.
    pub const PESTS: u16 = 1 << 2; // 4
    /// Building has >= 1 bedbug-infested dwelling unit in recent filings.
    pub const BEDBUGS: u16 = 1 << 3; // 8
    /// Building has recent mold or lead-paint complaints/violations.
    pub const MOLD_LEAD: u16 = 1 << 4; // 16
    /// DHCR status includes 421-a tax abatement.
    pub const STATUS_421A: u16 = 1 << 5; // 32
    /// DHCR status includes J-51 tax abatement/rehab.
    pub const STATUS_J51: u16 = 1 << 6; // 64
    /// Parent BBL has > 1 rent-stabilized building entry (multi-building lot / complex).
    pub const MULTI_BLDG_LOT: u16 = 1 << 7; // 128
    /// DHCR status includes GARDEN COMPLEX.
    pub const GARDEN_COMPLEX: u16 = 1 << 8; // 256
    /// DHCR status includes MULTIPLE DWELLING B / HOTEL / ROOMING HOUSE / SRO.
    pub const HOTEL_SRO: u16 = 1 << 9; // 512
    /// Building currently has >= 1 active apartment/lottery listing in `open_listings`.
    pub const HAS_OPEN_LISTING: u16 = 1 << 10; // 1024

    /// Mask of regulatory status bits populated during DHCR ingestion (`buildings.status_flags`).
    pub const DHCR_MASK: u16 = STATUS_421A | STATUS_J51 | GARDEN_COMPLEX | HOTEL_SRO;
}

/// Compact `u8` provenance code for `BoroughRow.16` (`rent_source`).
pub mod rent_source {
    pub const NONE: u8 = 0;
    pub const LIVE_LISTING: u8 = 1;
    pub const LAST_SEEN_LISTING: u8 = 2;
    pub const ZIP_BENCHMARK: u8 = 3;

    pub fn code_str(src: u8) -> &'static str {
        match src {
            LIVE_LISTING => "live",
            LAST_SEEN_LISTING => "last_seen",
            ZIP_BENCHMARK => "zip_est",
            _ => "none",
        }
    }
}

/// Bedroom availability bitmask (`u8`) stored at `BoroughRow.20` (`beds_mask`).
pub mod beds_mask {
    pub const NONE: u8 = 0;
    pub const STUDIO: u8 = 1 << 0; // 1 (<= 0.5 BR)
    pub const BR1: u8 = 1 << 1; // 2 (<= 1.5 BR)
    pub const BR2: u8 = 1 << 2; // 4 (<= 2.5 BR)
    pub const BR3_PLUS: u8 = 1 << 3; // 8 (> 2.5 BR)
    pub const ZIP_DEFAULT_1_2BR: u8 = BR1 | BR2; // 6
}

/// Canonical 24-bit `u32` bitmask for all NYC MTA Subway & Staten Island Railway lines (`BoroughRow.21`).
pub mod subway {
    pub const SUBWAY_LINES: [&str; 24] = [
        "1", "2", "3", "4", "5", "6", "7", "A", "B", "C", "D", "E", "F", "G", "J", "L", "M", "N",
        "Q", "R", "S", "W", "Z", "SIR",
    ];

    /// Maps a raw MTA GTFS / NY Open Data route token to its canonical 24-bit line bit (`1u32 << i`).
    /// Normalizes shuttle aliases (`"GS"`, `"FS"`, `"H"`, `"SR"` -> `"S"`), Staten Island Railway
    /// (`"SI"`, `"SIR"` -> `"SIR"`), and express diamond variants (`"5X"` -> `"5"`, `"6X"` -> `"6"`, `"7X"` -> `"7"`, `"FX"` -> `"F"`).
    pub fn line_to_bit(s: &str) -> u32 {
        let tok = s.trim().to_ascii_uppercase();
        let canon = match tok.as_str() {
            "GS" | "FS" | "H" | "SR" | "S" => "S",
            "SI" | "SIR" | "STATEN ISLAND RAILWAY" => "SIR",
            "5X" => "5",
            "6X" => "6",
            "7X" => "7",
            "FX" => "F",
            other => other,
        };
        for (i, &line) in SUBWAY_LINES.iter().enumerate() {
            if line == canon {
                return 1u32 << i;
            }
        }
        0
    }

    /// Encodes a whitespace/comma/slash-delimited route string (e.g. `"N Q R W 4 5 6 L"`) into a 24-bit `u32` mask.
    pub fn routes_str_to_mask(routes: &str) -> u32 {
        let mut mask = 0u32;
        for tok in routes.split(|c: char| c.is_whitespace() || c == ',' || c == '/' || c == '-') {
            if !tok.is_empty() {
                mask |= line_to_bit(tok);
            }
        }
        mask
    }

    /// Decodes a 24-bit `subway_mask` into canonical `SUBWAY_LINES` order (`Vec<String>`).
    pub fn mask_to_lines(mask: u32) -> Vec<String> {
        let mut out = Vec::new();
        for (i, &line) in SUBWAY_LINES.iter().enumerate() {
            if (mask & (1u32 << i)) != 0 {
                out.push(line.to_string());
            }
        }
        out
    }
}

/// Computes `beds_mask` (`1=Studio, 2=1BR, 4=2BR, 8=3BR+`) from an iterator of `f32` bedroom counts.
pub fn beds_mask_from_iter<I>(beds: I) -> u8
where
    I: IntoIterator<Item = f32>,
{
    let mut mask = 0u8;
    for b in beds {
        if !b.is_finite() || b < 0.0 {
            continue;
        }
        if b <= 0.5 {
            mask |= beds_mask::STUDIO;
        } else if b <= 1.5 {
            mask |= beds_mask::BR1;
        } else if b <= 2.5 {
            mask |= beds_mask::BR2;
        } else {
            mask |= beds_mask::BR3_PLUS;
        }
    }
    mask
}

/// Extracts DHCR regulatory status bitflags from STATUS1/STATUS2/STATUS3 text,
/// tolerating intra-word PDF kerning spaces (e.g. `"GAR DEN COMPL EX"`).
pub fn parse_dhcr_status_flags(status1: &str, status2: Option<&str>, status3: Option<&str>) -> u16 {
    let mut bits = 0u16;
    for raw in [Some(status1), status2, status3].into_iter().flatten() {
        let compact: String = raw
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_uppercase();
        if compact.contains("421-A") || compact.contains("421A") {
            bits |= flags::STATUS_421A;
        }
        if compact.contains("J-51") || compact.contains("J51") {
            bits |= flags::STATUS_J51;
        }
        if compact.contains("GARDENCOMPLEX") {
            bits |= flags::GARDEN_COMPLEX;
        }
        if compact.contains("MULTIPLEDWELLINGB")
            || compact.contains("HOTEL")
            || compact.contains("ROOMINGHOUSE")
            || compact.contains("SRO")
        {
            bits |= flags::HOTEL_SRO;
        }
    }
    bits
}

/// Normalizes `(borough_id, block, lot)` into a canonical 10-digit NYC BBL (`[1-5][0-9]{5}[0-9]{4}`).
/// Returns `None` if `borough_id` is outside `1..=5`, `block` is `0` or `> 99_999`, or `lot` is `0` or `> 9_999`.
pub fn normalize_bbl(borough_id: u8, block: u32, lot: u32) -> Option<String> {
    if !(1..=5).contains(&borough_id) || block == 0 || block > 99_999 || lot == 0 || lot > 9_999 {
        return None;
    }
    Some(format!("{borough_id}{block:05}{lot:04}"))
}

/// Parses a canonical 10-digit BBL from a raw Socrata `bbl` string (handling PLUTO's
/// `"3061930039.00000000"` decimal suffix), falling back to `(boro, block, lot)` when `bbl` is null/empty.
pub fn parse_or_compose_bbl(
    raw_bbl: Option<&str>,
    raw_boro: Option<&str>,
    raw_block: Option<&str>,
    raw_lot: Option<&str>,
) -> Option<String> {
    if let Some(b) = raw_bbl {
        let core = b.trim().split('.').next().unwrap_or("").trim();
        if core.len() == 10 && core.bytes().all(|c| c.is_ascii_digit()) {
            let boro = core.as_bytes()[0] - b'0';
            let block: u32 = core[1..6].parse().ok()?;
            let lot: u32 = core[6..10].parse().ok()?;
            if let Some(valid) = normalize_bbl(boro, block, lot) {
                return Some(valid);
            }
        }
    }
    let boro = Borough::parse_str(raw_boro?)?.id();
    let block: u32 = raw_block?.trim().parse().ok()?;
    let lot: u32 = raw_lot?.trim().parse().ok()?;
    normalize_bbl(boro, block, lot)
}

/// Deterministic sub-parent building ID (`"{bbl}-{seq:02}"`, 1-indexed) for buildings on a parent BBL.
pub fn make_bldg_id(bbl: &str, seq_one_based: usize) -> String {
    format!("{bbl}-{seq_one_based:02}")
}

/// Canonical HPD Online URL for a building (`building_id` direct overview when known, else BBL search).
pub fn make_hpd_url(hpd_building_id: Option<i64>, _bbl: &str) -> String {
    match hpd_building_id {
        Some(id) if id > 0 => format!("https://hpdonline.nyc.gov/hpdonline/building/{id}/overview"),
        _ => "https://hpdonline.nyc.gov/hpdonline/".to_string(),
    }
}

/// Computes lowercase hex SHA-256 digest of `bytes` (for PDF change detection in `scrape_runs`).
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

/// Deterministic 2-hex-character shard bucket (`"00"`..`"ff"`) from a 10-digit `bbl`.
///
/// Uses 32-bit FNV-1a over the ASCII bytes of `bbl`, XOR-folded to 8 bits.
/// Identical 5-line implementation in JS (`Math.imul(h, 0x01000193)`).
pub fn detail_bucket_hex(bbl: &str) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for &b in bbl.as_bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    let folded = (h ^ (h >> 8) ^ (h >> 16) ^ (h >> 24)) & 0xff;
    format!("{folded:02x}")
}

/// Maps a 0..=100 Livability Score to its letter grade (`A`..`F`).
///
/// Grade bands:
/// - `A`: `score >= 88.0`
/// - `B`: `75.0 <= score < 88.0`
/// - `C`: `60.0 <= score < 75.0`
/// - `D`: `42.0 <= score < 60.0`
/// - `F`: `score < 42.0`
pub fn score_to_grade(score: f64) -> &'static str {
    if score >= 88.0 {
        "A"
    } else if score >= 75.0 {
        "B"
    } else if score >= 60.0 {
        "C"
    } else if score >= 42.0 {
        "D"
    } else {
        "F"
    }
}

// ============================================================================
// SQLite Relational Domain Models
// ============================================================================

/// Parent level: one row per unique 10-digit NYC tax lot (`bbl_lots`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BblLot {
    pub bbl: String,
    pub borough: u8,
    pub block: u32,
    pub lot: u32,
    pub zipcode: String,
    pub city: String,
    pub dhcr_building_count: u32,
    pub pluto_units_res: Option<u32>,
    pub pluto_units_total: Option<u32>,
    pub year_built: Option<u16>,
    pub owner_name: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub neighborhood: Option<String>,
    pub updated_at: String,
}

/// Sub-parent level: individual rent-stabilized building address on a parent BBL (`buildings`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Building {
    pub bldg_id: String,
    pub bbl: String,
    pub borough: u8,
    pub hpd_building_id: Option<i64>,
    pub bin: Option<String>,
    pub house_num1: String,
    pub street1: String,
    pub primary_address: String,
    pub secondary_address: Option<String>,
    pub zipcode: String,
    pub status1: String,
    pub status2: Option<String>,
    pub status3: Option<String>,
    pub status_flags: u16,
    pub residential_units: Option<u32>,
    pub stories: Option<u16>,
    pub year_built: Option<u16>,
    pub owner_name: Option<String>,
}

/// Child level: reported apartment/unit under a building (`units`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnitRecord {
    pub bbl: String,
    pub bldg_id: String,
    pub unit_number: String,
    pub story: Option<String>,
    pub violation_count: u32,
    pub open_violation_count: u32,
    pub class_c_count: u32,
    pub complaint_count: u32,
    pub heat_complaint_count: u32,
    pub pest_complaint_count: u32,
    pub mold_leak_count: u32,
    pub last_event_date: Option<String>,
    pub issue_flags: u16,
}

/// HPD Violation record (`hpd_violations`, source dataset `wvxf-dwi5`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HpdViolation {
    pub violation_id: i64,
    pub bbl: String,
    pub bldg_id: Option<String>,
    pub hpd_building_id: Option<i64>,
    pub apartment: Option<String>,
    pub story: Option<String>,
    pub class: String,
    pub inspection_date: Option<String>,
    pub approved_date: Option<String>,
    pub nov_issued_date: Option<String>,
    pub original_correct_by_date: Option<String>,
    pub status: String,
    pub current_status: Option<String>,
    pub current_status_date: Option<String>,
    pub rent_impairing: bool,
    pub nov_description: String,
}

/// HPD Complaint Problem record (`hpd_complaints`, source dataset `ygpa-z7cr`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HpdComplaint {
    pub problem_id: i64,
    pub complaint_id: i64,
    pub bbl: String,
    pub bldg_id: Option<String>,
    pub hpd_building_id: Option<i64>,
    pub apartment: Option<String>,
    pub unit_type: Option<String>,
    pub urgency_type: Option<String>,
    pub major_category: String,
    pub minor_category: Option<String>,
    pub problem_code: Option<String>,
    pub received_date: String,
    pub status: String,
    pub status_date: Option<String>,
    pub status_description: Option<String>,
}

/// HPD Bedbug Annual Filing record (`hpd_bedbugs`, source dataset `wz6d-d3jb`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HpdBedbug {
    pub bedbug_key: String,
    pub bbl: String,
    pub bldg_id: Option<String>,
    pub hpd_building_id: Option<i64>,
    pub dwelling_units: Option<u32>,
    pub infested_units: u32,
    pub eradicated_units: u32,
    pub reinfested_units: u32,
    pub filing_date: Option<String>,
    pub period_start: String,
    pub period_end: Option<String>,
}

/// Computed Livability Score & Misery Breakdown (`building_scores`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildingScore {
    pub bldg_id: String,
    pub bbl: String,
    pub borough: u8,
    pub effective_units: u32,
    pub score: f64,
    pub grade: String,
    pub penalty_heat: f64,
    pub penalty_pests: f64,
    pub penalty_hazards: f64,
    pub penalty_persistence: f64,
    pub open_a: u32,
    pub open_b: u32,
    pub open_c: u32,
    pub total_violations: u32,
    pub heat_complaints_recent: u32,
    pub pest_complaints_recent: u32,
    pub mold_complaints_recent: u32,
    pub total_complaints: u32,
    pub bedbug_infested_units: u32,
    pub flags: u16,
    pub borough_rank: u32,
    pub city_rank: u32,
    pub scored_at: String,
}

/// Provenance & SHA-256 change-detection log (`scrape_runs`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScrapeRun {
    pub run_key: String,
    pub source_url: String,
    pub sha256: Option<String>,
    pub row_count: u64,
    pub status: String,
    pub finished_at: String,
    pub notes: Option<String>,
}

/// Active or historical apartment/lottery listing matched to a rent-stabilized building (`open_listings`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenListing {
    /// Unique ID within `source` (e.g. Housing Connect `lottery_id` or landlord unit slug).
    pub listing_id: String,
    /// Connector key (`"housing_connect"`, `"stuytown"`, `"tfc"`, `"brodsky"`, `"rudin"`, etc.).
    pub source: String,
    /// `"lottery"` or `"rental"`.
    pub listing_type: String,
    /// Matched 10-digit parent BBL (`bbl_lots.bbl`).
    pub bbl: String,
    /// Matched sub-parent `buildings.bldg_id` (`"{bbl}-{seq:02}"`).
    pub bldg_id: String,
    /// Street address or lottery development name.
    pub address: String,
    /// Apartment/unit identifier (e.g. `"4A"`) or lottery title/unit label.
    pub unit: Option<String>,
    /// Bedroom count (`0.0` = Studio, `1.0` = 1 BR, `2.0` = 2 BR; `None` when multi-band lottery).
    pub bedrooms: Option<f32>,
    /// Monthly rent in USD (or minimum lottery rent when known).
    pub monthly_rent: Option<u32>,
    /// Optional human-readable AMI / unit-mix / fee summary.
    pub summary: Option<String>,
    /// Canonical `https://...` direct listing or lottery URL.
    pub url: String,
    /// Lottery deadline or listing expiration (`YYYY-MM-DD`) when applicable.
    pub deadline: Option<String>,
    /// ISO-8601 UTC timestamp when first observed.
    pub first_seen_at: String,
    /// ISO-8601 UTC timestamp when most recently observed active.
    pub last_seen_at: String,
    /// Whether this listing is currently active (`true` = active).
    pub is_active: bool,
}

/// Cached NYC Planning Labs GeoSearch v2 resolution (`geocode_cache`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeocodeCacheEntry {
    pub norm_query: String,
    pub bbl: Option<String>,
    pub bin: Option<String>,
    pub confidence: Option<f64>,
    pub cached_at: String,
}

/// Official NYC 5-digit ZIP code monthly rent benchmark (`zip_rent_benchmarks`, HUD SAFMR / Census ACS).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZipRentBenchmark {
    pub zip: String,
    pub rent_studio: Option<u32>,
    pub rent_1br: Option<u32>,
    pub rent_2br: Option<u32>,
    pub rent_3br: Option<u32>,
    pub source: String,
    pub updated_at: String,
}

// ============================================================================
// Edge JSON Shard Contract Structs (`web/data/*`)
// ============================================================================

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GradeCounts {
    pub a: u32,
    pub b: u32,
    pub c: u32,
    pub d: u32,
    pub f: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeaderboardEntry {
    pub id: String,
    pub bbl: String,
    pub addr: String,
    pub zip: String,
    pub boro: String,
    pub units: u32,
    pub score: f32,
    pub grade: String,
    pub open_c: u32,
    pub flags: u16,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AggregateStats {
    pub buildings: u32,
    pub lots: u32,
    pub estimated_units: u32,
    pub median_score: f32,
    pub mean_score: f32,
    pub grades: GradeCounts,
    pub open_c_total: u32,
    pub heat_buildings: u32,
    pub pest_buildings: u32,
    pub bedbug_buildings: u32,
    #[serde(default)]
    pub open_listings_count: usize,
    #[serde(default)]
    pub buildings_with_listings: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoroughSummary {
    pub code: String,
    pub id: u8,
    pub name: String,
    pub shard: String,
    pub buildings: u32,
    pub lots: u32,
    pub estimated_units: u32,
    pub median_score: f32,
    pub mean_score: f32,
    pub grades: GradeCounts,
    pub open_c_total: u32,
    pub heat_buildings: u32,
    pub pest_buildings: u32,
    pub bedbug_buildings: u32,
    #[serde(default)]
    pub open_listings_count: usize,
    #[serde(default)]
    pub buildings_with_listings: usize,
    pub top_buildings: Vec<LeaderboardEntry>,
    pub worst_buildings: Vec<LeaderboardEntry>,
}

pub type BoroughMeta = BoroughSummary;

/// `web/data/meta.json` root document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaFile {
    pub generated_at: String,
    pub dhcr_year: u16,
    pub totals: AggregateStats,
    /// Keyed by `"mn"`, `"bx"`, `"bk"`, `"qn"`, `"si"`.
    pub boroughs: BTreeMap<String, BoroughSummary>,
}

/// Positional 22-element tuple struct serialized by `serde_json` as a compact JSON array:
/// `[id, bbl, addr, addr2, zip, units, score, grade, flags, open_c, heat, pests, bedbugs, lot_bldgs, rent_min, rent_max, rent_source, nbhd_idx, lat_e4, lon_e4, beds_mask, subway_mask]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoroughRow(
    pub String, // 0: id ("1015380021-01")
    pub String, // 1: bbl ("1015380021")
    pub String, // 2: addr ("235 EAST 92 ST")
    pub String, // 3: addr2 ("" or secondary street address)
    pub String, // 4: zip ("10128")
    pub u32,    // 5: units (registered residential units, 0 if unknown)
    pub f32,    // 6: score (0.0..=100.0 rounded to 1 decimal)
    pub String, // 7: grade ("A".."F")
    pub u16,    // 8: flags bitmask (models::flags::*)
    pub u32,    // 9: open_c (open Class C violations)
    pub u32,    // 10: heat (recent heat/hot-water complaints)
    pub u32,    // 11: pests (recent pest/vermin complaints)
    pub u32,    // 12: bedbugs (recent infested dwelling units)
    pub u16,    // 13: lot_bldgs (sub-buildings on parent BBL; >1 = multi-building lot)
    pub u32,    // 14: rent_min (monthly USD min rent estimate, 0 if unknown)
    pub u32,    // 15: rent_max (monthly USD max rent estimate, 0 if unknown)
    pub u8,     // 16: rent_source (0=none, 1=live_listing, 2=last_seen_listing, 3=zip_benchmark)
    pub u16,    // 17: nbhd_idx (index into BoroughShard.neighborhoods; 0 = Unknown / "")
    pub i32,    // 18: lat_e4 ((lat * 10_000.0).round() as i32, 0 if missing)
    pub i32,    // 19: lon_e4 ((lon * 10_000.0).round() as i32, 0 if missing)
    pub u8,     // 20: beds_mask (1=Studio, 2=1BR, 4=2BR, 8=3BR+; 0=unknown)
    pub u32,    // 21: subway_mask (24-bit MTA subway line bitmask, models::subway::*)
);

pub const BOROUGH_SHARD_COLUMNS: [&str; 22] = [
    "id",
    "bbl",
    "addr",
    "addr2",
    "zip",
    "units",
    "score",
    "grade",
    "flags",
    "open_c",
    "heat",
    "pests",
    "bedbugs",
    "lot_bldgs",
    "rent_min",
    "rent_max",
    "rent_source",
    "nbhd_idx",
    "lat_e4",
    "lon_e4",
    "beds_mask",
    "subway_mask",
];

/// `web/data/<boro>.json` (`mn.json`, `bx.json`, `bk.json`, `qn.json`, `si.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoroughShard {
    pub boro: String,
    pub boro_id: u8,
    pub columns: Vec<String>,
    /// Deduplicated per-borough neighborhood table (`index 0` is always `""` for Unknown).
    #[serde(default)]
    pub neighborhoods: Vec<String>,
    pub rows: Vec<BoroughRow>,
}

/// Positive `0.0..=10.0` Pillar Health Scores (`10.0` = spotless/clean, `0.0` = severe misery).
/// Composite score satisfies `score ≈ 3.0*heat_score + 3.0*pest_score + 2.5*hazard_score + 1.5*responsiveness_score`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoreBreakdown {
    pub heat_score: f32,
    pub pest_score: f32,
    pub hazard_score: f32,
    pub responsiveness_score: f32,
}

impl ScoreBreakdown {
    pub fn from_penalties(
        penalty_heat: f32,
        penalty_pests: f32,
        penalty_hazards: f32,
        penalty_persistence: f32,
    ) -> Self {
        let round1 = |v: f32| ((v.clamp(0.0, 10.0) * 10.0).round()) / 10.0;
        Self {
            heat_score: round1(10.0 * (1.0 - penalty_heat / 30.0)),
            pest_score: round1(10.0 * (1.0 - penalty_pests / 30.0)),
            hazard_score: round1(10.0 * (1.0 - penalty_hazards / 25.0)),
            responsiveness_score: round1(10.0 * (1.0 - penalty_persistence / 15.0)),
        }
    }
}

/// Building-level rent range / price provenance (`BuildingDetail.rent_estimate`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RentEstimate {
    pub min: u32,
    pub max: u32,
    /// `"live"` | `"last_seen"` | `"zip_est"`
    pub source: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueCounts {
    pub open_a: u32,
    pub open_b: u32,
    pub open_c: u32,
    pub total_violations: u32,
    pub total_complaints: u32,
    pub heat_recent: u32,
    pub pests_recent: u32,
    pub mold_recent: u32,
    pub bedbug_infested_units: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApartmentDetail {
    pub unit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub story: Option<String>,
    pub open_v: u32,
    pub class_c: u32,
    pub total_v: u32,
    pub complaints: u32,
    pub heat: u32,
    pub pests: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_date: Option<String>,
    pub flags: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ViolationSummary {
    pub id: i64,
    pub class: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apt: Option<String>,
    pub desc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComplaintSummary {
    pub id: i64,
    pub status: String,
    pub date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apt: Option<String>,
    pub category: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BedbugSummary {
    pub period_start: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period_end: Option<String>,
    pub infested: u32,
    pub eradicated: u32,
    pub reinfested: u32,
}

/// Compact open-listing item inside `BuildingDetail.open_listings` (`web/data/details/<hex>.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenListingDetail {
    pub id: String,
    pub source: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beds: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rent: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline: Option<String>,
}

impl From<&OpenListing> for OpenListingDetail {
    fn from(l: &OpenListing) -> Self {
        Self {
            id: l.listing_id.clone(),
            source: l.source.clone(),
            kind: l.listing_type.clone(),
            unit: l.unit.clone(),
            beds: l.bedrooms,
            rent: l.monthly_rent,
            summary: l.summary.clone(),
            url: l.url.clone(),
            deadline: l.deadline.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildingDetail {
    pub id: String,
    pub addr: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub addr2: Option<String>,
    pub zip: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hpd_building_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bin: Option<String>,
    pub hpd_url: String,
    pub units: u32,
    pub effective_units: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stories: Option<u16>,
    pub statuses: Vec<String>,
    pub score: f32,
    pub grade: String,
    pub borough_rank: u32,
    pub city_rank: u32,
    pub flags: u16,
    pub breakdown: ScoreBreakdown,
    pub counts: IssueCounts,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rent_estimate: Option<RentEstimate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_listings: Vec<OpenListingDetail>,
    pub apartments: Vec<ApartmentDetail>,
    pub recent_violations: Vec<ViolationSummary>,
    pub recent_complaints: Vec<ComplaintSummary>,
    pub bedbug_filings: Vec<BedbugSummary>,
}

/// Closest MTA subway station & walking distance summary (`LotDetail.closest_subway`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubwaySummary {
    pub station: String,
    pub lines: Vec<String>,
    pub dist_mi: f32,
    pub walk_min: u16,
}

/// Entry inside `web/data/details/<2-hex-prefix>.json` (root is `BTreeMap<String, LotDetail>` keyed by 10-digit `bbl`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LotDetail {
    pub bbl: String,
    pub boro: String,
    pub boro_id: u8,
    pub block: u32,
    pub lot: u32,
    pub zip: String,
    pub city: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub neighborhood: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lon: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year_built: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lot_units_res: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closest_subway: Option<SubwaySummary>,
    pub buildings: Vec<BuildingDetail>,
}

pub type DetailShardMap = BTreeMap<String, LotDetail>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_and_parse_bbl() {
        assert_eq!(normalize_bbl(1, 1538, 21).as_deref(), Some("1015380021"));
        assert_eq!(normalize_bbl(5, 595, 15).as_deref(), Some("5005950015"));
        assert_eq!(normalize_bbl(0, 595, 15), None);
        assert_eq!(normalize_bbl(6, 595, 15), None);
        assert_eq!(normalize_bbl(1, 0, 15), None);
        assert_eq!(normalize_bbl(1, 595, 0), None);

        // PLUTO decimal format
        assert_eq!(
            parse_or_compose_bbl(Some("3061930039.00000000"), None, None, None).as_deref(),
            Some("3061930039")
        );
        // Fallback composition when bbl is null
        assert_eq!(
            parse_or_compose_bbl(None, Some("BROOKLYN"), Some("3031"), Some("15")).as_deref(),
            Some("3030310015")
        );
        assert_eq!(
            parse_or_compose_bbl(Some(""), Some("4"), Some("339"), Some("4")).as_deref(),
            Some("4003390004")
        );
    }

    #[test]
    fn test_dhcr_status_flags_with_kerning_spaces() {
        let f = parse_dhcr_status_flags(
            "MULTIPLE DWELLING A",
            Some("GAR DEN COMPL EX"),
            Some("421-A (1-15)"),
        );
        assert_ne!(f & flags::GARDEN_COMPLEX, 0);
        assert_ne!(f & flags::STATUS_421A, 0);
        assert_eq!(f & flags::STATUS_J51, 0);
    }

    #[test]
    fn test_detail_bucket_hex_vectors() {
        let b1 = detail_bucket_hex("1015380021");
        let b2 = detail_bucket_hex("5005950015");
        let b3 = detail_bucket_hex("3013610043");
        println!("VECTORS: 1015380021={b1}, 5005950015={b2}, 3013610043={b3}");
        assert_eq!(b1.len(), 2);
        assert_eq!(b2.len(), 2);
        assert!(b1.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(b1, detail_bucket_hex("1015380021"));

        let row = BoroughRow(
            "1015380021-01".into(),
            "1015380021".into(),
            "235 EAST 92 ST".into(),
            "".into(),
            "10128".into(),
            48,
            88.5,
            "A".into(),
            0,
            0,
            0,
            0,
            0,
            1,
            2800,
            3600,
            rent_source::ZIP_BENCHMARK,
            1,
            407821,
            -739514,
            beds_mask::ZIP_DEFAULT_1_2BR,
            subway::routes_str_to_mask("4 5 6 Q"),
        );
        let json = serde_json::to_string(&row).unwrap();
        assert!(json.starts_with("[\"1015380021-01\",\"1015380021\","));
        assert_eq!(BOROUGH_SHARD_COLUMNS.len(), 22);
        assert_eq!(BOROUGH_SHARD_COLUMNS[21], "subway_mask");

        let usq_mask = subway::routes_str_to_mask("4 5 6 L N Q R W");
        assert_eq!(
            subway::mask_to_lines(usq_mask),
            vec!["4", "5", "6", "L", "N", "Q", "R", "W"]
        );
        assert_eq!(subway::line_to_bit("GS"), subway::line_to_bit("S"));
        assert_eq!(subway::line_to_bit("FS"), subway::line_to_bit("S"));
        assert_eq!(subway::line_to_bit("H"), subway::line_to_bit("S"));
        assert_eq!(subway::line_to_bit("SR"), subway::line_to_bit("S"));
        assert_eq!(subway::line_to_bit("SI"), subway::line_to_bit("SIR"));
        assert_eq!(subway::line_to_bit("SIR"), 1u32 << 23);
        assert_eq!(subway::line_to_bit("1"), 1u32 << 0);
        assert_eq!(subway::line_to_bit("UNKNOWN"), 0);

        assert_eq!(beds_mask_from_iter([0.0, 1.0, 2.0, 3.0]), 1 | 2 | 4 | 8);
        assert_eq!(beds_mask_from_iter([0.5, 2.5]), 1 | 4);
        assert_eq!(beds_mask_from_iter(std::iter::empty()), 0);

        let bd = ScoreBreakdown::from_penalties(0.0, 15.0, 25.0, 3.0);
        assert_eq!(bd.heat_score, 10.0);
        assert_eq!(bd.pest_score, 5.0);
        assert_eq!(bd.hazard_score, 0.0);
        assert_eq!(bd.responsiveness_score, 8.0);
    }

    #[test]
    fn test_grade_bands() {
        assert_eq!(score_to_grade(100.0), "A");
        assert_eq!(score_to_grade(88.0), "A");
        assert_eq!(score_to_grade(87.9), "B");
        assert_eq!(score_to_grade(75.0), "B");
        assert_eq!(score_to_grade(60.0), "C");
        assert_eq!(score_to_grade(42.0), "D");
        assert_eq!(score_to_grade(41.9), "F");
        assert_eq!(score_to_grade(0.0), "F");

        assert_eq!(
            make_hpd_url(Some(1065), "1000010001"),
            "https://hpdonline.nyc.gov/hpdonline/building/1065/overview"
        );
        assert_eq!(
            make_hpd_url(None, "1000010001"),
            "https://hpdonline.nyc.gov/hpdonline/"
        );
    }
}
