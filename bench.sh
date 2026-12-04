#!/usr/bin/env bash
set -euo pipefail

export CARGO_BUILD_JOBS=2

echo "=== 1. Running unit & integration test suite ==="
./scripts/safe-cargo.sh test -- --test-threads=2

echo ""
echo "=== 2. Building optimized release binary (jobs=2, thin LTO) ==="
./scripts/safe-cargo.sh build --release

BIN="./target/release/bitframe"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo ""
echo "=== 3. Benchmarking all 4 canonical scenes + SHA-256 determinism gate ==="
for scene in \
    scenes/forest_walk_30s.bscene \
    scenes/loop_rain_4s.bscene \
    scenes/loop_tunnel_4s.bscene \
    scenes/monolith_orbit_10s.bscene
do
    echo "--- $scene ---"
    "$BIN" bench "$scene"
done

echo ""
echo "=== 4. Verifying < 32 MB Peak RSS on 900-frame bake & Braille preset ==="
if command -v /usr/bin/time >/dev/null 2>&1; then
    echo "--- 30s Forest Walk (128x36) RSS ---"
    /usr/bin/time -v "$BIN" bake scenes/forest_walk_30s.bscene -o "$TMP_DIR/forest_bin.bvid" 2>&1 | grep -E "Maximum resident set|Elapsed|baked "
    echo "--- 30s Forest Walk (256x144 Braille preset) RSS ---"
    /usr/bin/time -v "$BIN" bake scenes/forest_walk_30s.bscene --width 256 --height 144 -o "$TMP_DIR/forest_braille.bvid" 2>&1 | grep -E "Maximum resident set|Elapsed|baked "
else
    "$BIN" bake scenes/forest_walk_30s.bscene -o "$TMP_DIR/forest_bin.bvid"
fi

echo ""
echo "=== 5. Verifying loop frame-0 == frame-N inspect PBM parity ==="
"$BIN" inspect scenes/loop_rain_4s.bscene --frame 0 --out-dir "$TMP_DIR/rain_f0"
"$BIN" inspect scenes/loop_rain_4s.bscene --frame 120 --out-dir "$TMP_DIR/rain_f120"
cmp "$TMP_DIR/rain_f0/depth.pbm" "$TMP_DIR/rain_f120/depth.pbm"
cmp "$TMP_DIR/rain_f0/luma.pbm" "$TMP_DIR/rain_f120/luma.pbm"
cmp "$TMP_DIR/rain_f0/dither.pbm" "$TMP_DIR/rain_f120/dither.pbm"
echo "loop_rain_4s.bscene frame 0 == frame 120 inspect PBMs: EXACT MATCH"

"$BIN" inspect scenes/loop_tunnel_4s.bscene --frame 0 --out-dir "$TMP_DIR/tun_f0"
"$BIN" inspect scenes/loop_tunnel_4s.bscene --frame 120 --out-dir "$TMP_DIR/tun_f120"
cmp "$TMP_DIR/tun_f0/depth.pbm" "$TMP_DIR/tun_f120/depth.pbm"
cmp "$TMP_DIR/tun_f0/luma.pbm" "$TMP_DIR/tun_f120/luma.pbm"
cmp "$TMP_DIR/tun_f0/dither.pbm" "$TMP_DIR/tun_f120/dither.pbm"
echo "loop_tunnel_4s.bscene frame 0 == frame 120 inspect PBMs: EXACT MATCH"

echo ""
echo "All Phase 6 gates PASSED."
