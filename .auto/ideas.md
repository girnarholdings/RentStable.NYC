# GrowthHack Optimization Log & Hypotheses (`nyc-rs-index`)

Target metrics (`.auto/measure.sh`, release build on full 5-borough 8.6M-row SQLite DB):
- `score_ms` (lower is better)
- `export_ms` (lower is better)
- `total_borough_br_bytes` / `max_borough_br_bytes` (target every borough `< 300 KB` Brotli q=6)
- `max_detail_bucket_br_bytes` / `total_detail_br_bytes` (compact edge-cacheable detail shards)

All iterations preserve the exact `SCHEMA.md` JSON contract and pass `.auto/checks.sh`.

## Measured Results Ledger

| Iteration | Changes | `score_ms` | `export_ms` | `total_borough_br_bytes` | `max_borough_br_bytes` | `max_detail_bucket_br_bytes` | `total_detail_br_bytes` | Status |
|---|---|---:|---:|---:|---:|---:|---:|---|
| Baseline (Run 0) | Sequential SQLite scans, `String` per-row allocs, `score DESC` shard order, caps 50/15/15/5 (180c) | 21,457 | 15,467 | 938,471 | 321,505 | 142,936 | 28,013,240 | PASS |
| Iter 1 | Parallel WAL table scans (`rayon::join`), zero-copy `col_str` + `u64` BBL/apt/cat hashing, `(zip,bbl,id)` sort, caps 20/8/8/2 (120c), closed-vs-open calibration | 14,271 (-33.5%) | 5,848 (-62.2%) | 837,717 (-10.7%) | 289,365 (<300 KB) | 99,623 (-30.3%) | 20,535,809 (-26.7%) | PASS |
| Iter 2 | Single-pass zero-alloc ASCII word scanner for `classify_violation_desc` (~15-20x faster), 8-way skewed PK-sharded parallel WAL readers (`rayon`) for 4.0M violations + 3.8M complaints, `(bbl,id)` optimal Brotli sort, crisp drawer caps 12/6/6/2 (100c) | **1,984 (-90.8% / 10.8x)** | **3,397 (-78.0% / 4.6x)** | **833,689 (-11.2%)** | **287,459 (280.7 KB)** | **86,093 (-39.8%)** | **17,096,655 (-39.0%)** | PASS |

## Future Ideas (if further scaling is ever needed)
- **512 detail buckets (`000`..`1ff`)**: Halves `max_detail_bucket_br_bytes` to ~43 KB if `SCHEMA.md` contract ever moves from 2-hex to 9-bit prefix.
- **Pre-compressed `.br` sidecar emission**: Optional build-time Brotli sidecars if serving from an origin that lacks edge compression (Cloudflare Pages compresses JSON with Brotli automatically at the edge).
- **Columnar TypedArray binary shards**: Would shrink borough shards another ~25% at the cost of human-readable JSON contract.
