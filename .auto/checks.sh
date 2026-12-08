#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

DB_PATH="${DB_PATH:-data/nyc_rs.db}"
DATA_DIR="${DATA_DIR:-web/data}"

echo "[checks] 1/3 running cargo test..."
cargo test --quiet

echo "[checks] 2/3 verifying SQLite integrity, 5-borough coverage, and score invariants..."
python3 - "$DB_PATH" <<'PY'
import math, os, re, sqlite3, sys

db_path = sys.argv[1]
assert os.path.isfile(db_path), f"SQLite DB not found at {db_path}"

conn = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
cur = conn.cursor()

# 1. Integrity check
integrity = cur.execute("PRAGMA integrity_check;").fetchall()
assert integrity == [("ok",)], f"SQLite integrity check failed: {integrity}"

# 2. All 5 boroughs non-zero across lots, buildings, scores
for table in ("bbl_lots", "buildings", "building_scores"):
    rows = dict(cur.execute(f"SELECT borough, COUNT(*) FROM {table} GROUP BY borough").fetchall())
    for b in (1, 2, 3, 4, 5):
        cnt = rows.get(b, 0)
        assert cnt > 0, f"Table {table} has 0 rows for borough {b}"

# 3. Every building is scored
bldg_count = cur.execute("SELECT COUNT(*) FROM buildings").fetchone()[0]
score_count = cur.execute("SELECT COUNT(*) FROM building_scores").fetchone()[0]
assert bldg_count > 0, "buildings table is empty"
assert score_count == bldg_count, f"score_count ({score_count}) != bldg_count ({bldg_count})"

# 4. Real HPD datasets & unit hierarchy non-zero
for table in ("hpd_violations", "hpd_complaints", "hpd_bedbugs", "units"):
    cnt = cur.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0]
    assert cnt > 0, f"Table {table} is empty (expected real NYC Open Data rows)"

# 5. Zero null/empty addresses and valid 10-digit BBLs
bad_addr = cur.execute(
    "SELECT COUNT(*) FROM buildings WHERE primary_address IS NULL OR trim(primary_address) = ''"
).fetchone()[0]
assert bad_addr == 0, f"Found {bad_addr} buildings with null/empty primary_address"

bad_bbl = cur.execute(
    "SELECT COUNT(*) FROM bbl_lots WHERE length(bbl) != 10 OR bbl GLOB '*[^0-9]*'"
).fetchone()[0]
assert bad_bbl == 0, f"Found {bad_bbl} malformed BBLs"

# 6. Score bounds, no NaN/Inf, valid grades, realistic spread, ranks > 0
grade_counts = {}
for (
    bldg_id, score, grade, p_heat, p_pests, p_haz, p_pers, eff_u, b_rank, c_rank
) in cur.execute(
    """SELECT bldg_id, score, grade, penalty_heat, penalty_pests, penalty_hazards,
              penalty_persistence, effective_units, borough_rank, city_rank
       FROM building_scores"""
):
    for name, val in (
        ("score", score),
        ("penalty_heat", p_heat),
        ("penalty_pests", p_pests),
        ("penalty_hazards", p_haz),
        ("penalty_persistence", p_pers),
    ):
        assert isinstance(val, (int, float)) and math.isfinite(val), f"{bldg_id}: non-finite {name}={val}"
    assert 0.0 <= score <= 100.0, f"{bldg_id}: score out of bounds: {score}"
    assert 0.0 <= p_heat <= 30.0, f"{bldg_id}: penalty_heat out of bounds: {p_heat}"
    assert 0.0 <= p_pests <= 30.0, f"{bldg_id}: penalty_pests out of bounds: {p_pests}"
    assert 0.0 <= p_haz <= 25.0, f"{bldg_id}: penalty_hazards out of bounds: {p_haz}"
    assert 0.0 <= p_pers <= 15.0, f"{bldg_id}: penalty_persistence out of bounds: {p_pers}"
    assert grade in ("A", "B", "C", "D", "F"), f"{bldg_id}: invalid grade {grade}"
    assert eff_u > 0, f"{bldg_id}: effective_units must be > 0"
    assert b_rank > 0 and c_rank > 0, f"{bldg_id}: missing rank ({b_rank}, {c_rank})"
    grade_counts[grade] = grade_counts.get(grade, 0) + 1

assert len(grade_counts) >= 3, f"Unrealistic grade distribution (need >= 3 grades): {grade_counts}"
max_share = max(grade_counts.values()) / score_count
assert max_share < 0.98, f"Suspiciously uniform grade distribution ({max_share:.1%}): {grade_counts}"

# 7. Open listings integrity & HAS_OPEN_LISTING (1024) bit consistency
active_listings = cur.execute(
    "SELECT source, listing_id, listing_type, bbl, bldg_id, url FROM open_listings WHERE is_active = 1"
).fetchall()
active_listing_bldgs = set()
for src, lid, ltype, bbl, bldg_id, url in active_listings:
    assert src and lid, f"Empty source/listing_id in open_listings"
    assert ltype in ("lottery", "rental"), f"Invalid listing_type {ltype} for {src}/{lid}"
    assert url.startswith("https://"), f"Non-HTTPS listing URL for {src}/{lid}: {url}"
    active_listing_bldgs.add(bldg_id)

flagged_bldgs = {
    r[0]
    for r in cur.execute("SELECT bldg_id FROM building_scores WHERE (flags & 1024) != 0")
}
assert flagged_bldgs == active_listing_bldgs, (
    f"HAS_OPEN_LISTING flag mismatch in DB: flagged={len(flagged_bldgs)} vs active_listings_bldgs={len(active_listing_bldgs)}"
)

# 8. v0.3 ZIP rent benchmarks + lot geo/neighborhood coverage
zip_bench_cnt = cur.execute("SELECT COUNT(*) FROM zip_rent_benchmarks").fetchone()[0]
assert zip_bench_cnt >= 100, f"Expected >= 100 NYC zip_rent_benchmarks rows, found {zip_bench_cnt}"

lot_total = cur.execute("SELECT COUNT(*) FROM bbl_lots").fetchone()[0]
lot_geo = cur.execute(
    "SELECT COUNT(*) FROM bbl_lots WHERE lat BETWEEN 40.4 AND 41.0 AND lon BETWEEN -74.3 AND -73.6"
).fetchone()[0]
lot_nbhd = cur.execute(
    "SELECT COUNT(*) FROM bbl_lots WHERE neighborhood IS NOT NULL AND trim(neighborhood) != ''"
).fetchone()[0]
lot_subway = cur.execute(
    "SELECT COUNT(*) FROM bbl_lots WHERE subway_mask > 0 AND subway_mask < 16777216 AND subway_station IS NOT NULL AND trim(subway_station) != ''"
).fetchone()[0]
assert lot_geo / lot_total >= 0.95, f"Low lot lat/lon coverage: {lot_geo}/{lot_total} ({lot_geo/lot_total:.1%})"
assert lot_nbhd / lot_total >= 0.95, f"Low lot neighborhood coverage: {lot_nbhd}/{lot_total} ({lot_nbhd/lot_total:.1%})"
assert lot_subway / lot_geo >= 0.99, f"Low lot subway coverage among geo-coded lots: {lot_subway}/{lot_geo} ({lot_subway/lot_geo:.1%})"

print(
    f"[checks] SQLite OK: {bldg_count} scored buildings, "
    f"{len(active_listings)} active open listings across {len(active_listing_bldgs)} buildings, "
    f"{zip_bench_cnt} ZIP rent benchmarks, geo={lot_geo}/{lot_total} ({lot_geo/lot_total:.1%}), "
    f"nbhd={lot_nbhd}/{lot_total} ({lot_nbhd/lot_total:.1%}), "
    f"subway={lot_subway}/{lot_geo} ({lot_subway/lot_geo:.1%}), "
    f"grades={dict(sorted(grade_counts.items()))}"
)
PY

echo "[checks] 3/3 verifying exported JSON shards in ${DATA_DIR}..."
python3 - "$DATA_DIR" <<'PY'
import json, math, os, sys

data_dir = sys.argv[1]

def strict_loads(path):
    def reject_const(c):
        raise ValueError(f"Non-standard JSON constant {c} in {path}")
    with open(path, "r", encoding="utf-8") as f:
        return json.load(f, parse_constant=reject_const)

def detail_bucket_hex(bbl: str) -> str:
    h = 0x811c9dc5
    for ch in bbl:
        h ^= ord(ch)
        h = (h * 0x01000193) & 0xFFFFFFFF
    folded = (h ^ (h >> 8) ^ (h >> 16) ^ (h >> 24)) & 0xFF
    return f"{folded:02x}"

# Verify FNV-1a test vectors match SCHEMA.md
assert detail_bucket_hex("1015380021") == "51"
assert detail_bucket_hex("5005950015") == "d6"
assert detail_bucket_hex("3013610043") == "cc"

meta_path = os.path.join(data_dir, "meta.json")
assert os.path.isfile(meta_path), f"Missing {meta_path}"
meta = strict_loads(meta_path)

boros = ("mn", "bx", "bk", "qn", "si")
assert set(meta["boroughs"].keys()) == set(boros), f"Unexpected boroughs: {meta['boroughs'].keys()}"

expected_cols = [
    "id", "bbl", "addr", "addr2", "zip", "units", "score",
    "grade", "flags", "open_c", "heat", "pests", "bedbugs", "lot_bldgs",
    "rent_min", "rent_max", "rent_source", "nbhd_idx", "lat_e4", "lon_e4", "beds_mask", "subway_mask"
]

total_rows = 0
all_bbls_in_shards = set()
shard_flagged_bldgs = set()
meta_listings_sum = 0
meta_bldg_listings_sum = 0
rent_covered = 0
geo_covered = 0
nbhd_covered = 0
subway_covered = 0

for code in boros:
    bmeta = meta["boroughs"][code]
    assert bmeta["buildings"] > 0, f"Borough {code} has 0 buildings in meta.json"
    meta_listings_sum += bmeta.get("open_listings_count", 0)
    meta_bldg_listings_sum += bmeta.get("buildings_with_listings", 0)
    shard_path = os.path.join(data_dir, f"{code}.json")
    assert os.path.isfile(shard_path), f"Missing {shard_path}"
    shard = strict_loads(shard_path)
    assert shard["boro"] == code
    assert shard["columns"] == expected_cols, f"Column mismatch in {code}.json"
    nbhds = shard.get("neighborhoods")
    assert isinstance(nbhds, list) and len(nbhds) >= 2 and nbhds[0] == "", (
        f"Invalid neighborhoods table in {code}.json (len={len(nbhds) if isinstance(nbhds, list) else None})"
    )
    rows = shard["rows"]
    assert len(rows) == bmeta["buildings"], f"Row count mismatch for {code}: {len(rows)} vs {bmeta['buildings']}"
    total_rows += len(rows)
    for r in rows:
        assert isinstance(r, list) and len(r) == 22, f"Bad row len in {code}.json: {len(r)}"
        (
            bldg_id, bbl, addr, addr2, z, units, score, grade, flg,
            open_c, heat, pests, bedbugs, lot_bldgs,
            rent_min, rent_max, rent_src, nbhd_idx, lat_e4, lon_e4, beds_mask, subway_mask
        ) = r
        assert bldg_id and len(bbl) == 10 and bbl.isdigit()
        assert isinstance(addr, str) and addr.strip() != "", f"Empty addr for {bldg_id}"
        assert isinstance(score, (int, float)) and 0.0 <= score <= 100.0
        assert grade in ("A", "B", "C", "D", "F")
        assert lot_bldgs >= 1
        assert rent_src in (0, 1, 2, 3), f"Bad rent_source {rent_src} for {bldg_id}"
        assert isinstance(beds_mask, int) and 0 <= beds_mask <= 15, f"Bad beds_mask {beds_mask} for {bldg_id}"
        assert isinstance(subway_mask, int) and 0 <= subway_mask < (1 << 24), f"Bad subway_mask {subway_mask} for {bldg_id}"
        if rent_src == 3:
            assert beds_mask == 6, f"Expected ZIP benchmark beds_mask=6 on {bldg_id}, got {beds_mask}"
        if rent_src != 0:
            assert 0 < rent_min <= rent_max <= 50000, f"Bad rent range {rent_min}..{rent_max} for {bldg_id}"
            rent_covered += 1
        else:
            assert rent_min == 0 and rent_max == 0
        assert 0 <= nbhd_idx < len(nbhds), f"nbhd_idx out of range for {bldg_id}"
        if nbhd_idx > 0:
            nbhd_covered += 1
        if lat_e4 != 0 or lon_e4 != 0:
            assert 404000 <= lat_e4 <= 410000 and -743000 <= lon_e4 <= -736000, (
                f"Out-of-bounds NYC coords ({lat_e4}, {lon_e4}) for {bldg_id}"
            )
            geo_covered += 1
        if subway_mask > 0:
            subway_covered += 1
        if (flg & 1024) != 0:
            shard_flagged_bldgs.add(bldg_id)
        all_bbls_in_shards.add(bbl)

assert total_rows == meta["totals"]["buildings"], f"Total row mismatch: {total_rows} vs {meta['totals']['buildings']}"
assert meta_listings_sum == meta["totals"].get("open_listings_count", 0), "meta open_listings_count mismatch"
assert meta_bldg_listings_sum == meta["totals"].get("buildings_with_listings", 0), "meta buildings_with_listings mismatch"
assert rent_covered / total_rows >= 0.95, f"Low shard rent coverage: {rent_covered}/{total_rows}"
assert geo_covered / total_rows >= 0.95, f"Low shard geo coverage: {geo_covered}/{total_rows}"
assert nbhd_covered / total_rows >= 0.95, f"Low shard neighborhood coverage: {nbhd_covered}/{total_rows}"
assert subway_covered / geo_covered >= 0.99, f"Low shard subway coverage: {subway_covered}/{geo_covered}"

details_dir = os.path.join(data_dir, "details")
assert os.path.isdir(details_dir), f"Missing {details_dir}"
detail_bbls = set()
detail_bldgs = 0
detail_listing_bldgs = set()
detail_listing_items = 0
for i in range(256):
    hex_name = f"{i:02x}"
    p = os.path.join(details_dir, f"{hex_name}.json")
    assert os.path.isfile(p), f"Missing detail shard {p}"
    bucket = strict_loads(p)
    assert isinstance(bucket, dict)
    for bbl, lot in bucket.items():
        assert detail_bucket_hex(bbl) == hex_name, f"BBL {bbl} in wrong bucket {hex_name}"
        assert lot["bbl"] == bbl
        assert len(lot["buildings"]) >= 1
        if "lat" in lot or "lon" in lot:
            assert 40.4 <= lot["lat"] <= 41.0 and -74.3 <= lot["lon"] <= -73.6, f"Bad lot lat/lon on {bbl}"
        cs = lot.get("closest_subway")
        if cs is not None:
            assert cs.get("station") and isinstance(cs.get("lines"), list) and len(cs["lines"]) >= 1, f"Bad closest_subway on {bbl}: {cs}"
            assert 0.0 <= cs["dist_mi"] <= 15.0 and cs["walk_min"] >= 1, f"Bad subway dist/walk on {bbl}: {cs}"
        detail_bbls.add(bbl)
        for b in lot["buildings"]:
            detail_bldgs += 1
            assert b["hpd_url"].startswith("https://hpdonline.nyc.gov/"), f"Bad hpd_url: {b['hpd_url']}"
            assert 0.0 <= b["score"] <= 100.0
            assert b["grade"] in ("A", "B", "C", "D", "F")
            bd = b["breakdown"]
            hs = bd["heat_score"]
            ps = bd["pest_score"]
            hz = bd["hazard_score"]
            rs = bd["responsiveness_score"]
            for k, val in (("heat_score", hs), ("pest_score", ps), ("hazard_score", hz), ("responsiveness_score", rs)):
                assert 0.0 <= val <= 10.0, f"Pillar {k}={val} out of 0..=10 on {b['id']}"
            recon = 3.0 * hs + 3.0 * ps + 2.5 * hz + 1.5 * rs
            assert abs(recon - b["score"]) <= 1.0, (
                f"Pillar sum mismatch on {b['id']}: recon={recon:.2f} vs score={b['score']}"
            )
            rest = b.get("rent_estimate")
            if rest is not None:
                assert 0 < rest["min"] <= rest["max"] <= 50000, f"Bad rent_estimate on {b['id']}: {rest}"
                assert rest["source"] in ("live", "last_seen", "zip_est"), f"Bad rent source on {b['id']}: {rest}"
            olist = b.get("open_listings") or []
            if olist:
                detail_listing_bldgs.add(b["id"])
                detail_listing_items += len(olist)
                for item in olist:
                    assert item.get("id") and item.get("source"), f"Bad listing entry on {b['id']}"
                    assert item.get("kind") in ("lottery", "rental"), f"Bad listing kind on {b['id']}: {item.get('kind')}"
                    assert str(item.get("url", "")).startswith("https://"), f"Bad listing url on {b['id']}: {item.get('url')}"

assert detail_bbls == all_bbls_in_shards, (
    f"BBL mismatch between borough shards ({len(all_bbls_in_shards)}) and detail buckets ({len(detail_bbls)})"
)
assert detail_bldgs == total_rows, (
    f"Building mismatch between borough shards ({total_rows}) and detail buckets ({detail_bldgs})"
)
assert shard_flagged_bldgs == detail_listing_bldgs, (
    f"HAS_OPEN_LISTING mismatch between borough shards ({len(shard_flagged_bldgs)}) and detail buckets ({len(detail_listing_bldgs)})"
)
assert len(detail_listing_bldgs) == meta["totals"].get("buildings_with_listings", 0), (
    f"buildings_with_listings mismatch: details={len(detail_listing_bldgs)} vs meta={meta['totals'].get('buildings_with_listings')}"
)

print(
    f"[checks] Shards OK: {total_rows} buildings, {len(detail_bbls)} lots, "
    f"{detail_listing_items} open listings on {len(detail_listing_bldgs)} buildings, "
    f"rent={rent_covered/total_rows:.1%}, geo={geo_covered/total_rows:.1%}, "
    f"nbhd={nbhd_covered/total_rows:.1%}, subway={subway_covered/geo_covered:.1%}"
)

# 9. v1.1 rankings.json & drops.xml validation
import xml.etree.ElementTree as ET

rankings_path = os.path.join(data_dir, "rankings.json")
assert os.path.isfile(rankings_path), f"Missing {rankings_path}"
rankings = strict_loads(rankings_path)
assert rankings.get("generated_at"), "rankings.json missing generated_at"
expected_rank_keys = {"all", "mn", "bk", "bx", "qn", "si"}
assert set(rankings.get("boroughs", {}).keys()) == expected_rank_keys, (
    f"rankings.json boroughs mismatch: {rankings.get('boroughs', {}).keys()}"
)
req_item_fields = {
    "bbl", "id", "addr", "boro", "nbhd", "zip", "units", "score", "grade",
    "open_c", "heat", "pests", "bedbugs", "rent_min", "rent_max", "rent_source",
    "open_count", "subway_mask"
}
for rk in expected_rank_keys:
    entry = rankings["boroughs"][rk]
    for sec in ("best_gems", "best_available", "worst_offenders"):
        arr = entry.get(sec)
        assert isinstance(arr, list) and len(arr) <= 25, f"Bad {rk}.{sec} in rankings.json"
        for it in arr:
            assert req_item_fields.issubset(it.keys()), f"Missing fields in {rk}.{sec}: {it.keys()}"
            assert 0.0 <= it["score"] <= 100.0
    assert len(entry["best_gems"]) > 0, f"{rk}.best_gems is empty"
    assert len(entry["worst_offenders"]) > 0, f"{rk}.worst_offenders is empty"
assert len(rankings["boroughs"]["all"]["best_available"]) > 0, "all.best_available is empty"

drops_path = os.path.join(os.path.dirname(os.path.abspath(data_dir)), "drops.xml")
assert os.path.isfile(drops_path), f"Missing {drops_path}"
tree = ET.parse(drops_path)
root = tree.getroot()
assert root.tag == "rss" and root.attrib.get("version") == "2.0", f"Invalid RSS root: {root.tag} {root.attrib}"
channel = root.find("channel")
assert channel is not None, "drops.xml missing <channel>"
rss_items = channel.findall("item")
assert 0 < len(rss_items) <= 100, f"Expected 1..=100 items in drops.xml, got {len(rss_items)}"
for item in rss_items:
    title = item.findtext("title") or ""
    link = item.findtext("link") or ""
    guid = item.findtext("guid") or ""
    pub = item.findtext("pubDate") or ""
    desc = item.findtext("description") or ""
    assert title.strip() and guid.strip() and pub.strip() and desc.strip(), "Empty field in drops.xml <item>"
    assert link.startswith("https://rentstable.nyc/b/") and len(link.rsplit("/", 1)[-1]) == 10, f"Bad RSS link: {link}"

print(
    f"[checks] v1.1 OK: rankings.json (6 scopes, {len(rankings['boroughs']['all']['best_available'])} top available) "
    f"& drops.xml ({len(rss_items)} RSS 2.0 items)"
)
PY

echo "[checks] ALL CHECKS PASSED"
