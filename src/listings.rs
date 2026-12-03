use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use chrono::Utc;
use regex::Regex;
use rusqlite::Connection;
use serde::Deserialize;
use tokio::sync::Semaphore;

use crate::db;
use crate::models::{
    Borough, GeocodeCacheEntry, OpenListing, ScrapeRun, ZipRentBenchmark, parse_or_compose_bbl,
};

const HC_LOTTERIES_URL: &str = "https://data.cityofnewyork.us/resource/vy5i-a666.json";
const HC_BUILDINGS_URL: &str = "https://data.cityofnewyork.us/resource/nibs-na6y.json";
const STUYTOWN_API_URL: &str = "https://units.stuytown.com/api/units?itemsOnPage=500";
const BRODSKY_RENTALS_URL: &str = "https://brodsky.com/rentals";
const ROCKROSE_AVAIL_URL: &str = "https://rockrose.com/availabilities/";
const STONEHENGE_AVAIL_URL: &str = "https://www.stonehengenyc.com/apartments";
const RELATED_NYC_URL: &str = "https://www.relatedrentals.com/apartment-rentals/new-york-city";
const RENTCAST_API_URL: &str = "https://api.rentcast.io/v1/listings/rental/long-term";
const RENTCAST_PAGE_LIMIT: usize = 500;
const DEFAULT_RENTCAST_MAX_CALLS: usize = 1;
const HARD_MAX_RENTCAST_CALLS: usize = 25;
const DEFAULT_RENTCAST_DAYS_OLD: u32 = 1;
const RENTCAST_ROLLING_TTL_DAYS: i64 = 14;
const NYC_CENTER_LAT: &str = "40.7306";
const NYC_CENTER_LON: &str = "-73.9352";
const NYC_RADIUS_MILES: &str = "16";
const ZILLOW_ZORI_CSV_URL: &str =
    "https://files.zillowstatic.com/research/public_csvs/zori/Zip_zori_uc_sfrcondomfr_sm_month.csv";
const GEOSEARCH_URL: &str = "https://geosearch.planninglabs.nyc/v2/search";

// ============================================================================
// Raw Listing & Modular ListingSource Trait
// ============================================================================

#[derive(Debug, Clone)]
pub struct RawListing {
    pub listing_id: String,
    pub source: String,
    pub listing_type: String, // "lottery" | "rental"
    pub direct_bbl: Option<String>,
    pub hpd_building_id: Option<i64>,
    pub borough_hint: Option<u8>,
    pub zip_hint: Option<String>,
    pub address: String,
    pub unit: Option<String>,
    pub bedrooms: Option<f32>,
    pub monthly_rent: Option<u32>,
    pub summary: Option<String>,
    pub url: String,
    pub deadline: Option<String>,
}

pub trait ListingSource: Send + Sync {
    fn source_key(&self) -> &'static str;
    fn fetch_active<'a>(
        &'a self,
        client: &'a reqwest::Client,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RawListing>>> + Send + 'a>>;
}

// ============================================================================
// O(1) In-Memory NYC Rent-Stabilized Address-to-BBL Index
// ============================================================================

#[derive(Debug, Clone)]
struct IndexedBuilding {
    bldg_id: String,
    bbl: String,
    house_num1: String,
    street1: String,
}

#[derive(Debug, Default)]
pub struct RsAddressIndex {
    by_bbl: HashMap<String, Vec<IndexedBuilding>>,
    by_hpd_id: HashMap<i64, (String, String)>,
    /// `(borough_id, norm_house_num, norm_street) -> (bbl, bldg_id)`
    by_boro_addr: HashMap<(u8, String, String), (String, String)>,
    /// `(zip5, norm_house_num, norm_street) -> (bbl, bldg_id)`
    by_zip_addr: HashMap<(String, String, String), (String, String)>,
    /// Unambiguous `(norm_house_num, norm_street) -> Option<(bbl, bldg_id)>` (`None` = collision across boroughs)
    by_any_addr: HashMap<(String, String), Option<(String, String)>>,
}

impl RsAddressIndex {
    pub fn load_from_db(conn: &Connection) -> Result<Self> {
        let mut stmt = conn.prepare(
            "SELECT bldg_id, bbl, borough, hpd_building_id, house_num1, street1, secondary_address, zipcode
             FROM buildings",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u8>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
            ))
        })?;

        let mut idx = Self::default();
        for row in rows {
            let (bldg_id, bbl, boro, hpd_id, house_num1, street1, secondary_address, zipcode) =
                row?;
            idx.insert_building(
                bldg_id,
                bbl,
                boro,
                hpd_id,
                &house_num1,
                &street1,
                secondary_address.as_deref(),
                &zipcode,
            );
        }
        Ok(idx)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_building(
        &mut self,
        bldg_id: String,
        bbl: String,
        boro: u8,
        hpd_id: Option<i64>,
        house_num1: &str,
        street1: &str,
        secondary_address: Option<&str>,
        zipcode: &str,
    ) {
        let target = (bbl.clone(), bldg_id.clone());
        if let Some(hid) = hpd_id {
            self.by_hpd_id.entry(hid).or_insert_with(|| target.clone());
        }
        self.by_bbl
            .entry(bbl.clone())
            .or_default()
            .push(IndexedBuilding {
                bldg_id,
                bbl,
                house_num1: house_num1.to_string(),
                street1: street1.to_string(),
            });

        self.index_house_and_street(boro, zipcode, house_num1, street1, &target);

        if let Some(addr2) = secondary_address
            && let Some((h2, s2)) = split_address_line(addr2)
        {
            self.index_house_and_street(boro, zipcode, &h2, &s2, &target);
        }
    }

    fn index_house_and_street(
        &mut self,
        boro: u8,
        zipcode: &str,
        raw_house: &str,
        raw_street: &str,
        target: &(String, String),
    ) {
        let norm_street = normalize_street_name(raw_street);
        if norm_street.is_empty() {
            return;
        }
        let houses = expand_house_variants(raw_house);
        let zip5 = zipcode.trim().to_string();

        for h in houses {
            self.by_boro_addr
                .entry((boro, h.clone(), norm_street.clone()))
                .or_insert_with(|| target.clone());

            if zip5.len() == 5 {
                self.by_zip_addr
                    .entry((zip5.clone(), h.clone(), norm_street.clone()))
                    .or_insert_with(|| target.clone());
            }

            self.by_any_addr
                .entry((h, norm_street.clone()))
                .and_modify(|slot| {
                    if let Some(existing) = slot
                        && existing.0 != target.0
                    {
                        *slot = None; // ambiguous across boroughs
                    }
                })
                .or_insert_with(|| Some(target.clone()));
        }
    }

    /// Resolves a `RawListing` in O(1) without network I/O.
    /// Returns `Some((bbl, bldg_id))` on direct BBL, HPD ID, or canonical address match.
    pub fn resolve_direct(&self, raw: &RawListing) -> Option<(String, String)> {
        // Step 1a: Direct HPD building_id
        if let Some(hid) = raw.hpd_building_id
            && let Some(hit) = self.by_hpd_id.get(&hid)
        {
            return Some(hit.clone());
        }

        // Step 1b: Direct 10-digit BBL
        if let Some(bbl) = &raw.direct_bbl
            && let Some(hit) = self.resolve_bbl_to_bldg(bbl, &raw.address)
        {
            return Some(hit);
        }

        // Step 2: Canonicalized O(1) address lookup
        let (raw_house, raw_street) = split_address_line(&raw.address)?;
        let norm_street = normalize_street_name(&raw_street);
        if norm_street.is_empty() {
            return None;
        }
        let houses = expand_house_variants(&raw_house);
        let boro = raw
            .borough_hint
            .or_else(|| raw.zip_hint.as_deref().and_then(borough_from_zip));

        for h in &houses {
            if let Some(b) = boro
                && let Some(hit) = self.by_boro_addr.get(&(b, h.clone(), norm_street.clone()))
            {
                return Some(hit.clone());
            }
            if let Some(zip) = &raw.zip_hint
                && let Some(hit) =
                    self.by_zip_addr
                        .get(&(zip.clone(), h.clone(), norm_street.clone()))
            {
                return Some(hit.clone());
            }
            if let Some(Some(hit)) = self.by_any_addr.get(&(h.clone(), norm_street.clone())) {
                return Some(hit.clone());
            }
        }
        None
    }

    /// Maps a matched 10-digit BBL to its best sub-parent `bldg_id` on that lot.
    pub fn resolve_bbl_to_bldg(&self, bbl: &str, address_hint: &str) -> Option<(String, String)> {
        let candidates = self.by_bbl.get(bbl)?;
        if candidates.len() == 1 {
            let c = &candidates[0];
            return Some((c.bbl.clone(), c.bldg_id.clone()));
        }
        if let Some((raw_h, raw_s)) = split_address_line(address_hint) {
            let norm_h_set: HashSet<String> = expand_house_variants(&raw_h).into_iter().collect();
            let norm_s = normalize_street_name(&raw_s);
            let mut best = &candidates[0];
            let mut best_score = -1i32;
            for c in candidates {
                let mut sc = 0i32;
                let c_houses = expand_house_variants(&c.house_num1);
                if c_houses.iter().any(|ch| norm_h_set.contains(ch)) {
                    sc += 100;
                }
                if normalize_street_name(&c.street1) == norm_s {
                    sc += 50;
                }
                if sc > best_score {
                    best_score = sc;
                    best = c;
                }
            }
            return Some((best.bbl.clone(), best.bldg_id.clone()));
        }
        let first = &candidates[0];
        Some((first.bbl.clone(), first.bldg_id.clone()))
    }
}

// ============================================================================
// Address Canonicalization Helpers
// ============================================================================

/// Splits `"253 West 72nd Street"` or `"41-15 34th St"` or `"6 TO 14 ARLO RD"` into `(house, street)`.
pub(crate) fn split_address_line(raw: &str) -> Option<(String, String)> {
    // Strip trailing ", New York, NY 10023" if present.
    let head = raw.split(',').next()?.trim();
    let tokens: Vec<&str> = head.split_whitespace().collect();
    if tokens.len() < 2 {
        return None;
    }
    // Check for range form: `<num> TO <num> <street...>`
    if tokens.len() >= 4
        && tokens[1].eq_ignore_ascii_case("TO")
        && starts_with_digit(tokens[0])
        && starts_with_digit(tokens[2])
    {
        let house = format!("{} TO {}", tokens[0], tokens[2]);
        let street = tokens[3..].join(" ");
        return Some((house, street));
    }
    if !starts_with_digit(tokens[0]) {
        return None;
    }
    Some((tokens[0].to_string(), tokens[1..].join(" ")))
}

fn starts_with_digit(s: &str) -> bool {
    s.bytes().next().is_some_and(|b| b.is_ascii_digit())
}

/// Expands a raw house number into canonical lookup variants:
/// - `"6 TO 14"` -> `["6", "8", "10", "12", "14", "6-14"]` (same-parity bounded range)
/// - `"41-15"` / `"041-015"` -> `["41-15", "4115"]` (Queens hyphenated + compact)
/// - `"0235"` -> `["235"]`
pub(crate) fn expand_house_variants(raw: &str) -> Vec<String> {
    let up = raw.trim().to_ascii_uppercase();
    if up.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();

    // Range form: "6 TO 14"
    if let Some((a, b)) = up.split_once(" TO ") {
        let a_clean = strip_leading_zeros_token(a.trim());
        let b_clean = strip_leading_zeros_token(b.trim());
        if let (Ok(lo), Ok(hi)) = (a_clean.parse::<u32>(), b_clean.parse::<u32>()) {
            let (start, end) = if lo <= hi { (lo, hi) } else { (hi, lo) };
            let step = if (end - start) % 2 == 0 { 2 } else { 1 };
            let mut cur = start;
            let mut count = 0usize;
            while cur <= end && count < 40 {
                out.push(cur.to_string());
                cur = cur.saturating_add(step);
                count += 1;
            }
            if !out.contains(&end.to_string()) {
                out.push(end.to_string());
            }
            out.push(format!("{start}-{end}"));
            return out;
        }
    }

    // Queens / hyphenated form: "41-15" or "041-015"
    if let Some((left, right)) = up.split_once('-') {
        let l = strip_leading_zeros_token(left.trim());
        let r = strip_leading_zeros_token(right.trim());
        if !l.is_empty() && !r.is_empty() {
            out.push(format!("{l}-{r}"));
            // Also index compact form without hyphen for listings that drop the dash
            if l.bytes().all(|b| b.is_ascii_digit()) && r.bytes().all(|b| b.is_ascii_digit()) {
                out.push(format!("{l}{r}"));
            }
            return out;
        }
    }

    out.push(strip_leading_zeros_token(&up));
    out
}

fn strip_leading_zeros_token(s: &str) -> String {
    let trimmed = s.trim_start_matches('0');
    if trimmed.is_empty() && !s.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Canonicalizes NYC street names:
/// - Uppercase ASCII, strip punctuation, collapse spaces
/// - Strip ordinals (`42ND` -> `42`, `1ST` -> `1`, `3RD` -> `3`)
/// - Canonicalize spelled-out NYC avenues (`FIRST`..`TWELFTH` -> `1`..`12`)
/// - Canonicalize directionals (`WEST` -> `W`, `EAST` -> `E`) and suffixes (`STREET` -> `ST`, `AVENUE` -> `AVE`)
/// - Map NYC avenue aliases (`AVE OF THE AMERICAS` -> `6 AVE`, `CENTRAL PARK W` -> `CPW`, etc.)
pub(crate) fn normalize_street_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c.is_ascii_whitespace() {
                c.to_ascii_uppercase()
            } else {
                ' '
            }
        })
        .collect();

    let mut tokens: Vec<String> = cleaned
        .split_whitespace()
        .map(|tok| {
            let no_ord = strip_ordinal_suffix(tok);
            match no_ord.as_str() {
                "EAST" => "E".to_string(),
                "WEST" => "W".to_string(),
                "NORTH" => "N".to_string(),
                "SOUTH" => "S".to_string(),
                "STREET" | "STR" => "ST".to_string(),
                "AVENUE" | "AV" => "AVE".to_string(),
                "BOULEVARD" => "BLVD".to_string(),
                "PLACE" => "PL".to_string(),
                "PARKWAY" => "PKWY".to_string(),
                "ROAD" => "RD".to_string(),
                "DRIVE" => "DR".to_string(),
                "COURT" => "CT".to_string(),
                "TERRACE" => "TER".to_string(),
                "LANE" => "LN".to_string(),
                "CONCOURSE" => "CONC".to_string(),
                "SQUARE" => "SQ".to_string(),
                "PLAZA" => "PLZ".to_string(),
                "CIRCLE" => "CIR".to_string(),
                "SAINT" => "ST".to_string(),
                "FORT" => "FT".to_string(),
                "MOUNT" => "MT".to_string(),
                "FIRST" => "1".to_string(),
                "SECOND" => "2".to_string(),
                "THIRD" => "3".to_string(),
                "FOURTH" => "4".to_string(),
                "FIFTH" => "5".to_string(),
                "SIXTH" => "6".to_string(),
                "SEVENTH" => "7".to_string(),
                "EIGHTH" => "8".to_string(),
                "NINTH" => "9".to_string(),
                "TENTH" => "10".to_string(),
                "ELEVENTH" => "11".to_string(),
                "TWELFTH" => "12".to_string(),
                _ => no_ord,
            }
        })
        .collect();

    // Remove trailing "NYC" / "NY" if accidentally included
    while tokens
        .last()
        .is_some_and(|t| t == "NY" || t == "NYC" || t == "MANHATTAN" || t == "BROOKLYN")
    {
        tokens.pop();
    }

    let joined = tokens.join(" ");
    match joined.as_str() {
        "AVE OF THE AMERICAS" | "AVENUE OF THE AMERICAS" => "6 AVE".to_string(),
        "ADAM CLAYTON POWELL JR BLVD" | "ADAM CLAYTON POWELL BLVD" => "7 AVE".to_string(),
        "FREDERICK DOUGLASS BLVD" => "8 AVE".to_string(),
        "MALCOLM X BLVD" => "LENOX AVE".to_string(),
        "FASHION AVE" => "7 AVE".to_string(),
        "CENTRAL PARK W" => "CPW".to_string(),
        _ => joined,
    }
}

fn strip_ordinal_suffix(tok: &str) -> String {
    for suf in ["ST", "ND", "RD", "TH"] {
        if let Some(prefix) = tok.strip_suffix(suf)
            && !prefix.is_empty()
            && prefix.bytes().all(|b| b.is_ascii_digit())
        {
            return prefix.to_string();
        }
    }
    tok.to_string()
}

pub(crate) fn borough_from_zip(zip: &str) -> Option<u8> {
    let z: u32 = zip.trim().parse().ok()?;
    match z {
        10001..=10292 => Some(1),                 // Manhattan
        10301..=10314 => Some(5),                 // Staten Island
        10451..=10475 => Some(2),                 // Bronx
        11201..=11256 => Some(3),                 // Brooklyn
        11004..=11109 | 11351..=11697 => Some(4), // Queens
        _ => None,
    }
}

// ============================================================================
// Connector 1: NYC Open Data Housing Connect (`vy5i-a666` ⋈ `nibs-na6y`)
// ============================================================================

struct HousingConnectSource;

#[derive(Debug, Deserialize)]
struct HcLotteryRow {
    lottery_id: Option<String>,
    lottery_name: Option<String>,
    lottery_end_date: Option<String>,
    unit_count: Option<String>,
    unit_distribution_studio: Option<String>,
    unit_distribution_1bed: Option<String>,
    unit_distribution_2bed: Option<String>,
    unit_distribution_3bed: Option<String>,
    applied_income_ami_extremely_low: Option<String>,
    applied_income_ami_very_low: Option<String>,
    applied_income_ami_low: Option<String>,
    applied_income_ami_moderate: Option<String>,
    applied_income_ami_middle: Option<String>,
    borough: Option<String>,
    postcode: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HcBuildingRow {
    lottery_id: Option<String>,
    hc_building_id: Option<String>,
    hpd_building_id: Option<String>,
    house_number: Option<String>,
    street_name: Option<String>,
    borough: Option<String>,
    address_zipcode: Option<String>,
    address_bbl: Option<String>,
    unit_count: Option<String>,
}

impl ListingSource for HousingConnectSource {
    fn source_key(&self) -> &'static str {
        "housing_connect"
    }

    fn fetch_active<'a>(
        &'a self,
        client: &'a reqwest::Client,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RawListing>>> + Send + 'a>> {
        Box::pin(async move {
            let today = Utc::now().format("%Y-%m-%d").to_string();
            let where_clause =
                format!("lottery_status='Active' AND lottery_end_date >= '{today}T00:00:00.000'");
            let lotteries: Vec<HcLotteryRow> = client
                .get(HC_LOTTERIES_URL)
                .query(&[("$where", where_clause), ("$limit", "1000".to_string())])
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;

            if lotteries.is_empty() {
                return Ok(Vec::new());
            }

            let mut lottery_map: HashMap<String, &HcLotteryRow> = HashMap::new();
            let mut ids = Vec::new();
            for l in &lotteries {
                if let Some(id) = l
                    .lottery_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    lottery_map.insert(id.to_string(), l);
                    ids.push(format!("'{id}'"));
                }
            }

            let bldg_where = format!("lottery_id in ({})", ids.join(","));
            let hc_bldgs: Vec<HcBuildingRow> = client
                .get(HC_BUILDINGS_URL)
                .query(&[("$where", bldg_where), ("$limit", "5000".to_string())])
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;

            Ok(parse_housing_connect_rows(&lotteries, &hc_bldgs, &today))
        })
    }
}

fn parse_housing_connect_rows(
    lotteries: &[HcLotteryRow],
    hc_bldgs: &[HcBuildingRow],
    today: &str,
) -> Vec<RawListing> {
    let mut by_id: HashMap<&str, &HcLotteryRow> = HashMap::new();
    for l in lotteries {
        if let Some(id) = l
            .lottery_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            by_id.insert(id, l);
        }
    }

    let mut out = Vec::new();
    let mut seen_ids = HashSet::new();

    for b in hc_bldgs {
        let Some(lid) = b.lottery_id.as_deref().map(str::trim) else {
            continue;
        };
        let Some(lot) = by_id.get(lid) else {
            continue;
        };
        let deadline = lot
            .lottery_end_date
            .as_deref()
            .and_then(|s| s.get(0..10))
            .map(str::to_string);
        if let Some(dl) = &deadline
            && dl.as_str() < today
        {
            continue;
        }

        let hc_bid = b.hc_building_id.as_deref().unwrap_or("0").trim();
        let listing_id = format!("hc-{lid}-{hc_bid}");
        if !seen_ids.insert(listing_id.clone()) {
            continue;
        }

        let bbl = parse_or_compose_bbl(b.address_bbl.as_deref(), None, None, None);
        let hpd_building_id = b
            .hpd_building_id
            .as_deref()
            .and_then(|s| s.trim().parse::<i64>().ok());
        let boro = b
            .borough
            .as_deref()
            .or(lot.borough.as_deref())
            .and_then(Borough::parse_str)
            .map(Borough::id);
        let zip = b
            .address_zipcode
            .as_deref()
            .or(lot.postcode.as_deref())
            .map(|s| s.trim().to_string())
            .filter(|s| s.len() == 5);

        let address = match (
            b.house_number
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            b.street_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        ) {
            (Some(h), Some(s)) => format!("{h} {s}"),
            _ => lot
                .lottery_name
                .clone()
                .unwrap_or_else(|| format!("Housing Connect Lottery #{lid}")),
        };

        let unit_mix = format_hc_summary(lot, b.unit_count.as_deref());
        let title = lot
            .lottery_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|n| format!("Lottery: {n}"));

        out.push(RawListing {
            listing_id,
            source: "housing_connect".to_string(),
            listing_type: "lottery".to_string(),
            direct_bbl: bbl,
            hpd_building_id,
            borough_hint: boro,
            zip_hint: zip,
            address,
            unit: title,
            bedrooms: None,
            monthly_rent: None,
            summary: Some(unit_mix),
            url: format!("https://housingconnect.nyc.gov/PublicWeb/details/{lid}"),
            deadline,
        });
    }
    out
}

fn format_hc_summary(lot: &HcLotteryRow, bldg_units: Option<&str>) -> String {
    let mut parts = Vec::new();
    let total = bldg_units
        .or(lot.unit_count.as_deref())
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0);
    if total > 0 {
        parts.push(format!("{total} affordable units"));
    }
    let mut mix = Vec::new();
    for (label, val) in [
        ("Studio", &lot.unit_distribution_studio),
        ("1BR", &lot.unit_distribution_1bed),
        ("2BR", &lot.unit_distribution_2bed),
        ("3BR", &lot.unit_distribution_3bed),
    ] {
        if let Some(n) = val.as_deref().and_then(|s| s.trim().parse::<u32>().ok())
            && n > 0
        {
            mix.push(format!("{n}×{label}"));
        }
    }
    if !mix.is_empty() {
        parts.push(mix.join(", "));
    }
    let mut amis = Vec::new();
    for (label, val) in [
        ("Ext-Low AMI", &lot.applied_income_ami_extremely_low),
        ("Very-Low AMI", &lot.applied_income_ami_very_low),
        ("Low AMI", &lot.applied_income_ami_low),
        ("Moderate AMI", &lot.applied_income_ami_moderate),
        ("Middle AMI", &lot.applied_income_ami_middle),
    ] {
        if val
            .as_deref()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .is_some_and(|n| n > 0)
        {
            amis.push(label);
        }
    }
    if !amis.is_empty() {
        parts.push(amis.join(" / "));
    }
    if parts.is_empty() {
        "NYC Housing Connect Lottery".to_string()
    } else {
        parts.join(" · ")
    }
}

// ============================================================================
// Connector 2: StuyTown / Peter Cooper Village (`units.stuytown.com/api/units`)
// ============================================================================

struct StuyTownSource;

#[derive(Debug, Deserialize)]
struct StuyTownResponse {
    #[serde(rename = "unitModels", default)]
    unit_models: Vec<StuyTownUnit>,
}

#[derive(Debug, Deserialize)]
struct StuyTownUnit {
    #[serde(rename = "unitSpk")]
    unit_spk: Option<String>,
    #[serde(rename = "unitNumber")]
    unit_number: Option<String>,
    bedrooms: Option<f32>,
    bathrooms: Option<f32>,
    price: Option<f64>,
    sqft: Option<u32>,
    #[serde(rename = "isAvailable")]
    is_available: Option<bool>,
    building: Option<StuyTownBuilding>,
    property: Option<StuyTownProperty>,
}

#[derive(Debug, Deserialize)]
struct StuyTownBuilding {
    address: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StuyTownProperty {
    name: Option<String>,
}

impl ListingSource for StuyTownSource {
    fn source_key(&self) -> &'static str {
        "stuytown"
    }

    fn fetch_active<'a>(
        &'a self,
        client: &'a reqwest::Client,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RawListing>>> + Send + 'a>> {
        Box::pin(async move {
            let body = client
                .get(STUYTOWN_API_URL)
                .header("Accept", "application/json")
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?;
            parse_stuytown_json(&body)
        })
    }
}

pub(crate) fn parse_stuytown_json(json_text: &str) -> Result<Vec<RawListing>> {
    let parsed: StuyTownResponse =
        serde_json::from_str(json_text).context("failed to parse StuyTown JSON")?;
    let mut out = Vec::new();
    for u in parsed.unit_models {
        if u.is_available == Some(false) {
            continue;
        }
        let Some(spk) = u
            .unit_spk
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(addr) = u
            .building
            .as_ref()
            .and_then(|b| b.address.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let rent = u
            .price
            .map(|p| p.round() as u32)
            .filter(|&r| (300..=50_000).contains(&r));

        let mut summary_parts = Vec::new();
        if let Some(prop) = u.property.as_ref().and_then(|p| p.name.as_deref()) {
            summary_parts.push(prop.trim().to_string());
        }
        if let Some(sqft) = u.sqft.filter(|&s| s > 0) {
            summary_parts.push(format!("{sqft} sqft"));
        }
        if let Some(ba) = u.bathrooms.filter(|&b| b > 0.0) {
            summary_parts.push(format!("{ba:.0} BA"));
        }
        summary_parts.push("No-fee direct landlord".to_string());

        out.push(RawListing {
            listing_id: spk.to_string(),
            source: "stuytown".to_string(),
            listing_type: "rental".to_string(),
            direct_bbl: None,
            hpd_building_id: None,
            borough_hint: Some(1), // Manhattan
            zip_hint: Some("10009".to_string()),
            address: addr.to_string(),
            unit: u
                .unit_number
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            bedrooms: u.bedrooms,
            monthly_rent: rent,
            summary: Some(summary_parts.join(" · ")),
            url: format!("https://www.stuytown.com/nyc-apartments-for-rent/unit?unitSpk={spk}"),
            deadline: None,
        });
    }
    Ok(out)
}

// ============================================================================
// Connector 3: The Brodsky Organization (`brodsky.com/rentals` SSR JSON)
// ============================================================================

struct BrodskySource;

#[derive(Debug, Deserialize)]
struct BrodskyApt {
    uid: Option<String>,
    url: Option<String>,
    #[serde(rename = "apartmentName")]
    apartment_name: Option<String>,
    beds: Option<f32>,
    #[serde(rename = "minimumRent")]
    minimum_rent: Option<f64>,
    #[serde(rename = "effectiveMinRent")]
    effective_min_rent: Option<f64>,
    #[serde(rename = "propertyName")]
    property_name: Option<String>,
    #[serde(rename = "neighborhoodName")]
    neighborhood_name: Option<String>,
    #[serde(rename = "zipCode")]
    zip_code: Option<String>,
    bedrooms: Option<String>,
}

impl ListingSource for BrodskySource {
    fn source_key(&self) -> &'static str {
        "brodsky"
    }

    fn fetch_active<'a>(
        &'a self,
        client: &'a reqwest::Client,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RawListing>>> + Send + 'a>> {
        Box::pin(async move {
            let html = client
                .get(BRODSKY_RENTALS_URL)
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?;
            Ok(parse_brodsky_html(&html))
        })
    }
}

pub(crate) fn parse_brodsky_html(html: &str) -> Vec<RawListing> {
    // Next.js flight payload escapes quotes as `\"uid\":` inside script strings.
    let unescaped = html.replace("\\\"", "\"");
    let needle = "{\"uid\":\"";

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut search_from = 0usize;

    while let Some(rel) = unescaped[search_from..].find(needle) {
        let start = search_from + rel;
        search_from = start + needle.len();

        let Some(end) = find_balanced_json_object_end(&unescaped, start) else {
            continue;
        };
        let slice = &unescaped[start..=end];
        if !slice.contains("\"propertyUid\":\"") || !slice.contains("\"apartmentName\":") {
            continue;
        }
        let Ok(apt) = serde_json::from_str::<BrodskyApt>(slice) else {
            continue;
        };
        let Some(uid) = apt.uid.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        if !seen.insert(uid.to_string()) {
            continue;
        }
        let Some(addr) = apt
            .property_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let rel_url = apt.url.as_deref().unwrap_or("/rentals").trim();
        let url = if rel_url.starts_with("https://") {
            rel_url.to_string()
        } else {
            format!("https://brodsky.com{rel_url}")
        };

        let rent = apt
            .effective_min_rent
            .or(apt.minimum_rent)
            .map(|r| r.round() as u32)
            .filter(|&r| (300..=50_000).contains(&r));
        let zip = apt
            .zip_code
            .as_deref()
            .map(str::trim)
            .filter(|z| z.len() == 5)
            .map(str::to_string);
        let boro = zip.as_deref().and_then(borough_from_zip);

        let mut parts = vec!["Brodsky Direct".to_string()];
        if let Some(nbhd) = apt
            .neighborhood_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(nbhd.to_string());
        }
        if let Some(br) = apt
            .bedrooms
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(br.to_string());
        }

        out.push(RawListing {
            listing_id: uid.to_string(),
            source: "brodsky".to_string(),
            listing_type: "rental".to_string(),
            direct_bbl: None,
            hpd_building_id: None,
            borough_hint: boro,
            zip_hint: zip,
            address: addr.to_string(),
            unit: apt
                .apartment_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            bedrooms: apt.beds,
            monthly_rent: rent,
            summary: Some(parts.join(" · ")),
            url,
            deadline: None,
        });
    }
    out
}

/// Finds the inclusive byte index of the matching `}` for a JSON object starting at `start`.
fn find_balanced_json_object_end(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.get(start) != Some(&b'{') {
        return None;
    }
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escape = false;
    let limit = (start + 16_384).min(bytes.len());
    for (i, &b) in bytes[start..limit].iter().enumerate() {
        if in_str {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_str = false;
            }
        } else {
            match b {
                b'"' => in_str = true,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(start + i);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

// ============================================================================
// NYC Planning Labs GeoSearch v2 Fallback (Cached in SQLite `geocode_cache`)
// ============================================================================

#[derive(Debug, Deserialize)]
struct GeoSearchResponse {
    #[serde(default)]
    features: Vec<GeoFeature>,
}

#[derive(Debug, Deserialize)]
struct GeoFeature {
    properties: Option<GeoProps>,
}

#[derive(Debug, Deserialize)]
struct GeoProps {
    confidence: Option<f64>,
    addendum: Option<GeoAddendum>,
}

#[derive(Debug, Deserialize)]
struct GeoAddendum {
    pad: Option<GeoPad>,
}

#[derive(Debug, Deserialize)]
struct GeoPad {
    bbl: Option<String>,
    bin: Option<String>,
}

async fn geocode_with_cache(
    conn: &Connection,
    client: &reqwest::Client,
    raw: &RawListing,
    geosearch_calls: &mut usize,
) -> Result<Option<String>> {
    let boro_name = raw
        .borough_hint
        .or_else(|| raw.zip_hint.as_deref().and_then(borough_from_zip))
        .and_then(Borough::from_id)
        .map(Borough::name)
        .unwrap_or("New York");
    let query_text = format!("{}, {boro_name}, NY", raw.address.trim());
    let norm_query = query_text.to_ascii_uppercase();

    if let Some(cached) = db::get_geocode_cache(conn, &norm_query)? {
        return Ok(cached.bbl);
    }

    *geosearch_calls += 1;
    let resp = client
        .get(GEOSEARCH_URL)
        .query(&[("text", query_text.as_str()), ("size", "1")])
        .send()
        .await;

    let (bbl, bin, confidence) = match resp {
        Ok(r) if r.status().is_success() => match r.json::<GeoSearchResponse>().await {
            Ok(parsed) => {
                if let Some(props) = parsed
                    .features
                    .into_iter()
                    .next()
                    .and_then(|f| f.properties)
                {
                    let conf = props.confidence.unwrap_or(0.0);
                    let pad = props.addendum.and_then(|a| a.pad);
                    let bbl_val = if conf >= 0.75 {
                        pad.as_ref()
                            .and_then(|p| p.bbl.as_deref())
                            .and_then(|b| parse_or_compose_bbl(Some(b), None, None, None))
                    } else {
                        None
                    };
                    let bin_val = pad.and_then(|p| p.bin);
                    (bbl_val, bin_val, Some(conf))
                } else {
                    (None, None, None)
                }
            }
            Err(_) => (None, None, None),
        },
        _ => return Ok(None), // transient error — don't poison cache
    };

    db::put_geocode_cache(
        conn,
        &GeocodeCacheEntry {
            norm_query,
            bbl: bbl.clone(),
            bin,
            confidence,
            cached_at: Utc::now().to_rfc3339(),
        },
    )?;

    Ok(bbl)
}

// ============================================================================
// Connector 4: Rockrose Development (`rockrose.com/availabilities/` SSR HTML)
// ============================================================================

struct RockroseSource;

impl ListingSource for RockroseSource {
    fn source_key(&self) -> &'static str {
        "rockrose"
    }

    fn fetch_active<'a>(
        &'a self,
        client: &'a reqwest::Client,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RawListing>>> + Send + 'a>> {
        Box::pin(async move {
            let html = client
                .get(ROCKROSE_AVAIL_URL)
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?;
            Ok(parse_rockrose_html(&html))
        })
    }
}

pub(crate) fn parse_rockrose_html(html: &str) -> Vec<RawListing> {
    let href_re =
        Regex::new(r#"href="(https://rockrose\.com/listing/[^"]+)""#).expect("valid href regex");
    let addr_re =
        Regex::new(r#"(?s)<span class=['"]address['"]>(.*?)</span>"#).expect("valid addr regex");
    let nbhd_re = Regex::new(r#"(?s)<span class=['"]neighborhood[^'"]*['"]>(.*?)</span>"#)
        .expect("valid nbhd regex");
    let price_re =
        Regex::new(r#"(?s)<li class=['"]price['"]>(.*?)</li>"#).expect("valid price regex");
    let size_re = Regex::new(r#"(?s)<li class=['"]size['"]>(.*?)</li>"#).expect("valid size regex");
    let zip_re = Regex::new(r"\b(1[01][0-9]{3})\b").expect("valid zip regex");

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for chunk in html.split("grid-card__card-content").skip(1) {
        // Look at the card content (capped to 2000 bytes).
        let card = &chunk[..chunk.len().min(2000)];
        // Also find the listing URL immediately preceding this card by scanning back in `html`.
        let card_offset = chunk.as_ptr() as usize - html.as_ptr() as usize;
        let back_start = card_offset.saturating_sub(900);
        let header_slice = &html[back_start..card_offset];
        let url = href_re
            .captures_iter(header_slice)
            .last()
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .unwrap_or_else(|| ROCKROSE_AVAIL_URL.to_string());

        let spans: Vec<String> = addr_re
            .captures_iter(card)
            .filter_map(|c| c.get(1).map(|m| strip_html_tags(m.as_str())))
            .collect();
        if spans.is_empty() {
            continue;
        }
        let full_addr = &spans[0];
        let street_addr = full_addr.split(',').next().unwrap_or(full_addr).trim();
        if street_addr.is_empty() {
            continue;
        }
        let zip = zip_re
            .captures(full_addr)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string());
        let boro = zip.as_deref().and_then(borough_from_zip).or_else(|| {
            let up = full_addr.to_ascii_uppercase();
            if up.contains("MANHATTAN") {
                Some(1)
            } else if up.contains("BROOKLYN") {
                Some(3)
            } else if up.contains("QUEENS") || up.contains("LONG ISLAND CITY") {
                Some(4)
            } else {
                None
            }
        });

        let unit = spans
            .get(1)
            .map(|u| u.trim().trim_start_matches('#').trim().to_string())
            .filter(|s| !s.is_empty());

        let rent = price_re
            .captures(card)
            .and_then(|c| c.get(1))
            .and_then(|m| parse_usd_price(m.as_str()));
        let size_text = size_re
            .captures(card)
            .and_then(|c| c.get(1))
            .map(|m| strip_html_tags(m.as_str()));
        let beds = size_text.as_deref().and_then(parse_bedrooms_text);
        let nbhd = nbhd_re
            .captures(card)
            .and_then(|c| c.get(1))
            .map(|m| strip_html_tags(m.as_str()))
            .filter(|s| !s.is_empty());

        let slug = url
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("unit");
        let listing_id = format!(
            "rr-{}-{}",
            slug,
            unit.as_deref().unwrap_or("x").to_ascii_lowercase()
        );
        if !seen.insert(listing_id.clone()) {
            continue;
        }

        let mut parts = vec!["Rockrose Direct".to_string()];
        if let Some(n) = nbhd {
            parts.push(n);
        }
        if let Some(sz) = size_text.filter(|s| !s.is_empty()) {
            parts.push(sz);
        }

        out.push(RawListing {
            listing_id,
            source: "rockrose".to_string(),
            listing_type: "rental".to_string(),
            direct_bbl: None,
            hpd_building_id: None,
            borough_hint: boro,
            zip_hint: zip,
            address: street_addr.to_string(),
            unit,
            bedrooms: beds,
            monthly_rent: rent,
            summary: Some(parts.join(" · ")),
            url,
            deadline: None,
        });
    }
    out
}

// ============================================================================
// Connector 5: Stonehenge NYC (`stonehengenyc.com/apartments` SSR HTML)
// ============================================================================

struct StonehengeSource;

impl ListingSource for StonehengeSource {
    fn source_key(&self) -> &'static str {
        "stonehenge"
    }

    fn fetch_active<'a>(
        &'a self,
        client: &'a reqwest::Client,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RawListing>>> + Send + 'a>> {
        Box::pin(async move {
            let html = client
                .get(STONEHENGE_AVAIL_URL)
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?;
            Ok(parse_stonehenge_html(&html))
        })
    }
}

pub(crate) fn parse_stonehenge_html(html: &str) -> Vec<RawListing> {
    let href_re =
        Regex::new(r#"href="(/apartments/[a-zA-Z0-9\-_]+)""#).expect("valid sh href regex");
    let nbhd_re = Regex::new(r#"(?s)fs-cmsfilter-field="Neighborhood"[^>]*>(.*?)</div>"#)
        .expect("valid sh nbhd regex");
    let unit_re =
        Regex::new(r#"(?s)<h4[^>]*text-size-medium[^>]*>(.*?)</h4>"#).expect("valid sh unit regex");
    let addr_re = Regex::new(
        r#"(?s)<div class="text-color-secondary text-size-small cards-text">(.*?)</div>"#,
    )
    .expect("valid sh addr regex");
    let bed_re = Regex::new(r#"(?s)fs-cmsfilter-field="Bedroom"[^>]*>(.*?)</div>"#)
        .expect("valid sh bed regex");
    let price_re = Regex::new(r#"(?s)fs-cmsfilter-field="Price"[^>]*>(.*?)</h4>"#)
        .expect("valid sh price regex");

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for chunk in html.split("padding-xsmall w-inline-block").skip(1) {
        let card = &chunk[..chunk.len().min(3200)];
        let card_offset = chunk.as_ptr() as usize - html.as_ptr() as usize;
        let back_start = card_offset.saturating_sub(260);
        let header_slice = &html[back_start..card_offset];

        let Some(rel_url) = href_re
            .captures_iter(header_slice)
            .last()
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
        else {
            continue;
        };
        let slug = rel_url.trim_start_matches("/apartments/");
        if slug.is_empty() || !seen.insert(slug.to_string()) {
            continue;
        }

        let Some(addr) = addr_re
            .captures(card)
            .and_then(|c| c.get(1))
            .map(|m| strip_html_tags(m.as_str()))
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let unit = unit_re
            .captures(card)
            .and_then(|c| c.get(1))
            .map(|m| strip_html_tags(m.as_str()))
            .filter(|s| !s.is_empty());
        let nbhd = nbhd_re
            .captures(card)
            .and_then(|c| c.get(1))
            .map(|m| strip_html_tags(m.as_str()))
            .filter(|s| !s.is_empty());
        let bed_text = bed_re
            .captures(card)
            .and_then(|c| c.get(1))
            .map(|m| strip_html_tags(m.as_str()));
        let beds = bed_text.as_deref().and_then(parse_bedrooms_text);
        let rent = price_re
            .captures(card)
            .and_then(|c| c.get(1))
            .and_then(|m| parse_usd_price(m.as_str()));

        let boro = nbhd.as_deref().map(|n| {
            let up = n.to_ascii_uppercase();
            if up.contains("LONG ISLAND CITY") || up.contains("QUEENS") || up.contains("ASTORIA") {
                4
            } else if up.contains("BROOKLYN") {
                3
            } else {
                1
            }
        });

        let mut parts = vec!["Stonehenge Direct".to_string()];
        if let Some(n) = nbhd {
            parts.push(n);
        }
        if let Some(bt) = bed_text.filter(|s| !s.is_empty()) {
            parts.push(bt);
        }

        out.push(RawListing {
            listing_id: format!("sh-{slug}"),
            source: "stonehenge".to_string(),
            listing_type: "rental".to_string(),
            direct_bbl: None,
            hpd_building_id: None,
            borough_hint: boro.or(Some(1)),
            zip_hint: None,
            address: addr,
            unit,
            bedrooms: beds,
            monthly_rent: rent,
            summary: Some(parts.join(" · ")),
            url: format!("https://www.stonehengenyc.com{rel_url}"),
            deadline: None,
        });
    }
    out
}

fn strip_html_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&nbsp;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_usd_price(raw: &str) -> Option<u32> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    let v: u32 = digits.parse().ok()?;
    if (300..=50_000).contains(&v) {
        Some(v)
    } else {
        None
    }
}

fn parse_bedrooms_text(raw: &str) -> Option<f32> {
    let up = raw.trim().to_ascii_uppercase();
    if up.contains("STUDIO") || up == "0" {
        return Some(0.0);
    }
    for tok in up.split(|c: char| !c.is_ascii_digit() && c != '.') {
        if let Ok(v) = tok.parse::<f32>()
            && (0.0..=6.0).contains(&v)
        {
            return Some(v);
        }
    }
    None
}

// ============================================================================
// Official NYC ZIP Rent Benchmarks (Zillow Research ZORI Public CSV)
// ============================================================================

fn sync_zip_rent_benchmarks(
    conn: &mut Connection,
    client: &reqwest::Client,
    rt: &tokio::runtime::Runtime,
) -> Result<(usize, usize)> {
    let st = Instant::now();
    let csv_text = rt.block_on(async {
        client
            .get(ZILLOW_ZORI_CSV_URL)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await
    })?;

    let (zori_map, latest_month) = parse_zori_ny_csv(&csv_text)?;
    let now = Utc::now().to_rfc3339();

    // Load all distinct 5-digit ZIPs present in our rent-stabilized `buildings` table.
    let mut db_zips: Vec<(String, u8)> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT zipcode, borough FROM buildings WHERE length(zipcode) = 5 GROUP BY zipcode",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u8>(1)?)))?;
        for r in rows {
            db_zips.push(r?);
        }
    }

    // Compute per-borough median ZORI for fallback on the ~24 low-density ZIPs absent from ZORI.
    let mut boro_vals: HashMap<u8, Vec<u32>> = HashMap::new();
    for (zip, boro) in &db_zips {
        if let Some(&v) = zori_map.get(zip) {
            boro_vals.entry(*boro).or_default().push(v);
        }
    }
    let mut boro_median: HashMap<u8, u32> = HashMap::new();
    for (boro, mut vals) in boro_vals {
        vals.sort_unstable();
        if !vals.is_empty() {
            boro_median.insert(boro, vals[vals.len() / 2]);
        }
    }

    let mut benchmarks: Vec<ZipRentBenchmark> = Vec::with_capacity(zori_map.len() + 32);
    let mut seen_zips = HashSet::new();
    let mut direct_rs_zips = 0usize;

    let src_direct = format!("zillow_zori_{latest_month}");
    let src_fallback = format!("zillow_zori_boro_median_{latest_month}");

    for (zip, boro) in &db_zips {
        seen_zips.insert(zip.clone());
        if let Some(&zori) = zori_map.get(zip) {
            direct_rs_zips += 1;
            benchmarks.push(make_zip_benchmark(zip, zori, &src_direct, &now));
        } else if let Some(&med) = boro_median.get(boro) {
            benchmarks.push(make_zip_benchmark(zip, med, &src_fallback, &now));
        }
    }

    // Also store any other NY ZIPs from ZORI for completeness.
    for (zip, &zori) in &zori_map {
        if seen_zips.insert(zip.clone()) {
            benchmarks.push(make_zip_benchmark(zip, zori, &src_direct, &now));
        }
    }

    db::upsert_zip_rent_benchmarks(conn, &benchmarks)?;
    db::record_scrape_run(
        conn,
        &ScrapeRun {
            run_key: "zip_rent_benchmarks".to_string(),
            source_url: ZILLOW_ZORI_CSV_URL.to_string(),
            sha256: None,
            row_count: benchmarks.len() as u64,
            status: "ok".to_string(),
            finished_at: now,
            notes: Some(format!(
                "latest={latest_month}, rs_zips_direct={direct_rs_zips}/{}, total_zips={}",
                db_zips.len(),
                benchmarks.len()
            )),
        },
    )?;

    println!(
        "  [zip_rent_benchmarks] Zillow ZORI ({latest_month}): {direct_rs_zips}/{} RS ZIPs direct + {} boro-median fallback = 100% RS coverage in {:.2}s",
        db_zips.len(),
        db_zips.len().saturating_sub(direct_rs_zips),
        st.elapsed().as_secs_f64()
    );
    Ok((direct_rs_zips, db_zips.len()))
}

fn make_zip_benchmark(zip: &str, zori: u32, source: &str, updated_at: &str) -> ZipRentBenchmark {
    let f = f64::from(zori);
    ZipRentBenchmark {
        zip: zip.to_string(),
        rent_studio: Some((f * 0.80).round() as u32),
        rent_1br: Some((f * 0.90).round() as u32),
        rent_2br: Some((f * 1.15).round() as u32),
        rent_3br: Some((f * 1.40).round() as u32),
        source: source.to_string(),
        updated_at: updated_at.to_string(),
    }
}

pub(crate) fn parse_zori_ny_csv(csv_text: &str) -> Result<(HashMap<String, u32>, String)> {
    let mut rdr = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(csv_text.as_bytes());
    let headers = rdr.headers()?.clone();

    let i_zip = headers
        .iter()
        .position(|h| h == "RegionName")
        .ok_or_else(|| anyhow!("ZORI CSV missing RegionName column"))?;
    let i_state = headers
        .iter()
        .position(|h| h == "State")
        .ok_or_else(|| anyhow!("ZORI CSV missing State column"))?;

    // Collect the last 6 monthly date columns (`YYYY-MM-DD`) in reverse order (newest first).
    let mut date_cols: Vec<(usize, String)> = headers
        .iter()
        .enumerate()
        .filter(|(_, h)| h.len() == 10 && h.starts_with("202"))
        .map(|(i, h)| (i, h.to_string()))
        .collect();
    let latest_month = date_cols
        .last()
        .map(|(_, s)| s.clone())
        .unwrap_or_else(|| "2026".to_string());
    date_cols.reverse();
    date_cols.truncate(6);

    let mut out = HashMap::new();
    for rec in rdr.records().flatten() {
        if rec.get(i_state) != Some("NY") {
            continue;
        }
        let Some(raw_zip) = rec.get(i_zip).map(str::trim) else {
            continue;
        };
        let zip = if raw_zip.len() < 5 {
            format!("{raw_zip:0>5}")
        } else {
            raw_zip.to_string()
        };
        if zip.len() != 5 || !zip.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        for &(ci, _) in &date_cols {
            if let Some(val_s) = rec.get(ci).map(str::trim).filter(|s| !s.is_empty())
                && let Ok(v) = val_s.parse::<f64>()
                && v.is_finite()
                && (500.0..=25_000.0).contains(&v)
            {
                out.insert(zip, v.round() as u32);
                break;
            }
        }
    }
    Ok((out, latest_month))
}

// ============================================================================
// Connector 6: Related Rentals (`relatedrentals.com` SSR HTML)
// ============================================================================

struct RelatedRentalsSource;

impl ListingSource for RelatedRentalsSource {
    fn source_key(&self) -> &'static str {
        "related"
    }

    fn fetch_active<'a>(
        &'a self,
        client: &'a reqwest::Client,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RawListing>>> + Send + 'a>> {
        Box::pin(async move {
            let index_html = client
                .get(RELATED_NYC_URL)
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?;
            let bldg_paths = extract_related_nyc_building_paths(&index_html);
            if bldg_paths.is_empty() {
                return Ok(Vec::new());
            }

            let sem = Arc::new(Semaphore::new(8));
            let mut handles = Vec::with_capacity(bldg_paths.len());
            for path in bldg_paths {
                let c = client.clone();
                let sem = Arc::clone(&sem);
                handles.push(tokio::spawn(async move {
                    let _permit = sem.acquire_owned().await.expect("semaphore open");
                    let url = format!("https://www.relatedrentals.com{path}");
                    let resp = match c.get(&url).send().await {
                        Ok(r) if r.status().is_success() => r,
                        _ => return Vec::new(),
                    };
                    match resp.text().await {
                        Ok(html) => parse_related_building_html(&html),
                        Err(_) => Vec::new(),
                    }
                }));
            }

            let mut all = Vec::new();
            let mut seen = HashSet::new();
            for h in handles {
                if let Ok(items) = h.await {
                    for item in items {
                        if seen.insert(item.listing_id.clone()) {
                            all.push(item);
                        }
                    }
                }
            }
            Ok(all)
        })
    }
}

pub(crate) fn extract_related_nyc_building_paths(html: &str) -> Vec<String> {
    let re = Regex::new(r#"href="(/apartment-rentals/new-york-city/[a-z0-9\-]+/[a-z0-9\-]+)""#)
        .expect("valid related bldg regex");
    let mut set = HashSet::new();
    let mut out = Vec::new();
    for cap in re.captures_iter(html) {
        if let Some(m) = cap.get(1) {
            let p = m.as_str();
            if set.insert(p.to_string()) {
                out.push(p.to_string());
            }
        }
    }
    out
}

pub(crate) fn parse_related_building_html(html: &str) -> Vec<RawListing> {
    let addr_re = Regex::new(r#""address":"([^"]+?,\s*New York,\s*NY\s*([0-9]{5}))""#)
        .expect("valid related addr regex");
    let Some(addr_cap) = addr_re.captures(html) else {
        return Vec::new();
    };
    let full_addr = addr_cap.get(1).map(|m| m.as_str()).unwrap_or("");
    let street_addr = full_addr.split(',').next().unwrap_or("").trim();
    if street_addr.is_empty() {
        return Vec::new();
    }
    let zip = addr_cap.get(2).map(|m| m.as_str().to_string());
    let boro = zip.as_deref().and_then(borough_from_zip).or(Some(1));

    let id_re = Regex::new(r#"data-api-id="([0-9]+)""#).expect("valid api-id regex");
    let price_re = Regex::new(r#"data-price="([0-9]+)""#).expect("valid price regex");
    let cat_re = Regex::new(r#"data-category="([^"]+)""#).expect("valid cat regex");
    let var_re = Regex::new(r#"data-variant="([^"]+)""#).expect("valid var regex");
    let beds_re = Regex::new(r#"data-dimension6="([0-9.]+)""#).expect("valid beds regex");
    let href_re = Regex::new(r#"href="(/apartment-rentals/new-york-city/[^"]+)""#)
        .expect("valid unit href regex");

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for chunk in html.split("data-api-id=\"").skip(1) {
        let snippet = format!("data-api-id=\"{}", &chunk[..chunk.len().min(600)]);
        let Some(api_id) = id_re
            .captures(&snippet)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
        else {
            continue;
        };
        let listing_id = format!("rel-{api_id}");
        if !seen.insert(listing_id.clone()) {
            continue;
        }
        let rent = price_re
            .captures(&snippet)
            .and_then(|c| c.get(1))
            .and_then(|m| parse_usd_price(m.as_str()));
        let beds = beds_re
            .captures(&snippet)
            .and_then(|c| c.get(1))
            .and_then(|m| m.as_str().parse::<f32>().ok())
            .map(|b| if b < 1.0 { 0.0 } else { b });
        let nbhd = cat_re
            .captures(&snippet)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().trim().to_string());
        let variant = var_re
            .captures(&snippet)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().trim().to_string());
        let rel_url = href_re
            .captures(&snippet)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
            .unwrap_or("/apartment-rentals/new-york-city");

        let mut parts = vec!["Related Direct".to_string()];
        if let Some(n) = nbhd.filter(|s| !s.is_empty()) {
            parts.push(n);
        }
        if let Some(v) = variant.filter(|s| !s.is_empty()) {
            parts.push(v);
        }

        out.push(RawListing {
            listing_id,
            source: "related".to_string(),
            listing_type: "rental".to_string(),
            direct_bbl: None,
            hpd_building_id: None,
            borough_hint: boro,
            zip_hint: zip.clone(),
            address: street_addr.to_string(),
            unit: Some(format!("#{api_id}")),
            bedrooms: beds,
            monthly_rent: rent,
            summary: Some(parts.join(" · ")),
            url: format!("https://www.relatedrentals.com{rel_url}"),
            deadline: None,
        });
    }
    out
}

// ============================================================================
// Connector 7 (Tier 2 Broad Market): RentCast API Inverted Join
// ============================================================================

struct RentCastSource {
    api_key: String,
    max_calls: usize,
    days_old: u32,
}

#[derive(Debug, Deserialize)]
struct RentCastListing {
    id: Option<String>,
    #[serde(rename = "formattedAddress")]
    formatted_address: Option<String>,
    #[serde(rename = "addressLine1")]
    address_line1: Option<String>,
    #[serde(rename = "addressLine2")]
    address_line2: Option<String>,
    city: Option<String>,
    state: Option<String>,
    #[serde(rename = "zipCode")]
    zip_code: Option<String>,
    price: Option<f64>,
    bedrooms: Option<f32>,
    bathrooms: Option<f32>,
    #[serde(rename = "squareFootage")]
    square_footage: Option<u32>,
    status: Option<String>,
    #[serde(rename = "listedDate")]
    listed_date: Option<String>,
}

/// Loads `RENTCAST_API_KEY` from process environment, `~/.config/girnar/RentCast_API`,
/// or `~/.config/girnar/rentcast.env`. Never logs or prints the secret value.
fn load_rentcast_api_key() -> Option<String> {
    if let Ok(val) = std::env::var("RENTCAST_API_KEY") {
        let trimmed = val.trim().trim_matches('"').trim_matches('\'');
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let home = std::env::var("HOME").ok()?;
    for rel in [".config/girnar/RentCast_API", ".config/girnar/rentcast.env"] {
        let path = PathBuf::from(&home).join(rel);
        if let Ok(content) = std::fs::read_to_string(&path)
            && let Some(key) = parse_rentcast_env_file(&content)
        {
            return Some(key);
        }
    }
    None
}

pub(crate) fn parse_rentcast_env_file(content: &str) -> Option<String> {
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let stripped = line.strip_prefix("export ").unwrap_or(line).trim();
        if let Some((k, v)) = stripped.split_once('=') {
            if k.trim() == "RENTCAST_API_KEY" {
                let val = v.trim().trim_matches('"').trim_matches('\'');
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        } else if !stripped.contains(char::is_whitespace) {
            return Some(stripped.to_string());
        }
    }
    None
}

pub(crate) fn clamp_rentcast_max_calls(requested: usize) -> usize {
    requested.clamp(1, HARD_MAX_RENTCAST_CALLS)
}

pub(crate) fn should_continue_rentcast_page(
    returned_len: usize,
    page_limit: usize,
    calls_used: usize,
    max_calls: usize,
) -> bool {
    let cap = clamp_rentcast_max_calls(max_calls);
    returned_len >= page_limit && calls_used < cap
}

impl ListingSource for RentCastSource {
    fn source_key(&self) -> &'static str {
        "rentcast"
    }

    fn fetch_active<'a>(
        &'a self,
        client: &'a reqwest::Client,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RawListing>>> + Send + 'a>> {
        Box::pin(async move {
            // Compile-time hard clamp: physically impossible to exceed HARD_MAX_RENTCAST_CALLS (25).
            let max_calls = clamp_rentcast_max_calls(self.max_calls);
            let days_old_param = format!("*:{}", self.days_old.max(1));

            let mut all = Vec::new();
            let mut seen_ids = HashSet::new();
            let mut calls_used = 0usize;
            let mut raw_total = 0usize;
            let mut last_http_status: u16 = 0;
            let mut offset = 0usize;

            loop {
                if calls_used >= max_calls {
                    break;
                }
                calls_used += 1;

                let resp = client
                    .get(RENTCAST_API_URL)
                    .header("X-Api-Key", &self.api_key)
                    .header("Accept", "application/json")
                    .query(&[
                        ("latitude", NYC_CENTER_LAT),
                        ("longitude", NYC_CENTER_LON),
                        ("radius", NYC_RADIUS_MILES),
                        ("status", "Active"),
                        ("daysOld", days_old_param.as_str()),
                        ("limit", &RENTCAST_PAGE_LIMIT.to_string()),
                        ("offset", &offset.to_string()),
                    ])
                    .send()
                    .await?;

                let status = resp.status();
                last_http_status = status.as_u16();
                if !status.is_success() {
                    if all.is_empty() {
                        return Err(anyhow!(
                            "RentCast API returned HTTP {status} (offset={offset}, daysOld={days_old_param})"
                        ));
                    }
                    eprintln!(
                        "  [rentcast] HTTP {status} on call #{calls_used} (offset={offset}); keeping {} fetched NY listings",
                        all.len()
                    );
                    break;
                }

                let body = resp.text().await?;
                let (page_items, raw_count) = parse_rentcast_page_json(&body, 0)?;
                raw_total += raw_count;
                for item in page_items {
                    if seen_ids.insert(item.listing_id.clone()) {
                        all.push(item);
                    }
                }

                if !should_continue_rentcast_page(
                    raw_count,
                    RENTCAST_PAGE_LIMIT,
                    calls_used,
                    max_calls,
                ) {
                    break;
                }
                offset += RENTCAST_PAGE_LIMIT;
            }

            println!(
                "  [rentcast] HTTP {} | calls={}/{} (hard_cap={}) | daysOld={} | raw_returned={} | ny_filtered={}",
                last_http_status,
                calls_used,
                max_calls,
                HARD_MAX_RENTCAST_CALLS,
                days_old_param,
                raw_total,
                all.len()
            );
            Ok(all)
        })
    }
}

pub(crate) fn parse_rentcast_page_json(
    json_text: &str,
    default_boro: u8,
) -> Result<(Vec<RawListing>, usize)> {
    let rows: Vec<RentCastListing> =
        serde_json::from_str(json_text).context("failed to parse RentCast JSON array")?;
    let raw_count = rows.len();
    let mut out = Vec::with_capacity(raw_count);

    for row in rows {
        // Drop NJ/CT/etc. spillover from the 16-mile NYC radius query.
        if let Some(st_code) = row.state.as_deref().map(str::trim)
            && !st_code.is_empty()
            && !st_code.eq_ignore_ascii_case("NY")
        {
            continue;
        }
        if let Some(st) = row.status.as_deref()
            && !st.eq_ignore_ascii_case("active")
        {
            continue;
        }
        let Some(raw_line1) = row
            .address_line1
            .as_deref()
            .or_else(|| {
                row.formatted_address
                    .as_deref()
                    .and_then(|f| f.split(',').next())
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        // Split inline unit suffix (e.g. "31-50 33rd St #4B" or "Apt 2A") from street address.
        let (street_addr, inline_unit) = split_inline_unit(raw_line1);
        if street_addr.is_empty() {
            continue;
        }
        let unit = row
            .address_line2
            .as_deref()
            .map(|u| {
                u.trim()
                    .trim_start_matches("Apt ")
                    .trim_start_matches("APT ")
                    .trim_start_matches("Unit ")
                    .trim_start_matches('#')
                    .trim()
                    .to_string()
            })
            .filter(|s| !s.is_empty())
            .or(inline_unit);

        let zip = row
            .zip_code
            .as_deref()
            .map(|z| z.trim().chars().take(5).collect::<String>())
            .filter(|z| z.len() == 5 && z.bytes().all(|b| b.is_ascii_digit()));
        let boro = zip
            .as_deref()
            .and_then(borough_from_zip)
            .or_else(|| {
                row.city
                    .as_deref()
                    .and_then(Borough::parse_str)
                    .map(Borough::id)
            })
            .or(if default_boro > 0 {
                Some(default_boro)
            } else {
                None
            });
        // Drop Nassau/Westchester NY spillover outside NYC's 5 boroughs when ZIP is known.
        if zip.is_some() && boro.is_none() {
            continue;
        }

        let rent = row
            .price
            .map(|p| p.round() as u32)
            .filter(|&r| (300..=50_000).contains(&r));

        let listing_id = row
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|id| format!("rc-{id}"))
            .unwrap_or_else(|| {
                format!(
                    "rc-{}-{}",
                    street_addr.to_ascii_lowercase().replace(' ', "-"),
                    unit.as_deref().unwrap_or("x")
                )
            });

        let mut parts = vec!["RentCast".to_string()];
        if let Some(br) = row.bedrooms {
            if br == 0.0 {
                parts.push("Studio".to_string());
            } else {
                parts.push(format!("{br:.0} BR"));
            }
        }
        if let Some(ba) = row.bathrooms.filter(|&b| b > 0.0) {
            parts.push(format!("{ba:.0} BA"));
        }
        if let Some(sq) = row.square_footage.filter(|&s| s > 0) {
            parts.push(format!("{sq} sqft"));
        }
        if let Some(ld) = row.listed_date.as_deref().and_then(|s| s.get(0..10)) {
            parts.push(format!("Listed {ld}"));
        }

        let search_q = row
            .formatted_address
            .as_deref()
            .unwrap_or(street_addr)
            .trim();
        let url = format!(
            "https://www.google.com/search?q={}",
            percent_encode_query(&format!("{search_q} apartment rent"))
        );

        out.push(RawListing {
            listing_id,
            source: "rentcast".to_string(),
            listing_type: "rental".to_string(),
            direct_bbl: None,
            hpd_building_id: None,
            borough_hint: boro,
            zip_hint: zip,
            address: street_addr.to_string(),
            unit,
            bedrooms: row.bedrooms,
            monthly_rent: rent,
            summary: Some(parts.join(" · ")),
            url,
            deadline: None,
        });
    }

    Ok((out, raw_count))
}

fn split_inline_unit(raw: &str) -> (&str, Option<String>) {
    for sep in [" #", " APT ", " Apt ", " UNIT ", " Unit "] {
        if let Some((left, right)) = raw.split_once(sep) {
            let u = right.trim().trim_start_matches('#').trim();
            if !u.is_empty() {
                return (left.trim(), Some(u.to_string()));
            }
        }
    }
    (raw.trim(), None)
}

fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(b as char),
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push_str(&format!("{b:02X}"));
            }
        }
    }
    out
}

// ============================================================================
// Orchestrator: `sync_listings`
// ============================================================================

pub fn sync_listings(db_path: &Path, _force: bool) -> Result<()> {
    let t0 = Instant::now();
    let mut conn = db::open_db(db_path)?;

    let idx_t0 = Instant::now();
    let index = RsAddressIndex::load_from_db(&conn)?;
    println!(
        "Listings sync: indexed {} RS lots ({} direct address keys) in {:.1}ms",
        index.by_bbl.len(),
        index.by_boro_addr.len(),
        idx_t0.elapsed().as_secs_f64() * 1000.0
    );

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build tokio runtime")?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .connect_timeout(Duration::from_secs(15))
        .user_agent("RentStableNYC/0.8 (+https://github.com/girnarholdings/RentStable.NYC)")
        .build()
        .context("failed to build HTTP client")?;

    // Backfill PLUTO lat/lon + NYC neighborhood on `bbl_lots` if missing.
    let missing_geo: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM bbl_lots WHERE lat IS NULL OR neighborhood IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if missing_geo > 500 {
        println!(
            "  [pluto_geo] {missing_geo} lots missing lat/lon/neighborhood; running PLUTO geo backfill..."
        );
        if let Err(e) = crate::hpd::backfill_pluto_geo(&mut conn, &client, &rt) {
            eprintln!("  [pluto_geo] warning: backfill failed ({e})");
        }
    }

    // Refresh official NYC ZIP rent benchmarks (Zillow Research ZORI public CSV).
    if let Err(e) = sync_zip_rent_benchmarks(&mut conn, &client, &rt) {
        eprintln!("  [zip_rent_benchmarks] warning: fetch failed ({e})");
    }

    let mut sources: Vec<Box<dyn ListingSource>> = vec![
        Box::new(HousingConnectSource),
        Box::new(StuyTownSource),
        Box::new(BrodskySource),
        Box::new(RockroseSource),
        Box::new(StonehengeSource),
        Box::new(RelatedRentalsSource),
    ];

    if let Some(api_key) = load_rentcast_api_key() {
        let max_calls = clamp_rentcast_max_calls(
            std::env::var("RENTCAST_MAX_CALLS")
                .ok()
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(DEFAULT_RENTCAST_MAX_CALLS),
        );
        let days_old = std::env::var("RENTCAST_DAYS_OLD")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|&n| n > 0)
            .unwrap_or(DEFAULT_RENTCAST_DAYS_OLD);
        sources.push(Box::new(RentCastSource {
            api_key,
            max_calls,
            days_old,
        }));
    } else {
        println!(
            "  [rentcast] skipped (RENTCAST_API_KEY not set and ~/.config/girnar/RentCast_API not found)"
        );
    }

    // Fetch all Tier 1 sources concurrently via tokio.
    let fetch_t0 = Instant::now();
    let fetched_results: Vec<(&'static str, Result<Vec<RawListing>>)> = rt.block_on(async {
        let mut handles = Vec::with_capacity(sources.len());
        for src in sources {
            let key = src.source_key();
            let c = client.clone();
            handles.push(tokio::spawn(async move {
                let res = src.fetch_active(&c).await;
                (key, res)
            }));
        }
        let mut out = Vec::with_capacity(handles.len());
        for h in handles {
            match h.await {
                Ok(pair) => out.push(pair),
                Err(e) => out.push(("unknown", Err(anyhow!("connector task panicked: {e}")))),
            }
        }
        out
    });
    let fetch_ms = fetch_t0.elapsed().as_millis();

    let now = Utc::now().to_rfc3339();
    let mut total_raw = 0usize;
    let mut total_matched = 0usize;
    let mut direct_matched = 0usize;
    let mut geosearch_calls = 0usize;
    let mut matched_bldgs: HashSet<String> = HashSet::new();

    for (source_key, res) in fetched_results {
        let raw_list = match res {
            Ok(list) => list,
            Err(e) => {
                eprintln!("  [{source_key}] warning: fetch failed ({e}); keeping existing rows");
                continue;
            }
        };

        let raw_count = raw_list.len();
        total_raw += raw_count;

        let mut active_rows = Vec::new();
        let mut src_direct = 0usize;
        let mut src_geo = 0usize;

        for raw in raw_list {
            // Validate URL contract (`https://...`)
            if !raw.url.starts_with("https://") {
                continue;
            }

            let resolved = if let Some(hit) = index.resolve_direct(&raw) {
                src_direct += 1;
                Some(hit)
            } else if source_key != "rentcast"
                && geosearch_calls < 100
                && let Ok(Some(geo_bbl)) = rt.block_on(geocode_with_cache(
                    &conn,
                    &client,
                    &raw,
                    &mut geosearch_calls,
                ))
            {
                if let Some(hit) = index.resolve_bbl_to_bldg(&geo_bbl, &raw.address) {
                    src_geo += 1;
                    Some(hit)
                } else {
                    None
                }
            } else {
                None
            };

            if let Some((bbl, bldg_id)) = resolved {
                matched_bldgs.insert(bldg_id.clone());
                active_rows.push(OpenListing {
                    listing_id: raw.listing_id,
                    source: raw.source,
                    listing_type: raw.listing_type,
                    bbl,
                    bldg_id,
                    address: raw.address,
                    unit: raw.unit,
                    bedrooms: raw.bedrooms,
                    monthly_rent: raw.monthly_rent,
                    summary: raw.summary,
                    url: raw.url,
                    deadline: raw.deadline,
                    first_seen_at: now.clone(),
                    last_seen_at: now.clone(),
                    is_active: true,
                });
            }
        }

        let matched_count = active_rows.len();
        direct_matched += src_direct;
        total_matched += matched_count;

        if source_key == "rentcast" {
            let expire_before =
                (Utc::now() - chrono::Duration::days(RENTCAST_ROLLING_TTL_DAYS)).to_rfc3339();
            let expired = db::upsert_open_listings_rolling_ttl(
                &mut conn,
                source_key,
                &active_rows,
                &expire_before,
            )?;
            println!(
                "  [rentcast] rolling 14d TTL upsert: +{matched_count} active, {expired} expired (>14d)"
            );
        } else {
            db::upsert_open_listings_for_source(&mut conn, source_key, &active_rows)?;
        }
        db::record_scrape_run(
            &conn,
            &ScrapeRun {
                run_key: format!("listings_{source_key}"),
                source_url: source_key.to_string(),
                sha256: None,
                row_count: matched_count as u64,
                status: "ok".to_string(),
                finished_at: now.clone(),
                notes: Some(format!(
                    "raw={raw_count}, matched={matched_count}, direct={src_direct}, geo={src_geo}"
                )),
            },
        )?;

        println!(
            "  [{source_key}] raw={raw_count} -> matched={matched_count} (direct={src_direct}, geosearch={src_geo})"
        );
    }

    let match_pct = if total_raw > 0 {
        (total_matched as f64 / total_raw as f64) * 100.0
    } else {
        0.0
    };
    let direct_pct = if total_matched > 0 {
        (direct_matched as f64 / total_matched as f64) * 100.0
    } else {
        100.0
    };

    println!(
        "Listings sync complete: {total_matched}/{total_raw} matched ({match_pct:.1}%), {} distinct RS buildings, direct O(1) share={direct_pct:.1}%, geosearch_calls={geosearch_calls}, fetch={fetch_ms}ms, total={:.2}s",
        matched_bldgs.len(),
        t0.elapsed().as_secs_f64()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_street_normalization_and_aliases() {
        assert_eq!(normalize_street_name("West 42nd Street"), "W 42 ST");
        assert_eq!(normalize_street_name("East 92nd St."), "E 92 ST");
        assert_eq!(normalize_street_name("Avenue of the Americas"), "6 AVE");
        assert_eq!(normalize_street_name("Sixth Avenue"), "6 AVE");
        assert_eq!(normalize_street_name("First Avenue"), "1 AVE");
        assert_eq!(normalize_street_name("Central Park West"), "CPW");
        assert_eq!(
            normalize_street_name("Adam Clayton Powell Jr. Boulevard"),
            "7 AVE"
        );
        assert_eq!(normalize_street_name("Frederick Douglass Blvd"), "8 AVE");
    }

    #[test]
    fn test_house_range_expansion_and_queens_hyphen() {
        let range = expand_house_variants("6 TO 14");
        assert!(range.contains(&"6".to_string()));
        assert!(range.contains(&"10".to_string()));
        assert!(range.contains(&"14".to_string()));
        assert!(range.contains(&"6-14".to_string()));

        let queens = expand_house_variants("041-015");
        assert_eq!(queens, vec!["41-15".to_string(), "4115".to_string()]);
    }

    #[test]
    fn test_address_index_range_queens_and_corner_addr2() {
        let mut idx = RsAddressIndex::default();
        idx.insert_building(
            "5005950015-01".into(),
            "5005950015".into(),
            5,
            None,
            "6 TO 14",
            "ARLO RD",
            Some("351 WOODSTOCK AVE"),
            "10301",
        );
        idx.insert_building(
            "4003390004-01".into(),
            "4003390004".into(),
            4,
            None,
            "35-15",
            "34 ST",
            None,
            "11106",
        );

        let mk = |addr: &str, boro: u8| RawListing {
            listing_id: "t".into(),
            source: "test".into(),
            listing_type: "rental".into(),
            direct_bbl: None,
            hpd_building_id: None,
            borough_hint: Some(boro),
            zip_hint: None,
            address: addr.into(),
            unit: Some("2A".into()),
            bedrooms: Some(1.0),
            monthly_rent: Some(2500),
            summary: None,
            url: "https://example.com/1".into(),
            deadline: None,
        };

        // Range match: 10 Arlo Road -> 6 TO 14 ARLO RD
        assert_eq!(
            idx.resolve_direct(&mk("10 Arlo Road", 5)),
            Some(("5005950015".into(), "5005950015-01".into()))
        );
        // Corner addr2 match: 351 Woodstock Avenue -> 5005950015-01
        assert_eq!(
            idx.resolve_direct(&mk("351 Woodstock Avenue", 5)),
            Some(("5005950015".into(), "5005950015-01".into()))
        );
        // Queens hyphen preserved AND compact match
        assert_eq!(
            idx.resolve_direct(&mk("35-15 34th Street", 4)),
            Some(("4003390004".into(), "4003390004-01".into()))
        );
        assert_eq!(
            idx.resolve_direct(&mk("3515 34th St", 4)),
            Some(("4003390004".into(), "4003390004-01".into()))
        );
    }

    #[test]
    fn test_stuytown_json_parser() {
        let sample = r#"{
            "count": 1,
            "unitModels": [{
                "unitSpk": "P~NYST31~B~287~U~0T-A",
                "bedrooms": 2,
                "bathrooms": 1,
                "price": 5905,
                "sqft": 766,
                "unitNumber": "0T-A",
                "isAvailable": true,
                "building": { "address": "287 AVENUE C" },
                "property": { "name": "Stuyvesant Town" }
            }]
        }"#;
        let list = parse_stuytown_json(sample).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].address, "287 AVENUE C");
        assert_eq!(list[0].unit.as_deref(), Some("0T-A"));
        assert_eq!(list[0].monthly_rent, Some(5905));
        assert_eq!(list[0].bedrooms, Some(2.0));
        assert_eq!(
            list[0].url,
            "https://www.stuytown.com/nyc-apartments-for-rent/unit?unitSpk=P~NYST31~B~287~U~0T-A"
        );
    }

    #[test]
    fn test_brodsky_html_parser() {
        let sample = r#"<script>self.__next_f.push([1,"{\"uid\":\"253-west-72nd-street-apartment-710\",\"propertyUid\":\"253-west-72nd-street\",\"neighborhoodUid\":\"upper-west-side\",\"url\":\"/rentals/upper-west-side/253-west-72nd-street/253-west-72nd-street-apartment-710\",\"apartmentName\":\"710\",\"bedrooms\":\"1 Bedroom\",\"beds\":1,\"minimumRent\":4850,\"effectiveMinRent\":4850,\"propertyName\":\"253 West 72nd Street\",\"neighborhoodName\":\"Upper West Side\",\"zipCode\":\"10023\"}"])</script>"#;
        let list = parse_brodsky_html(sample);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].address, "253 West 72nd Street");
        assert_eq!(list[0].unit.as_deref(), Some("710"));
        assert_eq!(list[0].monthly_rent, Some(4850));
        assert_eq!(list[0].borough_hint, Some(1));
        assert_eq!(
            list[0].url,
            "https://brodsky.com/rentals/upper-west-side/253-west-72nd-street/253-west-72nd-street-apartment-710"
        );
    }

    #[test]
    fn test_housing_connect_filters_expired_lotteries() {
        let lotteries = vec![
            HcLotteryRow {
                lottery_id: Some("7663".into()),
                lottery_name: Some("1619 Undercliff Avenue".into()),
                lottery_end_date: Some("2026-12-18T00:00:00.000".into()),
                unit_count: Some("6".into()),
                unit_distribution_studio: None,
                unit_distribution_1bed: Some("3".into()),
                unit_distribution_2bed: Some("3".into()),
                unit_distribution_3bed: None,
                applied_income_ami_extremely_low: None,
                applied_income_ami_very_low: None,
                applied_income_ami_low: Some("6".into()),
                applied_income_ami_moderate: None,
                applied_income_ami_middle: None,
                borough: Some("BX".into()),
                postcode: Some("10453".into()),
            },
            HcLotteryRow {
                lottery_id: Some("1001".into()),
                lottery_name: Some("Expired Lottery".into()),
                lottery_end_date: Some("2026-11-01T00:00:00.000".into()),
                unit_count: Some("4".into()),
                unit_distribution_studio: None,
                unit_distribution_1bed: None,
                unit_distribution_2bed: None,
                unit_distribution_3bed: None,
                applied_income_ami_extremely_low: None,
                applied_income_ami_very_low: None,
                applied_income_ami_low: None,
                applied_income_ami_moderate: None,
                applied_income_ami_middle: None,
                borough: Some("MN".into()),
                postcode: Some("10001".into()),
            },
        ];
        let bldgs = vec![
            HcBuildingRow {
                lottery_id: Some("7663".into()),
                hc_building_id: Some("99".into()),
                hpd_building_id: Some("12345".into()),
                house_number: Some("1619".into()),
                street_name: Some("UNDERCLIFF AVENUE".into()),
                borough: Some("BX".into()),
                address_zipcode: Some("10453".into()),
                address_bbl: Some("2028790190".into()),
                unit_count: Some("6".into()),
            },
            HcBuildingRow {
                lottery_id: Some("1001".into()),
                hc_building_id: Some("100".into()),
                hpd_building_id: None,
                house_number: Some("100".into()),
                street_name: Some("MAIN ST".into()),
                borough: Some("MN".into()),
                address_zipcode: Some("10001".into()),
                address_bbl: Some("1000010001".into()),
                unit_count: Some("4".into()),
            },
        ];

        let out = parse_housing_connect_rows(&lotteries, &bldgs, "2026-12-02");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].listing_id, "hc-7663-99");
        assert_eq!(out[0].direct_bbl.as_deref(), Some("2028790190"));
        assert_eq!(out[0].deadline.as_deref(), Some("2026-12-18"));
    }

    #[test]
    fn test_rockrose_html_parser() {
        let html = r#"
            <header><a href="https://rockrose.com/listing/618-3/">img</a></header>
            <div class="grid-card__card-content">
                <div class="address-wrapper">
                    <span class='address'>410 W 53rd Street,<br>Manhattan, NY 10019</span>
                    <span class='address'>#618</span>
                    <span class='neighborhood text-gray'>Midtown West</span>
                </div>
                <ul>
                    <li class='price'>$3,830</li>
                    <li class='size'>Studio, 1 Bath</li>
                </ul>
            </div>
        "#;
        let out = parse_rockrose_html(html);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].address, "410 W 53rd Street");
        assert_eq!(out[0].unit.as_deref(), Some("618"));
        assert_eq!(out[0].monthly_rent, Some(3830));
        assert_eq!(out[0].bedrooms, Some(0.0));
        assert_eq!(out[0].borough_hint, Some(1));
        assert_eq!(out[0].url, "https://rockrose.com/listing/618-3/");
    }

    #[test]
    fn test_stonehenge_html_parser() {
        let html = r#"
            <a title="Stonehenge 61 - N-02C" href="/apartments/1143scnd-n-02c" class="padding-xsmall w-inline-block">
                <div fs-cmsfilter-field="Neighborhood" class="cards-text">Upper East Side</div>
                <h4 fs-cmsfilter-field="building" class="heading-style-h4">Stonehenge 61</h4>
                <h4 class="heading-style-h4 text-color-secondary text-size-medium">N-02C</h4>
                <div class="text-color-secondary text-size-small cards-text">252 East 61st Street</div>
                <div fs-cmsfilter-field="Bedroom" class="text-size-small">1 BR</div>
                <h4 wfu-format="usd" fs-cmsfilter-field="Price" class="card-price">3895</h4>
            </a>
        "#;
        let out = parse_stonehenge_html(html);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].address, "252 East 61st Street");
        assert_eq!(out[0].unit.as_deref(), Some("N-02C"));
        assert_eq!(out[0].monthly_rent, Some(3895));
        assert_eq!(out[0].bedrooms, Some(1.0));
        assert_eq!(
            out[0].url,
            "https://www.stonehengenyc.com/apartments/1143scnd-n-02c"
        );
    }

    #[test]
    fn test_zori_csv_parser_and_neighborhoods() {
        let csv = "RegionID,SizeRank,RegionName,RegionType,StateName,State,City,Metro,CountyName,2026-09-30,2026-10-31\n\
                   61623,1,10009,zip,NY,NY,New York,New York,New York,4700.5,4742.2\n\
                   99999,2,90210,zip,CA,CA,Beverly Hills,LA,LA,5000,5100\n";
        let (map, latest) = parse_zori_ny_csv(csv).unwrap();
        assert_eq!(latest, "2026-10-31");
        assert_eq!(map.get("10009"), Some(&4742));
        assert!(!map.contains_key("90210"));

        assert_eq!(
            crate::hpd::derive_nyc_neighborhood(1, "10012", Some(40.722), Some(-73.996)),
            "Little Italy / Nolita"
        );
        assert_eq!(
            crate::hpd::derive_nyc_neighborhood(1, "10014", Some(40.733), Some(-74.003)),
            "West Village"
        );
        assert_eq!(
            crate::hpd::derive_nyc_neighborhood(3, "11211", Some(40.714), Some(-73.957)),
            "Williamsburg"
        );
    }

    #[test]
    fn test_rentcast_json_parser_and_astoria_walkup_match() {
        let json = r#"[
            {
                "id": "astoria-1",
                "formattedAddress": "31-50 33rd St, Apt 4B, Astoria, NY 11106",
                "addressLine1": "31-50 33rd St",
                "addressLine2": "Apt 4B",
                "city": "Queens",
                "state": "NY",
                "zipCode": "11106",
                "price": 2450,
                "bedrooms": 1,
                "bathrooms": 1,
                "squareFootage": 650,
                "status": "Active",
                "listedDate": "2026-11-29T00:00:00.000Z"
            },
            {
                "id": "mn-walkup-2",
                "formattedAddress": "235 East 92nd Street #3A, New York, NY 10128",
                "addressLine1": "235 East 92nd Street #3A",
                "city": "New York",
                "state": "NY",
                "zipCode": "10128",
                "price": 3100,
                "bedrooms": 2,
                "bathrooms": 1,
                "status": "Active",
                "listedDate": "2026-11-28T00:00:00.000Z"
            },
            {
                "id": "bk-3",
                "formattedAddress": "1420 Carroll St, Unit 2C, Brooklyn, NY 11213",
                "addressLine1": "1420 Carroll St",
                "addressLine2": "Unit 2C",
                "city": "Brooklyn",
                "state": "NY",
                "zipCode": "11213",
                "price": 2200,
                "bedrooms": 1,
                "status": "Active"
            },
            {
                "id": "bx-inactive",
                "addressLine1": "1619 Undercliff Ave",
                "city": "Bronx",
                "zipCode": "10453",
                "price": 1950,
                "status": "Inactive"
            }
        ]"#;

        let (items, raw_count) = parse_rentcast_page_json(json, 4).unwrap();
        assert_eq!(raw_count, 4);
        assert_eq!(items.len(), 3); // inactive filtered out

        // Verify Astoria Queens hyphenated walkup matches O(1) index cleanly
        let mut idx = RsAddressIndex::default();
        idx.insert_building(
            "4006140061-01".into(),
            "4006140061".into(),
            4,
            Some(420591),
            "31-50",
            "33 ST",
            None,
            "11106",
        );
        idx.insert_building(
            "1015380021-01".into(),
            "1015380021".into(),
            1,
            Some(1065),
            "235",
            "E 92 ST",
            None,
            "10128",
        );

        assert_eq!(items[0].unit.as_deref(), Some("4B"));
        assert_eq!(items[0].monthly_rent, Some(2450));
        assert_eq!(items[0].borough_hint, Some(4));
        assert_eq!(
            idx.resolve_direct(&items[0]),
            Some(("4006140061".into(), "4006140061-01".into()))
        );

        assert_eq!(items[1].unit.as_deref(), Some("3A"));
        assert_eq!(items[1].borough_hint, Some(1));
        assert_eq!(
            idx.resolve_direct(&items[1]),
            Some(("1015380021".into(), "1015380021-01".into()))
        );

        assert_eq!(items[2].unit.as_deref(), Some("2C"));
        assert_eq!(items[2].borough_hint, Some(3));
    }

    #[test]
    fn test_rentcast_pagination_stop_and_env_parser() {
        // Hard compile-time clamp: physically impossible to exceed 25 calls
        assert_eq!(clamp_rentcast_max_calls(0), 1);
        assert_eq!(clamp_rentcast_max_calls(3), 3);
        assert_eq!(clamp_rentcast_max_calls(100), HARD_MAX_RENTCAST_CALLS);

        assert!(should_continue_rentcast_page(500, 500, 1, 3));
        assert!(!should_continue_rentcast_page(499, 500, 1, 3));
        assert!(!should_continue_rentcast_page(500, 500, 3, 3));
        assert!(!should_continue_rentcast_page(500, 500, 25, 100));

        // NJ spillover is dropped by state == "NY" filter
        let spillover_json = r#"[
            {"id":"nj-1","addressLine1":"100 River St","city":"Hoboken","state":"NJ","zipCode":"07030","price":3200,"status":"Active"},
            {"id":"ny-1","addressLine1":"235 East 92nd Street","city":"New York","state":"NY","zipCode":"10128","price":3100,"status":"Active"}
        ]"#;
        let (items, raw) = parse_rentcast_page_json(spillover_json, 0).unwrap();
        assert_eq!(raw, 2);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].listing_id, "rc-ny-1");

        assert_eq!(
            parse_rentcast_env_file("# comment\nexport RENTCAST_API_KEY=\"rc_test_123\"\n"),
            Some("rc_test_123".to_string())
        );
        assert_eq!(
            parse_rentcast_env_file("RENTCAST_API_KEY=plain_key\n"),
            Some("plain_key".to_string())
        );
        assert_eq!(
            parse_rentcast_env_file("raw_single_line_key_32chars\n"),
            Some("raw_single_line_key_32chars".to_string())
        );
    }

    #[test]
    fn test_related_rentals_html_parser() {
        let html = r#"
            {"address":"535 West 23rd Street, New York, NY 10011"}
            <article data-api-id="27069" data-price="6350" data-brand="New York City" data-category="Chelsea" data-variant="0.5bd 1.0ba" data-dimension6="0.5">
              <a href="/apartment-rentals/new-york-city/chelsea/the-tate/alcove-studio-1-bath-27069">View</a>
            </article>
        "#;
        let out = parse_related_building_html(html);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].listing_id, "rel-27069");
        assert_eq!(out[0].address, "535 West 23rd Street");
        assert_eq!(out[0].monthly_rent, Some(6350));
        assert_eq!(out[0].bedrooms, Some(0.0));
        assert_eq!(out[0].borough_hint, Some(1));
        assert_eq!(
            out[0].url,
            "https://www.relatedrentals.com/apartment-rentals/new-york-city/chelsea/the-tate/alcove-studio-1-bath-27069"
        );
    }
}
