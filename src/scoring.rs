use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use chrono::{Datelike, NaiveDate, SecondsFormat, Utc};
use rayon::prelude::*;
use rusqlite::{Connection, OpenFlags, Row, params};

use crate::db;
use crate::models::{BuildingScore, flags, score_to_grade};

/// Conservative unit floor when neither HPD registration, bedbug filings, PLUTO,
/// nor observed apartment counts provide a known unit count.
pub const DEFAULT_UNKNOWN_UNIT_FLOOR: u32 = 6;

const DAYS_PER_MONTH: f64 = 30.4375;

#[derive(Debug, Clone)]
struct BldgBase {
    bldg_id: String,
    bbl: String,
    borough: u8,
    dhcr_status_flags: u16,
    registered_units: Option<u32>,
    lot_pluto_units_share: Option<u32>,
    lot_building_count: u32,
}

#[derive(Debug)]
pub(crate) struct BldgLookup {
    pub by_bldg_id: HashMap<String, usize>,
    pub by_hpd_id: HashMap<i64, usize>,
    pub by_bbl: HashMap<u64, Vec<usize>>,
}

impl BldgLookup {
    #[inline]
    pub fn resolve(
        &self,
        bbl_str: &str,
        bldg_id: Option<&str>,
        hpd_building_id: Option<i64>,
    ) -> Option<usize> {
        if let Some(id) = bldg_id
            && let Some(&idx) = self.by_bldg_id.get(id)
        {
            return Some(idx);
        }
        if let Some(hid) = hpd_building_id
            && let Some(&idx) = self.by_hpd_id.get(&hid)
        {
            return Some(idx);
        }
        let bbl_num = parse_bbl_u64(bbl_str)?;
        self.by_bbl
            .get(&bbl_num)
            .and_then(|list| list.first().copied())
    }
}

#[derive(Debug, Default)]
struct ViolAcc {
    observed_units: HashSet<u64>,
    open_a: u32,
    open_b: u32,
    open_c: u32,
    open_c_rent_impairing: u32,
    open_b_rent_impairing: u32,
    total_violations: u32,
    closed_c_weighted: f64,
    heat_class_c_weighted: f64,
    heat_other_v_weighted: f64,
    open_heat_c: u32,
    pest_mold_class_c_weighted: f64,
    pest_mold_other_v_weighted: f64,
    open_pest_v: u32,
    open_mold_lead_v: u32,
    prolonged_open_load: f64,
}

impl ViolAcc {
    fn merge_from(&mut self, other: &ViolAcc) {
        if other.total_violations == 0 {
            return;
        }
        self.observed_units.extend(&other.observed_units);
        self.open_a += other.open_a;
        self.open_b += other.open_b;
        self.open_c += other.open_c;
        self.open_c_rent_impairing += other.open_c_rent_impairing;
        self.open_b_rent_impairing += other.open_b_rent_impairing;
        self.total_violations += other.total_violations;
        self.closed_c_weighted += other.closed_c_weighted;
        self.heat_class_c_weighted += other.heat_class_c_weighted;
        self.heat_other_v_weighted += other.heat_other_v_weighted;
        self.open_heat_c += other.open_heat_c;
        self.pest_mold_class_c_weighted += other.pest_mold_class_c_weighted;
        self.pest_mold_other_v_weighted += other.pest_mold_other_v_weighted;
        self.open_pest_v += other.open_pest_v;
        self.open_mold_lead_v += other.open_mold_lead_v;
        self.prolonged_open_load += other.prolonged_open_load;
    }
}

#[derive(Debug, Default)]
struct CompAcc {
    observed_units: HashSet<u64>,
    total_complaints: u32,
    heat_complaints_recent: u32,
    pest_complaints_recent: u32,
    mold_complaints_recent: u32,
    heat_complaints_weighted: f64,
    pest_complaints_weighted: f64,
    mold_complaints_weighted: f64,
    recent_heat_months: HashSet<u32>,
    recent_category_counts: HashMap<u64, u32>,
}

impl CompAcc {
    fn merge_from(&mut self, other: &CompAcc) {
        if other.total_complaints == 0 {
            return;
        }
        self.observed_units.extend(&other.observed_units);
        self.total_complaints += other.total_complaints;
        self.heat_complaints_recent += other.heat_complaints_recent;
        self.pest_complaints_recent += other.pest_complaints_recent;
        self.mold_complaints_recent += other.mold_complaints_recent;
        self.heat_complaints_weighted += other.heat_complaints_weighted;
        self.pest_complaints_weighted += other.pest_complaints_weighted;
        self.mold_complaints_weighted += other.mold_complaints_weighted;
        self.recent_heat_months.extend(&other.recent_heat_months);
        for (&k, &v) in &other.recent_category_counts {
            *self.recent_category_counts.entry(k).or_insert(0) += v;
        }
    }
}

#[derive(Debug, Default)]
struct BedbugAcc {
    bedbug_dwelling_units: Option<u32>,
    bedbug_latest_period: u32,
    bedbug_infested_recent: u32,
    bedbug_weighted: f64,
}

/// Computes 0-100 Livability Scores, A-F grades, flags, and rankings for all buildings in `db_path`.
pub fn score_all(db_path: &Path) -> Result<()> {
    let mut conn = db::open_db(db_path)?;
    let as_of = Utc::now().date_naive();
    let count = score_db_impl(&mut conn, Some(db_path), as_of)?;
    eprintln!("[score] scored {count} buildings as of {as_of}");
    Ok(())
}

/// Scores all buildings in an open SQLite connection as of `as_of` and persists `building_scores`.
pub fn score_db(conn: &mut Connection, as_of: NaiveDate) -> Result<usize> {
    score_db_impl(conn, None, as_of)
}

pub(crate) fn open_readonly_wal(db_path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| {
        format!(
            "failed to open read-only SQLite DB at {}",
            db_path.display()
        )
    })?;
    conn.execute_batch(
        "PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -65536;
         PRAGMA mmap_size = 268435456;
         PRAGMA busy_timeout = 10000;",
    )?;
    Ok(conn)
}

/// Builds 8 non-overlapping, exhaustive `[lo, hi]` PK ranges covering `[min_id, max_id]`
/// with finer partitioning in the dense recent tail (top 40% of PKs).
pub(crate) fn compute_pk_ranges(
    conn: &Connection,
    table: &str,
    pk_col: &str,
) -> Result<Vec<(i64, i64)>> {
    let sql = format!("SELECT MIN({pk_col}), MAX({pk_col}) FROM {table}");
    let (min_opt, max_opt): (Option<i64>, Option<i64>) =
        conn.query_row(&sql, [], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let (Some(min_id), Some(max_id)) = (min_opt, max_opt) else {
        return Ok(Vec::new());
    };
    if max_id - min_id < 50_000 {
        return Ok(vec![(min_id, max_id)]);
    }

    // Fractions tailored to HPD PK distribution (sparse pre-2020 open tail + dense 2020-2026 rows)
    const FRACS: [f64; 9] = [0.0, 0.45, 0.65, 0.75, 0.82, 0.87, 0.92, 0.96, 1.0];
    let span = (max_id - min_id) as f64;
    let mut bounds: Vec<i64> = FRACS
        .iter()
        .map(|&f| min_id + (span * f).round() as i64)
        .collect();
    bounds[0] = min_id;
    *bounds.last_mut().unwrap() = max_id;

    let mut ranges = Vec::with_capacity(8);
    let mut prev_hi: Option<i64> = None;
    for w in bounds.windows(2) {
        let lo = match prev_hi {
            None => w[0],
            Some(p) => p.saturating_add(1),
        };
        let hi = w[1];
        if lo <= hi {
            ranges.push((lo, hi));
            prev_hi = Some(hi);
        }
    }
    Ok(ranges)
}

fn score_db_impl(conn: &mut Connection, db_path: Option<&Path>, as_of: NaiveDate) -> Result<usize> {
    let started = Instant::now();
    let scored_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);

    // 1. Load parent lot metadata
    let mut lot_info: HashMap<u64, (u32, Option<u32>)> = HashMap::with_capacity(55_000);
    {
        let mut stmt =
            conn.prepare("SELECT bbl, dhcr_building_count, pluto_units_res FROM bbl_lots")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let Some(bbl_num) = col_str(row, 0).and_then(parse_bbl_u64) else {
                continue;
            };
            let count: i64 = row.get(1)?;
            let pluto_res: Option<i64> = row.get(2)?;
            lot_info.insert(
                bbl_num,
                (
                    count.max(1) as u32,
                    pluto_res.filter(|&v| v > 0).map(|v| v as u32),
                ),
            );
        }
    }

    // 2. Load all buildings and construct O(1) lookup maps
    let mut bases: Vec<BldgBase> = Vec::with_capacity(55_000);
    let mut by_bldg_id: HashMap<String, usize> = HashMap::with_capacity(55_000);
    let mut by_hpd_id: HashMap<i64, usize> = HashMap::with_capacity(55_000);
    let mut by_bbl: HashMap<u64, Vec<usize>> = HashMap::with_capacity(55_000);

    {
        let mut stmt = conn.prepare(
            "SELECT bldg_id, bbl, borough, hpd_building_id, status_flags, residential_units
             FROM buildings
             ORDER BY bldg_id ASC",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let bldg_id: String = row.get(0)?;
            let bbl: String = row.get(1)?;
            let borough: u8 = row.get(2)?;
            let hpd_building_id: Option<i64> = row.get(3)?;
            let status_flags: u16 = row.get(4)?;
            let residential_units: Option<i64> = row.get(5)?;

            let bbl_num = parse_bbl_u64(&bbl).unwrap_or(0);
            let (lot_count, pluto_res) = lot_info.get(&bbl_num).copied().unwrap_or((1, None));
            let pluto_share = pluto_res.map(|u| u.div_ceil(lot_count.max(1)));

            let idx = bases.len();
            by_bldg_id.insert(bldg_id.clone(), idx);
            if let Some(hid) = hpd_building_id
                && hid > 0
            {
                by_hpd_id.entry(hid).or_insert(idx);
            }
            by_bbl.entry(bbl_num).or_default().push(idx);

            bases.push(BldgBase {
                bldg_id,
                bbl,
                borough,
                dhcr_status_flags: status_flags & flags::DHCR_MASK,
                registered_units: residential_units.filter(|&v| v > 0).map(|v| v as u32),
                lot_pluto_units_share: pluto_share,
                lot_building_count: lot_count,
            });
        }
    }

    for indices in by_bbl.values() {
        let actual = indices.len() as u32;
        for &idx in indices {
            if actual > bases[idx].lot_building_count {
                bases[idx].lot_building_count = actual;
            }
        }
    }

    if bases.is_empty() {
        return Ok(0);
    }

    let lookup = BldgLookup {
        by_bldg_id,
        by_hpd_id,
        by_bbl,
    };
    let n = bases.len();

    // 3-5. Scan violations (8-way PK sharded), complaints (8-way PK sharded), and bedbugs in parallel!
    let (viols, (comps, bedbugs)) = if let Some(path) = db_path {
        let v_ranges = compute_pk_ranges(conn, "hpd_violations", "violation_id")?;
        let c_ranges = compute_pk_ranges(conn, "hpd_complaints", "problem_id")?;

        let (r_viol, (r_comp, r_bb)) = rayon::join(
            || -> Result<Vec<ViolAcc>> {
                if v_ranges.is_empty() {
                    return Ok((0..n).map(|_| ViolAcc::default()).collect());
                }
                let chunks: Result<Vec<Vec<ViolAcc>>> = v_ranges
                    .par_iter()
                    .map(|&(lo, hi)| {
                        let c = open_readonly_wal(path)?;
                        scan_violations_range(&c, n, &lookup, as_of, Some((lo, hi)))
                    })
                    .collect();
                let chunks = chunks?;
                Ok((0..n)
                    .into_par_iter()
                    .map(|i| {
                        let mut merged = ViolAcc::default();
                        for ch in &chunks {
                            merged.merge_from(&ch[i]);
                        }
                        merged
                    })
                    .collect())
            },
            || {
                rayon::join(
                    || -> Result<Vec<CompAcc>> {
                        if c_ranges.is_empty() {
                            return Ok((0..n).map(|_| CompAcc::default()).collect());
                        }
                        let chunks: Result<Vec<Vec<CompAcc>>> = c_ranges
                            .par_iter()
                            .map(|&(lo, hi)| {
                                let c = open_readonly_wal(path)?;
                                scan_complaints_range(&c, n, &lookup, as_of, Some((lo, hi)))
                            })
                            .collect();
                        let chunks = chunks?;
                        Ok((0..n)
                            .into_par_iter()
                            .map(|i| {
                                let mut merged = CompAcc::default();
                                for ch in &chunks {
                                    merged.merge_from(&ch[i]);
                                }
                                merged
                            })
                            .collect())
                    },
                    || {
                        let c = open_readonly_wal(path)?;
                        scan_bedbugs(&c, n, &lookup, as_of)
                    },
                )
            },
        );
        (r_viol?, (r_comp?, r_bb?))
    } else {
        let v = scan_violations_range(conn, n, &lookup, as_of, None)?;
        let c = scan_complaints_range(conn, n, &lookup, as_of, None)?;
        let b = scan_bedbugs(conn, n, &lookup, as_of)?;
        (v, (c, b))
    };

    // 5b. Load buildings that currently have >= 1 active open listing (filter signal only, never a score penalty)
    let mut has_open_listing = vec![false; n];
    {
        let mut stmt =
            conn.prepare("SELECT DISTINCT bldg_id FROM open_listings WHERE is_active = 1")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if let Some(id) = col_str(row, 0)
                && let Some(&idx) = lookup.by_bldg_id.get(id)
            {
                has_open_listing[idx] = true;
            }
        }
    }

    // 6. Compute BuildingScore in parallel across all buildings
    let mut scores: Vec<BuildingScore> = (0..n)
        .into_par_iter()
        .map(|i| {
            compute_building_score(
                &bases[i],
                &viols[i],
                &comps[i],
                &bedbugs[i],
                has_open_listing[i],
                &scored_at,
            )
        })
        .collect();

    // 7. Assign deterministic city_rank and borough_rank
    assign_rankings(&mut scores);

    // 8. Persist into SQLite in a single atomic transaction
    replace_scores_atomic(conn, &scores)?;

    let elapsed_ms = started.elapsed().as_millis();
    eprintln!(
        "[score] computed {} scores in {} ms",
        scores.len(),
        elapsed_ms
    );
    Ok(scores.len())
}

fn scan_violations_range(
    conn: &Connection,
    n: usize,
    lookup: &BldgLookup,
    as_of: NaiveDate,
    range: Option<(i64, i64)>,
) -> Result<Vec<ViolAcc>> {
    let mut accs: Vec<ViolAcc> = (0..n).map(|_| ViolAcc::default()).collect();
    let sql = if range.is_some() {
        "SELECT bbl, bldg_id, hpd_building_id, apartment, class,
                inspection_date, nov_issued_date, status, rent_impairing, nov_description
         FROM hpd_violations
         WHERE violation_id BETWEEN ?1 AND ?2"
    } else {
        "SELECT bbl, bldg_id, hpd_building_id, apartment, class,
                inspection_date, nov_issued_date, status, rent_impairing, nov_description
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
        let hpd_building_id: Option<i64> = row.get(2)?;
        let Some(idx) = lookup.resolve(bbl, bldg_id, hpd_building_id) else {
            continue;
        };

        let acc = &mut accs[idx];
        acc.total_violations += 1;

        if let Some(apt_hash) = col_str(row, 3).and_then(apartment_token_hash) {
            acc.observed_units.insert(apt_hash);
        }

        let status = col_str(row, 7).unwrap_or("");
        let is_open = is_status_open(status);
        let event_date = col_str(row, 5)
            .and_then(parse_date)
            .or_else(|| col_str(row, 6).and_then(parse_date));
        let w = recency_weight(event_date, as_of, is_open);

        let class_byte = col_str(row, 4)
            .and_then(|s| s.trim().bytes().next())
            .map(|b| b.to_ascii_uppercase())
            .unwrap_or(b'I');
        let is_ri = row.get::<_, i32>(8)? != 0;

        if is_open {
            match class_byte {
                b'C' => {
                    acc.open_c += 1;
                    if is_ri {
                        acc.open_c_rent_impairing += 1;
                    }
                }
                b'B' => {
                    acc.open_b += 1;
                    if is_ri {
                        acc.open_b_rent_impairing += 1;
                    }
                }
                b'A' => {
                    acc.open_a += 1;
                }
                _ => {}
            }

            if let Some(d) = event_date {
                let age_days = (as_of - d).num_days().max(0) as f64;
                if age_days > 90.0 {
                    let excess_years = ((age_days - 90.0) / 365.25).min(4.0);
                    let class_w = match class_byte {
                        b'C' => 1.5,
                        b'B' => 0.7,
                        b'A' => 0.2,
                        _ => 0.1,
                    };
                    acc.prolonged_open_load += excess_years * class_w;
                }
            }
        } else if class_byte == b'C' {
            acc.closed_c_weighted += w;
        }

        let nov_desc = col_str(row, 9).unwrap_or("");
        let cats = classify_violation_desc(nov_desc);
        if !(cats.heat || cats.pest || cats.mold_lead) {
            continue;
        }
        let status_mult = if is_open { 1.0 } else { 0.25 };

        if cats.heat {
            if class_byte == b'C' {
                acc.heat_class_c_weighted += w * status_mult;
                if is_open {
                    acc.open_heat_c += 1;
                }
            } else {
                acc.heat_other_v_weighted += w * status_mult;
            }
        }
        if cats.pest || cats.mold_lead {
            if class_byte == b'C' {
                acc.pest_mold_class_c_weighted += w * status_mult;
            } else {
                acc.pest_mold_other_v_weighted += w * status_mult;
            }
            if is_open {
                if cats.pest {
                    acc.open_pest_v += 1;
                }
                if cats.mold_lead {
                    acc.open_mold_lead_v += 1;
                }
            }
        }
    }
    Ok(accs)
}

fn scan_complaints_range(
    conn: &Connection,
    n: usize,
    lookup: &BldgLookup,
    as_of: NaiveDate,
    range: Option<(i64, i64)>,
) -> Result<Vec<CompAcc>> {
    let mut accs: Vec<CompAcc> = (0..n).map(|_| CompAcc::default()).collect();
    let sql = if range.is_some() {
        "SELECT bbl, bldg_id, hpd_building_id, apartment, major_category,
                minor_category, problem_code, received_date, status
         FROM hpd_complaints
         WHERE problem_id BETWEEN ?1 AND ?2"
    } else {
        "SELECT bbl, bldg_id, hpd_building_id, apartment, major_category,
                minor_category, problem_code, received_date, status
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
        let hpd_building_id: Option<i64> = row.get(2)?;
        let Some(idx) = lookup.resolve(bbl, bldg_id, hpd_building_id) else {
            continue;
        };

        let acc = &mut accs[idx];
        acc.total_complaints += 1;

        if let Some(apt_hash) = col_str(row, 3).and_then(apartment_token_hash) {
            acc.observed_units.insert(apt_hash);
        }

        let major = col_str(row, 4).unwrap_or("");
        let minor = col_str(row, 5);
        let problem_code = col_str(row, 6);
        let received_date = col_str(row, 7).unwrap_or("");
        let status = col_str(row, 8).unwrap_or("");

        let event_date = parse_date(received_date);
        let is_open = is_status_open(status);
        let w = recency_weight(event_date, as_of, is_open);
        let is_recent_24m = is_within_months(event_date, as_of, 24.0) || is_open;

        let cats = classify_complaint(major, minor, problem_code);
        if cats.heat {
            let winter_mult = if event_date.is_some_and(is_nyc_heat_season) {
                1.2
            } else {
                1.0
            };
            acc.heat_complaints_weighted += w * winter_mult;
            if is_recent_24m {
                acc.heat_complaints_recent += 1;
                if let Some(d) = event_date {
                    acc.recent_heat_months
                        .insert((d.year() as u32) * 12 + d.month());
                }
            }
        }
        if cats.pest {
            acc.pest_complaints_weighted += w;
            if is_recent_24m {
                acc.pest_complaints_recent += 1;
            }
        }
        if cats.mold_lead {
            acc.mold_complaints_weighted += w;
            if is_recent_24m {
                acc.mold_complaints_recent += 1;
            }
        }

        if is_recent_24m {
            let cat_hash = hash_category_ci(major.trim(), minor.unwrap_or("").trim());
            *acc.recent_category_counts.entry(cat_hash).or_insert(0) += 1;
        }
    }
    Ok(accs)
}

fn scan_bedbugs(
    conn: &Connection,
    n: usize,
    lookup: &BldgLookup,
    as_of: NaiveDate,
) -> Result<Vec<BedbugAcc>> {
    let mut accs: Vec<BedbugAcc> = (0..n).map(|_| BedbugAcc::default()).collect();
    let mut stmt = conn.prepare(
        "SELECT bbl, bldg_id, hpd_building_id, dwelling_units,
                infested_units, reinfested_units, period_start, period_end
         FROM hpd_bedbugs",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let Some(bbl) = col_str(row, 0) else {
            continue;
        };
        let bldg_id = col_str(row, 1);
        let hpd_building_id: Option<i64> = row.get(2)?;
        let Some(idx) = lookup.resolve(bbl, bldg_id, hpd_building_id) else {
            continue;
        };

        let dwelling_units: Option<i64> = row.get(3)?;
        let infested: i64 = row.get(4)?;
        let reinfested: i64 = row.get(5)?;
        let period_start = col_str(row, 6).unwrap_or("");
        let period_end = col_str(row, 7);

        let acc = &mut accs[idx];

        let start_date = parse_date(period_start);
        let packed_start = start_date
            .map(|d| (d.year() as u32) * 10_000 + d.month() * 100 + d.day())
            .unwrap_or(0);
        if let Some(du) = dwelling_units.filter(|&v| v > 0)
            && packed_start >= acc.bedbug_latest_period
        {
            acc.bedbug_latest_period = packed_start;
            acc.bedbug_dwelling_units = Some(du as u32);
        }

        let infested_u = infested.max(0) as u32;
        let reinfested_u = reinfested.max(0) as u32;
        if infested_u == 0 && reinfested_u == 0 {
            continue;
        }

        let ref_date = period_end.and_then(parse_date).or(start_date);
        let w = recency_weight(ref_date, as_of, false);
        acc.bedbug_weighted += (f64::from(infested_u) + 1.5 * f64::from(reinfested_u)) * w;

        if is_within_months(ref_date, as_of, 30.0) {
            acc.bedbug_infested_recent = acc.bedbug_infested_recent.saturating_add(infested_u);
        }
    }
    Ok(accs)
}

fn replace_scores_atomic(conn: &mut Connection, rows: &[BuildingScore]) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM building_scores", [])?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO building_scores (
                bldg_id, bbl, borough, effective_units, score, grade,
                penalty_heat, penalty_pests, penalty_hazards, penalty_persistence,
                open_a, open_b, open_c, total_violations,
                heat_complaints_recent, pest_complaints_recent, mold_complaints_recent,
                total_complaints, bedbug_infested_units, flags,
                borough_rank, city_rank, scored_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9, ?10,
                ?11, ?12, ?13, ?14,
                ?15, ?16, ?17,
                ?18, ?19, ?20,
                ?21, ?22, ?23
             )",
        )?;
        for s in rows {
            stmt.execute(params![
                s.bldg_id,
                s.bbl,
                s.borough,
                s.effective_units,
                s.score,
                s.grade,
                s.penalty_heat,
                s.penalty_pests,
                s.penalty_hazards,
                s.penalty_persistence,
                s.open_a,
                s.open_b,
                s.open_c,
                s.total_violations,
                s.heat_complaints_recent,
                s.pest_complaints_recent,
                s.mold_complaints_recent,
                s.total_complaints,
                s.bedbug_infested_units,
                s.flags,
                s.borough_rank,
                s.city_rank,
                s.scored_at,
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn compute_building_score(
    base: &BldgBase,
    viol: &ViolAcc,
    comp: &CompAcc,
    bb: &BedbugAcc,
    has_open_listing: bool,
    scored_at: &str,
) -> BuildingScore {
    let observed_units = if viol.observed_units.is_empty() {
        comp.observed_units.len() as u32
    } else if comp.observed_units.is_empty() {
        viol.observed_units.len() as u32
    } else {
        let mut count = viol.observed_units.len();
        for h in &comp.observed_units {
            if !viol.observed_units.contains(h) {
                count += 1;
            }
        }
        count as u32
    };

    let effective_units = resolve_effective_units(
        base.registered_units,
        bb.bedbug_dwelling_units,
        base.lot_pluto_units_share,
        observed_units,
    );
    let units_f = f64::from(effective_units);

    // 1. Heat & Hot Water Penalty (0..=30)
    let distinct_heat_months = comp.recent_heat_months.len() as u32;
    let repeat_amp = if distinct_heat_months >= 2 {
        1.0 + 0.12 * f64::from((distinct_heat_months - 1).min(5))
    } else if comp.heat_complaints_recent >= 3 {
        1.15
    } else {
        1.0
    };
    let heat_load = (comp.heat_complaints_weighted
        + 3.0 * viol.heat_class_c_weighted
        + 1.0 * viol.heat_other_v_weighted)
        * repeat_amp;
    let penalty_heat = if heat_load > 0.0 {
        let rate = heat_load / units_f;
        let x = 0.85 * rate + 0.015 * (1.0 + heat_load).ln();
        round1((30.0 * (1.0 - (-x).exp())).clamp(0.0, 30.0))
    } else {
        0.0
    };

    // 2. Pests, Rats, Bedbugs & Mold Penalty (0..=30)
    let pest_load = comp.pest_complaints_weighted
        + 1.0 * comp.mold_complaints_weighted
        + 3.0 * viol.pest_mold_class_c_weighted
        + 1.2 * viol.pest_mold_other_v_weighted
        + 4.0 * bb.bedbug_weighted;
    let penalty_pests = if pest_load > 0.0 {
        let rate = pest_load / units_f;
        let x = 0.90 * rate + 0.015 * (1.0 + pest_load).ln();
        round1((30.0 * (1.0 - (-x).exp())).clamp(0.0, 30.0))
    } else {
        0.0
    };

    // 3. Open Hazard Load Penalty (0..=25)
    let hazard_load = 3.0 * f64::from(viol.open_c)
        + 0.8 * f64::from(viol.open_c_rent_impairing)
        + 0.8 * f64::from(viol.open_b)
        + 0.25 * f64::from(viol.open_b_rent_impairing)
        + 0.2 * f64::from(viol.open_a)
        + 0.2 * viol.closed_c_weighted;
    let penalty_hazards = if hazard_load > 0.0 {
        let rate = hazard_load / units_f;
        let x = 0.70 * rate + 0.015 * (1.0 + hazard_load).ln();
        round1((25.0 * (1.0 - (-x).exp())).clamp(0.0, 25.0))
    } else {
        0.0
    };

    // 4. Persistence & Resolution Drag Penalty (0..=15)
    let open_total = viol.open_a + viol.open_b + viol.open_c;
    let unresolved_pts = if viol.total_violations > 0 && open_total > 0 {
        let ratio = f64::from(open_total) / f64::from(viol.total_violations);
        let volume_damp = 1.0 - (-f64::from(open_total) / 4.0).exp();
        5.0 * ratio * volume_damp
    } else {
        0.0
    };

    let prolonged_pts = if viol.prolonged_open_load > 0.0 {
        let rate = viol.prolonged_open_load / units_f;
        6.0 * (1.0 - (-0.65 * rate).exp())
    } else {
        0.0
    };

    let repeat_excess: u32 = comp
        .recent_category_counts
        .values()
        .map(|&c| c.saturating_sub(1))
        .sum();
    let repeat_pts = if repeat_excess > 0 {
        let rate = f64::from(repeat_excess) / units_f;
        4.0 * (1.0 - (-0.85 * rate).exp())
    } else {
        0.0
    };

    let penalty_persistence =
        round1((unresolved_pts + prolonged_pts + repeat_pts).clamp(0.0, 15.0));

    let total_penalty = penalty_heat + penalty_pests + penalty_hazards + penalty_persistence;
    let score = round1((100.0 - total_penalty).clamp(0.0, 100.0));
    let grade = score_to_grade(score).to_string();

    let mut bldg_flags = base.dhcr_status_flags;
    if viol.open_c >= 1 {
        bldg_flags |= flags::OPEN_C;
    }
    if comp.heat_complaints_recent >= 1 || viol.open_heat_c >= 1 {
        bldg_flags |= flags::HEAT;
    }
    if comp.pest_complaints_recent >= 1 || viol.open_pest_v >= 1 {
        bldg_flags |= flags::PESTS;
    }
    if bb.bedbug_infested_recent >= 1 {
        bldg_flags |= flags::BEDBUGS;
    }
    if comp.mold_complaints_recent >= 1 || viol.open_mold_lead_v >= 1 {
        bldg_flags |= flags::MOLD_LEAD;
    }
    if base.lot_building_count > 1 {
        bldg_flags |= flags::MULTI_BLDG_LOT;
    }
    if has_open_listing {
        bldg_flags |= flags::HAS_OPEN_LISTING;
    }

    BuildingScore {
        bldg_id: base.bldg_id.clone(),
        bbl: base.bbl.clone(),
        borough: base.borough,
        effective_units,
        score,
        grade,
        penalty_heat,
        penalty_pests,
        penalty_hazards,
        penalty_persistence,
        open_a: viol.open_a,
        open_b: viol.open_b,
        open_c: viol.open_c,
        total_violations: viol.total_violations,
        heat_complaints_recent: comp.heat_complaints_recent,
        pest_complaints_recent: comp.pest_complaints_recent,
        mold_complaints_recent: comp.mold_complaints_recent,
        total_complaints: comp.total_complaints,
        bedbug_infested_units: bb.bedbug_infested_recent,
        flags: bldg_flags,
        borough_rank: 0,
        city_rank: 0,
        scored_at: scored_at.to_string(),
    }
}

fn assign_rankings(scores: &mut [BuildingScore]) {
    scores.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.open_c.cmp(&b.open_c))
            .then_with(|| b.effective_units.cmp(&a.effective_units))
            .then_with(|| a.bldg_id.cmp(&b.bldg_id))
    });

    let mut boro_counters = [0u32; 6];
    for (idx, s) in scores.iter_mut().enumerate() {
        s.city_rank = (idx + 1) as u32;
        let b = usize::from(s.borough);
        if b < boro_counters.len() {
            boro_counters[b] += 1;
            s.borough_rank = boro_counters[b];
        }
    }
}

/// Resolves the unit denominator for per-unit normalization.
pub fn resolve_effective_units(
    registered_units: Option<u32>,
    bedbug_dwelling_units: Option<u32>,
    pluto_share: Option<u32>,
    observed_units: u32,
) -> u32 {
    if let Some(u) = registered_units.filter(|&v| v > 0) {
        return u.max(observed_units);
    }
    if let Some(u) = bedbug_dwelling_units.filter(|&v| v > 0) {
        return u.max(observed_units);
    }
    if let Some(u) = pluto_share.filter(|&v| v > 0) {
        return u.max(observed_units);
    }
    observed_units.max(DEFAULT_UNKNOWN_UNIT_FLOOR)
}

/// Computes recency decay weight relative to `as_of`:
/// - Open violations/complaints: always `1.0`
/// - `<= 24 months`: `1.0`
/// - `24..=60 months`: `0.45`
/// - `> 60 months`: `0.15`
/// - Missing date: `0.45`
pub fn recency_weight(date: Option<NaiveDate>, as_of: NaiveDate, is_open: bool) -> f64 {
    if is_open {
        return 1.0;
    }
    let Some(d) = date else {
        return 0.45;
    };
    let age_days = (as_of - d).num_days().max(0) as f64;
    let months = age_days / DAYS_PER_MONTH;
    if months <= 24.0 {
        1.0
    } else if months <= 60.0 {
        0.45
    } else {
        0.15
    }
}

#[inline]
fn is_within_months(date: Option<NaiveDate>, as_of: NaiveDate, max_months: f64) -> bool {
    let Some(d) = date else {
        return false;
    };
    let age_days = (as_of - d).num_days().max(0) as f64;
    age_days <= max_months * DAYS_PER_MONTH
}

#[inline]
fn is_nyc_heat_season(d: NaiveDate) -> bool {
    let m = d.month();
    m >= 10 || m <= 5
}

#[inline]
pub(crate) fn is_status_open(status: &str) -> bool {
    let trimmed = status.trim();
    trimmed.len() >= 4 && trimmed[..4].eq_ignore_ascii_case("OPEN")
}

/// Zero-copy string slice borrow from a `rusqlite::Row`.
#[inline]
pub(crate) fn col_str<'a>(row: &'a Row<'_>, idx: usize) -> Option<&'a str> {
    row.get_ref(idx).ok()?.as_str().ok()
}

/// Zero-allocation parser for 10-digit NYC BBLs into `u64`.
#[inline]
pub(crate) fn parse_bbl_u64(s: &str) -> Option<u64> {
    let bytes = s.as_bytes();
    if bytes.len() != 10 {
        return None;
    }
    let mut val = 0u64;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val * 10 + u64::from(b - b'0');
    }
    Some(val)
}

/// Fast zero-allocation ISO-8601 (`YYYY-MM-DD...`) and `MM/DD/YYYY` date parser.
#[inline]
pub fn parse_date(raw: &str) -> Option<NaiveDate> {
    let s = raw.trim();
    let bytes = s.as_bytes();
    if bytes.len() >= 10 && bytes[4] == b'-' && bytes[7] == b'-' {
        let y = parse_u32_slice(&bytes[0..4])? as i32;
        let m = parse_u32_slice(&bytes[5..7])?;
        let d = parse_u32_slice(&bytes[8..10])?;
        return NaiveDate::from_ymd_opt(y, m, d);
    }
    if bytes.len() >= 10 && bytes[2] == b'/' && bytes[5] == b'/' {
        let m = parse_u32_slice(&bytes[0..2])?;
        let d = parse_u32_slice(&bytes[3..5])?;
        let y = parse_u32_slice(&bytes[6..10])? as i32;
        return NaiveDate::from_ymd_opt(y, m, d);
    }
    None
}

#[inline]
fn parse_u32_slice(bytes: &[u8]) -> Option<u32> {
    let mut val = 0u32;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val * 10 + u32::from(b - b'0');
    }
    Some(val)
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct IssueCategories {
    pub heat: bool,
    pub pest: bool,
    pub mold_lead: bool,
}

#[inline]
fn starts_with_ci(word: &[u8], prefix_upper: &[u8]) -> bool {
    word.len() >= prefix_upper.len()
        && word[..prefix_upper.len()]
            .iter()
            .zip(prefix_upper)
            .all(|(&a, &b)| a.to_ascii_uppercase() == b)
}

/// Single-pass zero-allocation ASCII word scanner for HPD violation descriptions.
/// ~15-20x faster than 22 separate substring scans over 4M+ rows.
pub(crate) fn classify_violation_desc(desc: &str) -> IssueCategories {
    let bytes = desc.as_bytes();
    let len = bytes.len();
    let mut cats = IssueCategories::default();
    let mut i = 0;
    let mut prev_hot = false;
    let mut prev_presumed = false;
    let mut prev_lead = false;

    while i < len {
        // Advance to next ASCII alphabetic token
        while i < len && !bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        if i >= len {
            break;
        }
        let start = i;
        while i < len && bytes[i].is_ascii_alphanumeric() {
            i += 1;
        }
        let word = &bytes[start..i];
        let first = word[0].to_ascii_uppercase();

        if prev_hot && word.eq_ignore_ascii_case(b"WATER") {
            cats.heat = true;
        }
        if prev_lead && (word.eq_ignore_ascii_case(b"BASED") || word.eq_ignore_ascii_case(b"PAINT"))
        {
            cats.mold_lead = true;
        }

        match first {
            b'H' => {
                if word.eq_ignore_ascii_case(b"HEAT") || starts_with_ci(word, b"HEATING") {
                    cats.heat = true;
                }
            }
            b'R' => {
                if word.eq_ignore_ascii_case(b"RAT")
                    || word.eq_ignore_ascii_case(b"RATS")
                    || starts_with_ci(word, b"ROACH")
                    || starts_with_ci(word, b"RODENT")
                {
                    cats.pest = true;
                } else if starts_with_ci(word, b"RADIATOR") {
                    cats.heat = true;
                }
            }
            b'B' => {
                if starts_with_ci(word, b"BOILER") {
                    cats.heat = true;
                } else if starts_with_ci(word, b"BEDBUG") {
                    cats.pest = true;
                }
            }
            b'M' => {
                if word.eq_ignore_ascii_case(b"MICE") {
                    cats.pest = true;
                } else if word.eq_ignore_ascii_case(b"MOLD") || starts_with_ci(word, b"MILDEW") {
                    cats.mold_lead = true;
                }
            }
            b'V' => {
                if starts_with_ci(word, b"VERMIN") {
                    cats.pest = true;
                }
            }
            b'P' => {
                if word.eq_ignore_ascii_case(b"PEST") || word.eq_ignore_ascii_case(b"PESTS") {
                    cats.pest = true;
                }
            }
            b'I' => {
                if starts_with_ci(word, b"INFEST") {
                    cats.pest = true;
                }
            }
            b'L' => {
                if word.eq_ignore_ascii_case(b"LEAD") && prev_presumed {
                    cats.mold_lead = true;
                }
            }
            _ => {}
        }

        if cats.heat && cats.pest && cats.mold_lead {
            break;
        }

        prev_hot = first == b'H' && word.eq_ignore_ascii_case(b"HOT");
        prev_presumed = first == b'P' && word.eq_ignore_ascii_case(b"PRESUMED");
        prev_lead = first == b'L' && word.eq_ignore_ascii_case(b"LEAD");
    }

    cats
}

/// Fast-path complaint classifier tuned to official NYC HPD `major_category` / `minor_category` / `problem_code` tokens.
pub(crate) fn classify_complaint(
    major: &str,
    minor: Option<&str>,
    code: Option<&str>,
) -> IssueCategories {
    let mut cats = IssueCategories::default();

    // Fast path for the 2 dominant HPD categories (~65% of all complaints)
    let major_t = major.trim();
    if major_t.len() >= 4 && major_t[..4].eq_ignore_ascii_case("HEAT") {
        cats.heat = true;
    } else if contains_ascii_ci(major_t, "HEAT") || contains_ascii_ci(major_t, "HOT WATER") {
        cats.heat = true;
    }

    if let Some(m) = minor.map(str::trim).filter(|s| !s.is_empty()) {
        let b0 = m.as_bytes()[0].to_ascii_uppercase();
        match b0 {
            b'P' if starts_with_ci(m.as_bytes(), b"PEST") => cats.pest = true,
            b'M' if m.eq_ignore_ascii_case("MOLD") || starts_with_ci(m.as_bytes(), b"MOLD") => {
                cats.mold_lead = true;
            }
            b'H' if contains_ascii_ci(m, "HEAT") => cats.heat = true,
            b'L' if contains_ascii_ci(m, "LEAD") => cats.mold_lead = true,
            b'R' if m.eq_ignore_ascii_case("RAT") || m.eq_ignore_ascii_case("RATS") => {
                cats.pest = true;
            }
            _ => {
                if contains_ascii_ci(m, "PEST") {
                    cats.pest = true;
                } else if contains_ascii_ci(m, "MOLD") || contains_ascii_ci(m, "LEAD") {
                    cats.mold_lead = true;
                }
            }
        }
    }

    if let Some(c) = code.map(str::trim).filter(|s| !s.is_empty()) {
        let c_cats = classify_violation_desc(c);
        cats.heat |= c_cats.heat;
        cats.pest |= c_cats.pest || contains_ascii_ci(c, "FLEA") || contains_ascii_ci(c, "INSECT");
        cats.mold_lead |= c_cats.mold_lead || contains_ascii_ci(c, "LEAD");
    }

    cats
}

fn contains_ascii_ci(haystack: &str, needle_upper: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle_upper.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return false;
    }
    let first = n[0];
    let last_start = h.len() - n.len();
    for i in 0..=last_start {
        if h[i].to_ascii_uppercase() == first
            && h[i + 1..i + n.len()]
                .iter()
                .zip(&n[1..])
                .all(|(&a, &b)| a.to_ascii_uppercase() == b)
        {
            return true;
        }
    }
    false
}

/// Zero-allocation apartment token filter + 64-bit FNV-1a hash for distinct unit counting.
fn apartment_token_hash(raw: &str) -> Option<u64> {
    let t = raw.trim();
    if t.is_empty() || t.len() > 16 {
        return None;
    }
    for bad in [
        "BLDG",
        "BUILDING",
        "ALL",
        "PUBLIC",
        "BASEMENT",
        "CELLAR",
        "HALL",
        "HALLWAY",
        "LOBBY",
        "ROOF",
        "SUPT",
        "SUPER",
        "EXTERIOR",
        "ENTIRE",
        "ENTIRE BUILDING",
        "COMMON",
        "COMMON AREA",
        "PUBLIC AREA",
        "YARD",
        "GARAGE",
        "BOILER",
        "N/A",
        "NA",
        "NONE",
        "-",
    ] {
        if t.eq_ignore_ascii_case(bad) {
            return None;
        }
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in t.bytes() {
        h ^= u64::from(b.to_ascii_uppercase());
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some(h)
}

fn hash_category_ci(major: &str, minor: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in major.bytes() {
        h ^= u64::from(b.to_ascii_uppercase());
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h ^= u64::from(b'|');
    h = h.wrapping_mul(0x0000_0100_0000_01b3);
    for b in minor.bytes() {
        h ^= u64::from(b.to_ascii_uppercase());
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn round1(v: f64) -> f64 {
    let r = (v * 10.0).round() / 10.0;
    if r == 0.0 { 0.0 } else { r }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{BblLot, Building, HpdBedbug, HpdComplaint, HpdViolation};

    fn as_of_date() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 2).unwrap()
    }

    fn seed_lot_and_building(
        conn: &mut Connection,
        bbl: &str,
        bldg_id: &str,
        borough: u8,
        units: Option<u32>,
        status_flags: u16,
        dhcr_count: u32,
    ) {
        let lot = BblLot {
            bbl: bbl.to_string(),
            borough,
            block: 100,
            lot: 10,
            zipcode: "10025".to_string(),
            city: "MANHATTAN".to_string(),
            dhcr_building_count: dhcr_count,
            pluto_units_res: units,
            pluto_units_total: units,
            year_built: Some(1925),
            owner_name: Some("TEST OWNER LLC".to_string()),
            lat: Some(40.7985),
            lon: Some(-73.9682),
            neighborhood: Some("Upper West Side".to_string()),
            updated_at: "2026-12-02T00:00:00Z".to_string(),
        };
        let bldg = Building {
            bldg_id: bldg_id.to_string(),
            bbl: bbl.to_string(),
            borough,
            hpd_building_id: Some(12345),
            bin: Some("1000001".to_string()),
            house_num1: "100".to_string(),
            street1: "WEST 90 ST".to_string(),
            primary_address: "100 WEST 90 ST".to_string(),
            secondary_address: None,
            zipcode: "10025".to_string(),
            status1: "MULTIPLE DWELLING A".to_string(),
            status2: None,
            status3: None,
            status_flags,
            residential_units: units,
            stories: Some(6),
            year_built: Some(1925),
            owner_name: Some("TEST OWNER LLC".to_string()),
        };
        db::upsert_dhcr_borough(conn, &[lot], &[bldg]).unwrap();
    }

    fn fetch_score(conn: &Connection, bldg_id: &str) -> BuildingScore {
        conn.query_row(
            "SELECT bldg_id, bbl, borough, effective_units, score, grade,
                    penalty_heat, penalty_pests, penalty_hazards, penalty_persistence,
                    open_a, open_b, open_c, total_violations,
                    heat_complaints_recent, pest_complaints_recent, mold_complaints_recent,
                    total_complaints, bedbug_infested_units, flags,
                    borough_rank, city_rank, scored_at
             FROM building_scores WHERE bldg_id = ?1",
            [bldg_id],
            |r| {
                Ok(BuildingScore {
                    bldg_id: r.get(0)?,
                    bbl: r.get(1)?,
                    borough: r.get(2)?,
                    effective_units: r.get(3)?,
                    score: r.get(4)?,
                    grade: r.get(5)?,
                    penalty_heat: r.get(6)?,
                    penalty_pests: r.get(7)?,
                    penalty_hazards: r.get(8)?,
                    penalty_persistence: r.get(9)?,
                    open_a: r.get(10)?,
                    open_b: r.get(11)?,
                    open_c: r.get(12)?,
                    total_violations: r.get(13)?,
                    heat_complaints_recent: r.get(14)?,
                    pest_complaints_recent: r.get(15)?,
                    mold_complaints_recent: r.get(16)?,
                    total_complaints: r.get(17)?,
                    bedbug_infested_units: r.get(18)?,
                    flags: r.get(19)?,
                    borough_rank: r.get(20)?,
                    city_rank: r.get(21)?,
                    scored_at: r.get(22)?,
                })
            },
        )
        .unwrap()
    }

    #[test]
    fn test_clean_building_gets_perfect_a() {
        let mut conn = db::open_in_memory().unwrap();
        seed_lot_and_building(
            &mut conn,
            "1001000010",
            "1001000010-01",
            1,
            Some(40),
            flags::STATUS_421A,
            1,
        );

        score_db(&mut conn, as_of_date()).unwrap();
        let s = fetch_score(&conn, "1001000010-01");
        assert_eq!(s.score, 100.0);
        assert_eq!(s.grade, "A");
        assert_eq!(s.penalty_heat, 0.0);
        assert_eq!(s.penalty_pests, 0.0);
        assert_eq!(s.penalty_hazards, 0.0);
        assert_eq!(s.penalty_persistence, 0.0);
        assert_eq!(s.flags, flags::STATUS_421A);
        assert_eq!(s.borough_rank, 1);
        assert_eq!(s.city_rank, 1);
    }

    #[test]
    fn test_unit_normalization_200_units_vs_6_units() {
        let mut conn = db::open_in_memory().unwrap();
        seed_lot_and_building(&mut conn, "1001000001", "1001000001-01", 1, Some(200), 0, 1);
        seed_lot_and_building(&mut conn, "1001000002", "1001000002-01", 1, Some(6), 0, 1);

        let complaints = vec![
            HpdComplaint {
                problem_id: 1,
                complaint_id: 101,
                bbl: "1001000001".into(),
                bldg_id: Some("1001000001-01".into()),
                hpd_building_id: None,
                apartment: Some("3A".into()),
                unit_type: Some("APARTMENT".into()),
                urgency_type: Some("EMERGENCY".into()),
                major_category: "HEAT/HOT WATER".into(),
                minor_category: Some("APARTMENT ONLY".into()),
                problem_code: Some("NO HEAT".into()),
                received_date: "2026-01-15".into(),
                status: "CLOSE".into(),
                status_date: Some("2026-01-17".into()),
                status_description: None,
            },
            HpdComplaint {
                problem_id: 2,
                complaint_id: 102,
                bbl: "1001000001".into(),
                bldg_id: Some("1001000001-01".into()),
                hpd_building_id: None,
                apartment: Some("4B".into()),
                unit_type: Some("APARTMENT".into()),
                urgency_type: Some("EMERGENCY".into()),
                major_category: "HEAT/HOT WATER".into(),
                minor_category: Some("APARTMENT ONLY".into()),
                problem_code: Some("NO HEAT".into()),
                received_date: "2026-02-10".into(),
                status: "CLOSE".into(),
                status_date: Some("2026-02-12".into()),
                status_description: None,
            },
            HpdComplaint {
                problem_id: 3,
                complaint_id: 103,
                bbl: "1001000002".into(),
                bldg_id: Some("1001000002-01".into()),
                hpd_building_id: None,
                apartment: Some("1A".into()),
                unit_type: Some("APARTMENT".into()),
                urgency_type: Some("EMERGENCY".into()),
                major_category: "HEAT/HOT WATER".into(),
                minor_category: Some("APARTMENT ONLY".into()),
                problem_code: Some("NO HEAT".into()),
                received_date: "2026-01-15".into(),
                status: "CLOSE".into(),
                status_date: Some("2026-01-17".into()),
                status_description: None,
            },
            HpdComplaint {
                problem_id: 4,
                complaint_id: 104,
                bbl: "1001000002".into(),
                bldg_id: Some("1001000002-01".into()),
                hpd_building_id: None,
                apartment: Some("2B".into()),
                unit_type: Some("APARTMENT".into()),
                urgency_type: Some("EMERGENCY".into()),
                major_category: "HEAT/HOT WATER".into(),
                minor_category: Some("APARTMENT ONLY".into()),
                problem_code: Some("NO HEAT".into()),
                received_date: "2026-02-10".into(),
                status: "CLOSE".into(),
                status_date: Some("2026-02-12".into()),
                status_description: None,
            },
        ];
        db::upsert_complaints_batch(&mut conn, &complaints).unwrap();

        score_db(&mut conn, as_of_date()).unwrap();
        let big = fetch_score(&conn, "1001000001-01");
        let small = fetch_score(&conn, "1001000002-01");

        assert!(
            big.score > small.score + 7.0,
            "200-unit score ({}) should be clearly higher than 6-unit score ({})",
            big.score,
            small.score
        );
        assert_eq!(big.grade, "A");
        assert!(big.penalty_heat < 2.0);
        assert!(small.penalty_heat > 8.0);
        assert_eq!(big.city_rank, 1);
        assert_eq!(small.city_rank, 2);
    }

    #[test]
    fn test_active_no_heat_rats_bedbugs_and_open_class_c_gets_f() {
        let mut conn = db::open_in_memory().unwrap();
        seed_lot_and_building(&mut conn, "2005000020", "2005000020-01", 2, Some(12), 0, 2);

        let mut violations = Vec::new();
        for i in 1..=5 {
            violations.push(HpdViolation {
                violation_id: i,
                bbl: "2005000020".into(),
                bldg_id: Some("2005000020-01".into()),
                hpd_building_id: Some(12345),
                apartment: Some(format!("{i}A")),
                story: Some("2".into()),
                class: "C".into(),
                inspection_date: Some("2025-01-10".into()),
                approved_date: None,
                nov_issued_date: Some("2025-01-12".into()),
                original_correct_by_date: None,
                status: "Open".into(),
                current_status: Some("OPEN".into()),
                current_status_date: None,
                rent_impairing: true,
                nov_description: if i % 2 == 0 {
                    "ABATE THE NUISANCE CONSISTING OF RATS AND MICE INFESTATION".into()
                } else {
                    "PROVIDE ADEQUATE SUPPLY OF HEAT AND HOT WATER".into()
                },
            });
        }
        db::upsert_violations_batch(&mut conn, &violations).unwrap();

        let mut complaints = Vec::new();
        for i in 1..=8 {
            complaints.push(HpdComplaint {
                problem_id: i,
                complaint_id: 200 + i,
                bbl: "2005000020".into(),
                bldg_id: Some("2005000020-01".into()),
                hpd_building_id: Some(12345),
                apartment: Some(format!("{i}B")),
                unit_type: Some("APARTMENT".into()),
                urgency_type: Some("IMMEDIATE EMERGENCY".into()),
                major_category: if i <= 4 {
                    "HEAT/HOT WATER".into()
                } else {
                    "UNSANITARY CONDITION".into()
                },
                minor_category: Some(if i <= 4 { "ENTIRE BUILDING" } else { "PESTS" }.into()),
                problem_code: Some(if i <= 4 { "NO HEAT" } else { "RATS" }.into()),
                received_date: format!("2026-0{}-10", ((i - 1) % 3) + 1),
                status: "OPEN".into(),
                status_date: None,
                status_description: None,
            });
        }
        db::upsert_complaints_batch(&mut conn, &complaints).unwrap();

        let bedbugs = vec![HpdBedbug {
            bedbug_key: "2005000020|12345|2024-11-01".into(),
            bbl: "2005000020".into(),
            bldg_id: Some("2005000020-01".into()),
            hpd_building_id: Some(12345),
            dwelling_units: Some(12),
            infested_units: 3,
            eradicated_units: 1,
            reinfested_units: 1,
            filing_date: Some("2025-12-01".into()),
            period_start: "2024-11-01".into(),
            period_end: Some("2025-10-31".into()),
        }];
        db::upsert_bedbugs_batch(&mut conn, &bedbugs).unwrap();

        score_db(&mut conn, as_of_date()).unwrap();
        let s = fetch_score(&conn, "2005000020-01");
        assert_eq!(
            s.grade, "F",
            "expected F grade, got {} ({})",
            s.grade, s.score
        );
        assert!(s.score < 42.0);
        assert_ne!(s.flags & flags::OPEN_C, 0);
        assert_ne!(s.flags & flags::HEAT, 0);
        assert_ne!(s.flags & flags::PESTS, 0);
        assert_ne!(s.flags & flags::BEDBUGS, 0);
        assert_ne!(s.flags & flags::MULTI_BLDG_LOT, 0);
    }

    #[test]
    fn test_old_resolved_vs_still_open_class_c() {
        let mut conn = db::open_in_memory().unwrap();
        seed_lot_and_building(&mut conn, "3002000001", "3002000001-01", 3, Some(10), 0, 1);
        seed_lot_and_building(&mut conn, "3002000002", "3002000002-01", 3, Some(10), 0, 1);

        let violations = vec![
            HpdViolation {
                violation_id: 9001,
                bbl: "3002000001".into(),
                bldg_id: Some("3002000001-01".into()),
                hpd_building_id: None,
                apartment: Some("2A".into()),
                story: Some("2".into()),
                class: "C".into(),
                inspection_date: Some("2019-01-15".into()),
                approved_date: None,
                nov_issued_date: Some("2019-01-20".into()),
                original_correct_by_date: None,
                status: "Close".into(),
                current_status: Some("VIOLATION CLOSED".into()),
                current_status_date: Some("2019-02-01".into()),
                rent_impairing: false,
                nov_description: "SUPPLY ADEQUATE HEAT AND HOT WATER".into(),
            },
            HpdViolation {
                violation_id: 9002,
                bbl: "3002000002".into(),
                bldg_id: Some("3002000002-01".into()),
                hpd_building_id: None,
                apartment: Some("2A".into()),
                story: Some("2".into()),
                class: "C".into(),
                inspection_date: Some("2019-01-15".into()),
                approved_date: None,
                nov_issued_date: Some("2019-01-20".into()),
                original_correct_by_date: None,
                status: "Open".into(),
                current_status: Some("NOV SENT".into()),
                current_status_date: None,
                rent_impairing: false,
                nov_description: "SUPPLY ADEQUATE HEAT AND HOT WATER".into(),
            },
        ];
        db::upsert_violations_batch(&mut conn, &violations).unwrap();

        score_db(&mut conn, as_of_date()).unwrap();
        let resolved = fetch_score(&conn, "3002000001-01");
        let still_open = fetch_score(&conn, "3002000002-01");

        assert_eq!(resolved.grade, "A");
        assert!(
            resolved.score >= 97.0,
            "old resolved should be >= 97, got {}",
            resolved.score
        );
        assert!(
            resolved.score > still_open.score + 12.0,
            "still-open old Class C ({}) should score far lower than old resolved ({})",
            still_open.score,
            resolved.score
        );
        assert_eq!(resolved.open_c, 0);
        assert_eq!(still_open.open_c, 1);
        assert_eq!(resolved.flags & flags::OPEN_C, 0);
        assert_ne!(still_open.flags & flags::OPEN_C, 0);
    }

    #[test]
    fn test_unknown_units_floor_and_word_boundaries() {
        assert_eq!(resolve_effective_units(None, None, None, 0), 6);
        assert_eq!(resolve_effective_units(None, None, None, 2), 6);
        assert_eq!(resolve_effective_units(None, None, None, 14), 14);
        assert_eq!(resolve_effective_units(Some(8), None, None, 12), 12);

        let non_pest = classify_violation_desc("REPAIR SEPARATE OPERATING GRATE NEAR THEATER DOOR");
        assert!(!non_pest.pest);
        assert!(!non_pest.heat);
        assert!(!non_pest.mold_lead);

        let real_pest = classify_violation_desc("ABATE NUISANCE OF RATS AND MOLD IN KITCHEN");
        assert!(real_pest.pest);
        assert!(real_pest.mold_lead);

        let lead = classify_violation_desc("REMOVE PRESUMED LEAD-BASED PAINT HAZARD");
        assert!(lead.mold_lead);
        assert!(!lead.pest);

        let hot_water = classify_violation_desc("SUPPLY ADEQUATE HOT WATER TO FIXTURES");
        assert!(hot_water.heat);
    }

    #[test]
    fn test_open_listing_sets_flag_without_distorting_score() {
        use crate::models::OpenListing;

        let mut conn = db::open_in_memory().unwrap();
        seed_lot_and_building(&mut conn, "1001000010", "1001000010-01", 1, Some(40), 0, 1);

        score_db(&mut conn, as_of_date()).unwrap();
        let before = fetch_score(&conn, "1001000010-01");
        assert_eq!(before.flags & flags::HAS_OPEN_LISTING, 0);

        let listing = OpenListing {
            listing_id: "hc-3600".into(),
            source: "housing_connect".into(),
            listing_type: "lottery".into(),
            bbl: "1001000010".into(),
            bldg_id: "1001000010-01".into(),
            address: "100 WEST 90 ST".into(),
            unit: Some("4A".into()),
            bedrooms: Some(1.0),
            monthly_rent: Some(2450),
            summary: Some("1 BR · 130% AMI".into()),
            url: "https://housingconnect.nyc.gov/PublicWeb/details/3600".into(),
            deadline: Some("2026-12-31".into()),
            first_seen_at: "2026-12-02T00:00:00Z".into(),
            last_seen_at: "2026-12-02T00:00:00Z".into(),
            is_active: true,
        };
        db::upsert_open_listings_for_source(&mut conn, "housing_connect", &[listing]).unwrap();

        score_db(&mut conn, as_of_date()).unwrap();
        let after = fetch_score(&conn, "1001000010-01");
        assert_ne!(after.flags & flags::HAS_OPEN_LISTING, 0);
        assert_eq!(after.score, before.score);
        assert_eq!(after.grade, before.grade);
        assert_eq!(after.penalty_heat, before.penalty_heat);
        assert_eq!(after.penalty_pests, before.penalty_pests);
        assert_eq!(after.penalty_hazards, before.penalty_hazards);
        assert_eq!(after.penalty_persistence, before.penalty_persistence);

        // Clearing active listings for source removes the bit on re-score
        db::upsert_open_listings_for_source(&mut conn, "housing_connect", &[]).unwrap();
        score_db(&mut conn, as_of_date()).unwrap();
        let cleared = fetch_score(&conn, "1001000010-01");
        assert_eq!(cleared.flags & flags::HAS_OPEN_LISTING, 0);
    }
}
