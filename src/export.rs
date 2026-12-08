use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use rayon::prelude::*;
use rusqlite::{Connection, params};
use serde::Serialize;

use crate::db;
use crate::models::{
    AggregateStats, ApartmentDetail, BOROUGH_SHARD_COLUMNS, BedbugSummary, Borough, BoroughRow,
    BoroughShard, BoroughSummary, BuildingDetail, ComplaintSummary, DetailShardMap, GradeCounts,
    IssueCounts, LeaderboardEntry, LotDetail, MetaFile, OpenListing, OpenListingDetail,
    RentEstimate, ScoreBreakdown, SubwaySummary, ViolationSummary, ZipRentBenchmark, beds_mask,
    beds_mask_from_iter, detail_bucket_hex, flags, make_hpd_url, rent_source, subway,
};
use crate::scoring::{
    BldgLookup, col_str, compute_pk_ranges, is_status_open, open_readonly_wal, parse_bbl_u64,
};

const MAX_APARTMENTS_PER_BLDG: usize = 12;
const MAX_VIOLATIONS_PER_BLDG: usize = 6;
const MAX_COMPLAINTS_PER_BLDG: usize = 6;
const MAX_BEDBUGS_PER_BLDG: usize = 2;
const MAX_LISTINGS_PER_BLDG: usize = 40;
const MAX_VIOLATION_DESC_CHARS: usize = 100;
const LEADERBOARD_LIMIT: usize = 20;
const RANKINGS_LIMIT: usize = 25;
const RSS_DROPS_LIMIT: usize = 100;

#[derive(Debug, Serialize)]
struct RankingsFile {
    generated_at: String,
    boroughs: BTreeMap<String, BoroughRankings>,
}

#[derive(Debug, Serialize)]
struct BoroughRankings {
    best_gems: Vec<RankingEntry>,
    best_available: Vec<RankingEntry>,
    worst_offenders: Vec<RankingEntry>,
}

#[derive(Debug, Clone, Serialize)]
struct RankingEntry {
    bbl: String,
    id: String,
    addr: String,
    boro: String,
    nbhd: String,
    zip: String,
    units: u32,
    score: f32,
    grade: String,
    open_c: u32,
    heat: u32,
    pests: u32,
    bedbugs: u32,
    rent_min: u32,
    rent_max: u32,
    rent_source: u8,
    open_count: usize,
    subway_mask: u32,
}

#[derive(Debug, Clone)]
pub struct ExportReport {
    pub buildings: usize,
    pub lots: usize,
    pub detail_buckets_written: usize,
    pub elapsed_ms: u128,
}

#[derive(Debug, Clone)]
struct LotRow {
    borough: u8,
    block: u32,
    lot: u32,
    zipcode: String,
    city: String,
    dhcr_building_count: u32,
    pluto_units_res: Option<u32>,
    year_built: Option<u16>,
    owner_name: Option<String>,
    lat: Option<f64>,
    lon: Option<f64>,
    neighborhood: Option<String>,
    subway_mask: u32,
    subway_station: Option<String>,
    subway_dist_mi: Option<f64>,
}

#[derive(Debug, Clone)]
struct ScoredBuilding {
    bldg_id: String,
    bbl: String,
    borough: u8,
    hpd_building_id: Option<i64>,
    bin: Option<String>,
    primary_address: String,
    secondary_address: Option<String>,
    zipcode: String,
    statuses: Vec<String>,
    registered_units: u32,
    effective_units: u32,
    stories: Option<u16>,
    score: f32,
    grade: String,
    penalty_heat: f32,
    penalty_pests: f32,
    penalty_hazards: f32,
    penalty_persistence: f32,
    open_a: u32,
    open_b: u32,
    open_c: u32,
    total_violations: u32,
    heat_recent: u32,
    pests_recent: u32,
    mold_recent: u32,
    total_complaints: u32,
    bedbug_infested: u32,
    flags: u16,
    borough_rank: u32,
    city_rank: u32,
    lot_bldgs: u16,
}

#[derive(Debug, Clone)]
struct RankedViolation {
    tier: u8,
    date_key: u32,
    id: i64,
    summary: ViolationSummary,
}

#[derive(Debug, Clone)]
struct RankedComplaint {
    open_rank: u8,
    date_key: u32,
    id: i64,
    summary: ComplaintSummary,
}

#[derive(Debug, Clone)]
struct RankedApartment {
    class_c: u32,
    open_v: u32,
    activity: u32,
    unit: String,
    detail: ApartmentDetail,
}

/// Exports `meta.json`, `{mn,bx,bk,qn,si}.json`, and `details/{00..ff}.json` into `out_dir`.
pub fn export_all(db_path: &Path, out_dir: &Path) -> Result<()> {
    let conn = db::open_db(db_path)?;
    let report = export_db_impl(&conn, Some(db_path), out_dir)?;
    eprintln!(
        "[export] wrote {} buildings ({} lots, {} detail buckets) to {} in {} ms",
        report.buildings,
        report.lots,
        report.detail_buckets_written,
        out_dir.display(),
        report.elapsed_ms
    );
    Ok(())
}

/// Exports all edge JSON shards from an open SQLite connection into `out_dir`.
pub fn export_db(conn: &Connection, out_dir: &Path) -> Result<ExportReport> {
    export_db_impl(conn, None, out_dir)
}

fn export_db_impl(
    conn: &Connection,
    db_path: Option<&Path>,
    out_dir: &Path,
) -> Result<ExportReport> {
    let started = Instant::now();
    let details_dir = out_dir.join("details");
    fs::create_dir_all(&details_dir)
        .with_context(|| format!("failed to create {}", details_dir.display()))?;

    // 1. Load parent lots (including v0.3 lat/lon/neighborhood & v1.0 closest subway)
    let mut lots_by_bbl: HashMap<u64, LotRow> = HashMap::with_capacity(55_000);
    {
        let mut stmt = conn.prepare(
            "SELECT bbl, borough, block, lot, zipcode, city, dhcr_building_count,
                    pluto_units_res, year_built, owner_name, lat, lon, neighborhood,
                    subway_mask, subway_station, subway_dist_mi
             FROM bbl_lots",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let Some(bbl_num) = col_str(row, 0).and_then(parse_bbl_u64) else {
                continue;
            };
            let raw_lat = row
                .get::<_, Option<f64>>(10)?
                .filter(|v| v.is_finite() && (40.4..=41.0).contains(v));
            let raw_lon = row
                .get::<_, Option<f64>>(11)?
                .filter(|v| v.is_finite() && (-74.3..=-73.6).contains(v));
            let (lat, lon) = match (raw_lat, raw_lon) {
                (Some(la), Some(lo)) => (Some(la), Some(lo)),
                _ => (None, None),
            };
            let neighborhood = row
                .get::<_, Option<String>>(12)?
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let subway_mask = row
                .get::<_, Option<i64>>(13)?
                .filter(|&v| v > 0)
                .map(|v| (v as u32) & ((1u32 << 24) - 1))
                .unwrap_or(0);
            let subway_station = row
                .get::<_, Option<String>>(14)?
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let subway_dist_mi = row
                .get::<_, Option<f64>>(15)?
                .filter(|v| v.is_finite() && *v >= 0.0);

            let lot = LotRow {
                borough: row.get(1)?,
                block: row.get(2)?,
                lot: row.get(3)?,
                zipcode: row.get(4)?,
                city: row.get(5)?,
                dhcr_building_count: row.get::<_, i64>(6)?.max(1) as u32,
                pluto_units_res: row
                    .get::<_, Option<i64>>(7)?
                    .filter(|&v| v > 0)
                    .map(|v| v as u32),
                year_built: row
                    .get::<_, Option<i64>>(8)?
                    .filter(|&v| v > 0)
                    .map(|v| v as u16),
                owner_name: row
                    .get::<_, Option<String>>(9)?
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                lat,
                lon,
                neighborhood,
                subway_mask,
                subway_station,
                subway_dist_mi,
            };
            lots_by_bbl.insert(bbl_num, lot);
        }
    }

    // 2. Load scored buildings
    let mut bldgs: Vec<ScoredBuilding> = Vec::with_capacity(55_000);
    let mut by_bldg_id: HashMap<String, usize> = HashMap::with_capacity(55_000);
    let mut by_hpd_id: HashMap<i64, usize> = HashMap::with_capacity(55_000);
    let mut by_bbl: HashMap<u64, Vec<usize>> = HashMap::with_capacity(55_000);

    {
        let mut stmt = conn.prepare(
            "SELECT b.bldg_id, b.bbl, b.borough, b.hpd_building_id, b.bin,
                    b.primary_address, b.secondary_address, b.zipcode,
                    b.status1, b.status2, b.status3, b.residential_units, b.stories,
                    s.effective_units, s.score, s.grade,
                    s.penalty_heat, s.penalty_pests, s.penalty_hazards, s.penalty_persistence,
                    s.open_a, s.open_b, s.open_c, s.total_violations,
                    s.heat_complaints_recent, s.pest_complaints_recent, s.mold_complaints_recent,
                    s.total_complaints, s.bedbug_infested_units, s.flags,
                    s.borough_rank, s.city_rank
             FROM buildings b
             INNER JOIN building_scores s ON s.bldg_id = b.bldg_id
             ORDER BY b.bldg_id ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let bldg_id: String = row.get(0)?;
            let bbl: String = row.get(1)?;
            let borough: u8 = row.get(2)?;
            let hpd_building_id: Option<i64> = row.get(3)?;
            let bin: Option<String> = row
                .get::<_, Option<String>>(4)?
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let primary_address: String = row.get(5)?;
            let secondary_address: Option<String> = row
                .get::<_, Option<String>>(6)?
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let zipcode: String = row.get(7)?;
            let status1: String = row.get(8)?;
            let status2: Option<String> = row.get(9)?;
            let status3: Option<String> = row.get(10)?;
            let residential_units = row
                .get::<_, Option<i64>>(11)?
                .filter(|&v| v > 0)
                .map(|v| v as u32)
                .unwrap_or(0);
            let stories = row
                .get::<_, Option<i64>>(12)?
                .filter(|&v| v > 0)
                .map(|v| v as u16);

            let mut statuses = Vec::with_capacity(3);
            for raw in [Some(status1), status2, status3].into_iter().flatten() {
                let t = collapse_spaces(&raw);
                if !t.is_empty() && !statuses.contains(&t) {
                    statuses.push(t);
                }
            }

            let bbl_num = parse_bbl_u64(&bbl).unwrap_or(0);
            let lot_bldgs = lots_by_bbl
                .get(&bbl_num)
                .map(|l| l.dhcr_building_count.min(u32::from(u16::MAX)) as u16)
                .unwrap_or(1);

            let idx = bldgs.len();
            by_bldg_id.insert(bldg_id.clone(), idx);
            if let Some(hid) = hpd_building_id
                && hid > 0
            {
                by_hpd_id.entry(hid).or_insert(idx);
            }
            by_bbl.entry(bbl_num).or_default().push(idx);

            bldgs.push(ScoredBuilding {
                bldg_id,
                bbl,
                borough,
                hpd_building_id,
                bin,
                primary_address,
                secondary_address,
                zipcode,
                statuses,
                registered_units: residential_units,
                effective_units: row.get::<_, i64>(13)?.max(1) as u32,
                stories,
                score: round1_f32(row.get::<_, f64>(14)?),
                grade: row.get(15)?,
                penalty_heat: round1_f32(row.get::<_, f64>(16)?),
                penalty_pests: round1_f32(row.get::<_, f64>(17)?),
                penalty_hazards: round1_f32(row.get::<_, f64>(18)?),
                penalty_persistence: round1_f32(row.get::<_, f64>(19)?),
                open_a: row.get(20)?,
                open_b: row.get(21)?,
                open_c: row.get(22)?,
                total_violations: row.get(23)?,
                heat_recent: row.get(24)?,
                pests_recent: row.get(25)?,
                mold_recent: row.get(26)?,
                total_complaints: row.get(27)?,
                bedbug_infested: row.get(28)?,
                flags: row.get(29)?,
                borough_rank: row.get(30)?,
                city_rank: row.get(31)?,
                lot_bldgs,
            });
        }
    }

    for indices in by_bbl.values() {
        let count = indices.len().min(usize::from(u16::MAX)) as u16;
        for &idx in indices {
            if count > bldgs[idx].lot_bldgs {
                bldgs[idx].lot_bldgs = count;
            }
        }
    }

    let n = bldgs.len();
    let lookup = BldgLookup {
        by_bldg_id,
        by_hpd_id,
        by_bbl,
    };

    // 3-6. Scan units, PK-sharded violations, PK-sharded complaints, and bedbugs IN PARALLEL!
    let (
        mut apartments_per_bldg,
        mut violations_per_bldg,
        mut complaints_per_bldg,
        mut bedbugs_per_bldg,
    ) = if let Some(path) = db_path {
        let v_ranges = compute_pk_ranges(conn, "hpd_violations", "violation_id")?;
        let c_ranges = compute_pk_ranges(conn, "hpd_complaints", "problem_id")?;

        let ((r_apts, r_viols), (r_comps, r_bb)) = rayon::join(
            || {
                rayon::join(
                    || {
                        let c = open_readonly_wal(path)?;
                        scan_units_top_k(&c, n, &lookup.by_bldg_id)
                    },
                    || -> Result<Vec<Vec<RankedViolation>>> {
                        if v_ranges.is_empty() {
                            return Ok(vec![Vec::new(); n]);
                        }
                        let chunks: Result<Vec<Vec<Vec<RankedViolation>>>> = v_ranges
                            .par_iter()
                            .map(|&(lo, hi)| {
                                let c = open_readonly_wal(path)?;
                                scan_violations_top_k_range(&c, n, &lookup, Some((lo, hi)))
                            })
                            .collect();
                        let chunks = chunks?;
                        Ok((0..n)
                            .into_par_iter()
                            .map(|i| {
                                let mut merged = Vec::new();
                                for ch in &chunks {
                                    for item in &ch[i] {
                                        insert_top_k(
                                            &mut merged,
                                            item.clone(),
                                            MAX_VIOLATIONS_PER_BLDG,
                                            cmp_viol,
                                        );
                                    }
                                }
                                merged
                            })
                            .collect())
                    },
                )
            },
            || {
                rayon::join(
                    || -> Result<Vec<Vec<RankedComplaint>>> {
                        if c_ranges.is_empty() {
                            return Ok(vec![Vec::new(); n]);
                        }
                        let chunks: Result<Vec<Vec<Vec<RankedComplaint>>>> = c_ranges
                            .par_iter()
                            .map(|&(lo, hi)| {
                                let c = open_readonly_wal(path)?;
                                scan_complaints_top_k_range(&c, n, &lookup, Some((lo, hi)))
                            })
                            .collect();
                        let chunks = chunks?;
                        Ok((0..n)
                            .into_par_iter()
                            .map(|i| {
                                let mut merged = Vec::new();
                                for ch in &chunks {
                                    for item in &ch[i] {
                                        insert_top_k(
                                            &mut merged,
                                            item.clone(),
                                            MAX_COMPLAINTS_PER_BLDG,
                                            cmp_complaint,
                                        );
                                    }
                                }
                                merged
                            })
                            .collect())
                    },
                    || {
                        let c = open_readonly_wal(path)?;
                        scan_bedbugs_top_k(&c, n, &lookup)
                    },
                )
            },
        );
        (r_apts?, r_viols?, r_comps?, r_bb?)
    } else {
        let a = scan_units_top_k(conn, n, &lookup.by_bldg_id)?;
        let v = scan_violations_top_k_range(conn, n, &lookup, None)?;
        let c = scan_complaints_top_k_range(conn, n, &lookup, None)?;
        let b = scan_bedbugs_top_k(conn, n, &lookup)?;
        (a, v, c, b)
    };

    // 6b. Load active & historical open listings + official ZIP rent benchmarks
    let active_by_bldg = db::load_active_listings_by_bldg(conn)?;
    let inactive_by_bldg = db::load_inactive_listings_by_bldg(conn)?;
    let zip_benchmarks = db::load_zip_rent_benchmarks(conn)?;

    let mut listings_per_bldg: Vec<Vec<OpenListingDetail>> = vec![Vec::new(); n];
    let mut raw_listing_counts: Vec<usize> = vec![0; n];
    let mut rent_ranges: Vec<(u32, u32, u8, u8)> =
        vec![(0, 0, rent_source::NONE, beds_mask::NONE); n];
    let mut rent_estimates: Vec<Option<RentEstimate>> = vec![None; n];

    for (idx, b) in bldgs.iter_mut().enumerate() {
        let active_list = active_by_bldg.get(&b.bldg_id).map(Vec::as_slice);
        if let Some(list) = active_list
            && !list.is_empty()
        {
            raw_listing_counts[idx] = list.len();
            listings_per_bldg[idx] = list
                .iter()
                .take(MAX_LISTINGS_PER_BLDG)
                .map(OpenListingDetail::from)
                .collect();
            b.flags |= flags::HAS_OPEN_LISTING;
        } else {
            b.flags &= !flags::HAS_OPEN_LISTING;
        }

        let inactive_list = inactive_by_bldg.get(&b.bldg_id).map(Vec::as_slice);
        let lot_zip = parse_bbl_u64(&b.bbl)
            .and_then(|num| lots_by_bbl.get(&num))
            .map(|l| l.zipcode.as_str());
        let (r_min, r_max, r_src, est) = compute_rent_estimate(
            active_list,
            inactive_list,
            &b.zipcode,
            lot_zip,
            &zip_benchmarks,
        );
        let b_mask = match r_src {
            rent_source::LIVE_LISTING => {
                beds_mask_from_iter(active_list.unwrap_or(&[]).iter().filter_map(|l| l.bedrooms))
            }
            rent_source::LAST_SEEN_LISTING => beds_mask_from_iter(
                inactive_list
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(|l| l.bedrooms),
            ),
            rent_source::ZIP_BENCHMARK => beds_mask::ZIP_DEFAULT_1_2BR,
            _ => beds_mask::NONE,
        };
        rent_ranges[idx] = (r_min, r_max, r_src, b_mask);
        rent_estimates[idx] = est;
    }

    // 7. Build MetaFile + 5 BoroughShards
    let mut boro_indices: [Vec<usize>; 6] = Default::default();
    for (idx, b) in bldgs.iter().enumerate() {
        let boro = usize::from(b.borough);
        if (1..=5).contains(&boro) {
            boro_indices[boro].push(idx);
        }
    }

    let mut all_scores: Vec<f32> = Vec::with_capacity(bldgs.len());
    let mut total_stats = AggregateStats::default();
    let mut boroughs_meta: BTreeMap<String, BoroughSummary> = BTreeMap::new();
    let mut borough_shards: Vec<(Borough, BoroughShard)> = Vec::with_capacity(5);

    for boro in Borough::ALL {
        let indices = &mut boro_indices[usize::from(boro.id())];
        indices.sort_by(|&ia, &ib| {
            let a = &bldgs[ia];
            let b = &bldgs[ib];
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.open_c.cmp(&b.open_c))
                .then_with(|| b.registered_units.cmp(&a.registered_units))
                .then_with(|| a.bldg_id.cmp(&b.bldg_id))
        });

        let mut boro_scores: Vec<f32> = Vec::with_capacity(indices.len());
        let mut boro_lots: std::collections::HashSet<&str> =
            std::collections::HashSet::with_capacity(indices.len());
        let mut grades = GradeCounts::default();
        let mut est_units: u32 = 0;
        let mut open_c_total: u32 = 0;
        let mut heat_bldgs: u32 = 0;
        let mut pest_bldgs: u32 = 0;
        let mut bedbug_bldgs: u32 = 0;
        let mut boro_open_listings: usize = 0;
        let mut boro_bldgs_with_listings: usize = 0;

        for &idx in indices.iter() {
            let b = &bldgs[idx];
            boro_scores.push(b.score);
            all_scores.push(b.score);
            boro_lots.insert(b.bbl.as_str());
            est_units = est_units.saturating_add(b.effective_units);
            open_c_total = open_c_total.saturating_add(b.open_c);
            if b.flags & flags::HEAT != 0 {
                heat_bldgs += 1;
            }
            if b.flags & flags::PESTS != 0 {
                pest_bldgs += 1;
            }
            if b.flags & flags::BEDBUGS != 0 {
                bedbug_bldgs += 1;
            }
            if raw_listing_counts[idx] > 0 {
                boro_open_listings += raw_listing_counts[idx];
                boro_bldgs_with_listings += 1;
            }
            match b.grade.as_str() {
                "A" => grades.a += 1,
                "B" => grades.b += 1,
                "C" => grades.c += 1,
                "D" => grades.d += 1,
                _ => grades.f += 1,
            }
        }

        let (median_score, mean_score) = score_summary(&mut boro_scores);

        let mut top_buildings: Vec<LeaderboardEntry> = Vec::with_capacity(LEADERBOARD_LIMIT);
        for &idx in indices.iter() {
            if top_buildings.len() >= LEADERBOARD_LIMIT {
                break;
            }
            let b = &bldgs[idx];
            if b.registered_units >= 6 {
                top_buildings.push(to_leaderboard_entry(b, boro));
            }
        }
        if top_buildings.len() < LEADERBOARD_LIMIT {
            for &idx in indices.iter() {
                if top_buildings.len() >= LEADERBOARD_LIMIT {
                    break;
                }
                let b = &bldgs[idx];
                if b.registered_units < 6 {
                    top_buildings.push(to_leaderboard_entry(b, boro));
                }
            }
        }

        let mut worst_indices = indices.clone();
        worst_indices.sort_by(|&ia, &ib| {
            let a = &bldgs[ia];
            let b = &bldgs[ib];
            a.score
                .total_cmp(&b.score)
                .then_with(|| b.open_c.cmp(&a.open_c))
                .then_with(|| b.effective_units.cmp(&a.effective_units))
                .then_with(|| a.bldg_id.cmp(&b.bldg_id))
        });
        let worst_buildings: Vec<LeaderboardEntry> = worst_indices
            .into_iter()
            .take(LEADERBOARD_LIMIT)
            .map(|idx| to_leaderboard_entry(&bldgs[idx], boro))
            .collect();

        // Sort exported shard rows by (bbl, bldg_id) — benchmarked optimal Brotli prefix compression!
        indices.sort_by(|&ia, &ib| {
            let a = &bldgs[ia];
            let b = &bldgs[ib];
            a.bbl.cmp(&b.bbl).then_with(|| a.bldg_id.cmp(&b.bldg_id))
        });

        // Build deduplicated sorted neighborhood table for this borough (`index 0` is always "" for Unknown)
        let mut nbhd_set: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        for &idx in indices.iter() {
            if let Some(bbl_num) = parse_bbl_u64(&bldgs[idx].bbl)
                && let Some(lot) = lots_by_bbl.get(&bbl_num)
                && let Some(nbhd) = lot.neighborhood.as_deref()
            {
                nbhd_set.insert(nbhd);
            }
        }
        let mut neighborhoods: Vec<String> = Vec::with_capacity(nbhd_set.len() + 1);
        neighborhoods.push(String::new());
        let mut nbhd_to_idx: HashMap<&str, u16> = HashMap::with_capacity(nbhd_set.len());
        for name in nbhd_set {
            let id = neighborhoods.len().min(usize::from(u16::MAX)) as u16;
            neighborhoods.push(name.to_string());
            nbhd_to_idx.insert(name, id);
        }

        let rows: Vec<BoroughRow> = indices
            .iter()
            .map(|&idx| {
                let b = &bldgs[idx];
                let (rent_min, rent_max, rent_src, b_mask) = rent_ranges[idx];
                let lot_opt = parse_bbl_u64(&b.bbl).and_then(|num| lots_by_bbl.get(&num));
                let nbhd_idx = lot_opt
                    .and_then(|l| l.neighborhood.as_deref())
                    .and_then(|name| nbhd_to_idx.get(name).copied())
                    .unwrap_or(0);
                let lat_e4 = lot_opt
                    .and_then(|l| l.lat)
                    .map(|v| (v * 10_000.0).round() as i32)
                    .unwrap_or(0);
                let lon_e4 = lot_opt
                    .and_then(|l| l.lon)
                    .map(|v| (v * 10_000.0).round() as i32)
                    .unwrap_or(0);
                let subway_mask = lot_opt.map(|l| l.subway_mask).unwrap_or(0);

                BoroughRow(
                    b.bldg_id.clone(),
                    b.bbl.clone(),
                    b.primary_address.clone(),
                    b.secondary_address.clone().unwrap_or_default(),
                    b.zipcode.clone(),
                    b.registered_units,
                    b.score,
                    b.grade.clone(),
                    b.flags,
                    b.open_c,
                    b.heat_recent,
                    b.pests_recent,
                    b.bedbug_infested,
                    b.lot_bldgs,
                    rent_min,
                    rent_max,
                    rent_src,
                    nbhd_idx,
                    lat_e4,
                    lon_e4,
                    b_mask,
                    subway_mask,
                )
            })
            .collect();

        let boro_count = indices.len() as u32;
        let lot_count = boro_lots.len() as u32;

        total_stats.buildings += boro_count;
        total_stats.lots += lot_count;
        total_stats.estimated_units = total_stats.estimated_units.saturating_add(est_units);
        total_stats.grades.a += grades.a;
        total_stats.grades.b += grades.b;
        total_stats.grades.c += grades.c;
        total_stats.grades.d += grades.d;
        total_stats.grades.f += grades.f;
        total_stats.open_c_total = total_stats.open_c_total.saturating_add(open_c_total);
        total_stats.heat_buildings += heat_bldgs;
        total_stats.pest_buildings += pest_bldgs;
        total_stats.bedbug_buildings += bedbug_bldgs;
        total_stats.open_listings_count += boro_open_listings;
        total_stats.buildings_with_listings += boro_bldgs_with_listings;

        boroughs_meta.insert(
            boro.code().to_string(),
            BoroughSummary {
                code: boro.code().to_string(),
                id: boro.id(),
                name: boro.name().to_string(),
                shard: boro.shard_filename().to_string(),
                buildings: boro_count,
                lots: lot_count,
                estimated_units: est_units,
                median_score,
                mean_score,
                grades,
                open_c_total,
                heat_buildings: heat_bldgs,
                pest_buildings: pest_bldgs,
                bedbug_buildings: bedbug_bldgs,
                open_listings_count: boro_open_listings,
                buildings_with_listings: boro_bldgs_with_listings,
                top_buildings,
                worst_buildings,
            },
        );

        borough_shards.push((
            boro,
            BoroughShard {
                boro: boro.code().to_string(),
                boro_id: boro.id(),
                columns: BOROUGH_SHARD_COLUMNS
                    .iter()
                    .map(|c| (*c).to_string())
                    .collect(),
                neighborhoods,
                rows,
            },
        ));
    }

    let (tot_med, tot_mean) = score_summary(&mut all_scores);
    total_stats.median_score = tot_med;
    total_stats.mean_score = tot_mean;

    let generated_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let meta = MetaFile {
        generated_at: generated_at.clone(),
        dhcr_year: 2025,
        totals: total_stats,
        boroughs: boroughs_meta,
    };

    // 7b. Build v1.1 rankings.json (all + 5 boroughs) & drops.xml (RSS 2.0 Grade A/B feed)
    let rankings = build_rankings_file(
        &generated_at,
        &bldgs,
        &lots_by_bbl,
        &rent_ranges,
        &raw_listing_counts,
    );
    let drops_xml = build_drops_rss_xml(&bldgs, &lots_by_bbl, &active_by_bldg);
    let drops_path = if out_dir.file_name() == Some(OsStr::new("data")) {
        out_dir
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(out_dir)
            .join("drops.xml")
    } else {
        out_dir.join("drops.xml")
    };

    // 8. Assemble 256 detail buckets keyed by 10-digit parent BBL
    let mut buckets: Vec<DetailShardMap> = (0..256).map(|_| DetailShardMap::new()).collect();

    for (&bbl_num, indices) in &lookup.by_bbl {
        let Some(lot) = lots_by_bbl.get(&bbl_num) else {
            continue;
        };
        let bbl = bldgs[indices[0]].bbl.clone();
        let boro = Borough::from_id(lot.borough).unwrap_or(Borough::Manhattan);
        let mut lot_buildings = Vec::with_capacity(indices.len());

        for &idx in indices {
            let b = &bldgs[idx];
            let open_listings = std::mem::take(&mut listings_per_bldg[idx]);
            let apartments = std::mem::take(&mut apartments_per_bldg[idx])
                .into_iter()
                .map(|r| r.detail)
                .collect();
            let recent_violations = std::mem::take(&mut violations_per_bldg[idx])
                .into_iter()
                .map(|r| r.summary)
                .collect();
            let recent_complaints = std::mem::take(&mut complaints_per_bldg[idx])
                .into_iter()
                .map(|r| r.summary)
                .collect();
            let bedbug_filings = std::mem::take(&mut bedbugs_per_bldg[idx]);

            lot_buildings.push(BuildingDetail {
                id: b.bldg_id.clone(),
                addr: b.primary_address.clone(),
                addr2: b.secondary_address.clone(),
                zip: b.zipcode.clone(),
                hpd_building_id: b.hpd_building_id,
                bin: b.bin.clone(),
                hpd_url: make_hpd_url(b.hpd_building_id, &b.bbl),
                units: b.registered_units,
                effective_units: b.effective_units,
                stories: b.stories,
                statuses: b.statuses.clone(),
                score: b.score,
                grade: b.grade.clone(),
                borough_rank: b.borough_rank,
                city_rank: b.city_rank,
                flags: b.flags,
                breakdown: ScoreBreakdown::from_penalties(
                    b.penalty_heat,
                    b.penalty_pests,
                    b.penalty_hazards,
                    b.penalty_persistence,
                ),
                counts: IssueCounts {
                    open_a: b.open_a,
                    open_b: b.open_b,
                    open_c: b.open_c,
                    total_violations: b.total_violations,
                    total_complaints: b.total_complaints,
                    heat_recent: b.heat_recent,
                    pests_recent: b.pests_recent,
                    mold_recent: b.mold_recent,
                    bedbug_infested_units: b.bedbug_infested,
                },
                rent_estimate: std::mem::take(&mut rent_estimates[idx]),
                open_listings,
                apartments,
                recent_violations,
                recent_complaints,
                bedbug_filings,
            });
        }

        let closest_subway = match (lot.subway_station.as_ref(), lot.subway_dist_mi) {
            (Some(station), Some(dist)) if lot.subway_mask != 0 => {
                let dist_mi = ((dist * 100.0).round() / 100.0) as f32;
                let walk_min = (dist * 20.0).round().max(1.0) as u16;
                Some(SubwaySummary {
                    station: station.clone(),
                    lines: subway::mask_to_lines(lot.subway_mask),
                    dist_mi,
                    walk_min,
                })
            }
            _ => None,
        };

        let hex = detail_bucket_hex(&bbl);
        let bucket_idx = usize::from_str_radix(&hex, 16).unwrap_or(0);
        buckets[bucket_idx].insert(
            bbl.clone(),
            LotDetail {
                bbl,
                boro: boro.code().to_string(),
                boro_id: boro.id(),
                block: lot.block,
                lot: lot.lot,
                zip: lot.zipcode.clone(),
                city: lot.city.clone(),
                neighborhood: lot.neighborhood.clone(),
                lat: lot.lat.map(round5),
                lon: lot.lon.map(round5),
                year_built: lot.year_built,
                owner: lot.owner_name.clone(),
                lot_units_res: lot.pluto_units_res,
                closest_subway,
                buildings: lot_buildings,
            },
        );
    }

    // 9. Write meta.json, rankings.json, drops.xml, 5 borough shards, and 256 detail buckets in parallel
    let (r1, r2) = rayon::join(
        || -> Result<()> {
            write_json_compact(&out_dir.join("meta.json"), &meta)?;
            write_json_compact(&out_dir.join("rankings.json"), &rankings)?;
            fs::write(&drops_path, drops_xml.as_bytes())
                .with_context(|| format!("failed to write {}", drops_path.display()))?;
            borough_shards.par_iter().try_for_each(|(boro, shard)| {
                let path = out_dir.join(boro.shard_filename());
                write_json_compact(&path, shard)
            })
        },
        || -> Result<()> {
            buckets.par_iter().enumerate().try_for_each(|(idx, map)| {
                let path = details_dir.join(format!("{idx:02x}.json"));
                write_json_compact(&path, map)
            })
        },
    );
    r1?;
    r2?;

    Ok(ExportReport {
        buildings: bldgs.len(),
        lots: lookup.by_bbl.len(),
        detail_buckets_written: 256,
        elapsed_ms: started.elapsed().as_millis(),
    })
}

fn scan_units_top_k(
    conn: &Connection,
    n: usize,
    by_bldg_id: &HashMap<String, usize>,
) -> Result<Vec<Vec<RankedApartment>>> {
    let mut out: Vec<Vec<RankedApartment>> = vec![Vec::new(); n];
    let mut stmt = conn.prepare(
        "SELECT bldg_id, unit_number, story, violation_count, open_violation_count,
                class_c_count, complaint_count, heat_complaint_count, pest_complaint_count,
                last_event_date, issue_flags
         FROM units",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let Some(bldg_id) = col_str(row, 0) else {
            continue;
        };
        let Some(&idx) = by_bldg_id.get(bldg_id) else {
            continue;
        };
        let class_c: u32 = row.get(5)?;
        let open_v: u32 = row.get(4)?;
        let total_v: u32 = row.get(3)?;
        let complaints: u32 = row.get(6)?;
        let activity = total_v.saturating_add(complaints);
        let unit_ref = col_str(row, 1).unwrap_or("");

        let list = &mut out[idx];
        if list.len() == MAX_APARTMENTS_PER_BLDG {
            let worst = &list[MAX_APARTMENTS_PER_BLDG - 1];
            if !apt_better(class_c, open_v, activity, unit_ref, worst) {
                continue;
            }
        }

        let story = col_str(row, 2)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let heat: u32 = row.get(7)?;
        let pests: u32 = row.get(8)?;
        let last_date = col_str(row, 9).and_then(short_date);
        let issue_flags: u16 = row.get(10)?;
        let unit = unit_ref.to_string();

        let candidate = RankedApartment {
            class_c,
            open_v,
            activity,
            unit: unit.clone(),
            detail: ApartmentDetail {
                unit,
                story,
                open_v,
                class_c,
                total_v,
                complaints,
                heat,
                pests,
                last_date,
                flags: issue_flags,
            },
        };
        insert_top_k(list, candidate, MAX_APARTMENTS_PER_BLDG, |a, b| {
            b.class_c
                .cmp(&a.class_c)
                .then_with(|| b.open_v.cmp(&a.open_v))
                .then_with(|| b.activity.cmp(&a.activity))
                .then_with(|| a.unit.cmp(&b.unit))
        });
    }
    Ok(out)
}

fn scan_violations_top_k_range(
    conn: &Connection,
    n: usize,
    lookup: &BldgLookup,
    range: Option<(i64, i64)>,
) -> Result<Vec<Vec<RankedViolation>>> {
    let mut out: Vec<Vec<RankedViolation>> = vec![Vec::new(); n];
    let sql = if range.is_some() {
        "SELECT bbl, bldg_id, hpd_building_id, violation_id, class, status,
                inspection_date, nov_issued_date, apartment, nov_description
         FROM hpd_violations
         WHERE violation_id BETWEEN ?1 AND ?2"
    } else {
        "SELECT bbl, bldg_id, hpd_building_id, violation_id, class, status,
                inspection_date, nov_issued_date, apartment, nov_description
         FROM hpd_violations"
    };
    let mut stmt = conn.prepare(sql)?;
    let mut rows = match range {
        Some((lo, hi)) => stmt.query(params![lo, hi])?,
        None => stmt.query([])?,
    };
    while let Some(row) = rows.next()? {
        let Some(bbl) = col_str(row, 0) else {
            continue;
        };
        let bldg_id = col_str(row, 1);
        let hpd_id: Option<i64> = row.get(2)?;
        let Some(idx) = lookup.resolve(bbl, bldg_id, hpd_id) else {
            continue;
        };

        let id: i64 = row.get(3)?;
        let class_ref = col_str(row, 4).unwrap_or("");
        let status_ref = col_str(row, 5).unwrap_or("");
        let date_ref = col_str(row, 6)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| col_str(row, 7).filter(|s| !s.trim().is_empty()));
        let date_key = date_ref.map(pack_date_u32).unwrap_or(0);
        let tier = violation_tier(status_ref, class_ref);

        let list = &mut out[idx];
        if list.len() == MAX_VIOLATIONS_PER_BLDG {
            let worst = &list[MAX_VIOLATIONS_PER_BLDG - 1];
            if !viol_better(tier, date_key, id, worst) {
                continue;
            }
        }

        let date = date_ref.and_then(short_date);
        let apt = col_str(row, 8)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let raw_desc = col_str(row, 9).unwrap_or("");
        let desc = truncate_clean(raw_desc, MAX_VIOLATION_DESC_CHARS);

        let candidate = RankedViolation {
            tier,
            date_key,
            id,
            summary: ViolationSummary {
                id,
                class: class_ref.trim().to_ascii_uppercase(),
                status: status_ref.trim().to_string(),
                date,
                apt,
                desc,
            },
        };
        insert_top_k(list, candidate, MAX_VIOLATIONS_PER_BLDG, cmp_viol);
    }
    Ok(out)
}

fn scan_complaints_top_k_range(
    conn: &Connection,
    n: usize,
    lookup: &BldgLookup,
    range: Option<(i64, i64)>,
) -> Result<Vec<Vec<RankedComplaint>>> {
    let mut out: Vec<Vec<RankedComplaint>> = vec![Vec::new(); n];
    let sql = if range.is_some() {
        "SELECT bbl, bldg_id, hpd_building_id, problem_id, status, received_date,
                apartment, major_category, minor_category, problem_code
         FROM hpd_complaints
         WHERE problem_id BETWEEN ?1 AND ?2"
    } else {
        "SELECT bbl, bldg_id, hpd_building_id, problem_id, status, received_date,
                apartment, major_category, minor_category, problem_code
         FROM hpd_complaints"
    };
    let mut stmt = conn.prepare(sql)?;
    let mut rows = match range {
        Some((lo, hi)) => stmt.query(params![lo, hi])?,
        None => stmt.query([])?,
    };
    while let Some(row) = rows.next()? {
        let Some(bbl) = col_str(row, 0) else {
            continue;
        };
        let bldg_id = col_str(row, 1);
        let hpd_id: Option<i64> = row.get(2)?;
        let Some(idx) = lookup.resolve(bbl, bldg_id, hpd_id) else {
            continue;
        };

        let id: i64 = row.get(3)?;
        let status_ref = col_str(row, 4).unwrap_or("");
        let raw_date = col_str(row, 5).unwrap_or("");
        let date_key = pack_date_u32(raw_date);
        let open_rank = if is_status_open(status_ref) { 0u8 } else { 1u8 };

        let list = &mut out[idx];
        if list.len() == MAX_COMPLAINTS_PER_BLDG {
            let worst = &list[MAX_COMPLAINTS_PER_BLDG - 1];
            if !complaint_better(open_rank, date_key, id, worst) {
                continue;
            }
        }

        let date = short_date(raw_date).unwrap_or_else(|| raw_date.to_string());
        let apt = col_str(row, 6)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let major_clean = col_str(row, 7).unwrap_or("").trim();
        let minor_clean = col_str(row, 8).map(str::trim).filter(|s| !s.is_empty());
        let code = col_str(row, 9)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let category = match minor_clean {
            Some(m) if !m.eq_ignore_ascii_case(major_clean) => format!("{major_clean} / {m}"),
            _ => major_clean.to_string(),
        };

        let candidate = RankedComplaint {
            open_rank,
            date_key,
            id,
            summary: ComplaintSummary {
                id,
                status: status_ref.trim().to_string(),
                date,
                apt,
                category,
                code,
            },
        };
        insert_top_k(list, candidate, MAX_COMPLAINTS_PER_BLDG, cmp_complaint);
    }
    Ok(out)
}

fn scan_bedbugs_top_k(
    conn: &Connection,
    n: usize,
    lookup: &BldgLookup,
) -> Result<Vec<Vec<BedbugSummary>>> {
    let mut out: Vec<Vec<BedbugSummary>> = vec![Vec::new(); n];
    let mut stmt = conn.prepare(
        "SELECT bbl, bldg_id, hpd_building_id, period_start, period_end,
                infested_units, eradicated_units, reinfested_units
         FROM hpd_bedbugs",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let Some(bbl) = col_str(row, 0) else {
            continue;
        };
        let bldg_id = col_str(row, 1);
        let hpd_id: Option<i64> = row.get(2)?;
        let Some(idx) = lookup.resolve(bbl, bldg_id, hpd_id) else {
            continue;
        };

        let raw_start = col_str(row, 3).unwrap_or("");
        let period_start = short_date(raw_start).unwrap_or_else(|| raw_start.to_string());
        let period_end = col_str(row, 4).and_then(short_date);
        let infested: u32 = row.get::<_, i64>(5)?.max(0) as u32;
        let eradicated: u32 = row.get::<_, i64>(6)?.max(0) as u32;
        let reinfested: u32 = row.get::<_, i64>(7)?.max(0) as u32;

        let summary = BedbugSummary {
            period_start,
            period_end,
            infested,
            eradicated,
            reinfested,
        };
        let list = &mut out[idx];
        insert_top_k(list, summary, MAX_BEDBUGS_PER_BLDG, |a, b| {
            b.period_start
                .cmp(&a.period_start)
                .then_with(|| b.infested.cmp(&a.infested))
        });
    }
    Ok(out)
}

fn cmp_viol(a: &RankedViolation, b: &RankedViolation) -> std::cmp::Ordering {
    a.tier
        .cmp(&b.tier)
        .then_with(|| b.date_key.cmp(&a.date_key))
        .then_with(|| b.id.cmp(&a.id))
}

fn cmp_complaint(a: &RankedComplaint, b: &RankedComplaint) -> std::cmp::Ordering {
    a.open_rank
        .cmp(&b.open_rank)
        .then_with(|| b.date_key.cmp(&a.date_key))
        .then_with(|| b.id.cmp(&a.id))
}

fn write_json_compact<T: serde::Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec(value)
        .with_context(|| format!("failed to serialize JSON for {}", path.display()))?;
    fs::write(path, bytes).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(())
}

fn build_rankings_file(
    generated_at: &str,
    bldgs: &[ScoredBuilding],
    lots_by_bbl: &HashMap<u64, LotRow>,
    rent_ranges: &[(u32, u32, u8, u8)],
    raw_listing_counts: &[usize],
) -> RankingsFile {
    let make_entry = |idx: usize| -> RankingEntry {
        let b = &bldgs[idx];
        let boro = Borough::from_id(b.borough).unwrap_or(Borough::Manhattan);
        let lot_opt = parse_bbl_u64(&b.bbl).and_then(|num| lots_by_bbl.get(&num));
        let (rent_min, rent_max, rent_src, _) = rent_ranges[idx];
        RankingEntry {
            bbl: b.bbl.clone(),
            id: b.bldg_id.clone(),
            addr: b.primary_address.clone(),
            boro: boro.code().to_string(),
            nbhd: lot_opt
                .and_then(|l| l.neighborhood.clone())
                .unwrap_or_default(),
            zip: b.zipcode.clone(),
            units: b.registered_units,
            score: b.score,
            grade: b.grade.clone(),
            open_c: b.open_c,
            heat: b.heat_recent,
            pests: b.pests_recent,
            bedbugs: b.bedbug_infested,
            rent_min,
            rent_max,
            rent_source: rent_src,
            open_count: raw_listing_counts[idx],
            subway_mask: lot_opt.map(|l| l.subway_mask).unwrap_or(0),
        }
    };

    let build_for_indices = |pool: &[usize]| -> BoroughRankings {
        let mut gems: Vec<usize> = pool
            .iter()
            .copied()
            .filter(|&i| bldgs[i].registered_units >= 20)
            .collect();
        gems.sort_by(|&ia, &ib| {
            let a = &bldgs[ia];
            let b = &bldgs[ib];
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.open_c.cmp(&b.open_c))
                .then_with(|| b.registered_units.cmp(&a.registered_units))
                .then_with(|| a.bldg_id.cmp(&b.bldg_id))
        });
        gems.truncate(RANKINGS_LIMIT);

        let mut avail: Vec<usize> = pool
            .iter()
            .copied()
            .filter(|&i| (bldgs[i].flags & flags::HAS_OPEN_LISTING) != 0)
            .collect();
        avail.sort_by(|&ia, &ib| {
            let a = &bldgs[ia];
            let b = &bldgs[ib];
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.open_c.cmp(&b.open_c))
                .then_with(|| raw_listing_counts[ib].cmp(&raw_listing_counts[ia]))
                .then_with(|| b.registered_units.cmp(&a.registered_units))
                .then_with(|| a.bldg_id.cmp(&b.bldg_id))
        });
        avail.truncate(RANKINGS_LIMIT);

        let mut worst: Vec<usize> = pool
            .iter()
            .copied()
            .filter(|&i| bldgs[i].open_c > 0)
            .collect();
        worst.sort_by(|&ia, &ib| {
            let a = &bldgs[ia];
            let b = &bldgs[ib];
            a.score
                .total_cmp(&b.score)
                .then_with(|| b.open_c.cmp(&a.open_c))
                .then_with(|| b.registered_units.cmp(&a.registered_units))
                .then_with(|| a.bldg_id.cmp(&b.bldg_id))
        });
        worst.truncate(RANKINGS_LIMIT);

        BoroughRankings {
            best_gems: gems.into_iter().map(&make_entry).collect(),
            best_available: avail.into_iter().map(&make_entry).collect(),
            worst_offenders: worst.into_iter().map(&make_entry).collect(),
        }
    };

    let all_indices: Vec<usize> = (0..bldgs.len()).collect();
    let mut boroughs = BTreeMap::new();
    boroughs.insert("all".to_string(), build_for_indices(&all_indices));
    for boro in Borough::ALL {
        let pool: Vec<usize> = (0..bldgs.len())
            .filter(|&i| bldgs[i].borough == boro.id())
            .collect();
        boroughs.insert(boro.code().to_string(), build_for_indices(&pool));
    }

    RankingsFile {
        generated_at: generated_at.to_string(),
        boroughs,
    }
}

fn build_drops_rss_xml(
    bldgs: &[ScoredBuilding],
    lots_by_bbl: &HashMap<u64, LotRow>,
    active_by_bldg: &HashMap<String, Vec<OpenListing>>,
) -> String {
    let mut candidates: Vec<(&ScoredBuilding, Option<&LotRow>, &OpenListing)> = Vec::new();
    for b in bldgs {
        if b.grade != "A" && b.grade != "B" {
            continue;
        }
        let Some(listings) = active_by_bldg.get(&b.bldg_id) else {
            continue;
        };
        let lot_opt = parse_bbl_u64(&b.bbl).and_then(|num| lots_by_bbl.get(&num));
        for l in listings {
            if l.is_active {
                candidates.push((b, lot_opt, l));
            }
        }
    }

    candidates.sort_by(|(ba, _, la), (bb, _, lb)| {
        lb.last_seen_at
            .cmp(&la.last_seen_at)
            .then_with(|| bb.score.total_cmp(&ba.score))
            .then_with(|| {
                la.monthly_rent
                    .unwrap_or(u32::MAX)
                    .cmp(&lb.monthly_rent.unwrap_or(u32::MAX))
            })
            .then_with(|| la.listing_id.cmp(&lb.listing_id))
    });
    candidates.truncate(RSS_DROPS_LIMIT);

    let now_rfc2822 = Utc::now().to_rfc2822();
    let mut xml = String::with_capacity(64 * 1024);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<rss version=\"2.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\">\n");
    xml.push_str("  <channel>\n");
    xml.push_str(
        "    <title>RentStable.NYC — Daily Grade A &amp; B Rent-Stabilized Drops</title>\n",
    );
    xml.push_str("    <link>https://rentstable.nyc/</link>\n");
    xml.push_str("    <atom:link href=\"https://rentstable.nyc/drops.xml\" rel=\"self\" type=\"application/rss+xml\"/>\n");
    xml.push_str("    <description>Newest active open apartment listings in Grade A and B NYC rent-stabilized buildings, scored from official DHCR and HPD records.</description>\n");
    xml.push_str("    <language>en-us</language>\n");
    let _ = writeln!(xml, "    <lastBuildDate>{now_rfc2822}</lastBuildDate>");

    for (b, lot_opt, l) in candidates {
        let boro_name = Borough::from_id(b.borough)
            .map(Borough::name)
            .unwrap_or("NYC");
        let nbhd = lot_opt
            .and_then(|lot| lot.neighborhood.as_deref())
            .filter(|s| !s.is_empty())
            .unwrap_or(boro_name);

        let rent_suffix = match l.monthly_rent.filter(|&r| r > 0) {
            Some(r) => format!(" · ${}/mo", fmt_commas(r)),
            None => String::new(),
        };
        let title = format!(
            "{} ({}) — Grade {} ({:.1}/100){}",
            b.primary_address, nbhd, b.grade, b.score, rent_suffix
        );

        let bd = ScoreBreakdown::from_penalties(
            b.penalty_heat,
            b.penalty_pests,
            b.penalty_hazards,
            b.penalty_persistence,
        );
        let mut desc_parts: Vec<String> = Vec::with_capacity(5);
        desc_parts.push(format!(
            "Health: Heat {:.1}/10 · Pests {:.1}/10 · Safety {:.1}/10 · Fix {:.1}/10",
            bd.heat_score, bd.pest_score, bd.hazard_score, bd.responsiveness_score
        ));
        let mut unit_bits: Vec<String> = Vec::new();
        if let Some(u) = l.unit.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            unit_bits.push(format!("Unit {u}"));
        }
        if let Some(beds) = l.bedrooms.filter(|v| v.is_finite() && *v >= 0.0) {
            if beds <= 0.5 {
                unit_bits.push("Studio".to_string());
            } else if (beds - beds.round()).abs() < 0.05 {
                unit_bits.push(format!("{}BR", beds.round() as u32));
            } else {
                unit_bits.push(format!("{beds:.1}BR"));
            }
        }
        if let Some(r) = l.monthly_rent.filter(|&v| v > 0) {
            unit_bits.push(format!("${}/mo", fmt_commas(r)));
        }
        if !unit_bits.is_empty() {
            desc_parts.push(unit_bits.join(" · "));
        }
        if let Some(lot) = lot_opt
            && lot.subway_mask != 0
            && let (Some(st), Some(dist)) = (lot.subway_station.as_deref(), lot.subway_dist_mi)
        {
            let lines = subway::mask_to_lines(lot.subway_mask).join("/");
            let walk_min = (dist * 20.0).round().max(1.0) as u16;
            desc_parts.push(format!(
                "Closest subway: {st} ({lines}, {dist:.2} mi · {walk_min}m walk)"
            ));
        }
        desc_parts.push(format!("Source: {} · Direct listing: {}", l.source, l.url));
        let description = desc_parts.join(" | ");

        let pub_date = DateTime::parse_from_rfc3339(&l.last_seen_at)
            .map(|dt| dt.to_rfc2822())
            .unwrap_or_else(|_| now_rfc2822.clone());
        let guid = format!("{}:{}", l.source, l.listing_id);

        xml.push_str("    <item>\n");
        let _ = writeln!(xml, "      <title>{}</title>", xml_escape(&title));
        let _ = writeln!(xml, "      <link>https://rentstable.nyc/b/{}</link>", b.bbl);
        let _ = writeln!(
            xml,
            "      <guid isPermaLink=\"false\">{}</guid>",
            xml_escape(&guid)
        );
        let _ = writeln!(xml, "      <pubDate>{pub_date}</pubDate>");
        let _ = writeln!(
            xml,
            "      <description>{}</description>",
            xml_escape(&description)
        );
        xml.push_str("    </item>\n");
    }

    xml.push_str("  </channel>\n");
    xml.push_str("</rss>\n");
    xml
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && c != '\n' && c != '\r' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

fn fmt_commas(n: u32) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(char::from(b));
    }
    out
}

fn to_leaderboard_entry(b: &ScoredBuilding, boro: Borough) -> LeaderboardEntry {
    LeaderboardEntry {
        id: b.bldg_id.clone(),
        bbl: b.bbl.clone(),
        addr: b.primary_address.clone(),
        zip: b.zipcode.clone(),
        boro: boro.code().to_string(),
        units: b.registered_units,
        score: b.score,
        grade: b.grade.clone(),
        open_c: b.open_c,
        flags: b.flags,
    }
}

fn score_summary(scores: &mut [f32]) -> (f32, f32) {
    if scores.is_empty() {
        return (0.0, 0.0);
    }
    scores.sort_by(|a, b| a.total_cmp(b));
    let mid = scores.len() / 2;
    let median = if scores.len().is_multiple_of(2) {
        (f64::from(scores[mid - 1]) + f64::from(scores[mid])) / 2.0
    } else {
        f64::from(scores[mid])
    };
    let sum: f64 = scores.iter().map(|&v| f64::from(v)).sum();
    let mean = sum / (scores.len() as f64);
    (round1_f32(median), round1_f32(mean))
}

fn round1_f32(v: f64) -> f32 {
    let r = (v * 10.0).round() / 10.0;
    if r == 0.0 { 0.0 } else { r as f32 }
}

fn round5(v: f64) -> f64 {
    (v * 100_000.0).round() / 100_000.0
}

/// Computes the building rent range with 3-tier transparent provenance:
/// 1. Live active listings (`rent_source::LIVE_LISTING`)
/// 2. Last-seen historical listings (`rent_source::LAST_SEEN_LISTING`)
/// 3. Official NYC ZIP rent benchmark (`rent_source::ZIP_BENCHMARK`)
fn compute_rent_estimate(
    active: Option<&[OpenListing]>,
    inactive: Option<&[OpenListing]>,
    bldg_zip: &str,
    lot_zip: Option<&str>,
    zip_benchmarks: &HashMap<String, ZipRentBenchmark>,
) -> (u32, u32, u8, Option<RentEstimate>) {
    // Priority 1: Active open listings with valid monthly rent
    if let Some(list) = active {
        let mut r_min = u32::MAX;
        let mut r_max = 0u32;
        let mut priced = 0usize;
        for item in list {
            if let Some(r) = item.monthly_rent.filter(|&v| v > 0) {
                r_min = r_min.min(r);
                r_max = r_max.max(r);
                priced += 1;
            }
        }
        if priced > 0 {
            let label = if priced == 1 {
                "1 active listing".to_string()
            } else {
                format!("{priced} active listings")
            };
            return (
                r_min,
                r_max,
                rent_source::LIVE_LISTING,
                Some(RentEstimate {
                    min: r_min,
                    max: r_max,
                    source: rent_source::code_str(rent_source::LIVE_LISTING).to_string(),
                    label,
                }),
            );
        }
    }

    // Priority 2: Most recent historical ("last seen") listings with valid monthly rent
    if let Some(list) = inactive {
        let mut r_min = u32::MAX;
        let mut r_max = 0u32;
        let mut priced = 0usize;
        let mut latest_month: Option<&str> = None;
        for item in list {
            if let Some(r) = item.monthly_rent.filter(|&v| v > 0) {
                r_min = r_min.min(r);
                r_max = r_max.max(r);
                priced += 1;
                if latest_month.is_none() && item.last_seen_at.len() >= 7 {
                    latest_month = Some(&item.last_seen_at[..7]);
                }
            }
        }
        if priced > 0 {
            let label = match latest_month {
                Some(ym) => format!("Last seen listing ({ym})"),
                None => "Last seen listing".to_string(),
            };
            return (
                r_min,
                r_max,
                rent_source::LAST_SEEN_LISTING,
                Some(RentEstimate {
                    min: r_min,
                    max: r_max,
                    source: rent_source::code_str(rent_source::LAST_SEEN_LISTING).to_string(),
                    label,
                }),
            );
        }
    }

    // Priority 3: Official ZIP-level rent benchmark (prefer 1BR–2BR range)
    let bench = zip_benchmarks
        .get(bldg_zip.trim())
        .or_else(|| lot_zip.and_then(|z| zip_benchmarks.get(z.trim())));
    if let Some(b) = bench {
        let low = b
            .rent_1br
            .or(b.rent_studio)
            .or(b.rent_2br)
            .or(b.rent_3br)
            .filter(|&v| v > 0);
        let high = b
            .rent_2br
            .or(b.rent_1br)
            .or(b.rent_3br)
            .or(b.rent_studio)
            .filter(|&v| v > 0);
        if let (Some(a), Some(c)) = (low, high) {
            let r_min = a.min(c);
            let r_max = a.max(c);
            let label = format!("ZIP {} {} (1BR–2BR)", b.zip, b.source);
            return (
                r_min,
                r_max,
                rent_source::ZIP_BENCHMARK,
                Some(RentEstimate {
                    min: r_min,
                    max: r_max,
                    source: rent_source::code_str(rent_source::ZIP_BENCHMARK).to_string(),
                    label,
                }),
            );
        }
    }

    (0, 0, rent_source::NONE, None)
}

fn violation_tier(status: &str, class: &str) -> u8 {
    let is_open = is_status_open(status);
    let c = class
        .trim()
        .bytes()
        .next()
        .map(|b| b.to_ascii_uppercase())
        .unwrap_or(b'I');
    match (is_open, c) {
        (true, b'C') => 0,
        (true, b'B') => 1,
        (true, _) => 2,
        (false, b'C') => 3,
        (false, _) => 4,
    }
}

#[inline]
fn pack_date_u32(raw: &str) -> u32 {
    let b = raw.trim().as_bytes();
    if b.len() >= 10 && b[4] == b'-' && b[7] == b'-' {
        let mut v = 0u32;
        for &i in &[0, 1, 2, 3, 5, 6, 8, 9] {
            let c = b[i];
            if !c.is_ascii_digit() {
                return 0;
            }
            v = v * 10 + u32::from(c - b'0');
        }
        return v;
    }
    0
}

#[inline]
fn viol_better(tier: u8, date_key: u32, id: i64, worst: &RankedViolation) -> bool {
    tier.cmp(&worst.tier)
        .then_with(|| worst.date_key.cmp(&date_key))
        .then_with(|| worst.id.cmp(&id))
        .is_lt()
}

#[inline]
fn complaint_better(open_rank: u8, date_key: u32, id: i64, worst: &RankedComplaint) -> bool {
    open_rank
        .cmp(&worst.open_rank)
        .then_with(|| worst.date_key.cmp(&date_key))
        .then_with(|| worst.id.cmp(&id))
        .is_lt()
}

#[inline]
fn apt_better(
    class_c: u32,
    open_v: u32,
    activity: u32,
    unit: &str,
    worst: &RankedApartment,
) -> bool {
    worst
        .class_c
        .cmp(&class_c)
        .then_with(|| worst.open_v.cmp(&open_v))
        .then_with(|| worst.activity.cmp(&activity))
        .then_with(|| unit.cmp(worst.unit.as_str()))
        .is_lt()
}

fn insert_top_k<T, F>(list: &mut Vec<T>, item: T, limit: usize, cmp: F)
where
    F: Fn(&T, &T) -> std::cmp::Ordering,
{
    let pos = list
        .binary_search_by(|existing| cmp(existing, &item))
        .unwrap_or_else(|e| e);
    if pos < limit {
        list.insert(pos, item);
        if list.len() > limit {
            list.truncate(limit);
        }
    }
}

fn short_date(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if t.len() >= 10 && t.as_bytes()[4] == b'-' && t.as_bytes()[7] == b'-' {
        return Some(t[..10].to_string());
    }
    Some(t.to_string())
}

fn collapse_spaces(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

fn truncate_clean(raw: &str, max_chars: usize) -> String {
    let cleaned = collapse_spaces(raw);
    let mut chars = cleaned.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}…", prefix.trim_end())
    } else {
        prefix
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{BblLot, Building, HpdComplaint, HpdViolation, UnitRecord};
    use crate::scoring::score_db;
    use chrono::NaiveDate;

    #[test]
    fn test_export_contract_and_bucket_routing() {
        let mut conn = db::open_in_memory().unwrap();
        let lot = BblLot {
            bbl: "1015380021".into(),
            borough: 1,
            block: 1538,
            lot: 21,
            zipcode: "10128".into(),
            city: "MANHATTAN".into(),
            dhcr_building_count: 1,
            pluto_units_res: Some(48),
            pluto_units_total: Some(48),
            year_built: Some(1928),
            owner_name: Some("235 E 92 LLC".into()),
            lat: Some(40.7821),
            lon: Some(-73.9514),
            neighborhood: Some("Upper East Side".into()),
            updated_at: "2026-12-02T00:00:00Z".into(),
        };
        let bldg = Building {
            bldg_id: "1015380021-01".into(),
            bbl: "1015380021".into(),
            borough: 1,
            hpd_building_id: Some(1065),
            bin: Some("1089874".into()),
            house_num1: "235".into(),
            street1: "EAST 92 ST".into(),
            primary_address: "235 EAST 92 ST".into(),
            secondary_address: None,
            zipcode: "10128".into(),
            status1: "MULTIPLE DWELLING A".into(),
            status2: None,
            status3: None,
            status_flags: 0,
            residential_units: Some(48),
            stories: Some(6),
            year_built: Some(1928),
            owner_name: Some("235 E 92 LLC".into()),
        };
        db::upsert_dhcr_borough(&mut conn, &[lot], &[bldg]).unwrap();
        db::upsert_units_batch(
            &mut conn,
            &[UnitRecord {
                bbl: "1015380021".into(),
                bldg_id: "1015380021-01".into(),
                unit_number: "4A".into(),
                story: Some("4".into()),
                violation_count: 1,
                open_violation_count: 1,
                class_c_count: 0,
                complaint_count: 1,
                heat_complaint_count: 0,
                pest_complaint_count: 1,
                mold_leak_count: 0,
                last_event_date: Some("2026-11-28".into()),
                issue_flags: flags::PESTS,
            }],
        )
        .unwrap();
        db::upsert_violations_batch(
            &mut conn,
            &[HpdViolation {
                violation_id: 19501940,
                bbl: "1015380021".into(),
                bldg_id: Some("1015380021-01".into()),
                hpd_building_id: Some(1065),
                apartment: Some("4A".into()),
                story: Some("4".into()),
                class: "B".into(),
                inspection_date: Some("2026-11-12T00:00:00.000".into()),
                approved_date: None,
                nov_issued_date: None,
                original_correct_by_date: None,
                status: "Open".into(),
                current_status: None,
                current_status_date: None,
                rent_impairing: false,
                nov_description: "REPAIR THE LEAKY FAUCETS AT SINK".into(),
            }],
        )
        .unwrap();
        db::upsert_complaints_batch(
            &mut conn,
            &[HpdComplaint {
                problem_id: 29580699,
                complaint_id: 1001,
                bbl: "1015380021".into(),
                bldg_id: Some("1015380021-01".into()),
                hpd_building_id: Some(1065),
                apartment: Some("4A".into()),
                unit_type: Some("APARTMENT".into()),
                urgency_type: Some("NON EMERGENCY".into()),
                major_category: "UNSANITARY CONDITION".into(),
                minor_category: Some("PESTS".into()),
                problem_code: Some("ROACHES".into()),
                received_date: "2026-11-28T00:00:00.000".into(),
                status: "OPEN".into(),
                status_date: None,
                status_description: None,
            }],
        )
        .unwrap();
        db::upsert_open_listings_for_source(
            &mut conn,
            "housing_connect",
            &[crate::models::OpenListing {
                listing_id: "hc-3600".into(),
                source: "housing_connect".into(),
                listing_type: "lottery".into(),
                bbl: "1015380021".into(),
                bldg_id: "1015380021-01".into(),
                address: "235 EAST 92 ST".into(),
                unit: Some("4A".into()),
                bedrooms: Some(1.0),
                monthly_rent: Some(2450),
                summary: Some("1 BR · 130% AMI".into()),
                url: "https://housingconnect.nyc.gov/PublicWeb/details/3600".into(),
                deadline: Some("2026-12-31".into()),
                first_seen_at: "2026-12-02T00:00:00Z".into(),
                last_seen_at: "2026-12-02T00:00:00Z".into(),
                is_active: true,
            }],
        )
        .unwrap();

        db::update_lot_geo_batch(
            &mut conn,
            &[(
                "1015380021".to_string(),
                Some(40.7822),
                Some(-73.9511),
                Some("Upper East Side".to_string()),
            )],
        )
        .unwrap();
        let q_6_mask = subway::routes_str_to_mask("Q 6");
        db::update_lot_subway_batch(
            &mut conn,
            &[(
                "1015380021".to_string(),
                q_6_mask,
                "96 St".to_string(),
                0.184,
            )],
        )
        .unwrap();
        db::upsert_zip_rent_benchmarks(
            &mut conn,
            &[ZipRentBenchmark {
                zip: "10128".into(),
                rent_studio: Some(2650),
                rent_1br: Some(2950),
                rent_2br: Some(3450),
                rent_3br: Some(4300),
                source: "HUD FY2026 SAFMR".into(),
                updated_at: "2026-12-02T00:00:00Z".into(),
            }],
        )
        .unwrap();

        score_db(&mut conn, NaiveDate::from_ymd_opt(2026, 12, 2).unwrap()).unwrap();

        let tmp = std::env::temp_dir().join(format!("nyc-rs-export-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let report = export_db(&conn, &tmp).unwrap();
        assert_eq!(report.buildings, 1);
        assert_eq!(report.detail_buckets_written, 256);

        let meta: MetaFile =
            serde_json::from_slice(&fs::read(tmp.join("meta.json")).unwrap()).unwrap();
        assert_eq!(meta.totals.buildings, 1);
        assert_eq!(meta.totals.open_listings_count, 1);
        assert_eq!(meta.totals.buildings_with_listings, 1);
        assert_eq!(meta.boroughs["mn"].buildings, 1);
        assert_eq!(meta.boroughs["mn"].open_listings_count, 1);
        assert_eq!(meta.boroughs["mn"].buildings_with_listings, 1);

        let mn: BoroughShard =
            serde_json::from_slice(&fs::read(tmp.join("mn.json")).unwrap()).unwrap();
        assert_eq!(mn.rows.len(), 1);
        assert_eq!(mn.neighborhoods, vec!["", "Upper East Side"]);
        assert_eq!(mn.rows[0].0, "1015380021-01");
        assert_eq!(mn.rows[0].5, 48);
        assert_ne!(mn.rows[0].8 & flags::HAS_OPEN_LISTING, 0);
        // Active listing takes priority over ZIP benchmark
        assert_eq!(mn.rows[0].14, 2450);
        assert_eq!(mn.rows[0].15, 2450);
        assert_eq!(mn.rows[0].16, rent_source::LIVE_LISTING);
        assert_eq!(mn.rows[0].17, 1);
        assert_eq!(mn.rows[0].18, 407822);
        assert_eq!(mn.rows[0].19, -739511);
        assert_eq!(mn.rows[0].20, beds_mask::BR1);
        assert_eq!(mn.rows[0].21, q_6_mask);

        let bucket_hex = detail_bucket_hex("1015380021");
        assert_eq!(bucket_hex, "51");
        let detail_map: DetailShardMap = serde_json::from_slice(
            &fs::read(tmp.join("details").join(format!("{bucket_hex}.json"))).unwrap(),
        )
        .unwrap();
        let lot_detail = &detail_map["1015380021"];
        assert_eq!(lot_detail.neighborhood.as_deref(), Some("Upper East Side"));
        assert_eq!(lot_detail.lat, Some(40.7822));
        assert_eq!(lot_detail.lon, Some(-73.9511));
        let sub = lot_detail.closest_subway.as_ref().unwrap();
        assert_eq!(sub.station, "96 St");
        assert_eq!(sub.lines, vec!["6", "Q"]);
        assert_eq!(sub.dist_mi, 0.18);
        assert_eq!(sub.walk_min, 4);
        assert_eq!(lot_detail.buildings.len(), 1);
        let bd = &lot_detail.buildings[0];
        assert_eq!(
            bd.hpd_url,
            "https://hpdonline.nyc.gov/hpdonline/building/1065/overview"
        );
        assert!((0.0..=10.0).contains(&bd.breakdown.heat_score));
        assert!((0.0..=10.0).contains(&bd.breakdown.pest_score));
        assert!((0.0..=10.0).contains(&bd.breakdown.hazard_score));
        assert!((0.0..=10.0).contains(&bd.breakdown.responsiveness_score));
        let est = bd.rent_estimate.as_ref().unwrap();
        assert_eq!(est.min, 2450);
        assert_eq!(est.max, 2450);
        assert_eq!(est.source, "live");
        assert_eq!(bd.open_listings.len(), 1);
        assert_eq!(bd.open_listings[0].source, "housing_connect");
        assert_eq!(bd.open_listings[0].rent, Some(2450));
        assert_eq!(bd.apartments.len(), 1);
        assert_eq!(bd.recent_violations[0].date.as_deref(), Some("2026-11-12"));
        assert_eq!(bd.recent_complaints[0].date, "2026-11-28");

        // Verify v1.1 rankings.json & drops.xml exports
        let rankings_val: serde_json::Value =
            serde_json::from_slice(&fs::read(tmp.join("rankings.json")).unwrap()).unwrap();
        assert_eq!(
            rankings_val["boroughs"]["all"]["best_gems"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            rankings_val["boroughs"]["mn"]["best_available"][0]["bbl"],
            "1015380021"
        );
        let drops_str = fs::read_to_string(tmp.join("drops.xml")).unwrap();
        assert!(drops_str.contains("<rss version=\"2.0\""));
        assert!(drops_str.contains("<link>https://rentstable.nyc/b/1015380021</link>"));
        assert!(drops_str.contains("$2,450/mo"));
        assert!(drops_str.contains("housing_connect:hc-3600"));

        // Verify fallback priority 2 (last_seen) and priority 3 (zip_est)
        let (lmin, lmax, lsrc, lest) = compute_rent_estimate(
            None,
            Some(&[OpenListing {
                listing_id: "old-1".into(),
                source: "stuytown".into(),
                listing_type: "rental".into(),
                bbl: "1015380021".into(),
                bldg_id: "1015380021-01".into(),
                address: "235 EAST 92 ST".into(),
                unit: Some("2B".into()),
                bedrooms: Some(1.0),
                monthly_rent: Some(3100),
                summary: None,
                url: "https://example.com/1".into(),
                deadline: None,
                first_seen_at: "2026-10-01T00:00:00Z".into(),
                last_seen_at: "2026-11-15T00:00:00Z".into(),
                is_active: false,
            }]),
            "10128",
            None,
            &HashMap::new(),
        );
        assert_eq!(
            (lmin, lmax, lsrc),
            (3100, 3100, rent_source::LAST_SEEN_LISTING)
        );
        assert_eq!(lest.unwrap().label, "Last seen listing (2026-11)");

        let mut zmap = HashMap::new();
        zmap.insert(
            "10128".to_string(),
            ZipRentBenchmark {
                zip: "10128".into(),
                rent_studio: Some(2650),
                rent_1br: Some(2950),
                rent_2br: Some(3450),
                rent_3br: Some(4300),
                source: "HUD FY2026 SAFMR".into(),
                updated_at: "2026-12-02T00:00:00Z".into(),
            },
        );
        let (zmin, zmax, zsrc, zest) = compute_rent_estimate(None, None, "10128", None, &zmap);
        assert_eq!((zmin, zmax, zsrc), (2950, 3450, rent_source::ZIP_BENCHMARK));
        assert_eq!(zest.unwrap().source, "zip_est");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_round1_f32_json_serialization() {
        assert_eq!(serde_json::to_string(&round1_f32(88.14)).unwrap(), "88.1");
        assert_eq!(serde_json::to_string(&round1_f32(100.0)).unwrap(), "100.0");
        assert_eq!(serde_json::to_string(&round1_f32(0.0)).unwrap(), "0.0");
    }
}
