use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use chrono::Utc;
use pdf_inspector::TextItem;
use rayon::prelude::*;
use regex::Regex;
use rusqlite::Connection;

use crate::db;
use crate::models::{
    self, BblLot, Borough, Building, ScrapeRun, make_bldg_id, normalize_bbl,
    parse_dhcr_status_flags, sha256_hex,
};

const RGB_LISTS_URL: &str =
    "https://rentguidelinesboard.cityofnewyork.us/resources/rent-stabilized-building-lists/";

/// Raw row extracted from a DHCR PDF page before lot/building grouping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawDhcrRow {
    pub zipcode: String,
    pub bldgno1: String,
    pub street1: String,
    pub stsufx1: String,
    pub bldgno2: String,
    pub street2: String,
    pub stsufx2: String,
    pub city: String,
    pub county: String,
    pub status1: String,
    pub status2: String,
    pub status3: String,
    pub block: u32,
    pub lot: u32,
}

/// Auto-discovers, downloads, parses (via `pdf-inspector` + `rayon`), and upserts all 5 NYC
/// borough DHCR Rent-Stabilized Building List PDFs into SQLite with SHA-256 change detection.
pub fn sync_dhcr(db_path: &Path, pdf_dir: &Path, force: bool) -> Result<()> {
    let t0 = Instant::now();
    std::fs::create_dir_all(pdf_dir)
        .with_context(|| format!("failed to create PDF dir {}", pdf_dir.display()))?;

    let mut conn = db::open_db(db_path)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(90))
        .user_agent("nyc-rs-index/0.1 (+https://github.com/girnarholdings)")
        .build()
        .context("failed to build HTTP client")?;

    let urls = discover_dhcr_pdf_urls(&client);
    println!("DHCR sync: resolved 5 borough PDF URLs:");
    for boro in Borough::ALL {
        println!("  {} -> {}", boro.name(), urls[&boro]);
    }

    // Download all 5 borough PDFs concurrently via rayon.
    let downloaded: Vec<(Borough, String, PathBuf, Vec<u8>, String)> = Borough::ALL
        .par_iter()
        .map(|&boro| {
            let url = urls[&boro].clone();
            let filename = url
                .rsplit('/')
                .next()
                .filter(|s| s.ends_with(".pdf"))
                .unwrap_or("dhcr.pdf");
            let local_path = pdf_dir.join(filename);
            let bytes = fetch_or_load_pdf(&client, &url, &local_path, force)
                .with_context(|| format!("failed to obtain PDF for {}", boro.name()))?;
            let sha = sha256_hex(&bytes);
            Ok((boro, url, local_path, bytes, sha))
        })
        .collect::<Result<Vec<_>>>()?;

    // Determine which boroughs need parsing based on SHA-256 in `scrape_runs`.
    let mut to_parse = Vec::new();
    for (boro, url, path, bytes, sha) in downloaded {
        let run_key = format!("dhcr_{}", boro.code());
        let prev_sha = db::get_scrape_sha256(&conn, &run_key)?;
        if !force && prev_sha.as_deref() == Some(sha.as_str()) {
            println!(
                "  [{}] unchanged (sha256={}..), skipping re-parse",
                boro.name(),
                &sha[..12]
            );
            continue;
        }
        to_parse.push((boro, url, path, bytes, sha, run_key));
    }

    if to_parse.is_empty() {
        println!(
            "DHCR sync: all 5 boroughs up-to-date in {:.2}s.",
            t0.elapsed().as_secs_f64()
        );
        return Ok(());
    }

    // Parse all changed PDFs in parallel across boroughs using rayon.
    let parsed: Vec<(
        Borough,
        String,
        String,
        String,
        Vec<BblLot>,
        Vec<Building>,
        usize,
    )> = to_parse
        .into_par_iter()
        .map(|(boro, url, _path, bytes, sha, run_key)| {
            let bt = Instant::now();
            let (lots, buildings, raw_rows) = parse_dhcr_pdf_bytes(boro, &bytes)
                .with_context(|| format!("failed to parse DHCR PDF for {}", boro.name()))?;
            println!(
                "  [{}] parsed {} raw rows -> {} lots, {} buildings in {:.2}s",
                boro.name(),
                raw_rows,
                lots.len(),
                buildings.len(),
                bt.elapsed().as_secs_f64()
            );
            Ok((boro, url, sha, run_key, lots, buildings, raw_rows))
        })
        .collect::<Result<Vec<_>>>()?;

    // Upsert each borough into SQLite in a single transaction per borough.
    let mut total_lots = 0usize;
    let mut total_bldgs = 0usize;
    for (boro, url, sha, run_key, lots, buildings, raw_rows) in parsed {
        total_lots += lots.len();
        total_bldgs += buildings.len();
        db::upsert_dhcr_borough(&mut conn, &lots, &buildings)
            .with_context(|| format!("failed to upsert DHCR rows for {}", boro.name()))?;
        record_dhcr_run(
            &conn,
            &run_key,
            &url,
            &sha,
            buildings.len() as u64,
            lots.len(),
            raw_rows,
        )?;
    }

    println!(
        "DHCR sync complete: upserted {} lots, {} buildings in {:.2}s.",
        total_lots,
        total_bldgs,
        t0.elapsed().as_secs_f64()
    );
    Ok(())
}

fn record_dhcr_run(
    conn: &Connection,
    run_key: &str,
    url: &str,
    sha: &str,
    bldg_count: u64,
    lot_count: usize,
    raw_rows: usize,
) -> Result<()> {
    db::record_scrape_run(
        conn,
        &ScrapeRun {
            run_key: run_key.to_string(),
            source_url: url.to_string(),
            sha256: Some(sha.to_string()),
            row_count: bldg_count,
            status: "ok".to_string(),
            finished_at: Utc::now().to_rfc3339(),
            notes: Some(format!("lots={lot_count}, raw_rows={raw_rows}")),
        },
    )
}

/// Auto-discovers the latest DHCR PDF URLs from the NYC Rent Guidelines Board page,
/// selecting the highest year per borough and falling back to `Borough::default_dhcr_pdf_url`.
pub(crate) fn discover_dhcr_pdf_urls(
    client: &reqwest::blocking::Client,
) -> HashMap<Borough, String> {
    let mut out: HashMap<Borough, String> = Borough::ALL
        .into_iter()
        .map(|b| (b, b.default_dhcr_pdf_url().to_string()))
        .collect();

    let html = match client
        .get(RGB_LISTS_URL)
        .timeout(Duration::from_secs(20))
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.text())
    {
        Ok(h) => h,
        Err(e) => {
            eprintln!("DHCR discovery warning (using 2025 fallback URLs): {e}");
            return out;
        }
    };

    let discovered = extract_latest_pdf_urls_from_html(&html);
    for (boro, url) in discovered {
        out.insert(boro, url);
    }
    out
}

/// Pure HTML parser for DHCR PDF auto-discovery (unit-testable without network).
pub(crate) fn extract_latest_pdf_urls_from_html(html: &str) -> HashMap<Borough, String> {
    let pdf_re = Regex::new(r#"https?://[^"'\s<>]+?\.pdf"#).expect("valid pdf regex");
    let year_re = Regex::new(r"(20[1-3][0-9])").expect("valid year regex");

    let mut best: HashMap<Borough, (u32, String)> = HashMap::new();
    for m in pdf_re.find_iter(html) {
        let url = m.as_str();
        let upper = url.to_ascii_uppercase();
        if !upper.contains("DHCR") {
            continue;
        }
        let boro = if upper.contains("MANHATTAN") {
            Borough::Manhattan
        } else if upper.contains("BRONX") {
            Borough::Bronx
        } else if upper.contains("BROOKLYN") {
            Borough::Brooklyn
        } else if upper.contains("QUEENS") {
            Borough::Queens
        } else if upper.contains("STATEN") {
            Borough::StatenIsland
        } else {
            continue;
        };

        // Prefer the year in the filename (e.g. `2025-DHCR-Bldg-File-...`) over the upload path year.
        let filename = url.rsplit('/').next().unwrap_or(url);
        let year: u32 = year_re
            .captures(filename)
            .and_then(|c| c.get(1))
            .and_then(|g| g.as_str().parse().ok())
            .unwrap_or(0);

        match best.get(&boro) {
            Some((prev_year, _)) if *prev_year >= year => {}
            _ => {
                best.insert(boro, (year, url.to_string()));
            }
        }
    }

    best.into_iter().map(|(b, (_, u))| (b, u)).collect()
}

fn fetch_or_load_pdf(
    client: &reqwest::blocking::Client,
    url: &str,
    local_path: &Path,
    force: bool,
) -> Result<Vec<u8>> {
    if !force && local_path.exists() {
        let meta = std::fs::metadata(local_path)?;
        if meta.len() > 10_000 {
            return std::fs::read(local_path)
                .with_context(|| format!("failed to read cached PDF {}", local_path.display()));
        }
    }

    let resp = client
        .get(url)
        .send()
        .with_context(|| format!("GET {url} failed"))?
        .error_for_status()
        .with_context(|| format!("GET {url} returned HTTP error"))?;
    let bytes = resp
        .bytes()
        .with_context(|| format!("failed reading body for {url}"))?
        .to_vec();

    if bytes.len() < 1024 || !bytes.starts_with(b"%PDF") {
        return Err(anyhow!(
            "downloaded content from {url} does not look like a PDF ({} bytes)",
            bytes.len()
        ));
    }

    // Write atomically via temp file in same directory.
    let tmp_path = local_path.with_extension("pdf.tmp");
    std::fs::write(&tmp_path, &bytes)
        .with_context(|| format!("failed writing {}", tmp_path.display()))?;
    std::fs::rename(&tmp_path, local_path)
        .with_context(|| format!("failed renaming temp PDF to {}", local_path.display()))?;
    Ok(bytes)
}

/// Parses a DHCR PDF from bytes into normalized parent `BblLot`s and sub-parent `Building`s.
pub(crate) fn parse_dhcr_pdf_bytes(
    default_boro: Borough,
    bytes: &[u8],
) -> Result<(Vec<BblLot>, Vec<Building>, usize)> {
    let items = pdf_inspector::extract_text_with_positions_mem(bytes)
        .map_err(|e| anyhow!("pdf_inspector extraction failed: {e}"))?;
    let raw_rows = extract_rows_from_text_items(&items);
    let raw_count = raw_rows.len();
    let (lots, buildings) = group_dhcr_rows(default_boro, &raw_rows);
    Ok((lots, buildings, raw_count))
}

/// Groups `pdf_inspector::TextItem`s by page and Y-coordinate band, bucketing each row into the
/// 14 verified DHCR column X-bands documented in `SCHEMA.md`.
pub(crate) fn extract_rows_from_text_items(items: &[TextItem]) -> Vec<RawDhcrRow> {
    let mut by_page: BTreeMap<u32, Vec<&TextItem>> = BTreeMap::new();
    for item in items {
        if item.text.trim().is_empty() {
            continue;
        }
        // Skip page title / header banner near top of landscape page (y > 574pt).
        if item.y > 574.0 {
            continue;
        }
        by_page.entry(item.page).or_default().push(item);
    }

    let mut rows_out = Vec::with_capacity(items.len() / 10);

    for (_page, mut page_items) in by_page {
        // Sort top-to-bottom (y descending), then left-to-right (x ascending).
        page_items.sort_by(|a, b| {
            b.y.partial_cmp(&a.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
        });

        // Cluster items into horizontal rows where |y_a - y_b| < 3.5pt (rows are ~10.64pt apart).
        let mut current_row: Vec<&TextItem> = Vec::new();
        let mut row_y: f32 = 0.0;

        for item in page_items {
            if current_row.is_empty() {
                row_y = item.y;
                current_row.push(item);
            } else if (item.y - row_y).abs() < 3.5 {
                current_row.push(item);
            } else {
                if let Some(parsed) = parse_row_items(&mut current_row) {
                    rows_out.push(parsed);
                }
                current_row.clear();
                row_y = item.y;
                current_row.push(item);
            }
        }
        if !current_row.is_empty()
            && let Some(parsed) = parse_row_items(&mut current_row)
        {
            rows_out.push(parsed);
        }
    }

    rows_out
}

/// Buckets one horizontal row's `TextItem`s into the 14 DHCR columns and validates it as a data row.
fn parse_row_items(row_items: &mut [&TextItem]) -> Option<RawDhcrRow> {
    row_items.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));

    let mut cols: [Vec<&TextItem>; 14] = Default::default();
    for &item in row_items.iter() {
        let idx = x_to_column_index(item.x);
        cols[idx].push(item);
    }

    let zip_raw = join_col_items(&cols[0]);
    let zip: String = zip_raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if zip.len() != 5 {
        return None;
    }

    let block_str: String = join_col_items(&cols[12])
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect();
    let lot_str: String = join_col_items(&cols[13])
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect();

    let block: u32 = block_str.parse().ok()?;
    let lot: u32 = lot_str.parse().ok()?;
    if block == 0 || lot == 0 {
        return None;
    }

    let bldgno1 = collapse_ws(&join_col_items(&cols[1]));
    let street1 = collapse_ws(&join_col_items(&cols[2]));
    if bldgno1.eq_ignore_ascii_case("BLDGNO1") || (bldgno1.is_empty() && street1.is_empty()) {
        return None;
    }

    let stsufx1 = collapse_ws(&join_col_items(&cols[3]));
    let bldgno2 = collapse_ws(&join_col_items(&cols[4]));
    let street2 = collapse_ws(&join_col_items(&cols[5]));
    let stsufx2 = collapse_ws(&join_col_items(&cols[6]));
    let city = collapse_ws(&join_col_items(&cols[7]));
    let county = collapse_ws(&join_col_items(&cols[8]));
    let status1 = normalize_status_text(&join_col_items(&cols[9]));
    let status2 = normalize_status_text(&join_col_items(&cols[10]));
    let status3 = normalize_status_text(&join_col_items(&cols[11]));

    Some(RawDhcrRow {
        zipcode: zip,
        bldgno1,
        street1,
        stsufx1,
        bldgno2,
        street2,
        stsufx2,
        city,
        county,
        status1,
        status2,
        status3,
        block,
        lot,
    })
}

/// Verified 14 column X-bands from `SCHEMA.md` (landscape 792pt DHCR PDFs).
fn x_to_column_index(x: f32) -> usize {
    if x < 40.0 {
        0 // ZIP
    } else if x < 92.0 {
        1 // BLDGNO1
    } else if x < 166.0 {
        2 // STREET1
    } else if x < 210.0 {
        3 // STSUFX1
    } else if x < 258.0 {
        4 // BLDGNO2
    } else if x < 307.0 {
        5 // STREET2
    } else if x < 350.0 {
        6 // STSUFX2
    } else if x < 403.0 {
        7 // CITY
    } else if x < 446.0 {
        8 // COUNTY
    } else if x < 522.0 {
        9 // STATUS1
    } else if x < 613.0 {
        10 // STATUS2
    } else if x < 698.0 {
        11 // STATUS3
    } else if x < 738.0 {
        12 // BLOCK
    } else {
        13 // LOT
    }
}

/// Joins `TextItem`s within a single column cell, avoiding spurious spaces when proportional-font
/// kerning splits a single word into tightly adjacent fragments.
fn join_col_items(items: &[&TextItem]) -> String {
    if items.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let mut prev_end: Option<f32> = None;
    for item in items {
        let t = item.text.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(end_x) = prev_end {
            let gap = item.x - end_x;
            // Small kerning gap (<1.8pt) -> same word; wider gap -> space separator.
            if gap > 1.8 && !out.ends_with(' ') {
                out.push(' ');
            }
        }
        out.push_str(t);
        prev_end = Some(item.x + item.width);
    }
    out
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Normalizes known DHCR PDF kerning glitches in STATUS1/STATUS2/STATUS3 text.
pub(crate) fn normalize_status_text(raw: &str) -> String {
    let cleaned = collapse_ws(raw).to_ascii_uppercase();
    if cleaned.is_empty() {
        return cleaned;
    }
    let compact: String = cleaned.chars().filter(|c| !c.is_whitespace()).collect();
    if compact == "GARDENCOMPLEX" {
        return "GARDEN COMPLEX".to_string();
    }
    if compact == "MULTIPLEDWELLINGA" {
        return "MULTIPLE DWELLING A".to_string();
    }
    if compact == "MULTIPLEDWELLINGB" {
        return "MULTIPLE DWELLING B".to_string();
    }
    if compact == "ROOMINGHOUSE" {
        return "ROOMING HOUSE".to_string();
    }
    if compact == "COOP/CONDOPLANFILE" || compact == "COOP/CONDOPLANFILED" {
        return "COOP/CONDO PLAN FILED".to_string();
    }
    cleaned
}

fn join_non_empty(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Groups raw DHCR rows into canonical parent `BblLot`s and sub-parent `Building`s,
/// deduplicating per-lot addresses and assigning deterministic `{bbl}-{seq:02}` IDs.
pub(crate) fn group_dhcr_rows(
    default_boro: Borough,
    rows: &[RawDhcrRow],
) -> (Vec<BblLot>, Vec<Building>) {
    let now = Utc::now().to_rfc3339();

    struct LotAcc {
        borough: u8,
        block: u32,
        lot: u32,
        zipcode: String,
        city: String,
        /// Keyed by normalized `primary_address` (BTreeMap ensures deterministic lexicographic order).
        buildings: BTreeMap<String, BldgAcc>,
    }

    struct BldgAcc {
        house_num1: String,
        street1: String,
        primary_address: String,
        secondary_address: Option<String>,
        zipcode: String,
        status1: String,
        status2: Option<String>,
        status3: Option<String>,
        status_flags: u16,
    }

    let mut lot_map: BTreeMap<String, LotAcc> = BTreeMap::new();

    for r in rows {
        let boro = Borough::parse_str(&r.county).unwrap_or(default_boro);
        let Some(bbl) = normalize_bbl(boro.id(), r.block, r.lot) else {
            continue;
        };

        let street1_full = join_non_empty(&[&r.street1, &r.stsufx1]).to_ascii_uppercase();
        let house_num1 = r.bldgno1.to_ascii_uppercase();
        let primary_address = join_non_empty(&[&house_num1, &street1_full]);
        if primary_address.is_empty() {
            continue;
        }

        let secondary_address = if !r.bldgno2.is_empty() || !r.street2.is_empty() {
            let s2 = join_non_empty(&[&r.bldgno2, &r.street2, &r.stsufx2]).to_ascii_uppercase();
            if s2.is_empty() { None } else { Some(s2) }
        } else {
            None
        };

        let status1 = if r.status1.is_empty() {
            "RENT STABILIZED".to_string()
        } else {
            r.status1.clone()
        };
        let status2 = if r.status2.is_empty() {
            None
        } else {
            Some(r.status2.clone())
        };
        let status3 = if r.status3.is_empty() {
            None
        } else {
            Some(r.status3.clone())
        };
        let flags = parse_dhcr_status_flags(&status1, status2.as_deref(), status3.as_deref());

        let city = if r.city.is_empty() {
            boro.name().to_ascii_uppercase()
        } else {
            r.city.to_ascii_uppercase()
        };

        let lot_entry = lot_map.entry(bbl).or_insert_with(|| LotAcc {
            borough: boro.id(),
            block: r.block,
            lot: r.lot,
            zipcode: r.zipcode.clone(),
            city,
            buildings: BTreeMap::new(),
        });

        lot_entry
            .buildings
            .entry(primary_address.clone())
            .and_modify(|existing| {
                existing.status_flags |= flags;
                if existing.secondary_address.is_none() && secondary_address.is_some() {
                    existing.secondary_address = secondary_address.clone();
                }
                if existing.status2.is_none() && status2.is_some() {
                    existing.status2 = status2.clone();
                }
                if existing.status3.is_none() && status3.is_some() {
                    existing.status3 = status3.clone();
                }
            })
            .or_insert_with(|| BldgAcc {
                house_num1,
                street1: street1_full,
                primary_address,
                secondary_address,
                zipcode: r.zipcode.clone(),
                status1,
                status2,
                status3,
                status_flags: flags,
            });
    }

    let mut lots = Vec::with_capacity(lot_map.len());
    let mut buildings = Vec::with_capacity(lot_map.len());

    for (bbl, acc) in lot_map {
        let count = acc.buildings.len() as u32;
        lots.push(BblLot {
            bbl: bbl.clone(),
            borough: acc.borough,
            block: acc.block,
            lot: acc.lot,
            zipcode: acc.zipcode,
            city: acc.city,
            dhcr_building_count: count,
            pluto_units_res: None,
            pluto_units_total: None,
            year_built: None,
            owner_name: None,
            lat: None,
            lon: None,
            neighborhood: None,
            updated_at: now.clone(),
        });

        for (idx, (_key, b)) in acc.buildings.into_iter().enumerate() {
            let bldg_id = make_bldg_id(&bbl, idx + 1);
            buildings.push(Building {
                bldg_id,
                bbl: bbl.clone(),
                borough: acc.borough,
                hpd_building_id: None,
                bin: None,
                house_num1: b.house_num1,
                street1: b.street1,
                primary_address: b.primary_address,
                secondary_address: b.secondary_address,
                zipcode: b.zipcode,
                status1: b.status1,
                status2: b.status2,
                status3: b.status3,
                status_flags: b.status_flags & models::flags::DHCR_MASK,
                residential_units: None,
                stories: None,
                year_built: None,
                owner_name: None,
            });
        }
    }

    (lots, buildings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::flags;

    #[test]
    fn test_discover_prefers_latest_year() {
        let html = r#"
            <a href="https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2023/10/2022-DHCR-Staten-Island.pdf">Old SI</a>
            <a href="https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2026/11/2025-DHCR-Bldg-File-Staten-Island.pdf">New SI</a>
            <a href="https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2026/11/2025-DHCR-Bldg-File-Manhattan.pdf">MN</a>
        "#;
        let urls = extract_latest_pdf_urls_from_html(html);
        assert_eq!(
            urls.get(&Borough::StatenIsland).map(String::as_str),
            Some(
                "https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2026/11/2025-DHCR-Bldg-File-Staten-Island.pdf"
            )
        );
        assert_eq!(
            urls.get(&Borough::Manhattan).map(String::as_str),
            Some(
                "https://rentguidelinesboard.cityofnewyork.us/wp-content/uploads/2026/11/2025-DHCR-Bldg-File-Manhattan.pdf"
            )
        );
    }

    #[test]
    fn test_multi_address_parent_subparent_grouping() {
        let rows = vec![
            RawDhcrRow {
                zipcode: "10301".into(),
                bldgno1: "22".into(),
                street1: "ARLO".into(),
                stsufx1: "RD".into(),
                bldgno2: "".into(),
                street2: "".into(),
                stsufx2: "".into(),
                city: "STATEN ISLAND".into(),
                county: "64".into(),
                status1: "MULTIPLE DWELLING A".into(),
                status2: "GARDEN COMPLEX".into(),
                status3: "".into(),
                block: 595,
                lot: 15,
            },
            RawDhcrRow {
                zipcode: "10301".into(),
                bldgno1: "6 TO 14".into(),
                street1: "ARLO".into(),
                stsufx1: "RD".into(),
                bldgno2: "351".into(),
                street2: "WOODSTOCK".into(),
                stsufx2: "AVE".into(),
                city: "STATEN ISLAND".into(),
                county: "64".into(),
                status1: "MULTIPLE DWELLING A".into(),
                status2: "GARDEN COMPLEX".into(),
                status3: "421-A (1-15)".into(),
                block: 595,
                lot: 15,
            },
            // Duplicate of 22 ARLO RD should merge flags, not create a 3rd building
            RawDhcrRow {
                zipcode: "10301".into(),
                bldgno1: "22".into(),
                street1: "ARLO".into(),
                stsufx1: "RD".into(),
                bldgno2: "".into(),
                street2: "".into(),
                stsufx2: "".into(),
                city: "STATEN ISLAND".into(),
                county: "64".into(),
                status1: "MULTIPLE DWELLING A".into(),
                status2: "J-51".into(),
                status3: "".into(),
                block: 595,
                lot: 15,
            },
        ];

        let (lots, buildings) = group_dhcr_rows(Borough::StatenIsland, &rows);
        assert_eq!(lots.len(), 1);
        assert_eq!(lots[0].bbl, "5005950015");
        assert_eq!(lots[0].dhcr_building_count, 2);
        assert_eq!(buildings.len(), 2);

        // Lexicographic order: "22 ARLO RD" < "6 TO 14 ARLO RD"
        assert_eq!(buildings[0].bldg_id, "5005950015-01");
        assert_eq!(buildings[0].primary_address, "22 ARLO RD");
        assert_ne!(buildings[0].status_flags & flags::GARDEN_COMPLEX, 0);
        assert_ne!(buildings[0].status_flags & flags::STATUS_J51, 0);

        assert_eq!(buildings[1].bldg_id, "5005950015-02");
        assert_eq!(buildings[1].primary_address, "6 TO 14 ARLO RD");
        assert_eq!(
            buildings[1].secondary_address.as_deref(),
            Some("351 WOODSTOCK AVE")
        );
        assert_ne!(buildings[1].status_flags & flags::STATUS_421A, 0);
    }

    #[test]
    fn test_real_staten_island_pdf_parsing() {
        let si_path = Path::new("data/raw/pdfs/2025-DHCR-Bldg-File-Staten-Island.pdf");
        if !si_path.exists() {
            return;
        }
        let bytes = std::fs::read(si_path).expect("read SI pdf");
        let (lots, buildings, raw_rows) =
            parse_dhcr_pdf_bytes(Borough::StatenIsland, &bytes).expect("parse SI pdf");
        println!(
            "SI PDF: raw_rows={}, lots={}, buildings={}",
            raw_rows,
            lots.len(),
            buildings.len()
        );
        assert!(
            raw_rows >= 150,
            "expected >=150 raw rows in SI PDF, got {raw_rows}"
        );
        assert!(
            lots.len() >= 100,
            "expected >=100 lots in SI PDF, got {}",
            lots.len()
        );
        assert!(buildings.len() >= lots.len());
        // Verify multi-building lot 5005950015 (Arlo Rd) is grouped cleanly
        let arlo_lot = lots.iter().find(|l| l.bbl == "5005950015");
        assert!(arlo_lot.is_some(), "expected BBL 5005950015 in SI PDF");
        assert!(
            arlo_lot.unwrap().dhcr_building_count > 1,
            "expected 5005950015 to be a multi-building lot"
        );
    }
}
