use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

use nyc_rs_index::db::DEFAULT_DB_PATH;

#[derive(Debug, Parser)]
#[command(
    name = "nyc-rs-index",
    version,
    about = "100% Rust NYC Rent-Stabilized Building Livability Index pipeline & server"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Discover, download, and parse the 5-borough DHCR Rent-Stabilized PDF lists into SQLite.
    SyncDhcr {
        #[arg(long, default_value = DEFAULT_DB_PATH)]
        db: PathBuf,
        #[arg(long, default_value = "data/raw/pdfs")]
        pdf_dir: PathBuf,
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Ingest official NYC Open Data HPD buildings, violations, complaints, and bedbug filings.
    SyncHpd {
        #[arg(long, default_value = DEFAULT_DB_PATH)]
        db: PathBuf,
        #[arg(long, default_value_t = 2020)]
        since_year: u16,
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Sync active NYC rental & Housing Connect lottery listings matched to rent-stabilized BBLs.
    SyncListings {
        #[arg(long, default_value = DEFAULT_DB_PATH)]
        db: PathBuf,
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Sync official NY State Open Data MTA Subway Stations (`39hk-dx4f`) into `bbl_lots`.
    SyncSubway {
        #[arg(long, default_value = DEFAULT_DB_PATH)]
        db: PathBuf,
    },
    /// Compute 0-100 Livability Scores, A-F grades, and rankings for all rent-stabilized buildings.
    Score {
        #[arg(long, default_value = DEFAULT_DB_PATH)]
        db: PathBuf,
    },
    /// Export compact edge-optimized JSON shards (`meta.json`, `<boro>.json`, `details/<hex>.json`).
    Export {
        #[arg(long, default_value = DEFAULT_DB_PATH)]
        db: PathBuf,
        #[arg(long, default_value = "web/data")]
        out_dir: PathBuf,
    },
    /// Run the full end-to-end refresh (`sync-dhcr` -> `sync-hpd` -> `sync-listings` -> `score` -> `export`).
    Refresh {
        #[arg(long, default_value = DEFAULT_DB_PATH)]
        db: PathBuf,
        #[arg(long, default_value = "data/raw/pdfs")]
        pdf_dir: PathBuf,
        #[arg(long, default_value = "web/data")]
        out_dir: PathBuf,
        #[arg(long, default_value_t = 2020)]
        since_year: u16,
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Serve `web/` locally over HTTP on `127.0.0.1:<port>` for preview and QA.
    Serve {
        #[arg(long, default_value = "web")]
        web_dir: PathBuf,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 18421)]
        port: u16,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Commands::SyncDhcr { db, pdf_dir, force } => {
            nyc_rs_index::dhcr::sync_dhcr(&db, &pdf_dir, force)?;
        }
        Commands::SyncHpd {
            db,
            since_year,
            force,
        } => {
            nyc_rs_index::hpd::sync_hpd(&db, since_year, force)?;
        }
        Commands::SyncListings { db, force } => {
            nyc_rs_index::listings::sync_listings(&db, force)?;
        }
        Commands::SyncSubway { db } => {
            nyc_rs_index::hpd::sync_subway(&db)?;
        }
        Commands::Score { db } => {
            nyc_rs_index::scoring::score_all(&db)?;
        }
        Commands::Export { db, out_dir } => {
            nyc_rs_index::export::export_all(&db, &out_dir)?;
        }
        Commands::Refresh {
            db,
            pdf_dir,
            out_dir,
            since_year,
            force,
        } => {
            nyc_rs_index::dhcr::sync_dhcr(&db, &pdf_dir, force)?;
            nyc_rs_index::hpd::sync_hpd(&db, since_year, force)?;
            nyc_rs_index::hpd::sync_subway(&db)?;
            nyc_rs_index::listings::sync_listings(&db, force)?;
            nyc_rs_index::scoring::score_all(&db)?;
            nyc_rs_index::export::export_all(&db, &out_dir)?;
        }
        Commands::Serve {
            web_dir,
            host,
            port,
        } => {
            nyc_rs_index::server::serve(&web_dir, &host, port)?;
        }
    }
    Ok(())
}
