use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use chrono::Utc;
use rusqlite::Connection;
use serde::Deserialize;

use crate::db;
use crate::models::{Borough, GeocodeCacheEntry, OpenListing, ScrapeRun, parse_or_compose_bbl};

const HC_LOTTERIES_URL: &str = "https://data.cityofnewyork.us/resource/vy5i-a666.json";
const HC_BUILDINGS_URL: &str = "https://data.cityofnewyork.us/resource/nibs-na6y.json";
const STUYTOWN_API_URL: &str = "https://units.stuytown.com/api/units?itemsOnPage=500";
const BRODSKY_RENTALS_URL: &str = "https://brodsky.com/rentals";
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
            url: format!("https://www.stuytown.com/nyc-apartments-for-rent/unit/{spk}"),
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
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(15))
        .user_agent("RentStableNYC/0.2 (+https://github.com/girnarholdings/RentStable.NYC)")
        .build()
        .context("failed to build HTTP client")?;

    let sources: Vec<Box<dyn ListingSource>> = vec![
        Box::new(HousingConnectSource),
        Box::new(StuyTownSource),
        Box::new(BrodskySource),
    ];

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
            } else if let Ok(Some(geo_bbl)) = rt.block_on(geocode_with_cache(
                &conn,
                &client,
                &raw,
                &mut geosearch_calls,
            )) {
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

        db::upsert_open_listings_for_source(&mut conn, source_key, &active_rows)?;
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
        assert!(list[0].url.starts_with("https://www.stuytown.com/"));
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
}
