use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};

use crate::models::{
    BblLot, Building, BuildingScore, GeocodeCacheEntry, HpdBedbug, HpdComplaint, HpdViolation,
    OpenListing, ScrapeRun, UnitRecord, ZipRentBenchmark,
};

pub const DEFAULT_DB_PATH: &str = "data/nyc_rs.db";

/// Opens (or creates) the SQLite database in WAL mode with tuned cache/mmap pragmas
/// and ensures all canonical tables and indexes exist.
pub fn open_db<P: AsRef<Path>>(path: P) -> Result<Connection> {
    let path_ref = path.as_ref();
    if let Some(parent) = path_ref.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create DB directory {}", parent.display()))?;
    }
    let conn = Connection::open(path_ref)
        .with_context(|| format!("failed to open SQLite DB at {}", path_ref.display()))?;
    configure_pragmas(&conn)?;
    init_schema(&conn)?;
    Ok(conn)
}

/// Opens an initialized in-memory SQLite database (for unit tests).
pub fn open_in_memory() -> Result<Connection> {
    let conn = Connection::open_in_memory().context("failed to open in-memory SQLite DB")?;
    configure_pragmas(&conn)?;
    init_schema(&conn)?;
    Ok(conn)
}

fn configure_pragmas(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -65536;
         PRAGMA mmap_size = 268435456;
         PRAGMA busy_timeout = 10000;",
    )
    .context("failed to configure SQLite pragmas")?;
    Ok(())
}

/// Creates all canonical tables, safe column migrations, and supporting indexes idempotently.
pub fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS bbl_lots (
            bbl                 TEXT PRIMARY KEY CHECK (length(bbl) = 10),
            borough             INTEGER NOT NULL CHECK (borough BETWEEN 1 AND 5),
            block               INTEGER NOT NULL CHECK (block > 0),
            lot                 INTEGER NOT NULL CHECK (lot > 0),
            zipcode             TEXT NOT NULL,
            city                TEXT NOT NULL,
            dhcr_building_count INTEGER NOT NULL DEFAULT 1,
            pluto_units_res     INTEGER,
            pluto_units_total   INTEGER,
            year_built          INTEGER,
            owner_name          TEXT,
            lat                 REAL,
            lon                 REAL,
            neighborhood        TEXT,
            subway_mask         INTEGER NOT NULL DEFAULT 0,
            subway_station      TEXT,
            subway_dist_mi      REAL,
            updated_at          TEXT NOT NULL
        );",
    )
    .context("failed to create bbl_lots table")?;

    // Safe online migration for existing databases created prior to v0.3 / v1.0
    ensure_column(conn, "bbl_lots", "lat", "REAL")?;
    ensure_column(conn, "bbl_lots", "lon", "REAL")?;
    ensure_column(conn, "bbl_lots", "neighborhood", "TEXT")?;
    ensure_column(conn, "bbl_lots", "subway_mask", "INTEGER DEFAULT 0")?;
    ensure_column(conn, "bbl_lots", "subway_station", "TEXT")?;
    ensure_column(conn, "bbl_lots", "subway_dist_mi", "REAL")?;

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS buildings (
            bldg_id             TEXT PRIMARY KEY,
            bbl                 TEXT NOT NULL REFERENCES bbl_lots(bbl) ON DELETE CASCADE,
            borough             INTEGER NOT NULL CHECK (borough BETWEEN 1 AND 5),
            hpd_building_id     INTEGER,
            bin                 TEXT,
            house_num1          TEXT NOT NULL,
            street1             TEXT NOT NULL,
            primary_address     TEXT NOT NULL,
            secondary_address   TEXT,
            zipcode             TEXT NOT NULL,
            status1             TEXT NOT NULL,
            status2             TEXT,
            status3             TEXT,
            status_flags        INTEGER NOT NULL DEFAULT 0,
            residential_units   INTEGER,
            stories             INTEGER,
            year_built          INTEGER,
            owner_name          TEXT
        );

        CREATE TABLE IF NOT EXISTS units (
            bldg_id               TEXT NOT NULL REFERENCES buildings(bldg_id) ON DELETE CASCADE,
            unit_number           TEXT NOT NULL,
            bbl                   TEXT NOT NULL REFERENCES bbl_lots(bbl) ON DELETE CASCADE,
            story                 TEXT,
            violation_count       INTEGER NOT NULL DEFAULT 0,
            open_violation_count  INTEGER NOT NULL DEFAULT 0,
            class_c_count         INTEGER NOT NULL DEFAULT 0,
            complaint_count       INTEGER NOT NULL DEFAULT 0,
            heat_complaint_count  INTEGER NOT NULL DEFAULT 0,
            pest_complaint_count  INTEGER NOT NULL DEFAULT 0,
            mold_leak_count       INTEGER NOT NULL DEFAULT 0,
            last_event_date       TEXT,
            issue_flags           INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (bldg_id, unit_number)
        );

        CREATE TABLE IF NOT EXISTS hpd_violations (
            violation_id             INTEGER PRIMARY KEY,
            bbl                      TEXT NOT NULL REFERENCES bbl_lots(bbl) ON DELETE CASCADE,
            bldg_id                  TEXT REFERENCES buildings(bldg_id) ON DELETE SET NULL,
            hpd_building_id          INTEGER,
            apartment                TEXT,
            story                    TEXT,
            class                    TEXT NOT NULL,
            inspection_date          TEXT,
            approved_date            TEXT,
            nov_issued_date          TEXT,
            original_correct_by_date TEXT,
            status                   TEXT NOT NULL,
            current_status           TEXT,
            current_status_date      TEXT,
            rent_impairing           INTEGER NOT NULL DEFAULT 0,
            nov_description          TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS hpd_complaints (
            problem_id          INTEGER PRIMARY KEY,
            complaint_id        INTEGER NOT NULL,
            bbl                 TEXT NOT NULL REFERENCES bbl_lots(bbl) ON DELETE CASCADE,
            bldg_id             TEXT REFERENCES buildings(bldg_id) ON DELETE SET NULL,
            hpd_building_id     INTEGER,
            apartment           TEXT,
            unit_type           TEXT,
            urgency_type        TEXT,
            major_category      TEXT NOT NULL,
            minor_category      TEXT,
            problem_code        TEXT,
            received_date       TEXT NOT NULL,
            status              TEXT NOT NULL,
            status_date         TEXT,
            status_description  TEXT
        );

        CREATE TABLE IF NOT EXISTS hpd_bedbugs (
            bedbug_key          TEXT PRIMARY KEY,
            bbl                 TEXT NOT NULL REFERENCES bbl_lots(bbl) ON DELETE CASCADE,
            bldg_id             TEXT REFERENCES buildings(bldg_id) ON DELETE SET NULL,
            hpd_building_id     INTEGER,
            dwelling_units      INTEGER,
            infested_units      INTEGER NOT NULL DEFAULT 0,
            eradicated_units    INTEGER NOT NULL DEFAULT 0,
            reinfested_units    INTEGER NOT NULL DEFAULT 0,
            filing_date         TEXT,
            period_start        TEXT NOT NULL,
            period_end          TEXT
        );

        CREATE TABLE IF NOT EXISTS building_scores (
            bldg_id                 TEXT PRIMARY KEY REFERENCES buildings(bldg_id) ON DELETE CASCADE,
            bbl                     TEXT NOT NULL REFERENCES bbl_lots(bbl) ON DELETE CASCADE,
            borough                 INTEGER NOT NULL CHECK (borough BETWEEN 1 AND 5),
            effective_units         INTEGER NOT NULL CHECK (effective_units > 0),
            score                   REAL NOT NULL CHECK (score >= 0.0 AND score <= 100.0),
            grade                   TEXT NOT NULL CHECK (grade IN ('A', 'B', 'C', 'D', 'F')),
            penalty_heat            REAL NOT NULL DEFAULT 0.0,
            penalty_pests           REAL NOT NULL DEFAULT 0.0,
            penalty_hazards         REAL NOT NULL DEFAULT 0.0,
            penalty_persistence     REAL NOT NULL DEFAULT 0.0,
            open_a                  INTEGER NOT NULL DEFAULT 0,
            open_b                  INTEGER NOT NULL DEFAULT 0,
            open_c                  INTEGER NOT NULL DEFAULT 0,
            total_violations        INTEGER NOT NULL DEFAULT 0,
            heat_complaints_recent  INTEGER NOT NULL DEFAULT 0,
            pest_complaints_recent  INTEGER NOT NULL DEFAULT 0,
            mold_complaints_recent  INTEGER NOT NULL DEFAULT 0,
            total_complaints        INTEGER NOT NULL DEFAULT 0,
            bedbug_infested_units   INTEGER NOT NULL DEFAULT 0,
            flags                   INTEGER NOT NULL DEFAULT 0,
            borough_rank            INTEGER NOT NULL DEFAULT 0,
            city_rank               INTEGER NOT NULL DEFAULT 0,
            scored_at               TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS scrape_runs (
            run_key      TEXT PRIMARY KEY,
            source_url   TEXT NOT NULL,
            sha256       TEXT,
            row_count    INTEGER NOT NULL DEFAULT 0,
            status       TEXT NOT NULL,
            finished_at  TEXT NOT NULL,
            notes        TEXT
        );

        CREATE TABLE IF NOT EXISTS open_listings (
            source          TEXT NOT NULL,
            listing_id      TEXT NOT NULL,
            listing_type    TEXT NOT NULL DEFAULT 'rental',
            bbl             TEXT NOT NULL REFERENCES bbl_lots(bbl) ON DELETE CASCADE,
            bldg_id         TEXT NOT NULL REFERENCES buildings(bldg_id) ON DELETE CASCADE,
            address         TEXT NOT NULL,
            unit            TEXT,
            bedrooms        REAL,
            monthly_rent    INTEGER,
            summary         TEXT,
            url             TEXT NOT NULL,
            deadline        TEXT,
            first_seen_at   TEXT NOT NULL,
            last_seen_at    TEXT NOT NULL,
            is_active       INTEGER NOT NULL DEFAULT 1,
            PRIMARY KEY (source, listing_id)
        );

        CREATE TABLE IF NOT EXISTS geocode_cache (
            norm_query      TEXT PRIMARY KEY,
            bbl             TEXT,
            bin             TEXT,
            confidence      REAL,
            cached_at       TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS zip_rent_benchmarks (
            zip          TEXT PRIMARY KEY,
            rent_studio  INTEGER,
            rent_1br     INTEGER,
            rent_2br     INTEGER,
            rent_3br     INTEGER,
            source       TEXT NOT NULL,
            updated_at   TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_bbl_lots_borough ON bbl_lots(borough);
        CREATE INDEX IF NOT EXISTS idx_buildings_bbl ON buildings(bbl);
        CREATE INDEX IF NOT EXISTS idx_buildings_borough ON buildings(borough);
        CREATE INDEX IF NOT EXISTS idx_buildings_hpd_id ON buildings(hpd_building_id) WHERE hpd_building_id IS NOT NULL;
        CREATE INDEX IF NOT EXISTS idx_units_bbl ON units(bbl);
        CREATE INDEX IF NOT EXISTS idx_units_bldg ON units(bldg_id);
        CREATE INDEX IF NOT EXISTS idx_violations_bbl ON hpd_violations(bbl);
        CREATE INDEX IF NOT EXISTS idx_violations_bldg ON hpd_violations(bldg_id);
        CREATE INDEX IF NOT EXISTS idx_violations_status_class ON hpd_violations(status, class);
        CREATE INDEX IF NOT EXISTS idx_complaints_bbl ON hpd_complaints(bbl);
        CREATE INDEX IF NOT EXISTS idx_complaints_bldg ON hpd_complaints(bldg_id);
        CREATE INDEX IF NOT EXISTS idx_complaints_date ON hpd_complaints(received_date);
        CREATE INDEX IF NOT EXISTS idx_bedbugs_bbl ON hpd_bedbugs(bbl);
        CREATE INDEX IF NOT EXISTS idx_scores_borough_score ON building_scores(borough, score DESC);
        CREATE INDEX IF NOT EXISTS idx_scores_score ON building_scores(score DESC);
        CREATE INDEX IF NOT EXISTS idx_open_listings_bbl ON open_listings(bbl);
        CREATE INDEX IF NOT EXISTS idx_open_listings_bldg ON open_listings(bldg_id);
        CREATE INDEX IF NOT EXISTS idx_open_listings_active ON open_listings(is_active, bbl, bldg_id);",
    )
    .context("failed to initialize SQLite schema")?;
    Ok(())
}

fn ensure_column(conn: &Connection, table: &str, col_name: &str, col_type: &str) -> Result<()> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt.query_map([], |r| r.get::<_, String>(1))?;
    for c in cols {
        if c?.eq_ignore_ascii_case(col_name) {
            return Ok(());
        }
    }
    conn.execute_batch(&format!(
        "ALTER TABLE {table} ADD COLUMN {col_name} {col_type};"
    ))
    .with_context(|| format!("failed to add column {table}.{col_name}"))?;
    Ok(())
}

/// Returns the recorded SHA-256 digest for `run_key` if its last run succeeded (`status = 'ok'`).
pub fn get_scrape_sha256(conn: &Connection, run_key: &str) -> Result<Option<String>> {
    let sha: Option<Option<String>> = conn
        .query_row(
            "SELECT sha256 FROM scrape_runs WHERE run_key = ?1 AND status = 'ok'",
            params![run_key],
            |row| row.get(0),
        )
        .optional()?;
    Ok(sha.flatten())
}

/// Upserts a provenance record in `scrape_runs`.
pub fn record_scrape_run(conn: &Connection, run: &ScrapeRun) -> Result<()> {
    conn.execute(
        "INSERT INTO scrape_runs (run_key, source_url, sha256, row_count, status, finished_at, notes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(run_key) DO UPDATE SET
            source_url  = excluded.source_url,
            sha256      = excluded.sha256,
            row_count   = excluded.row_count,
            status      = excluded.status,
            finished_at = excluded.finished_at,
            notes       = excluded.notes",
        params![
            run.run_key,
            run.source_url,
            run.sha256,
            run.row_count as i64,
            run.status,
            run.finished_at,
            run.notes,
        ],
    )?;
    Ok(())
}

/// Loads all canonical 10-digit rent-stabilized BBLs into a `HashSet<String>` for fast O(1) stream filtering.
pub fn load_all_bbls(conn: &Connection) -> Result<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT bbl FROM bbl_lots")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    let mut set = HashSet::with_capacity(50_000);
    for r in rows {
        set.insert(r?);
    }
    Ok(set)
}

/// Batch-upserts DHCR `bbl_lots` and `buildings` for a borough inside a single transaction,
/// preserving any previously enriched HPD/PLUTO metadata when `excluded` fields are NULL.
pub fn upsert_dhcr_borough(
    conn: &mut Connection,
    lots: &[BblLot],
    buildings: &[Building],
) -> Result<()> {
    let tx = conn.transaction()?;
    {
        let mut lot_stmt = tx.prepare_cached(
            "INSERT INTO bbl_lots (
                bbl, borough, block, lot, zipcode, city, dhcr_building_count,
                pluto_units_res, pluto_units_total, year_built, owner_name,
                lat, lon, neighborhood, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(bbl) DO UPDATE SET
                zipcode             = excluded.zipcode,
                city                = excluded.city,
                dhcr_building_count = excluded.dhcr_building_count,
                pluto_units_res     = COALESCE(excluded.pluto_units_res, bbl_lots.pluto_units_res),
                pluto_units_total   = COALESCE(excluded.pluto_units_total, bbl_lots.pluto_units_total),
                year_built          = COALESCE(excluded.year_built, bbl_lots.year_built),
                owner_name          = COALESCE(excluded.owner_name, bbl_lots.owner_name),
                lat                 = COALESCE(excluded.lat, bbl_lots.lat),
                lon                 = COALESCE(excluded.lon, bbl_lots.lon),
                neighborhood        = COALESCE(excluded.neighborhood, bbl_lots.neighborhood),
                updated_at          = excluded.updated_at",
        )?;
        for l in lots {
            lot_stmt.execute(params![
                l.bbl,
                l.borough,
                l.block,
                l.lot,
                l.zipcode,
                l.city,
                l.dhcr_building_count,
                l.pluto_units_res,
                l.pluto_units_total,
                l.year_built,
                l.owner_name,
                l.lat,
                l.lon,
                l.neighborhood,
                l.updated_at,
            ])?;
        }

        let mut bldg_stmt = tx.prepare_cached(
            "INSERT INTO buildings (
                bldg_id, bbl, borough, hpd_building_id, bin, house_num1, street1,
                primary_address, secondary_address, zipcode, status1, status2, status3,
                status_flags, residential_units, stories, year_built, owner_name
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
             ON CONFLICT(bldg_id) DO UPDATE SET
                bbl               = excluded.bbl,
                borough           = excluded.borough,
                house_num1        = excluded.house_num1,
                street1           = excluded.street1,
                primary_address   = excluded.primary_address,
                secondary_address = excluded.secondary_address,
                zipcode           = excluded.zipcode,
                status1           = excluded.status1,
                status2           = excluded.status2,
                status3           = excluded.status3,
                status_flags      = excluded.status_flags,
                hpd_building_id   = COALESCE(excluded.hpd_building_id, buildings.hpd_building_id),
                bin               = COALESCE(excluded.bin, buildings.bin),
                residential_units = COALESCE(excluded.residential_units, buildings.residential_units),
                stories           = COALESCE(excluded.stories, buildings.stories),
                year_built        = COALESCE(excluded.year_built, buildings.year_built),
                owner_name        = COALESCE(excluded.owner_name, buildings.owner_name)",
        )?;
        for b in buildings {
            bldg_stmt.execute(params![
                b.bldg_id,
                b.bbl,
                b.borough,
                b.hpd_building_id,
                b.bin,
                b.house_num1,
                b.street1,
                b.primary_address,
                b.secondary_address,
                b.zipcode,
                b.status1,
                b.status2,
                b.status3,
                b.status_flags,
                b.residential_units,
                b.stories,
                b.year_built,
                b.owner_name,
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Batch-upserts `hpd_violations` inside a single transaction.
pub fn upsert_violations_batch(conn: &mut Connection, rows: &[HpdViolation]) -> Result<()> {
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT OR REPLACE INTO hpd_violations (
                violation_id, bbl, bldg_id, hpd_building_id, apartment, story, class,
                inspection_date, approved_date, nov_issued_date, original_correct_by_date,
                status, current_status, current_status_date, rent_impairing, nov_description
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        )?;
        for v in rows {
            stmt.execute(params![
                v.violation_id,
                v.bbl,
                v.bldg_id,
                v.hpd_building_id,
                v.apartment,
                v.story,
                v.class,
                v.inspection_date,
                v.approved_date,
                v.nov_issued_date,
                v.original_correct_by_date,
                v.status,
                v.current_status,
                v.current_status_date,
                i32::from(v.rent_impairing),
                v.nov_description,
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Batch-upserts `hpd_complaints` inside a single transaction.
pub fn upsert_complaints_batch(conn: &mut Connection, rows: &[HpdComplaint]) -> Result<()> {
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT OR REPLACE INTO hpd_complaints (
                problem_id, complaint_id, bbl, bldg_id, hpd_building_id, apartment,
                unit_type, urgency_type, major_category, minor_category, problem_code,
                received_date, status, status_date, status_description
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        )?;
        for c in rows {
            stmt.execute(params![
                c.problem_id,
                c.complaint_id,
                c.bbl,
                c.bldg_id,
                c.hpd_building_id,
                c.apartment,
                c.unit_type,
                c.urgency_type,
                c.major_category,
                c.minor_category,
                c.problem_code,
                c.received_date,
                c.status,
                c.status_date,
                c.status_description,
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Batch-upserts `hpd_bedbugs` inside a single transaction.
pub fn upsert_bedbugs_batch(conn: &mut Connection, rows: &[HpdBedbug]) -> Result<()> {
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT OR REPLACE INTO hpd_bedbugs (
                bedbug_key, bbl, bldg_id, hpd_building_id, dwelling_units,
                infested_units, eradicated_units, reinfested_units,
                filing_date, period_start, period_end
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )?;
        for b in rows {
            stmt.execute(params![
                b.bedbug_key,
                b.bbl,
                b.bldg_id,
                b.hpd_building_id,
                b.dwelling_units,
                b.infested_units,
                b.eradicated_units,
                b.reinfested_units,
                b.filing_date,
                b.period_start,
                b.period_end,
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Batch-upserts `units` inside a single transaction.
pub fn upsert_units_batch(conn: &mut Connection, rows: &[UnitRecord]) -> Result<()> {
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT OR REPLACE INTO units (
                bldg_id, unit_number, bbl, story, violation_count, open_violation_count,
                class_c_count, complaint_count, heat_complaint_count, pest_complaint_count,
                mold_leak_count, last_event_date, issue_flags
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        )?;
        for u in rows {
            stmt.execute(params![
                u.bldg_id,
                u.unit_number,
                u.bbl,
                u.story,
                u.violation_count,
                u.open_violation_count,
                u.class_c_count,
                u.complaint_count,
                u.heat_complaint_count,
                u.pest_complaint_count,
                u.mold_leak_count,
                u.last_event_date,
                u.issue_flags,
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Batch-upserts `building_scores` inside a single transaction.
pub fn upsert_scores_batch(conn: &mut Connection, rows: &[BuildingScore]) -> Result<()> {
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT OR REPLACE INTO building_scores (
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

/// Atomically refreshes `open_listings` for a single `source`: marks previously seen rows
/// for `source` inactive (`is_active = 0`), then upserts all `active_rows` (`is_active = 1`),
/// preserving original `first_seen_at` timestamps on conflict.
pub fn upsert_open_listings_for_source(
    conn: &mut Connection,
    source: &str,
    active_rows: &[OpenListing],
) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE open_listings SET is_active = 0 WHERE source = ?1",
        params![source],
    )?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO open_listings (
                source, listing_id, listing_type, bbl, bldg_id, address, unit,
                bedrooms, monthly_rent, summary, url, deadline,
                first_seen_at, last_seen_at, is_active
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 1)
             ON CONFLICT(source, listing_id) DO UPDATE SET
                listing_type  = excluded.listing_type,
                bbl           = excluded.bbl,
                bldg_id       = excluded.bldg_id,
                address       = excluded.address,
                unit          = excluded.unit,
                bedrooms      = excluded.bedrooms,
                monthly_rent  = COALESCE(excluded.monthly_rent, open_listings.monthly_rent),
                summary       = excluded.summary,
                url           = excluded.url,
                deadline      = excluded.deadline,
                first_seen_at = COALESCE(open_listings.first_seen_at, excluded.first_seen_at),
                last_seen_at  = excluded.last_seen_at,
                is_active     = 1",
        )?;
        for r in active_rows {
            stmt.execute(params![
                source,
                r.listing_id,
                r.listing_type,
                r.bbl,
                r.bldg_id,
                r.address,
                r.unit,
                r.bedrooms,
                r.monthly_rent,
                r.summary,
                r.url,
                r.deadline,
                r.first_seen_at,
                r.last_seen_at,
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Incremental rolling-TTL upsert for delta feeds (e.g., daily 1-call RentCast `daysOld=*:1`):
/// upserts `active_rows` (`is_active = 1`), preserves recent prior rows from the same `source`,
/// and only deactivates rows whose `last_seen_at < expire_before_iso` (keeping `monthly_rent`
/// intact for Priority-2 historical `LAST` rent ranges).
pub fn upsert_open_listings_rolling_ttl(
    conn: &mut Connection,
    source: &str,
    active_rows: &[OpenListing],
    expire_before_iso: &str,
) -> Result<usize> {
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO open_listings (
                source, listing_id, listing_type, bbl, bldg_id, address, unit,
                bedrooms, monthly_rent, summary, url, deadline,
                first_seen_at, last_seen_at, is_active
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 1)
             ON CONFLICT(source, listing_id) DO UPDATE SET
                listing_type  = excluded.listing_type,
                bbl           = excluded.bbl,
                bldg_id       = excluded.bldg_id,
                address       = excluded.address,
                unit          = excluded.unit,
                bedrooms      = excluded.bedrooms,
                monthly_rent  = COALESCE(excluded.monthly_rent, open_listings.monthly_rent),
                summary       = excluded.summary,
                url           = excluded.url,
                deadline      = excluded.deadline,
                first_seen_at = COALESCE(open_listings.first_seen_at, excluded.first_seen_at),
                last_seen_at  = excluded.last_seen_at,
                is_active     = 1",
        )?;
        for r in active_rows {
            stmt.execute(params![
                source,
                r.listing_id,
                r.listing_type,
                r.bbl,
                r.bldg_id,
                r.address,
                r.unit,
                r.bedrooms,
                r.monthly_rent,
                r.summary,
                r.url,
                r.deadline,
                r.first_seen_at,
                r.last_seen_at,
            ])?;
        }
    }
    let expired = tx.execute(
        "UPDATE open_listings
         SET is_active = 0
         WHERE source = ?1 AND is_active = 1 AND last_seen_at < ?2",
        params![source, expire_before_iso],
    )?;
    tx.commit()?;
    Ok(expired)
}

/// Looks up a cached NYC GeoSearch query (`Some(entry)` on cache hit, including negative hits where `entry.bbl.is_none()`).
pub fn get_geocode_cache(conn: &Connection, norm_query: &str) -> Result<Option<GeocodeCacheEntry>> {
    let row = conn
        .query_row(
            "SELECT norm_query, bbl, bin, confidence, cached_at
             FROM geocode_cache
             WHERE norm_query = ?1",
            params![norm_query],
            |r| {
                Ok(GeocodeCacheEntry {
                    norm_query: r.get(0)?,
                    bbl: r.get(1)?,
                    bin: r.get(2)?,
                    confidence: r.get(3)?,
                    cached_at: r.get(4)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

/// Persists a positive or negative (`bbl = None`) NYC GeoSearch lookup in `geocode_cache`.
pub fn put_geocode_cache(conn: &Connection, entry: &GeocodeCacheEntry) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO geocode_cache (norm_query, bbl, bin, confidence, cached_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            entry.norm_query,
            entry.bbl,
            entry.bin,
            entry.confidence,
            entry.cached_at,
        ],
    )?;
    Ok(())
}

/// Loads all currently active (`is_active = 1`) open listings grouped by 10-digit parent `bbl`.
pub fn load_active_listings_by_bbl(conn: &Connection) -> Result<HashMap<String, Vec<OpenListing>>> {
    let mut stmt = conn.prepare(
        "SELECT listing_id, source, listing_type, bbl, bldg_id, address, unit,
                bedrooms, monthly_rent, summary, url, deadline,
                first_seen_at, last_seen_at, is_active
         FROM open_listings
         WHERE is_active = 1
         ORDER BY monthly_rent ASC NULLS LAST, source ASC, listing_id ASC",
    )?;
    let rows = stmt.query_map([], map_open_listing_row)?;
    let mut map: HashMap<String, Vec<OpenListing>> = HashMap::new();
    for r in rows {
        let item = r?;
        map.entry(item.bbl.clone()).or_default().push(item);
    }
    Ok(map)
}

/// Loads all currently active (`is_active = 1`) open listings grouped by sub-parent `bldg_id`.
pub fn load_active_listings_by_bldg(
    conn: &Connection,
) -> Result<HashMap<String, Vec<OpenListing>>> {
    let mut stmt = conn.prepare(
        "SELECT listing_id, source, listing_type, bbl, bldg_id, address, unit,
                bedrooms, monthly_rent, summary, url, deadline,
                first_seen_at, last_seen_at, is_active
         FROM open_listings
         WHERE is_active = 1
         ORDER BY monthly_rent ASC NULLS LAST, source ASC, listing_id ASC",
    )?;
    let rows = stmt.query_map([], map_open_listing_row)?;
    let mut map: HashMap<String, Vec<OpenListing>> = HashMap::new();
    for r in rows {
        let item = r?;
        map.entry(item.bldg_id.clone()).or_default().push(item);
    }
    Ok(map)
}

/// Loads historical (`is_active = 0`) listings with known `monthly_rent`, grouped by `bldg_id`
/// and ordered newest-first (`last_seen_at DESC`) for Priority-2 "last seen" rent ranges.
pub fn load_inactive_listings_by_bldg(
    conn: &Connection,
) -> Result<HashMap<String, Vec<OpenListing>>> {
    let mut stmt = conn.prepare(
        "SELECT listing_id, source, listing_type, bbl, bldg_id, address, unit,
                bedrooms, monthly_rent, summary, url, deadline,
                first_seen_at, last_seen_at, is_active
         FROM open_listings
         WHERE is_active = 0 AND monthly_rent IS NOT NULL AND monthly_rent > 0
         ORDER BY last_seen_at DESC, monthly_rent ASC",
    )?;
    let rows = stmt.query_map([], map_open_listing_row)?;
    let mut map: HashMap<String, Vec<OpenListing>> = HashMap::new();
    for r in rows {
        let item = r?;
        map.entry(item.bldg_id.clone()).or_default().push(item);
    }
    Ok(map)
}

/// Batch-upserts official NYC ZIP-code rent benchmarks (`zip_rent_benchmarks`).
pub fn upsert_zip_rent_benchmarks(conn: &mut Connection, rows: &[ZipRentBenchmark]) -> Result<()> {
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT OR REPLACE INTO zip_rent_benchmarks (
                zip, rent_studio, rent_1br, rent_2br, rent_3br, source, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        for z in rows {
            stmt.execute(params![
                z.zip,
                z.rent_studio,
                z.rent_1br,
                z.rent_2br,
                z.rent_3br,
                z.source,
                z.updated_at,
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Loads all `zip_rent_benchmarks` keyed by 5-digit `zip`.
pub fn load_zip_rent_benchmarks(conn: &Connection) -> Result<HashMap<String, ZipRentBenchmark>> {
    let mut stmt = conn.prepare(
        "SELECT zip, rent_studio, rent_1br, rent_2br, rent_3br, source, updated_at
         FROM zip_rent_benchmarks",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(ZipRentBenchmark {
            zip: r.get(0)?,
            rent_studio: r.get(1)?,
            rent_1br: r.get(2)?,
            rent_2br: r.get(3)?,
            rent_3br: r.get(4)?,
            source: r.get(5)?,
            updated_at: r.get(6)?,
        })
    })?;
    let mut map = HashMap::with_capacity(256);
    for r in rows {
        let item = r?;
        map.insert(item.zip.clone(), item);
    }
    Ok(map)
}

/// Fast single-transaction batch updater for `bbl_lots` coordinates & neighborhood (`(bbl, lat, lon, neighborhood)`).
pub fn update_lot_geo_batch(
    conn: &mut Connection,
    rows: &[(String, Option<f64>, Option<f64>, Option<String>)],
) -> Result<()> {
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "UPDATE bbl_lots
             SET lat          = COALESCE(?2, lat),
                 lon          = COALESCE(?3, lon),
                 neighborhood = COALESCE(?4, neighborhood)
             WHERE bbl = ?1",
        )?;
        for (bbl, lat, lon, nbhd) in rows {
            stmt.execute(params![bbl, lat, lon, nbhd])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Fast single-transaction batch updater for `bbl_lots` closest MTA subway & 0.5-mile line bitmask
/// (`(bbl, subway_mask, subway_station, subway_dist_mi)`).
pub fn update_lot_subway_batch(
    conn: &mut Connection,
    rows: &[(String, u32, String, f64)],
) -> Result<()> {
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "UPDATE bbl_lots
             SET subway_mask    = ?2,
                 subway_station = ?3,
                 subway_dist_mi = ?4
             WHERE bbl = ?1",
        )?;
        for (bbl, mask, station, dist_mi) in rows {
            stmt.execute(params![bbl, i64::from(*mask), station, dist_mi])?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn map_open_listing_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<OpenListing> {
    Ok(OpenListing {
        listing_id: r.get(0)?,
        source: r.get(1)?,
        listing_type: r.get(2)?,
        bbl: r.get(3)?,
        bldg_id: r.get(4)?,
        address: r.get(5)?,
        unit: r.get(6)?,
        bedrooms: r.get(7)?,
        monthly_rent: r.get(8)?,
        summary: r.get(9)?,
        url: r.get(10)?,
        deadline: r.get(11)?,
        first_seen_at: r.get(12)?,
        last_seen_at: r.get(13)?,
        is_active: r.get::<_, i64>(14)? != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_schema_init_and_roundtrip() -> Result<()> {
        let mut conn = open_in_memory()?;
        let lot = BblLot {
            bbl: "5005950015".to_string(),
            borough: 5,
            block: 595,
            lot: 15,
            zipcode: "10301".to_string(),
            city: "STATEN ISLAND".to_string(),
            dhcr_building_count: 2,
            pluto_units_res: Some(24),
            pluto_units_total: Some(24),
            year_built: Some(1952),
            owner_name: Some("ARLO GARDENS LLC".to_string()),
            lat: Some(40.6184),
            lon: Some(-74.0932),
            neighborhood: Some("Grymes Hill".to_string()),
            updated_at: "2026-12-02T00:00:00Z".to_string(),
        };
        let b1 = Building {
            bldg_id: "5005950015-01".to_string(),
            bbl: "5005950015".to_string(),
            borough: 5,
            hpd_building_id: None,
            bin: None,
            house_num1: "6 TO 14".to_string(),
            street1: "ARLO RD".to_string(),
            primary_address: "6 TO 14 ARLO RD".to_string(),
            secondary_address: None,
            zipcode: "10301".to_string(),
            status1: "MULTIPLE DWELLING A".to_string(),
            status2: Some("GARDEN COMPLEX".to_string()),
            status3: None,
            status_flags: 256,
            residential_units: Some(12),
            stories: Some(2),
            year_built: Some(1952),
            owner_name: None,
        };
        upsert_dhcr_borough(&mut conn, &[lot], &[b1])?;
        let bbls = load_all_bbls(&conn)?;
        assert!(bbls.contains("5005950015"));

        // Verify geocode_cache positive + negative hits
        assert!(get_geocode_cache(&conn, "6 ARLO RD|5")?.is_none());
        put_geocode_cache(
            &conn,
            &GeocodeCacheEntry {
                norm_query: "6 ARLO RD|5".to_string(),
                bbl: Some("5005950015".to_string()),
                bin: Some("5015000".to_string()),
                confidence: Some(0.95),
                cached_at: "2026-12-02T00:00:00Z".to_string(),
            },
        )?;
        assert_eq!(
            get_geocode_cache(&conn, "6 ARLO RD|5")?.and_then(|e| e.bbl),
            Some("5005950015".to_string())
        );

        // Verify open_listings upsert + stale deactivation per source
        let listing = OpenListing {
            listing_id: "lot-100".to_string(),
            source: "housing_connect".to_string(),
            listing_type: "lottery".to_string(),
            bbl: "5005950015".to_string(),
            bldg_id: "5005950015-01".to_string(),
            address: "6 TO 14 ARLO RD".to_string(),
            unit: Some("Lottery #100".to_string()),
            bedrooms: Some(1.0),
            monthly_rent: Some(1450),
            summary: Some("1 BR · 60% AMI".to_string()),
            url: "https://housingconnect.nyc.gov/PublicWeb/details/100".to_string(),
            deadline: Some("2027-01-15".to_string()),
            first_seen_at: "2026-12-02T00:00:00Z".to_string(),
            last_seen_at: "2026-12-02T00:00:00Z".to_string(),
            is_active: true,
        };
        upsert_open_listings_for_source(&mut conn, "housing_connect", &[listing])?;
        let by_bbl = load_active_listings_by_bbl(&conn)?;
        assert_eq!(by_bbl["5005950015"].len(), 1);

        // Empty refresh deactivates stale rows for that source while preserving historical rent
        upsert_open_listings_for_source(&mut conn, "housing_connect", &[])?;
        assert!(load_active_listings_by_bbl(&conn)?.is_empty());
        let inactive = load_inactive_listings_by_bldg(&conn)?;
        assert_eq!(inactive["5005950015-01"][0].monthly_rent, Some(1450));

        // Verify zip_rent_benchmarks roundtrip
        upsert_zip_rent_benchmarks(
            &mut conn,
            &[ZipRentBenchmark {
                zip: "10301".into(),
                rent_studio: Some(1680),
                rent_1br: Some(1890),
                rent_2br: Some(2290),
                rent_3br: Some(2880),
                source: "HUD_SAFMR_2025".into(),
                updated_at: "2026-12-02T00:00:00Z".into(),
            }],
        )?;
        let zb = load_zip_rent_benchmarks(&conn)?;
        assert_eq!(zb["10301"].rent_1br, Some(1890));

        // Verify update_lot_subway_batch roundtrip
        update_lot_subway_batch(
            &mut conn,
            &[(
                "5005950015".to_string(),
                1u32 << 23,
                "Tompkinsville".to_string(),
                0.42,
            )],
        )?;
        let (smask, sstation, sdist): (i64, Option<String>, Option<f64>) = conn.query_row(
            "SELECT subway_mask, subway_station, subway_dist_mi FROM bbl_lots WHERE bbl = '5005950015'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        assert_eq!(smask as u32, 1u32 << 23);
        assert_eq!(sstation.as_deref(), Some("Tompkinsville"));
        assert!((sdist.unwrap() - 0.42).abs() < 1e-6);
        Ok(())
    }
}
