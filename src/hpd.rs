use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use chrono::Utc;
use rayon::prelude::*;
use rusqlite::{Connection, params};
use serde::Deserialize;
use tokio::sync::Semaphore;

use crate::db;
use crate::models::{
    HpdBedbug, HpdComplaint, HpdViolation, ScrapeRun, UnitRecord, flags, parse_or_compose_bbl,
    subway,
};

const HPD_BUILDINGS_URL: &str = "https://data.cityofnewyork.us/resource/kj4p-ruqc.csv";
const PLUTO_URL: &str = "https://data.cityofnewyork.us/resource/64uk-42ks.csv";
const HPD_VIOLATIONS_URL: &str = "https://data.cityofnewyork.us/resource/wvxf-dwi5.csv";
const HPD_COMPLAINTS_URL: &str = "https://data.cityofnewyork.us/resource/ygpa-z7cr.csv";
const HPD_BEDBUGS_URL: &str = "https://data.cityofnewyork.us/resource/wz6d-d3jb.csv";
const MTA_SUBWAY_STATIONS_URL: &str = "https://data.ny.gov/resource/39hk-dx4f.json?$limit=1000";

const BBL_BATCH_SIZE: usize = 180;
const MAX_CONCURRENT_REQUESTS: usize = 12;
const SQLITE_BATCH_SIZE: usize = 25_000;

#[derive(Debug, Clone)]
struct BuildingRef {
    bldg_id: String,
    house_num1: String,
    street1: String,
}

#[derive(Debug, Clone)]
struct HpdBuildingRow {
    building_id: i64,
    bbl: String,
    house_number: String,
    street_name: String,
    bin: Option<String>,
    legal_stories: Option<u16>,
    residential_units: Option<u32>,
}

#[derive(Debug, Clone)]
struct PlutoLotRow {
    bbl: String,
    units_res: Option<u32>,
    units_total: Option<u32>,
    num_floors: Option<u16>,
    year_built: Option<u16>,
    owner_name: Option<String>,
    lat: Option<f64>,
    lon: Option<f64>,
}

/// Ingests official NYC Open Data HPD datasets (`kj4p-ruqc`, `64uk-42ks` PLUTO, `wvxf-dwi5`
/// violations, `ygpa-z7cr` complaints/problems, `wz6d-d3jb` bedbugs) keyed by our rent-stabilized
/// BBLs and rolls up apartment-level records into the `units` table.
pub fn sync_hpd(db_path: &Path, since_year: u16, force: bool) -> Result<()> {
    let t0 = Instant::now();
    let mut conn = db::open_db(db_path)?;

    let bbl_set = db::load_all_bbls(&conn)?;
    if bbl_set.is_empty() {
        bail!("bbl_lots is empty — run `sync-dhcr` before `sync-hpd`");
    }
    let mut bbls_sorted: Vec<String> = bbl_set.iter().cloned().collect();
    bbls_sorted.sort_unstable();
    let bbl_set = Arc::new(bbl_set);

    println!(
        "HPD sync: loaded {} rent-stabilized BBLs (since_year={since_year}, force={force})",
        bbls_sorted.len()
    );

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build tokio runtime")?;

    let mut headers = reqwest::header::HeaderMap::new();
    if let Ok(token) = std::env::var("NYC_OPEN_DATA_APP_TOKEN")
        && !token.trim().is_empty()
        && let Ok(val) = reqwest::header::HeaderValue::from_str(token.trim())
    {
        headers.insert("X-App-Token", val);
    }

    let client = reqwest::Client::builder()
        .default_headers(headers)
        .timeout(Duration::from_secs(120))
        .connect_timeout(Duration::from_secs(20))
        .pool_max_idle_per_host(MAX_CONCURRENT_REQUESTS * 2)
        .user_agent("nyc-rs-index/0.1 (+https://github.com/girnarholdings)")
        .build()
        .context("failed to build async HTTP client")?;

    // Load DHCR building lookup tables for BBL -> sub-building matching.
    let (bbl_to_bldgs, bbl_to_sole) = load_building_refs(&conn)?;

    // 1. HPD Buildings (kj4p-ruqc) -> enrich buildings + build HPD building_id -> bldg_id map.
    let mut hpd_id_to_bldg: HashMap<i64, String> = HashMap::with_capacity(60_000);
    if force || !stage_recently_completed(&conn, "hpd_buildings")? {
        let st = Instant::now();
        let hpd_rows = rt.block_on(fetch_hpd_buildings(&client, Arc::clone(&bbl_set)))?;
        let matched =
            apply_hpd_buildings(&mut conn, &hpd_rows, &bbl_to_bldgs, &mut hpd_id_to_bldg)?;
        println!(
            "  [hpd_buildings] fetched {} matching rows, enriched {} buildings in {:.2}s",
            hpd_rows.len(),
            matched,
            st.elapsed().as_secs_f64()
        );
        record_stage(
            &conn,
            "hpd_buildings",
            HPD_BUILDINGS_URL,
            hpd_rows.len() as u64,
            &format!("matched_buildings={matched}"),
        )?;
    } else {
        println!("  [hpd_buildings] recently completed, reusing DB mapping");
        load_existing_hpd_id_map(&conn, &mut hpd_id_to_bldg)?;
    }

    // 2. PLUTO (64uk-42ks) -> enrich bbl_lots & backfill buildings year_built/owner/units.
    if force || !stage_recently_completed(&conn, "pluto_lots")? {
        let st = Instant::now();
        let pluto_rows = rt.block_on(fetch_pluto_lots(&client, Arc::clone(&bbl_set)))?;
        apply_pluto_enrichment(&mut conn, &pluto_rows)?;
        println!(
            "  [pluto_lots] enriched {} rent-stabilized lots in {:.2}s",
            pluto_rows.len(),
            st.elapsed().as_secs_f64()
        );
        record_stage(
            &conn,
            "pluto_lots",
            PLUTO_URL,
            pluto_rows.len() as u64,
            "enriched bbl_lots + buildings",
        )?;
    } else {
        println!("  [pluto_lots] recently completed, skipping");
    }

    let hpd_id_map = Arc::new(hpd_id_to_bldg);
    let sole_map = Arc::new(bbl_to_sole);

    // 3. HPD Violations (wvxf-dwi5)
    if force || !stage_recently_completed(&conn, "hpd_violations")? {
        let st = Instant::now();
        let violations = rt.block_on(fetch_hpd_violations(
            &client,
            &bbls_sorted,
            since_year,
            Arc::clone(&bbl_set),
            Arc::clone(&hpd_id_map),
            Arc::clone(&sole_map),
        ))?;
        let count = violations.len();
        for chunk in violations.chunks(SQLITE_BATCH_SIZE) {
            db::upsert_violations_batch(&mut conn, chunk)?;
        }
        println!(
            "  [hpd_violations] loaded {} violations in {:.2}s",
            count,
            st.elapsed().as_secs_f64()
        );
        record_stage(
            &conn,
            "hpd_violations",
            HPD_VIOLATIONS_URL,
            count as u64,
            &format!("since_year={since_year}"),
        )?;
    } else {
        println!("  [hpd_violations] recently completed, skipping");
    }

    // 4. HPD Complaints & Problems (ygpa-z7cr)
    if force || !stage_recently_completed(&conn, "hpd_complaints")? {
        let st = Instant::now();
        let complaints = rt.block_on(fetch_hpd_complaints(
            &client,
            &bbls_sorted,
            since_year,
            Arc::clone(&bbl_set),
            Arc::clone(&hpd_id_map),
            Arc::clone(&sole_map),
        ))?;
        let count = complaints.len();
        for chunk in complaints.chunks(SQLITE_BATCH_SIZE) {
            db::upsert_complaints_batch(&mut conn, chunk)?;
        }
        println!(
            "  [hpd_complaints] loaded {} complaint problems in {:.2}s",
            count,
            st.elapsed().as_secs_f64()
        );
        record_stage(
            &conn,
            "hpd_complaints",
            HPD_COMPLAINTS_URL,
            count as u64,
            &format!("since_year={since_year}"),
        )?;
    } else {
        println!("  [hpd_complaints] recently completed, skipping");
    }

    // 5. HPD Bedbug Reporting (wz6d-d3jb)
    if force || !stage_recently_completed(&conn, "hpd_bedbugs")? {
        let st = Instant::now();
        let bedbugs = rt.block_on(fetch_hpd_bedbugs(
            &client,
            &bbls_sorted,
            Arc::clone(&bbl_set),
            Arc::clone(&hpd_id_map),
            Arc::clone(&sole_map),
        ))?;
        let count = bedbugs.len();
        for chunk in bedbugs.chunks(SQLITE_BATCH_SIZE) {
            db::upsert_bedbugs_batch(&mut conn, chunk)?;
        }
        println!(
            "  [hpd_bedbugs] loaded {} bedbug filings in {:.2}s",
            count,
            st.elapsed().as_secs_f64()
        );
        record_stage(
            &conn,
            "hpd_bedbugs",
            HPD_BEDBUGS_URL,
            count as u64,
            "all filings for RS BBLs",
        )?;
    } else {
        println!("  [hpd_bedbugs] recently completed, skipping");
    }

    // 6. Populate `units` rollup table from violations & complaints.
    {
        let st = Instant::now();
        let unit_count = rebuild_units_rollup(&mut conn)?;
        println!(
            "  [units_rollup] built {} apartment/unit records in {:.2}s",
            unit_count,
            st.elapsed().as_secs_f64()
        );
        record_stage(
            &conn,
            "units_rollup",
            "sqlite://hpd_violations+hpd_complaints",
            unit_count as u64,
            "apartment rollup",
        )?;
    }

    println!("HPD sync complete in {:.2}s.", t0.elapsed().as_secs_f64());
    Ok(())
}

fn stage_recently_completed(conn: &Connection, run_key: &str) -> Result<bool> {
    let row: Option<(String, i64, String)> = conn
        .query_row(
            "SELECT status, row_count, finished_at FROM scrape_runs WHERE run_key = ?1",
            params![run_key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok();
    let Some((status, row_count, finished_at)) = row else {
        return Ok(false);
    };
    if status != "ok" || row_count == 0 {
        return Ok(false);
    }
    if let Ok(ts) = chrono::DateTime::parse_from_rfc3339(&finished_at) {
        let age = Utc::now().signed_duration_since(ts.with_timezone(&Utc));
        return Ok(age.num_hours() < 6);
    }
    Ok(false)
}

fn record_stage(
    conn: &Connection,
    run_key: &str,
    url: &str,
    row_count: u64,
    notes: &str,
) -> Result<()> {
    db::record_scrape_run(
        conn,
        &ScrapeRun {
            run_key: run_key.to_string(),
            source_url: url.to_string(),
            sha256: None,
            row_count,
            status: "ok".to_string(),
            finished_at: Utc::now().to_rfc3339(),
            notes: Some(notes.to_string()),
        },
    )
}

fn load_building_refs(
    conn: &Connection,
) -> Result<(HashMap<String, Vec<BuildingRef>>, HashMap<String, String>)> {
    let mut stmt = conn.prepare("SELECT bldg_id, bbl, house_num1, street1 FROM buildings")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;

    let mut by_bbl: HashMap<String, Vec<BuildingRef>> = HashMap::with_capacity(48_000);
    for row in rows {
        let (bldg_id, bbl, house_num1, street1) = row?;
        by_bbl.entry(bbl).or_default().push(BuildingRef {
            bldg_id,
            house_num1,
            street1,
        });
    }

    let mut sole: HashMap<String, String> = HashMap::with_capacity(by_bbl.len());
    for (bbl, list) in &by_bbl {
        if list.len() == 1 {
            sole.insert(bbl.clone(), list[0].bldg_id.clone());
        }
    }
    Ok((by_bbl, sole))
}

fn load_existing_hpd_id_map(conn: &Connection, out: &mut HashMap<i64, String>) -> Result<()> {
    let mut stmt = conn.prepare(
        "SELECT hpd_building_id, bldg_id FROM buildings WHERE hpd_building_id IS NOT NULL",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (hid, bid) = row?;
        out.insert(hid, bid);
    }
    Ok(())
}

/// Fetches Socrata CSV text with exponential backoff retries on 429 / 5xx / transient errors.
async fn fetch_csv_with_retry(
    client: &reqwest::Client,
    url: &str,
    query: &[(&str, String)],
) -> Result<String> {
    let mut last_err = anyhow!("unknown error");
    for attempt in 0..5u32 {
        let resp = client.get(url).query(query).send().await;
        match resp {
            Ok(r) => {
                let status = r.status();
                if status.is_success() {
                    match r.text().await {
                        Ok(body) => return Ok(body),
                        Err(e) => last_err = anyhow!("body read error for {url}: {e}"),
                    }
                } else if status.as_u16() == 429 || status.is_server_error() {
                    last_err = anyhow!("HTTP {status} from {url}");
                } else {
                    let body_preview = r.text().await.unwrap_or_default();
                    let snippet: String = body_preview.chars().take(240).collect();
                    return Err(anyhow!("HTTP {status} from {url}: {snippet}"));
                }
            }
            Err(e) => {
                last_err = anyhow!("request error for {url}: {e}");
            }
        }
        let backoff_ms = 600u64 * (1u64 << attempt.min(4));
        tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
    }
    Err(last_err)
}

// ============================================================================
// 1. HPD Buildings (`kj4p-ruqc`)
// ============================================================================

async fn fetch_hpd_buildings(
    client: &reqwest::Client,
    bbl_set: Arc<HashSet<String>>,
) -> Result<Vec<HpdBuildingRow>> {
    let mut handles = Vec::with_capacity(5);
    for boro_id in 1..=5u8 {
        let client = client.clone();
        let bbl_set = Arc::clone(&bbl_set);
        handles.push(tokio::spawn(async move {
            let query = vec![
                (
                    "$select",
                    "buildingid,boroid,housenumber,streetname,block,lot,bin,legalstories,legalclassa,legalclassb"
                        .to_string(),
                ),
                (
                    "$where",
                    format!("recordstatus='Active' AND boroid='{boro_id}' AND block > 0 AND lot > 0"),
                ),
                ("$limit", "500000".to_string()),
            ];
            let body = fetch_csv_with_retry(&client, HPD_BUILDINGS_URL, &query).await?;
            parse_hpd_buildings_csv(&body, &bbl_set)
        }));
    }

    let mut all = Vec::with_capacity(60_000);
    for h in handles {
        let part = h.await.context("hpd_buildings task panicked")??;
        all.extend(part);
    }
    Ok(all)
}

fn parse_hpd_buildings_csv(
    csv_text: &str,
    bbl_set: &HashSet<String>,
) -> Result<Vec<HpdBuildingRow>> {
    let mut rdr = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(csv_text.as_bytes());
    let headers = rdr.headers()?.clone();
    let idx = header_index_map(&headers);

    let i_bid = idx.get("buildingid").copied();
    let i_boro = idx.get("boroid").copied();
    let i_hnum = idx.get("housenumber").copied();
    let i_st = idx.get("streetname").copied();
    let i_blk = idx.get("block").copied();
    let i_lot = idx.get("lot").copied();
    let i_bin = idx.get("bin").copied();
    let i_stories = idx.get("legalstories").copied();
    let i_ca = idx.get("legalclassa").copied();
    let i_cb = idx.get("legalclassb").copied();

    let mut out = Vec::new();
    for rec in rdr.records() {
        let rec = match rec {
            Ok(r) => r,
            Err(_) => continue,
        };
        let Some(bbl) = parse_or_compose_bbl(
            None,
            get_col(&rec, i_boro),
            get_col(&rec, i_blk),
            get_col(&rec, i_lot),
        ) else {
            continue;
        };
        if !bbl_set.contains(&bbl) {
            continue;
        }
        let Some(building_id) = parse_i64_opt(get_col(&rec, i_bid)) else {
            continue;
        };
        let ca = parse_u32_opt(get_col(&rec, i_ca)).unwrap_or(0);
        let cb = parse_u32_opt(get_col(&rec, i_cb)).unwrap_or(0);
        let units = ca.saturating_add(cb);

        out.push(HpdBuildingRow {
            building_id,
            bbl,
            house_number: get_col(&rec, i_hnum)
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase(),
            street_name: get_col(&rec, i_st)
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase(),
            bin: non_empty_string(get_col(&rec, i_bin)),
            legal_stories: parse_u16_opt(get_col(&rec, i_stories)).filter(|&s| s > 0 && s < 200),
            residential_units: if units > 0 { Some(units) } else { None },
        });
    }
    Ok(out)
}

fn apply_hpd_buildings(
    conn: &mut Connection,
    rows: &[HpdBuildingRow],
    bbl_to_bldgs: &HashMap<String, Vec<BuildingRef>>,
    hpd_id_to_bldg: &mut HashMap<i64, String>,
) -> Result<usize> {
    // Pick the best HPD building record per DHCR `bldg_id` (preferring highest unit count).
    let mut best_for_bldg: HashMap<String, &HpdBuildingRow> = HashMap::with_capacity(48_000);

    for row in rows {
        let Some(candidates) = bbl_to_bldgs.get(&row.bbl) else {
            continue;
        };
        let target = if candidates.len() == 1 {
            &candidates[0]
        } else {
            match_best_building(candidates, &row.house_number, &row.street_name)
        };
        hpd_id_to_bldg.insert(row.building_id, target.bldg_id.clone());

        best_for_bldg
            .entry(target.bldg_id.clone())
            .and_modify(|prev| {
                let prev_u = prev.residential_units.unwrap_or(0);
                let cur_u = row.residential_units.unwrap_or(0);
                if cur_u > prev_u {
                    *prev = row;
                }
            })
            .or_insert(row);
    }

    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "UPDATE buildings
             SET hpd_building_id   = ?1,
                 bin               = COALESCE(?2, bin),
                 residential_units = COALESCE(?3, residential_units),
                 stories           = COALESCE(?4, stories)
             WHERE bldg_id = ?5",
        )?;
        for (bldg_id, row) in &best_for_bldg {
            stmt.execute(params![
                row.building_id,
                row.bin,
                row.residential_units,
                row.legal_stories,
                bldg_id,
            ])?;
        }
    }
    tx.commit()?;
    Ok(best_for_bldg.len())
}

fn match_best_building<'a>(
    candidates: &'a [BuildingRef],
    hpd_house: &str,
    hpd_street: &str,
) -> &'a BuildingRef {
    let norm_hpd_street = normalize_street(hpd_street);
    let hpd_num = parse_leading_number(hpd_house);

    let mut best = &candidates[0];
    let mut best_score: i32 = -1;

    for c in candidates {
        let mut score = 0;
        if !hpd_house.is_empty() && c.house_num1 == hpd_house {
            score += 100;
        } else if let Some(n) = hpd_num
            && house_num_matches_range(&c.house_num1, n)
        {
            score += 80;
        }

        let norm_c_street = normalize_street(&c.street1);
        if !norm_hpd_street.is_empty() && norm_c_street == norm_hpd_street {
            score += 50;
        } else if !norm_hpd_street.is_empty()
            && !norm_c_street.is_empty()
            && (norm_c_street.contains(&norm_hpd_street)
                || norm_hpd_street.contains(&norm_c_street))
        {
            score += 25;
        }

        if score > best_score {
            best_score = score;
            best = c;
        }
    }
    best
}

fn parse_leading_number(s: &str) -> Option<u32> {
    let digits: String = s
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn house_num_matches_range(dhcr_house: &str, target: u32) -> bool {
    if let Some((a, b)) = dhcr_house.split_once(" TO ") {
        if let (Some(lo), Some(hi)) = (parse_leading_number(a), parse_leading_number(b)) {
            return target >= lo.min(hi) && target <= lo.max(hi);
        }
    }
    parse_leading_number(dhcr_house) == Some(target)
}

fn normalize_street(s: &str) -> String {
    s.split_whitespace()
        .map(|tok| match tok {
            "AVENUE" => "AVE",
            "STREET" => "ST",
            "ROAD" => "RD",
            "PLACE" => "PL",
            "BOULEVARD" => "BLVD",
            "DRIVE" => "DR",
            "PARKWAY" => "PKWY",
            "COURT" => "CT",
            "LANE" => "LN",
            "TERRACE" => "TER",
            "EAST" => "E",
            "WEST" => "W",
            "NORTH" => "N",
            "SOUTH" => "S",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

// ============================================================================
// 2. PLUTO (`64uk-42ks`)
// ============================================================================

async fn fetch_pluto_lots(
    client: &reqwest::Client,
    bbl_set: Arc<HashSet<String>>,
) -> Result<Vec<PlutoLotRow>> {
    let mut handles = Vec::with_capacity(5);
    for boro_id in 1..=5u64 {
        let client = client.clone();
        let bbl_set = Arc::clone(&bbl_set);
        handles.push(tokio::spawn(async move {
            let lo = boro_id * 1_000_000_000;
            let hi = (boro_id + 1) * 1_000_000_000;
            let query = vec![
                (
                    "$select",
                    "bbl,unitsres,unitstotal,numfloors,yearbuilt,ownername,latitude,longitude"
                        .to_string(),
                ),
                ("$where", format!("bbl >= {lo} AND bbl < {hi}")),
                ("$limit", "500000".to_string()),
            ];
            let body = fetch_csv_with_retry(&client, PLUTO_URL, &query).await?;
            parse_pluto_csv(&body, &bbl_set)
        }));
    }

    let mut all = Vec::with_capacity(48_000);
    for h in handles {
        let part = h.await.context("pluto task panicked")??;
        all.extend(part);
    }
    Ok(all)
}

fn parse_pluto_csv(csv_text: &str, bbl_set: &HashSet<String>) -> Result<Vec<PlutoLotRow>> {
    let mut rdr = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(csv_text.as_bytes());
    let headers = rdr.headers()?.clone();
    let idx = header_index_map(&headers);

    let i_bbl = idx.get("bbl").copied();
    let i_ures = idx.get("unitsres").copied();
    let i_utot = idx.get("unitstotal").copied();
    let i_flr = idx.get("numfloors").copied();
    let i_yr = idx.get("yearbuilt").copied();
    let i_own = idx.get("ownername").copied();
    let i_lat = idx.get("latitude").copied();
    let i_lon = idx.get("longitude").copied();

    let mut out = Vec::new();
    for rec in rdr.records() {
        let rec = match rec {
            Ok(r) => r,
            Err(_) => continue,
        };
        let Some(bbl) = parse_or_compose_bbl(get_col(&rec, i_bbl), None, None, None) else {
            continue;
        };
        if !bbl_set.contains(&bbl) {
            continue;
        }
        let units_res = parse_f64_u32_opt(get_col(&rec, i_ures)).filter(|&u| u > 0);
        let units_total = parse_f64_u32_opt(get_col(&rec, i_utot)).filter(|&u| u > 0);
        let num_floors = parse_f64_u16_opt(get_col(&rec, i_flr)).filter(|&f| f > 0 && f < 200);
        let year_built =
            parse_f64_u16_opt(get_col(&rec, i_yr)).filter(|&y| (1750..=2030).contains(&y));
        let owner_name = non_empty_string(get_col(&rec, i_own));
        let lat = parse_f64_opt(get_col(&rec, i_lat)).filter(|&v| (40.45..=40.95).contains(&v));
        let lon = parse_f64_opt(get_col(&rec, i_lon)).filter(|&v| (-74.30..=-73.65).contains(&v));

        out.push(PlutoLotRow {
            bbl,
            units_res,
            units_total,
            num_floors,
            year_built,
            owner_name,
            lat,
            lon,
        });
    }
    Ok(out)
}

fn parse_f64_opt(raw: Option<&str>) -> Option<f64> {
    let v: f64 = raw?.trim().parse().ok()?;
    if v.is_finite() { Some(v) } else { None }
}

fn apply_pluto_enrichment(conn: &mut Connection, rows: &[PlutoLotRow]) -> Result<()> {
    let lot_meta = load_lot_boro_zip(conn)?;
    let tx = conn.transaction()?;
    {
        let mut lot_stmt = tx.prepare_cached(
            "UPDATE bbl_lots
             SET pluto_units_res   = COALESCE(?1, pluto_units_res),
                 pluto_units_total = COALESCE(?2, pluto_units_total),
                 year_built        = COALESCE(?3, year_built),
                 owner_name        = COALESCE(?4, owner_name),
                 lat               = COALESCE(?5, lat),
                 lon               = COALESCE(?6, lon),
                 neighborhood      = COALESCE(?7, neighborhood)
             WHERE bbl = ?8",
        )?;
        let mut bldg_stmt = tx.prepare_cached(
            "UPDATE buildings
             SET year_built = COALESCE(year_built, ?1),
                 owner_name = COALESCE(owner_name, ?2),
                 stories    = COALESCE(stories, ?3)
             WHERE bbl = ?4",
        )?;
        let mut single_units_stmt = tx.prepare_cached(
            "UPDATE buildings
             SET residential_units = ?1
             WHERE bbl = ?2
               AND residential_units IS NULL
               AND (SELECT dhcr_building_count FROM bbl_lots WHERE bbl = ?2) = 1",
        )?;

        for r in rows {
            let nbhd = lot_meta
                .get(&r.bbl)
                .map(|(boro, zip)| derive_nyc_neighborhood(*boro, zip, r.lat, r.lon).to_string());
            lot_stmt.execute(params![
                r.units_res,
                r.units_total,
                r.year_built,
                r.owner_name,
                r.lat,
                r.lon,
                nbhd,
                r.bbl,
            ])?;
            bldg_stmt.execute(params![r.year_built, r.owner_name, r.num_floors, r.bbl])?;
            if let Some(u) = r.units_res {
                single_units_stmt.execute(params![u, r.bbl])?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

fn load_lot_boro_zip(conn: &Connection) -> Result<HashMap<String, (u8, String)>> {
    let mut stmt = conn.prepare("SELECT bbl, borough, zipcode FROM bbl_lots")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, u8>(1)?,
            r.get::<_, String>(2)?,
        ))
    })?;
    let mut map = HashMap::with_capacity(50_000);
    for row in rows {
        let (bbl, boro, zip) = row?;
        map.insert(bbl, (boro, zip));
    }
    Ok(map)
}

/// Fast single-pass PLUTO (`64uk-42ks`) coordinate + NYC neighborhood backfill for `bbl_lots`.
pub fn backfill_pluto_geo(
    conn: &mut Connection,
    client: &reqwest::Client,
    rt: &tokio::runtime::Runtime,
) -> Result<usize> {
    let st = Instant::now();
    let lot_meta = load_lot_boro_zip(conn)?;
    let bbl_set: Arc<HashSet<String>> = Arc::new(lot_meta.keys().cloned().collect());

    let mut geo_rows: HashMap<String, (Option<f64>, Option<f64>)> =
        HashMap::with_capacity(lot_meta.len());

    let pluto_coords: Vec<(String, Option<f64>, Option<f64>)> = rt.block_on(async {
        let mut handles = Vec::with_capacity(5);
        for boro_id in 1..=5u64 {
            let client = client.clone();
            let bbl_set = Arc::clone(&bbl_set);
            handles.push(tokio::spawn(async move {
                let lo = boro_id * 1_000_000_000;
                let hi = (boro_id + 1) * 1_000_000_000;
                let query = vec![
                    ("$select", "bbl,latitude,longitude".to_string()),
                    ("$where", format!("bbl >= {lo} AND bbl < {hi}")),
                    ("$limit", "500000".to_string()),
                ];
                let body = fetch_csv_with_retry(&client, PLUTO_URL, &query).await?;
                let mut rdr = csv::ReaderBuilder::new()
                    .flexible(true)
                    .from_reader(body.as_bytes());
                let headers = rdr.headers()?.clone();
                let idx = header_index_map(&headers);
                let i_bbl = idx.get("bbl").copied();
                let i_lat = idx.get("latitude").copied();
                let i_lon = idx.get("longitude").copied();
                let mut out = Vec::new();
                for rec in rdr.records().flatten() {
                    let Some(bbl) = parse_or_compose_bbl(get_col(&rec, i_bbl), None, None, None)
                    else {
                        continue;
                    };
                    if !bbl_set.contains(&bbl) {
                        continue;
                    }
                    let lat = parse_f64_opt(get_col(&rec, i_lat))
                        .filter(|&v| (40.45..=40.95).contains(&v));
                    let lon = parse_f64_opt(get_col(&rec, i_lon))
                        .filter(|&v| (-74.30..=-73.65).contains(&v));
                    out.push((bbl, lat, lon));
                }
                Ok::<_, anyhow::Error>(out)
            }));
        }
        let mut all = Vec::with_capacity(50_000);
        for h in handles {
            all.extend(h.await.context("pluto geo task panicked")??);
        }
        Ok::<_, anyhow::Error>(all)
    })?;

    for (bbl, lat, lon) in pluto_coords {
        geo_rows.insert(bbl, (lat, lon));
    }

    let mut updates: Vec<(String, Option<f64>, Option<f64>, Option<String>)> =
        Vec::with_capacity(lot_meta.len());
    let mut with_coords = 0usize;
    for (bbl, (boro, zip)) in &lot_meta {
        let (lat, lon) = geo_rows.get(bbl).copied().unwrap_or((None, None));
        if lat.is_some() && lon.is_some() {
            with_coords += 1;
        }
        let nbhd = derive_nyc_neighborhood(*boro, zip, lat, lon).to_string();
        updates.push((bbl.clone(), lat, lon, Some(nbhd)));
    }

    db::update_lot_geo_batch(conn, &updates)?;
    println!(
        "  [pluto_geo] updated {} lots ({} with lat/lon, 100% neighborhood) in {:.2}s",
        updates.len(),
        with_coords,
        st.elapsed().as_secs_f64()
    );
    Ok(with_coords)
}

/// Derives an accurate NYC neighborhood name from `(borough, zipcode, lat, lon)` using
/// coordinate-disambiguated ZIP boundaries and borough fallbacks.
pub(crate) fn derive_nyc_neighborhood(
    borough: u8,
    zipcode: &str,
    lat: Option<f64>,
    lon: Option<f64>,
) -> &'static str {
    let lat_v = lat.unwrap_or(0.0);
    let lon_v = lon.unwrap_or(0.0);
    let has_geo = lat.is_some() && lon.is_some();

    match zipcode.trim() {
        // Manhattan
        "10001" => {
            if has_geo && lon_v < -73.996 {
                "Chelsea"
            } else {
                "Midtown South / Penn Station"
            }
        }
        "10002" => {
            if has_geo && lon_v < -73.993 {
                "Chinatown"
            } else {
                "Lower East Side"
            }
        }
        "10003" => {
            if has_geo && lat_v >= 40.7335 {
                "Union Square / Gramercy"
            } else {
                "East Village"
            }
        }
        "10004" | "10005" | "10006" | "10007" | "10038" | "10280" | "10282" => "Financial District",
        "10009" => {
            if has_geo && lat_v >= 40.7305 {
                "StuyTown / Peter Cooper"
            } else {
                "East Village"
            }
        }
        "10010" => {
            if has_geo && lat_v >= 40.736 && lon_v > -73.982 {
                "StuyTown / Peter Cooper"
            } else {
                "Gramercy / Flatiron"
            }
        }
        "10011" => {
            if has_geo && lat_v < 40.7385 {
                "West Village"
            } else {
                "Chelsea"
            }
        }
        "10012" => {
            if has_geo && lon_v > -73.9975 && lat_v < 40.7245 {
                "Little Italy / Nolita"
            } else if has_geo && lat_v < 40.726 {
                "SoHo"
            } else {
                "Greenwich Village"
            }
        }
        "10013" => {
            if has_geo && lon_v > -74.001 && lat_v >= 40.717 {
                "Little Italy / Nolita"
            } else if has_geo && lon_v > -74.002 {
                "Chinatown"
            } else {
                "TriBeCa"
            }
        }
        "10014" => "West Village",
        "10016" => "Murray Hill / Kips Bay",
        "10017" => "Midtown East",
        "10018" => "Midtown West / Garment District",
        "10019" | "10036" => "Hell's Kitchen / Midtown West",
        "10021" | "10028" | "10065" | "10075" | "10128" => "Upper East Side",
        "10022" => "Midtown East / Sutton Place",
        "10023" | "10024" => "Upper West Side",
        "10025" => {
            if has_geo && lat_v >= 40.802 {
                "Morningside Heights"
            } else {
                "Upper West Side"
            }
        }
        "10026" | "10027" | "10030" | "10037" | "10039" => "Central Harlem",
        "10029" | "10035" => "East Harlem",
        "10031" => "Hamilton Heights",
        "10032" | "10033" => "Washington Heights",
        "10034" | "10040" => "Inwood",
        "10044" => "Roosevelt Island",

        // Bronx
        "10451" | "10454" | "10455" => "Mott Haven / Melrose",
        "10452" | "10456" => "Concourse / Highbridge",
        "10453" => "University Heights / Morris Heights",
        "10457" | "10458" => "Fordham / Belmont",
        "10459" | "10474" => "Hunts Point / Longwood",
        "10460" | "10462" => "Parkchester / West Farms",
        "10461" | "10465" => "Pelham Bay / Throgs Neck",
        "10463" | "10471" => "Riverdale / Kingsbridge",
        "10464" => "City Island / Pelham Bay",
        "10466" | "10469" | "10475" => "Williamsbridge / Baychester",
        "10467" | "10468" => "Norwood / Kingsbridge Heights",
        "10470" => "Woodlawn / Wakefield",
        "10472" | "10473" => "Soundview / Castle Hill",

        // Brooklyn
        "11201" => {
            if has_geo && lon_v < -73.991 {
                "Brooklyn Heights"
            } else {
                "Downtown Brooklyn"
            }
        }
        "11203" => "East Flatbush",
        "11204" | "11219" => "Bensonhurst / Borough Park",
        "11205" => "Fort Greene / Clinton Hill",
        "11206" | "11221" | "11237" => "Bushwick",
        "11207" | "11208" => "East New York / Cypress Hills",
        "11209" => "Bay Ridge",
        "11210" | "11230" => "Midwood / Flatbush",
        "11211" | "11249" => "Williamsburg",
        "11212" | "11236" => "Brownsville / Canarsie",
        "11213" | "11225" => "Crown Heights",
        "11214" => "Bath Beach / Bensonhurst",
        "11215" | "11217" => "Park Slope / Boerum Hill",
        "11216" | "11233" => "Bed-Stuy",
        "11218" => "Kensington / Windsor Terrace",
        "11220" | "11232" => "Sunset Park",
        "11222" => "Greenpoint",
        "11223" | "11229" => "Gravesend / Sheepshead Bay",
        "11224" => "Coney Island",
        "11226" => "Flatbush",
        "11228" => "Dyker Heights",
        "11231" => "Carroll Gardens / Cobble Hill",
        "11234" => "Flatlands / Marine Park",
        "11235" => "Brighton Beach / Sheepshead Bay",
        "11238" => "Prospect Heights / Clinton Hill",

        // Queens
        "11101" | "11109" => "Long Island City",
        "11102" | "11103" | "11105" | "11106" => "Astoria",
        "11104" => "Sunnyside",
        "11354" | "11355" | "11358" => "Flushing",
        "11356" | "11357" => "College Point / Whitestone",
        "11360" | "11361" | "11364" => "Bayside",
        "11365" | "11366" | "11367" => "Fresh Meadows / Kew Gardens Hills",
        "11368" => "Corona",
        "11369" | "11370" => "East Elmhurst",
        "11372" => "Jackson Heights",
        "11373" => "Elmhurst",
        "11374" => "Rego Park",
        "11375" => "Forest Hills",
        "11377" => "Woodside",
        "11378" | "11379" => "Maspeth / Middle Village",
        "11385" => "Ridgewood / Glendale",
        "11412" | "11423" | "11432" | "11433" | "11434" | "11435" => "Jamaica / Briarwood",
        "11414" | "11416" | "11417" => "Ozone Park / Howard Beach",
        "11415" | "11418" | "11419" | "11421" => "Kew Gardens / Richmond Hill",
        "11691" | "11692" | "11693" | "11694" => "Rockaways",

        // Staten Island
        "10301" => "St. George / Grymes Hill",
        "10302" | "10303" => "Port Richmond / Mariners Harbor",
        "10304" => "Stapleton",
        "10305" => "Rosebank / Arrochar",
        "10306" => "New Dorp",
        "10307" | "10308" | "10309" => "South Shore",
        "10310" => "West Brighton",
        "10312" => "Eltingville / Annadale",
        "10314" => "Willowbrook / Bulls Head",

        _ => match borough {
            1 => "Manhattan",
            2 => "Bronx",
            3 => "Brooklyn",
            4 => "Queens",
            5 => "Staten Island",
            _ => "New York City",
        },
    }
}

// ============================================================================
// 3. HPD Violations (`wvxf-dwi5`)
// ============================================================================

async fn fetch_hpd_violations(
    client: &reqwest::Client,
    bbls: &[String],
    since_year: u16,
    bbl_set: Arc<HashSet<String>>,
    hpd_id_map: Arc<HashMap<i64, String>>,
    sole_map: Arc<HashMap<String, String>>,
) -> Result<Vec<HpdViolation>> {
    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS));
    let mut handles = Vec::new();
    let since_iso = format!("{since_year}-01-01T00:00:00.000");

    for chunk in bbls.chunks(BBL_BATCH_SIZE) {
        let in_list = format_quoted_in_list(chunk);
        let client = client.clone();
        let sem = Arc::clone(&sem);
        let bbl_set = Arc::clone(&bbl_set);
        let hpd_id_map = Arc::clone(&hpd_id_map);
        let sole_map = Arc::clone(&sole_map);
        let since_iso = since_iso.clone();

        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await.expect("semaphore open");
            let query = vec![
                (
                    "$select",
                    "violationid,buildingid,boroid,block,lot,bbl,apartment,story,class,inspectiondate,approveddate,novissueddate,originalcorrectbydate,violationstatus,currentstatus,currentstatusdate,rentimpairing,novdescription"
                        .to_string(),
                ),
                (
                    "$where",
                    format!(
                        "(violationstatus='Open' OR inspectiondate>='{since_iso}') AND bbl in ({in_list})"
                    ),
                ),
                ("$limit", "500000".to_string()),
            ];
            let body = fetch_csv_with_retry(&client, HPD_VIOLATIONS_URL, &query).await?;
            parse_violations_csv(&body, &bbl_set, &hpd_id_map, &sole_map)
        }));
    }

    let mut all = Vec::with_capacity(500_000);
    for h in handles {
        let part = h.await.context("violations batch task panicked")??;
        all.extend(part);
    }
    Ok(all)
}

fn parse_violations_csv(
    csv_text: &str,
    bbl_set: &HashSet<String>,
    hpd_id_map: &HashMap<i64, String>,
    sole_map: &HashMap<String, String>,
) -> Result<Vec<HpdViolation>> {
    let mut rdr = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(csv_text.as_bytes());
    let headers = rdr.headers()?.clone();
    let idx = header_index_map(&headers);

    let i_vid = idx.get("violationid").copied();
    let i_bid = idx.get("buildingid").copied();
    let i_boro = idx.get("boroid").copied();
    let i_blk = idx.get("block").copied();
    let i_lot = idx.get("lot").copied();
    let i_bbl = idx.get("bbl").copied();
    let i_apt = idx.get("apartment").copied();
    let i_story = idx.get("story").copied();
    let i_class = idx.get("class").copied();
    let i_insp = idx.get("inspectiondate").copied();
    let i_appr = idx.get("approveddate").copied();
    let i_nov = idx.get("novissueddate").copied();
    let i_corr = idx.get("originalcorrectbydate").copied();
    let i_vstat = idx.get("violationstatus").copied();
    let i_cstat = idx.get("currentstatus").copied();
    let i_cdate = idx.get("currentstatusdate").copied();
    let i_ri = idx.get("rentimpairing").copied();
    let i_desc = idx.get("novdescription").copied();

    let mut out = Vec::new();
    for rec in rdr.records() {
        let rec = match rec {
            Ok(r) => r,
            Err(_) => continue,
        };
        let Some(violation_id) = parse_i64_opt(get_col(&rec, i_vid)) else {
            continue;
        };
        let Some(bbl) = parse_or_compose_bbl(
            get_col(&rec, i_bbl),
            get_col(&rec, i_boro),
            get_col(&rec, i_blk),
            get_col(&rec, i_lot),
        ) else {
            continue;
        };
        if !bbl_set.contains(&bbl) {
            continue;
        }
        let hpd_building_id = parse_i64_opt(get_col(&rec, i_bid));
        let bldg_id = resolve_bldg_id(&bbl, hpd_building_id, hpd_id_map, sole_map);

        let raw_status = get_col(&rec, i_vstat).unwrap_or("").trim();
        let status = if raw_status.eq_ignore_ascii_case("open") {
            "Open".to_string()
        } else {
            "Close".to_string()
        };

        let class = get_col(&rec, i_class)
            .unwrap_or("A")
            .trim()
            .to_ascii_uppercase();
        let class = if class.is_empty() {
            "A".to_string()
        } else {
            class
        };

        let ri_raw = get_col(&rec, i_ri).unwrap_or("").trim();
        let rent_impairing = ri_raw.eq_ignore_ascii_case("Y")
            || ri_raw.eq_ignore_ascii_case("TRUE")
            || ri_raw == "1";

        out.push(HpdViolation {
            violation_id,
            bbl,
            bldg_id,
            hpd_building_id,
            apartment: non_empty_upper(get_col(&rec, i_apt)),
            story: non_empty_upper(get_col(&rec, i_story)),
            class,
            inspection_date: normalize_iso_date(get_col(&rec, i_insp)),
            approved_date: normalize_iso_date(get_col(&rec, i_appr)),
            nov_issued_date: normalize_iso_date(get_col(&rec, i_nov)),
            original_correct_by_date: normalize_iso_date(get_col(&rec, i_corr)),
            status,
            current_status: non_empty_string(get_col(&rec, i_cstat)),
            current_status_date: normalize_iso_date(get_col(&rec, i_cdate)),
            rent_impairing,
            nov_description: get_col(&rec, i_desc).unwrap_or("").trim().to_string(),
        });
    }
    Ok(out)
}

// ============================================================================
// 4. HPD Complaints & Problems (`ygpa-z7cr`)
// ============================================================================

async fn fetch_hpd_complaints(
    client: &reqwest::Client,
    bbls: &[String],
    since_year: u16,
    bbl_set: Arc<HashSet<String>>,
    hpd_id_map: Arc<HashMap<i64, String>>,
    sole_map: Arc<HashMap<String, String>>,
) -> Result<Vec<HpdComplaint>> {
    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS));
    let mut handles = Vec::new();
    let since_iso = format!("{since_year}-01-01T00:00:00.000");

    for chunk in bbls.chunks(BBL_BATCH_SIZE) {
        let in_list = format_quoted_in_list(chunk);
        let client = client.clone();
        let sem = Arc::clone(&sem);
        let bbl_set = Arc::clone(&bbl_set);
        let hpd_id_map = Arc::clone(&hpd_id_map);
        let sole_map = Arc::clone(&sole_map);
        let since_iso = since_iso.clone();

        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await.expect("semaphore open");
            let query = vec![
                (
                    "$select",
                    "problem_id,complaint_id,building_id,borough,block,lot,bbl,apartment,unit_type,type,major_category,minor_category,problem_code,received_date,problem_status,problem_status_date,status_description"
                        .to_string(),
                ),
                (
                    "$where",
                    format!(
                        "(problem_status='OPEN' OR received_date>='{since_iso}') AND bbl in ({in_list})"
                    ),
                ),
                ("$limit", "500000".to_string()),
            ];
            let body = fetch_csv_with_retry(&client, HPD_COMPLAINTS_URL, &query).await?;
            parse_complaints_csv(&body, &bbl_set, &hpd_id_map, &sole_map)
        }));
    }

    let mut all = Vec::with_capacity(500_000);
    for h in handles {
        let part = h.await.context("complaints batch task panicked")??;
        all.extend(part);
    }
    Ok(all)
}

fn parse_complaints_csv(
    csv_text: &str,
    bbl_set: &HashSet<String>,
    hpd_id_map: &HashMap<i64, String>,
    sole_map: &HashMap<String, String>,
) -> Result<Vec<HpdComplaint>> {
    let mut rdr = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(csv_text.as_bytes());
    let headers = rdr.headers()?.clone();
    let idx = header_index_map(&headers);

    let i_pid = idx.get("problem_id").copied();
    let i_cid = idx.get("complaint_id").copied();
    let i_bid = idx.get("building_id").copied();
    let i_boro = idx.get("borough").copied();
    let i_blk = idx.get("block").copied();
    let i_lot = idx.get("lot").copied();
    let i_bbl = idx.get("bbl").copied();
    let i_apt = idx.get("apartment").copied();
    let i_utype = idx.get("unit_type").copied();
    let i_type = idx.get("type").copied();
    let i_maj = idx.get("major_category").copied();
    let i_min = idx.get("minor_category").copied();
    let i_code = idx.get("problem_code").copied();
    let i_recv = idx.get("received_date").copied();
    let i_pstat = idx.get("problem_status").copied();
    let i_sdate = idx.get("problem_status_date").copied();
    let i_sdesc = idx.get("status_description").copied();

    let mut out = Vec::new();
    for rec in rdr.records() {
        let rec = match rec {
            Ok(r) => r,
            Err(_) => continue,
        };
        let Some(problem_id) = parse_i64_opt(get_col(&rec, i_pid)) else {
            continue;
        };
        let complaint_id = parse_i64_opt(get_col(&rec, i_cid)).unwrap_or(problem_id);
        let Some(bbl) = parse_or_compose_bbl(
            get_col(&rec, i_bbl),
            get_col(&rec, i_boro),
            get_col(&rec, i_blk),
            get_col(&rec, i_lot),
        ) else {
            continue;
        };
        if !bbl_set.contains(&bbl) {
            continue;
        }
        let Some(received_date) = normalize_iso_date(get_col(&rec, i_recv)) else {
            continue;
        };
        let hpd_building_id = parse_i64_opt(get_col(&rec, i_bid));
        let bldg_id = resolve_bldg_id(&bbl, hpd_building_id, hpd_id_map, sole_map);

        let raw_status = get_col(&rec, i_pstat).unwrap_or("").trim();
        let status = if raw_status.eq_ignore_ascii_case("open") {
            "OPEN".to_string()
        } else {
            "CLOSE".to_string()
        };

        out.push(HpdComplaint {
            problem_id,
            complaint_id,
            bbl,
            bldg_id,
            hpd_building_id,
            apartment: non_empty_upper(get_col(&rec, i_apt)),
            unit_type: non_empty_upper(get_col(&rec, i_utype)),
            urgency_type: non_empty_upper(get_col(&rec, i_type)),
            major_category: get_col(&rec, i_maj)
                .unwrap_or("OTHER")
                .trim()
                .to_ascii_uppercase(),
            minor_category: non_empty_upper(get_col(&rec, i_min)),
            problem_code: non_empty_upper(get_col(&rec, i_code)),
            received_date,
            status,
            status_date: normalize_iso_date(get_col(&rec, i_sdate)),
            status_description: non_empty_string(get_col(&rec, i_sdesc)),
        });
    }
    Ok(out)
}

// ============================================================================
// 5. HPD Bedbug Reporting (`wz6d-d3jb`)
// ============================================================================

async fn fetch_hpd_bedbugs(
    client: &reqwest::Client,
    bbls: &[String],
    bbl_set: Arc<HashSet<String>>,
    hpd_id_map: Arc<HashMap<i64, String>>,
    sole_map: Arc<HashMap<String, String>>,
) -> Result<Vec<HpdBedbug>> {
    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS));
    let mut handles = Vec::new();

    for chunk in bbls.chunks(BBL_BATCH_SIZE) {
        let in_list = format_quoted_in_list(chunk);
        let client = client.clone();
        let sem = Arc::clone(&sem);
        let bbl_set = Arc::clone(&bbl_set);
        let hpd_id_map = Arc::clone(&hpd_id_map);
        let sole_map = Arc::clone(&sole_map);

        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await.expect("semaphore open");
            // NOTE: `filling_period_end_date` has two `l`s in NYC Open Data!
            let query = vec![
                (
                    "$select",
                    "building_id,of_dwelling_units,infested_dwelling_unit_count,eradicated_unit_count,re_infested_dwelling_unit,filing_date,filing_period_start_date,filling_period_end_date,bbl"
                        .to_string(),
                ),
                ("$where", format!("bbl in ({in_list})")),
                ("$limit", "500000".to_string()),
            ];
            let body = fetch_csv_with_retry(&client, HPD_BEDBUGS_URL, &query).await?;
            parse_bedbugs_csv(&body, &bbl_set, &hpd_id_map, &sole_map)
        }));
    }

    let mut all = Vec::with_capacity(150_000);
    for h in handles {
        let part = h.await.context("bedbugs batch task panicked")??;
        all.extend(part);
    }
    Ok(all)
}

fn parse_bedbugs_csv(
    csv_text: &str,
    bbl_set: &HashSet<String>,
    hpd_id_map: &HashMap<i64, String>,
    sole_map: &HashMap<String, String>,
) -> Result<Vec<HpdBedbug>> {
    let mut rdr = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(csv_text.as_bytes());
    let headers = rdr.headers()?.clone();
    let idx = header_index_map(&headers);

    let i_bid = idx.get("building_id").copied();
    let i_units = idx.get("of_dwelling_units").copied();
    let i_inf = idx.get("infested_dwelling_unit_count").copied();
    let i_erad = idx.get("eradicated_unit_count").copied();
    let i_reinf = idx.get("re_infested_dwelling_unit").copied();
    let i_fdate = idx.get("filing_date").copied();
    let i_start = idx.get("filing_period_start_date").copied();
    let i_end = idx
        .get("filling_period_end_date")
        .or_else(|| idx.get("filing_period_end_date"))
        .copied();
    let i_bbl = idx.get("bbl").copied();

    let mut out = Vec::new();
    for rec in rdr.records() {
        let rec = match rec {
            Ok(r) => r,
            Err(_) => continue,
        };
        let Some(bbl) = parse_or_compose_bbl(get_col(&rec, i_bbl), None, None, None) else {
            continue;
        };
        if !bbl_set.contains(&bbl) {
            continue;
        }
        let period_start = normalize_iso_date(get_col(&rec, i_start))
            .or_else(|| normalize_iso_date(get_col(&rec, i_fdate)))
            .unwrap_or_else(|| "unknown".to_string());
        let hpd_building_id = parse_i64_opt(get_col(&rec, i_bid));
        let bldg_id = resolve_bldg_id(&bbl, hpd_building_id, hpd_id_map, sole_map);
        let bedbug_key = format!("{}:{}:{period_start}", bbl, hpd_building_id.unwrap_or(0));

        out.push(HpdBedbug {
            bedbug_key,
            bbl,
            bldg_id,
            hpd_building_id,
            dwelling_units: parse_u32_opt(get_col(&rec, i_units)),
            infested_units: parse_u32_opt(get_col(&rec, i_inf)).unwrap_or(0),
            eradicated_units: parse_u32_opt(get_col(&rec, i_erad)).unwrap_or(0),
            reinfested_units: parse_u32_opt(get_col(&rec, i_reinf)).unwrap_or(0),
            filing_date: normalize_iso_date(get_col(&rec, i_fdate)),
            period_start,
            period_end: normalize_iso_date(get_col(&rec, i_end)),
        });
    }
    Ok(out)
}

// ============================================================================
// 6. Apartment/Unit Rollup (`units` table)
// ============================================================================

/// Normalizes an HPD `apartment` token into a real apartment identifier, returning `None`
/// for building-wide / public-area / non-apartment placeholders.
pub(crate) fn normalize_apartment_token(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_ascii_uppercase();
    for prefix in ["APT.", "APT ", "UNIT ", "APARTMENT ", "#"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim().to_string();
        }
    }
    if s.is_empty() || s.len() > 16 {
        return None;
    }
    if matches!(
        s.as_str(),
        "BLDG"
            | "BUILDING"
            | "BUILDING-WIDE"
            | "ALL"
            | "PUBLIC"
            | "PUBLIC AREA"
            | "BASEMENT"
            | "BSMT"
            | "CELLAR"
            | "HALL"
            | "HALLWAY"
            | "LOBBY"
            | "ROOF"
            | "SUPT"
            | "SUPER"
            | "NONE"
            | "N/A"
            | "NA"
            | "ENTIRE"
            | "WHOLE"
            | "COMMON"
            | "EXTERIOR"
            | "INTERIOR"
            | "YARD"
            | "GARAGE"
            | "STAIRS"
            | "STAIRWAY"
            | "BOILER"
            | "ELEVATOR"
            | "VESTIBULE"
            | "STORE"
            | "COMM"
            | "COMMERCIAL"
    ) {
        return None;
    }
    // Must contain at least one ASCII alphanumeric character.
    if !s.bytes().any(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    Some(s)
}

fn rebuild_units_rollup(conn: &mut Connection) -> Result<usize> {
    let mut units_map: HashMap<(String, String), UnitRecord> = HashMap::with_capacity(200_000);

    // Roll up violations by (bldg_id, apartment).
    {
        let mut stmt = conn.prepare(
            "SELECT bldg_id, bbl, apartment, story, class, status, inspection_date, nov_description
             FROM hpd_violations
             WHERE bldg_id IS NOT NULL AND apartment IS NOT NULL AND apartment != ''",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
            ))
        })?;
        for row in rows {
            let (bldg_id, bbl, apt_raw, story, class, status, insp_date, desc) = row?;
            let Some(unit_number) = normalize_apartment_token(&apt_raw) else {
                continue;
            };
            let entry = units_map
                .entry((bldg_id.clone(), unit_number.clone()))
                .or_insert_with(|| UnitRecord {
                    bbl,
                    bldg_id,
                    unit_number,
                    story: story.clone(),
                    violation_count: 0,
                    open_violation_count: 0,
                    class_c_count: 0,
                    complaint_count: 0,
                    heat_complaint_count: 0,
                    pest_complaint_count: 0,
                    mold_leak_count: 0,
                    last_event_date: None,
                    issue_flags: 0,
                });
            entry.violation_count += 1;
            if entry.story.is_none() && story.is_some() {
                entry.story = story;
            }
            let is_open = status.eq_ignore_ascii_case("open");
            if is_open {
                entry.open_violation_count += 1;
            }
            if class == "C" {
                entry.class_c_count += 1;
                if is_open {
                    entry.issue_flags |= flags::OPEN_C;
                }
            }
            let desc_up = desc.to_ascii_uppercase();
            if desc_up.contains("HEAT") || desc_up.contains("HOT WATER") {
                entry.issue_flags |= flags::HEAT;
            }
            if desc_up.contains("MICE")
                || desc_up.contains("ROACH")
                || desc_up.contains("RAT")
                || desc_up.contains("VERMIN")
                || desc_up.contains("PEST")
            {
                entry.issue_flags |= flags::PESTS;
            }
            if desc_up.contains("MOLD") || desc_up.contains("LEAD") || desc_up.contains("LEAK") {
                entry.mold_leak_count += 1;
                entry.issue_flags |= flags::MOLD_LEAD;
            }
            update_max_date(&mut entry.last_event_date, insp_date.as_deref());
        }
    }

    // Roll up complaints by (bldg_id, apartment).
    {
        let mut stmt = conn.prepare(
            "SELECT bldg_id, bbl, apartment, major_category, minor_category, problem_code, received_date
             FROM hpd_complaints
             WHERE bldg_id IS NOT NULL AND apartment IS NOT NULL AND apartment != ''",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, String>(6)?,
            ))
        })?;
        for row in rows {
            let (bldg_id, bbl, apt_raw, major, minor, code, recv_date) = row?;
            let Some(unit_number) = normalize_apartment_token(&apt_raw) else {
                continue;
            };
            let entry = units_map
                .entry((bldg_id.clone(), unit_number.clone()))
                .or_insert_with(|| UnitRecord {
                    bbl,
                    bldg_id,
                    unit_number,
                    story: None,
                    violation_count: 0,
                    open_violation_count: 0,
                    class_c_count: 0,
                    complaint_count: 0,
                    heat_complaint_count: 0,
                    pest_complaint_count: 0,
                    mold_leak_count: 0,
                    last_event_date: None,
                    issue_flags: 0,
                });
            entry.complaint_count += 1;

            let min_s = minor.as_deref().unwrap_or("");
            let code_s = code.as_deref().unwrap_or("");

            if major.contains("HEAT") || major.contains("HOT WATER") || code_s.contains("HEAT") {
                entry.heat_complaint_count += 1;
                entry.issue_flags |= flags::HEAT;
            }
            if min_s.contains("PEST")
                || code_s.contains("MICE")
                || code_s.contains("ROACH")
                || code_s.contains("RAT")
                || code_s.contains("VERMIN")
                || code_s.contains("BEDBUG")
            {
                entry.pest_complaint_count += 1;
                entry.issue_flags |= flags::PESTS;
            }
            if min_s.contains("MOLD")
                || major.contains("WATER LEAK")
                || code_s.contains("MOLD")
                || code_s.contains("LEAD")
            {
                entry.mold_leak_count += 1;
                entry.issue_flags |= flags::MOLD_LEAD;
            }
            update_max_date(&mut entry.last_event_date, Some(&recv_date));
        }
    }

    conn.execute("DELETE FROM units", [])?;
    let all_units: Vec<UnitRecord> = units_map.into_values().collect();
    let total = all_units.len();
    for chunk in all_units.chunks(SQLITE_BATCH_SIZE) {
        db::upsert_units_batch(conn, chunk)?;
    }
    Ok(total)
}

// ============================================================================
// Shared Parsing Helpers
// ============================================================================

fn resolve_bldg_id(
    bbl: &str,
    hpd_building_id: Option<i64>,
    hpd_id_map: &HashMap<i64, String>,
    sole_map: &HashMap<String, String>,
) -> Option<String> {
    if let Some(hid) = hpd_building_id
        && let Some(bid) = hpd_id_map.get(&hid)
    {
        return Some(bid.clone());
    }
    sole_map.get(bbl).cloned()
}

fn format_quoted_in_list(bbls: &[String]) -> String {
    let mut out = String::with_capacity(bbls.len() * 13);
    for (i, b) in bbls.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('\'');
        out.push_str(b);
        out.push('\'');
    }
    out
}

fn header_index_map(headers: &csv::StringRecord) -> HashMap<String, usize> {
    headers
        .iter()
        .enumerate()
        .map(|(i, h)| (h.trim().to_ascii_lowercase(), i))
        .collect()
}

fn get_col(rec: &csv::StringRecord, idx: Option<usize>) -> Option<&str> {
    idx.and_then(|i| rec.get(i))
}

fn non_empty_string(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

fn non_empty_upper(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_ascii_uppercase())
    }
}

fn parse_i64_opt(raw: Option<&str>) -> Option<i64> {
    raw?.trim().split('.').next()?.parse().ok()
}

fn parse_u32_opt(raw: Option<&str>) -> Option<u32> {
    raw?.trim().split('.').next()?.parse().ok()
}

fn parse_u16_opt(raw: Option<&str>) -> Option<u16> {
    raw?.trim().split('.').next()?.parse().ok()
}

fn parse_f64_u32_opt(raw: Option<&str>) -> Option<u32> {
    let v: f64 = raw?.trim().parse().ok()?;
    if v.is_finite() && v >= 0.0 {
        Some(v.round() as u32)
    } else {
        None
    }
}

fn parse_f64_u16_opt(raw: Option<&str>) -> Option<u16> {
    let v: f64 = raw?.trim().parse().ok()?;
    if v.is_finite() && v >= 0.0 && v <= f64::from(u16::MAX) {
        Some(v.round() as u16)
    } else {
        None
    }
}

/// Normalizes Socrata timestamps (`"2026-11-12T00:00:00.000"` or `"2026-11-12"`) to `"YYYY-MM-DD"`.
pub(crate) fn normalize_iso_date(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.len() >= 10
        && s.as_bytes()[4] == b'-'
        && s.as_bytes()[7] == b'-'
        && s.as_bytes()[0..4].iter().all(|b| b.is_ascii_digit())
    {
        return Some(s[0..10].to_string());
    }
    None
}

fn update_max_date(slot: &mut Option<String>, candidate: Option<&str>) {
    let Some(c) = candidate else {
        return;
    };
    match slot {
        Some(prev) if prev.as_str() >= c => {}
        _ => *slot = Some(c.to_string()),
    }
}

/// Syncs official NY State Open Data MTA Subway Stations (`data.ny.gov/resource/39hk-dx4f.json`)
/// against `bbl_lots` coordinates and writes `subway_mask`, `subway_station`, and `subway_dist_mi`.
pub fn sync_subway(db_path: &Path) -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to build tokio runtime")?;
    rt.block_on(sync_subway_async(db_path))
}

#[derive(Debug, Deserialize)]
struct MtaStationRaw {
    stop_name: Option<String>,
    daytime_routes: Option<String>,
    gtfs_latitude: Option<String>,
    gtfs_longitude: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct MtaStation {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub routes_mask: u32,
}

/// Great-circle Haversine distance in statute miles.
pub(crate) fn haversine_miles(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    const EARTH_RADIUS_MI: f64 = 3958.7613;
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();
    let a = (dlat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().atan2((1.0 - a).max(0.0).sqrt());
    EARTH_RADIUS_MI * c
}

/// Matches a `(lat, lon)` coordinate to the closest MTA station and computes the 24-bit
/// `subway_mask` as the union of all stations within `0.5` miles (~10 min walk), always
/// including the closest station's lines even when `dist_mi > 0.5`.
pub(crate) fn match_lot_to_subway(
    lat: f64,
    lon: f64,
    stations: &[MtaStation],
) -> Option<(u32, String, f64)> {
    const NEARBY_RADIUS_MI: f64 = 0.5;
    let mut best_dist = f64::INFINITY;
    let mut best_name = "";
    let mut best_mask = 0u32;
    let mut nearby_mask = 0u32;

    for st in stations {
        let d = haversine_miles(lat, lon, st.lat, st.lon);
        if d <= NEARBY_RADIUS_MI {
            nearby_mask |= st.routes_mask;
        }
        if d < best_dist {
            best_dist = d;
            best_name = &st.name;
            best_mask = st.routes_mask;
        }
    }

    if !best_dist.is_finite() || best_name.is_empty() {
        return None;
    }
    let final_mask = nearby_mask | best_mask;
    Some((final_mask, best_name.to_string(), best_dist))
}

pub async fn sync_subway_async(db_path: &Path) -> Result<()> {
    let t0 = Instant::now();
    let mut conn = db::open_db(db_path)?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(15))
        .user_agent("RentStableNYC/1.0 (+https://github.com/girnarholdings/RentStable.NYC)")
        .build()
        .context("failed to build HTTP client for MTA subway sync")?;

    let raw_stations: Vec<MtaStationRaw> = client
        .get(MTA_SUBWAY_STATIONS_URL)
        .send()
        .await
        .context("failed to fetch MTA subway stations from data.ny.gov")?
        .error_for_status()
        .context("MTA subway stations endpoint returned HTTP error")?
        .json()
        .await
        .context("failed to parse MTA subway stations JSON")?;

    let stations: Vec<MtaStation> = raw_stations
        .into_iter()
        .filter_map(|r| {
            let name = r.stop_name?.trim().to_string();
            if name.is_empty() {
                return None;
            }
            let lat: f64 = r.gtfs_latitude?.trim().parse().ok()?;
            let lon: f64 = r.gtfs_longitude?.trim().parse().ok()?;
            if !(40.45..=40.95).contains(&lat) || !(-74.30..=-73.65).contains(&lon) {
                return None;
            }
            let routes_mask = subway::routes_str_to_mask(r.daytime_routes.as_deref().unwrap_or(""));
            if routes_mask == 0 {
                return None;
            }
            Some(MtaStation {
                name,
                lat,
                lon,
                routes_mask,
            })
        })
        .collect();

    if stations.is_empty() {
        bail!("no valid MTA subway stations parsed from {MTA_SUBWAY_STATIONS_URL}");
    }

    let mut lots: Vec<(String, f64, f64)> = Vec::with_capacity(50_000);
    {
        let mut stmt = conn.prepare(
            "SELECT bbl, lat, lon FROM bbl_lots WHERE lat IS NOT NULL AND lon IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, f64>(1)?,
                r.get::<_, f64>(2)?,
            ))
        })?;
        for r in rows {
            lots.push(r?);
        }
    }

    let updates: Vec<(String, u32, String, f64)> = lots
        .par_iter()
        .filter_map(|(bbl, lat, lon)| {
            let (mask, station, dist_mi) = match_lot_to_subway(*lat, *lon, &stations)?;
            Some((bbl.clone(), mask, station, dist_mi))
        })
        .collect();

    let matched_count = updates.len();
    db::update_lot_subway_batch(&mut conn, &updates)?;
    record_stage(
        &conn,
        "mta_subway_stations",
        MTA_SUBWAY_STATIONS_URL,
        matched_count as u64,
        &format!("stations={}, matched_lots={matched_count}", stations.len()),
    )?;

    println!(
        "Subway sync complete: {} MTA stations -> matched {}/{} geo-coded lots in {:.2}s",
        stations.len(),
        matched_count,
        lots.len(),
        t0.elapsed().as_secs_f64()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_apartment_token_normalization() {
        assert_eq!(normalize_apartment_token(" 4a "), Some("4A".to_string()));
        assert_eq!(
            normalize_apartment_token("APT 12B"),
            Some("12B".to_string())
        );
        assert_eq!(normalize_apartment_token("#3R"), Some("3R".to_string()));
        assert_eq!(normalize_apartment_token("BLDG"), None);
        assert_eq!(normalize_apartment_token("PUBLIC AREA"), None);
        assert_eq!(normalize_apartment_token("BASEMENT"), None);
        assert_eq!(normalize_apartment_token("   "), None);
    }

    #[test]
    fn test_iso_date_normalization() {
        assert_eq!(
            normalize_iso_date(Some("2026-11-12T00:00:00.000")),
            Some("2026-11-12".to_string())
        );
        assert_eq!(
            normalize_iso_date(Some("2025-01-05")),
            Some("2025-01-05".to_string())
        );
        assert_eq!(normalize_iso_date(Some("")), None);
    }

    #[test]
    fn test_multi_building_house_range_matching() {
        let candidates = vec![
            BuildingRef {
                bldg_id: "5005950015-01".into(),
                house_num1: "22".into(),
                street1: "ARLO RD".into(),
            },
            BuildingRef {
                bldg_id: "5005950015-02".into(),
                house_num1: "6 TO 14".into(),
                street1: "ARLO RD".into(),
            },
        ];
        let m = match_best_building(&candidates, "10", "ARLO ROAD");
        assert_eq!(m.bldg_id, "5005950015-02");
        let m2 = match_best_building(&candidates, "22", "ARLO ROAD");
        assert_eq!(m2.bldg_id, "5005950015-01");
    }

    #[test]
    fn test_bedbug_csv_handles_double_l_typo() {
        let csv = "building_id,of_dwelling_units,infested_dwelling_unit_count,eradicated_unit_count,re_infested_dwelling_unit,filing_date,filing_period_start_date,filling_period_end_date,bbl\n\
                   1065,48,2,2,0,2025-12-01T00:00:00.000,2024-11-01T00:00:00.000,2025-10-31T00:00:00.000,1015380021\n";
        let mut bbls = HashSet::new();
        bbls.insert("1015380021".to_string());
        let hpd_map = HashMap::from([(1065, "1015380021-01".to_string())]);
        let sole_map = HashMap::new();
        let rows = parse_bedbugs_csv(csv, &bbls, &hpd_map, &sole_map).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].infested_units, 2);
        assert_eq!(rows[0].period_start, "2024-11-01");
        assert_eq!(rows[0].period_end.as_deref(), Some("2025-10-31"));
        assert_eq!(rows[0].bldg_id.as_deref(), Some("1015380021-01"));
    }

    #[test]
    fn test_haversine_and_subway_station_matching() {
        // Union Square (40.7357, -73.9906) to Broadway/31st St Astoria (40.7618, -73.9255) ~3.85 mi
        let d = haversine_miles(40.7357, -73.9906, 40.7618, -73.9255);
        assert!(d > 3.5 && d < 4.2, "unexpected distance: {d}");
        assert!(haversine_miles(40.7357, -73.9906, 40.7357, -73.9906) < 1e-6);

        let stations = vec![
            MtaStation {
                name: "14 St-Union Sq".into(),
                lat: 40.735736,
                lon: -73.990568,
                routes_mask: subway::routes_str_to_mask("4 5 6 L N Q R W"),
            },
            MtaStation {
                name: "3 Av".into(),
                lat: 40.732849,
                lon: -73.986122,
                routes_mask: subway::routes_str_to_mask("L"),
            },
            MtaStation {
                name: "Broadway".into(),
                lat: 40.76182,
                lon: -73.925508,
                routes_mask: subway::routes_str_to_mask("N W"),
            },
            MtaStation {
                name: "30 Av".into(),
                lat: 40.766779,
                lon: -73.921479,
                routes_mask: subway::routes_str_to_mask("N W"),
            },
        ];

        // Near Union Square -> matches 14 St-Union Sq with 4,5,6,L,N,Q,R,W
        let (mask_usq, st_usq, dist_usq) =
            match_lot_to_subway(40.7350, -73.9900, &stations).expect("union sq match");
        assert_eq!(st_usq, "14 St-Union Sq");
        assert!(dist_usq < 0.1);
        let lines_usq = subway::mask_to_lines(mask_usq);
        for expected in ["4", "5", "6", "L", "N", "Q", "R", "W"] {
            assert!(
                lines_usq.iter().any(|l| l == expected),
                "missing {expected} in {lines_usq:?}"
            );
        }

        // Astoria 31-50 33rd St (40.76243, -73.92316) -> Broadway (N/W)
        let (mask_ast, st_ast, dist_ast) =
            match_lot_to_subway(40.76243, -73.92316, &stations).expect("astoria match");
        assert_eq!(st_ast, "Broadway");
        assert!(dist_ast < 0.2);
        assert_eq!(subway::mask_to_lines(mask_ast), vec!["N", "W"]);

        // Outer-borough fallback (>0.5 mi away still gets closest station's lines)
        let (mask_far, st_far, dist_far) =
            match_lot_to_subway(40.7850, -73.9100, &stations).expect("far fallback match");
        assert_eq!(st_far, "30 Av");
        assert!(dist_far > 0.5);
        assert_eq!(subway::mask_to_lines(mask_far), vec!["N", "W"]);
    }
}
