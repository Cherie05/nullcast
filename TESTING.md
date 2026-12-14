# TESTING.md — 4-Tier Verification & Visual Defect Catalogue

All builds and test runs follow the low-RAM workstation guardrails:

```bash
./scripts/safe-cargo.sh test --workspace -- --test-threads=2
```

---

## Tier 1 — Defect-Signature Unit Tests

1. **DSL Ceilings, Post-Override Validation & Path Safety (`src/dsl.rs`):**
   - Rejects malformed blocks, `NaN`/`Inf`, `width % 64 != 0`, `width * height > 2_000_000`, `frames > 18_000`, `primitives > 4096`, `max_steps > 160`.
   - Re-validates ceilings *after* CLI flag overrides (`--width`, `--height`, `--fps`).
   - Rejects `..` path traversal on output paths (`-o`, `--out-dir`).
2. **Flat Pre-Order BVH vs Brute-Force Parity (`src/accel.rs`):**
   - Compares `FlatBvh::query` against sequential brute-force `min` across **3,600** exterior, surface, and deep-interior points across 180 rotated primitives (`Sphere`, `Box`, `Capsule`, `Cylinder`, `Cone`).
   - Verifies BVH cleanly bypasses infinite `Plane`, `repeat`, and procedural `Biome` fields while keeping exact CSG operator order.
3. **Cell-Boundary Seam Continuity (`src/sdf.rs`):**
   - Samples `±eps` across `cell_size` boundaries in `Forest`, `Tunnel`, and `Rain` biomes (`|d(p + eps) - d(p - eps)| <= 2.5 * eps`).
4. **Loop Phase Wrap (`src/render.rs`):**
   - Confirms `frame 0` and `frame N` produce bit-identical `luma` and `depth` buffers for `Orbit` and `Tunnel` loop rigs.
5. **3D Motion-Reprojected Hysteresis & SWAR Packing (`src/quantize.rs`, `src/render.rs`):**
   - Verifies embedded `64×64` void-and-cluster blue-noise table is an exact permutation of `0..4095`.
   - Confirms `hysteresis` deadband suppresses sub-pixel oscillation (`0` flips inside deadband) while pure black (`0.0`) and pure white (`1.0`) never latch.
   - Verifies 3D depth reprojection + disocclusion checks produce bit-identical output across `-t 1` and `-t 4`.
6. **Terminal Presenter, Multiplexer Detection, Sixel & Kitty (`src/present.rs`):**
   - Confirms DEC Mode 2026 (`\x1b[?2026h` ... `\x1b[?2026l`) wraps updates when enabled and is automatically suppressed inside `tmux`, `screen`, and `Zellij` under `--sync auto`.
   - Verifies dirty-row XOR diffing reduces emitted stdout bytes by `>= 40%` on static-sky scenes across `bin`, `half`, and `braille` modes.
   - Verifies Sixel DCS palette + 6-row RLE bands and chunked Base64 Kitty graphics APC framing (`q=2`, `i=1`).
7. **GIF89a LZW, Hot-Reload, Multi-Shot Timeline & `.bvid` v1/v2 Compatibility (`src/gif.rs`, `src/codec.rs`, `src/main.rs`, `src/dsl.rs`, `src/render.rs`):**
   - Verifies `GIF89a` header, `NETSCAPE2.0` loop extension, 4096-code dictionary resets with lossless LZW decode round-trip, and `0x3B` trailer.
   - Verifies `.bvid` v2 `8×8` tile-mask codec round-trips bit-identically and retains full `.bvid` v1 backward compatibility across all canonical scenes.
   - Verifies `HotReloader` preserves the last valid scene on syntax/validation errors and recovers cleanly once fixed.
   - Verifies multi-shot `cut` / `dissolve` boundary frame alignment and backward compatibility with all `v0.1`–`v0.5` `.bscene` files.
8. **External Media Ingest, Pipe Streaming, Adversarial Codec Hardening & WASM Core (`src/ingest.rs`, `tests/codec_hardening.rs`, `wasm/src/lib.rs`):**
   - Verifies sorted `.pgm` (`P5`) / `.ppm` (`P6`) ingest, Netpbm single-byte whitespace preservation (`0x0A`/`0x20` first pixel safety), `--raw-gray` stream error handling, `--filter painterly` (`0.35 * curr + 0.65 * prev`) temporal trail + 256-color GIF export, and `bake -o - | inspect-bvid -` O(1)-RAM piping.
   - `tests/codec_hardening.rs`: feeds truncated headers, `u32::MAX` counts/payloads, overflow dimensions, corrupt v2 tile masks, corrupt RLE tags, malformed/non-monotonic `BVIX` seek entries (including delta pointers), and a 600-case deterministic byte-mutation corpus — verifying zero panics and bounded allocations.
   - `wasm/` unit tests + `./scripts/build-wasm.sh`: verifies safe `nc_alloc_input` / `nc_parse_scene` / `nc_render_frame` / `nc_render_rgba_frame` ABI natively and in `wasm32-unknown-unknown` for both `1bit` and `color` scenes.
9. **Truecolor Atmospheric Pipeline, Blur/Bloom & 256-Color GIF (`src/color.rs`, `src/post.rs`, `src/layers.rs`, `src/present.rs`, `src/gif.rs`):**
   - Verifies `fbm_2d` determinism, seasonal blending, planar water reflection symmetry, `NaN`-safe separable box blur + bloom headroom, `--mode ascii-rgb` escape coalescing & dirty cell-span diffing at `160×90`, `-t 1 == -t 4` bit-exact parity across `lakeside_seasons`, `weather_waterfall`, `christmas_tree`, & `custom` scenes, and 256-color LZW dictionary reset round-trips.
10. **Lossless PNG, Color 3D SDF, Asset Bank & MCP E2E (`src/png.rs`, `src/json.rs`, `src/assets.rs`, `src/mcp.rs`, `src/render.rs`):**
   - Verifies lossless PNG encode/decode (`BTYPE=00`, `01`, `10`), filter unfiltering, CRC-32/Adler-32 checks, and corrupt header rejection.
   - Verifies full-color 3D SDF raymarching (`emissive`, `roughness`, `pattern grid/fbm/checker/rings`), `AssetBank` manifest loading + traversal rejection, and full JSON-RPC 2.0 `nullcast mcp` E2E flow (`initialize` → `search_assets` → `render_preview` → sandboxed `export_scene` → blocked traversal).
11. **Photorealistic Still Path Tracer, À-Trous Denoiser & Triplanar PBR Packs (`src/pathtrace.rs`, `src/denoise.rs`, `src/post.rs`, `src/sdf.rs`, `src/assets.rs`):**
   - Verifies `pipeline pathtrace` DSL parsing up to `2_500_000` still pixels (`1920×1080`), new shape SDFs (`Torus`, `Ellipsoid`, `RoundCone`, `Terrain`, `WaterPlane`), NaN-safe path tracing + dielectric Snell refraction + underwater `skip_water`, normal-guarded firefly despeckle + 5-pass Edge-Avoiding À-Trous denoising, built-in seamless triplanar PBR material packs, and `-t 1 == -t 4` SHA-256 determinism.

---

## Tier 2 — Bit-Identical Determinism Gate

Baking or benchmarking any scene with `-t 1` and `-t 4` MUST emit identical SHA-256 digests:

```bash
./target/release/nullcast assets verify assets_bank
./target/release/nullcast bench scenes/v0.9/sunset_fjord_still.bscene --width 160 --height 90 --samples 8
./target/release/nullcast bench scenes/v0.9/rainy_neon_alley_still.bscene --width 160 --height 90 --samples 8
./target/release/nullcast bench scenes/v0.9/studio_glass_and_brass_still.bscene --width 160 --height 90 --samples 8
./target/release/nullcast bench scenes/v0.9/sunlit_atrium_still.bscene --width 160 --height 90 --samples 8
./target/release/nullcast bench archive/scenes/v0.7/cyberpunk_alley_4s.bscene
./target/release/nullcast bench archive/scenes/v0.7/cozy_village_6s.bscene
./target/release/nullcast bench archive/scenes/v0.7/neon_3d_orbit_6s.bscene
./target/release/nullcast bench archive/scenes/v0.5/lakeside_seasons_24s.bscene
./target/release/nullcast bench archive/scenes/v0.5/weather_waterfall_20s.bscene
./target/release/nullcast bench archive/scenes/v0.5/christmas_tree_12s.bscene
./target/release/nullcast bench archive/scenes/v0.4/skyline_colonnade_loop_6s.bscene
./target/release/nullcast bench archive/scenes/v0.4/citadel_short_film_12s.bscene
./target/release/nullcast bench archive/scenes/v0.4/kinetic_array_orbit_8s.bscene
./target/release/nullcast bench archive/scenes/v0.1/forest_walk_30s.bscene
./target/release/nullcast bench archive/scenes/v0.1/loop_rain_4s.bscene
./target/release/nullcast bench archive/scenes/v0.1/loop_tunnel_4s.bscene
./target/release/nullcast bench archive/scenes/v0.1/monolith_orbit_10s.bscene
```

Each run asserts `sha256(-t 1) == sha256(-t 4)` directly using the built-in FIPS 180-4 SHA-256 implementation.

---

## Tier 3 — Streaming Memory & Codec Metrics

* **Streaming Memory Ceiling (< 32 MB 1-bit / < 96 MB 720p Path Trace / < 160 MB 1080p Path Trace):** `bake` and `play` keep only a 2-frame packed bitplane pair (`prev`, `curr: Vec<u64>`), and `pathtrace` reuses pre-allocated HDR, G-buffer, and À-Trous post buffers (`~56.5 MB` measured at `1280×720`, `~121.2 MB` measured at `1920×1080`). Verify via `/usr/bin/time -v`:
  ```bash
  /usr/bin/time -v ./target/release/nullcast bake archive/scenes/v0.1/forest_walk_30s.bscene -o /tmp/forest.bvid
  ```
* **Lossless 900-Frame Round-Trip & Seek Table:** `codec::tests::lossless_900_frame_codec_roundtrip_and_seek` verifies all 900 encoded frames (`I` every 60 frames + `P` XOR-delta + adaptive zero-skip RLE) decode bit-for-bit and random-access seek via the `BVIX` trailing seek table.

---

## Tier 4 — Visual Defect Catalogue (`nullcast inspect`)

Dump diagnostic `.pbm` (`P4` 1-bit) passes for any frame:

```bash
./target/release/nullcast inspect archive/scenes/v0.4/skyline_colonnade_loop_6s.bscene --frame 0 --out-dir /tmp/diag
```

Inspect the three generated passes (`depth.pbm`, `luma.pbm`, `dither.pbm`):

| Symptom | Diagnostic Pass Check | Root Cause & Fix |
| --- | --- | --- |
| **Sliced tree / clipped wall along a straight line** | Visible step discontinuity in `depth.pbm` | Cell boundary seam (`3×3` neighbor reach exceeded); tighten `max_tree_reach` or increase `cell_size`. |
| **Camera pops at loop seam** | Diff `frame 0` vs `frame N` `depth.pbm` | Non-integer cycle count or unwrapped camera Z travel; ensure `loop true` and integer `cells_per_loop`. |
| **Silhouettes lost in fog or flat grey** | Muddy foreground/sky in `luma.pbm` | Adjust `light.fog_density`, `light.fog_bias`, or `light.contrast`. |
| **Foliage shimmering / boiling in motion** | Speckled flicker in `dither.pbm` across consecutive frames | Increase `render.hysteresis` (`0.06..0.12`) or switch `dither` to `blue`. |
| **Plaid checkerboard texture on gradients** | Regular grid pattern in `dither.pbm` | Scene configured with `dither bayer`; switch to `dither blue`. |
