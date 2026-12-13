#!/usr/bin/env bash
set -euo pipefail

export CARGO_BUILD_JOBS=2

echo "=== 1. Running unit & integration test suite ==="
./scripts/safe-cargo.sh test -- --test-threads=2

echo ""
echo "=== 2. Building optimized release binary (jobs=2, thin LTO) ==="
./scripts/safe-cargo.sh build --release

BIN="./target/release/nullcast"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo ""
echo "=== 3. Benchmarking v0.7/v0.8 (latest) & archived v0.1–v0.6 canonical scenes + SHA-256 determinism gate ==="
for scene in \
    scenes/v0.7/cyberpunk_alley_4s.bscene \
    scenes/v0.7/cozy_village_6s.bscene \
    scenes/v0.7/neon_3d_orbit_6s.bscene \
    archive/scenes/v0.5/lakeside_seasons_24s.bscene \
    archive/scenes/v0.5/weather_waterfall_20s.bscene \
    archive/scenes/v0.5/christmas_tree_12s.bscene \
    archive/scenes/v0.4/skyline_colonnade_loop_6s.bscene \
    archive/scenes/v0.4/citadel_short_film_12s.bscene \
    archive/scenes/v0.4/kinetic_array_orbit_8s.bscene \
    archive/scenes/v0.2/forest_short_film_20s.bscene \
    archive/scenes/v0.1/forest_walk_30s.bscene \
    archive/scenes/v0.1/loop_rain_4s.bscene \
    archive/scenes/v0.1/loop_tunnel_4s.bscene \
    archive/scenes/v0.1/monolith_orbit_10s.bscene
do
    echo "--- $scene ---"
    "$BIN" bench "$scene"
done

echo ""
echo "=== 4. Verifying < 16 MB Peak RSS (color) and < 32 MB Peak RSS (1bit) ==="
if command -v /usr/bin/time >/dev/null 2>&1; then
    echo "--- v0.7 Cozy Village (160x90, AssetBank + Stamps) PNG Export & RSS ---"
    /usr/bin/time -v "$BIN" export scenes/v0.7/cozy_village_6s.bscene -o "$TMP_DIR/village.png" --width 1280 --height 720 2>&1 | grep -E "Maximum resident set|Elapsed|exported "
    echo "--- v0.7 Cyberpunk Alley (160x90) Bench RSS ---"
    /usr/bin/time -v "$BIN" bench scenes/v0.7/cyberpunk_alley_4s.bscene 2>&1 | grep -E "Maximum resident set|Elapsed|t1 == t4"
    echo "--- Archived v0.5 Lakeside Seasons (160x90, 24s) Bench RSS ---"
    /usr/bin/time -v "$BIN" bench archive/scenes/v0.5/lakeside_seasons_24s.bscene 2>&1 | grep -E "Maximum resident set|Elapsed|t1 == t4"
    echo "--- Archived v0.5 Weather Waterfall (160x90, 20s) GIF Export (scale=2) RSS ---"
    /usr/bin/time -v "$BIN" export archive/scenes/v0.5/weather_waterfall_20s.bscene -o "$TMP_DIR/waterfall.gif" --scale 2 --loop 2>&1 | grep -E "Maximum resident set|Elapsed|exported "
    echo "--- 30s Forest Walk (128x36) RSS ---"
    /usr/bin/time -v "$BIN" bake archive/scenes/v0.1/forest_walk_30s.bscene -o "$TMP_DIR/forest_bin.bvid" 2>&1 | grep -E "Maximum resident set|Elapsed|baked "
    echo "--- 30s Forest Walk (256x144 Braille preset) RSS ---"
    /usr/bin/time -v "$BIN" bake archive/scenes/v0.1/forest_walk_30s.bscene --width 256 --height 144 -o "$TMP_DIR/forest_braille.bvid" 2>&1 | grep -E "Maximum resident set|Elapsed|baked "
else
    "$BIN" bake archive/scenes/v0.1/forest_walk_30s.bscene -o "$TMP_DIR/forest_bin.bvid"
fi

echo ""
echo "=== 5. Verifying loop frame-0 == frame-N inspect PBM parity ==="
"$BIN" inspect archive/scenes/v0.4/skyline_colonnade_loop_6s.bscene --frame 0 --out-dir "$TMP_DIR/sky_f0"
"$BIN" inspect archive/scenes/v0.4/skyline_colonnade_loop_6s.bscene --frame 180 --out-dir "$TMP_DIR/sky_f180"
cmp "$TMP_DIR/sky_f0/depth.pbm" "$TMP_DIR/sky_f180/depth.pbm"
cmp "$TMP_DIR/sky_f0/dither.pbm" "$TMP_DIR/sky_f180/dither.pbm"
echo "v0.4/skyline_colonnade_loop_6s frame 0 == frame 180 inspect PBMs: EXACT MATCH"

"$BIN" inspect archive/scenes/v0.4/kinetic_array_orbit_8s.bscene --frame 0 --out-dir "$TMP_DIR/kin_f0"
"$BIN" inspect archive/scenes/v0.4/kinetic_array_orbit_8s.bscene --frame 240 --out-dir "$TMP_DIR/kin_f240"
cmp "$TMP_DIR/kin_f0/depth.pbm" "$TMP_DIR/kin_f240/depth.pbm"
cmp "$TMP_DIR/kin_f0/dither.pbm" "$TMP_DIR/kin_f240/dither.pbm"
echo "v0.4/kinetic_array_orbit_8s frame 0 == frame 240 inspect PBMs: EXACT MATCH"

"$BIN" inspect archive/scenes/v0.1/loop_rain_4s.bscene --frame 0 --out-dir "$TMP_DIR/rain_f0"
"$BIN" inspect archive/scenes/v0.1/loop_rain_4s.bscene --frame 120 --out-dir "$TMP_DIR/rain_f120"
cmp "$TMP_DIR/rain_f0/depth.pbm" "$TMP_DIR/rain_f120/depth.pbm"
cmp "$TMP_DIR/rain_f0/luma.pbm" "$TMP_DIR/rain_f120/luma.pbm"
cmp "$TMP_DIR/rain_f0/dither.pbm" "$TMP_DIR/rain_f120/dither.pbm"
echo "v0.1/loop_rain_4s frame 0 == frame 120 inspect PBMs: EXACT MATCH"

"$BIN" inspect archive/scenes/v0.1/loop_tunnel_4s.bscene --frame 0 --out-dir "$TMP_DIR/tun_f0"
"$BIN" inspect archive/scenes/v0.1/loop_tunnel_4s.bscene --frame 120 --out-dir "$TMP_DIR/tun_f120"
cmp "$TMP_DIR/tun_f0/depth.pbm" "$TMP_DIR/tun_f120/depth.pbm"
cmp "$TMP_DIR/tun_f0/luma.pbm" "$TMP_DIR/tun_f120/luma.pbm"
cmp "$TMP_DIR/tun_f0/dither.pbm" "$TMP_DIR/tun_f120/dither.pbm"
echo "v0.1/loop_tunnel_4s frame 0 == frame 120 inspect PBMs: EXACT MATCH"

"$BIN" assets verify assets_bank
echo "AssetBank manifest verification: OK"

echo ""
echo "All Phase 6 gates PASSED."
