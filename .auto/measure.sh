#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

DB_PATH="${DB_PATH:-data/nyc_rs.db}"
DATA_DIR="${DATA_DIR:-web/data}"

# Build optimized release binary first (excluded from runtime timing)
cargo build --release --quiet

BIN="target/release/nyc-rs-index"

# Measure score_ms
t0=$(python3 -c 'import time; print(int(time.perf_counter() * 1000))')
"$BIN" score --db "$DB_PATH" >/dev/null 2>&1
t1=$(python3 -c 'import time; print(int(time.perf_counter() * 1000))')
score_ms=$((t1 - t0))

# Measure export_ms
t2=$(python3 -c 'import time; print(int(time.perf_counter() * 1000))')
"$BIN" export --db "$DB_PATH" --out-dir "$DATA_DIR" >/dev/null 2>&1
t3=$(python3 -c 'import time; print(int(time.perf_counter() * 1000))')
export_ms=$((t3 - t2))

echo "METRIC score_ms=${score_ms}"
echo "METRIC export_ms=${export_ms}"

# Measure Brotli (quality=6, Cloudflare edge compression) byte sizes & listing totals
python3 - "$DATA_DIR" <<'PY'
import brotli, json, os, sys

data_dir = sys.argv[1]
boros = ("mn.json", "bx.json", "bk.json", "qn.json", "si.json")

total_boro_br = 0
max_boro_br = 0
total_boro_raw = 0
total_rows = 0
rent_cov = 0
geo_cov = 0
nbhd_cov = 0
subway_cov = 0
for name in boros:
    raw = open(os.path.join(data_dir, name), "rb").read()
    comp = brotli.compress(raw, quality=6)
    total_boro_raw += len(raw)
    total_boro_br += len(comp)
    max_boro_br = max(max_boro_br, len(comp))
    shard = json.loads(raw)
    for r in shard.get("rows", []):
        total_rows += 1
        if len(r) >= 20:
            if r[16] != 0:
                rent_cov += 1
            if r[17] != 0:
                nbhd_cov += 1
            if r[18] != 0 and r[19] != 0:
                geo_cov += 1
        if len(r) >= 22 and r[21] != 0:
            subway_cov += 1

meta_raw = open(os.path.join(data_dir, "meta.json"), "rb").read()
meta_br = len(brotli.compress(meta_raw, quality=6))
meta = json.loads(meta_raw)

details_dir = os.path.join(data_dir, "details")
max_detail_br = 0
total_detail_br = 0
for i in range(256):
    p = os.path.join(details_dir, f"{i:02x}.json")
    raw = open(p, "rb").read()
    comp = brotli.compress(raw, quality=6)
    sz = len(comp)
    total_detail_br += sz
    if sz > max_detail_br:
        max_detail_br = sz

pct = lambda n: round(100.0 * n / total_rows, 2) if total_rows else 0.0
print(f"METRIC total_borough_br_bytes={total_boro_br}")
print(f"METRIC max_borough_br_bytes={max_boro_br}")
print(f"METRIC total_borough_raw_bytes={total_boro_raw}")
print(f"METRIC meta_br_bytes={meta_br}")
print(f"METRIC max_detail_bucket_br_bytes={max_detail_br}")
print(f"METRIC total_detail_br_bytes={total_detail_br}")
print(f"METRIC open_listings_count={meta.get('totals', {}).get('open_listings_count', 0)}")
print(f"METRIC buildings_with_listings={meta.get('totals', {}).get('buildings_with_listings', 0)}")
print(f"METRIC rent_coverage_pct={pct(rent_cov)}")
print(f"METRIC geo_coverage_pct={pct(geo_cov)}")
print(f"METRIC nbhd_coverage_pct={pct(nbhd_cov)}")
print(f"METRIC subway_coverage_pct={pct(subway_cov)}")
PY
