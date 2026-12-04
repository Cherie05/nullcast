# bitframe

**A clean-room, CPU-only 1-bit (`0`/`1`) SDF & 24-bit truecolor atmospheric procedural engine** written in pure Rust (`std` only, zero external crates, `#![forbid(unsafe_code)]`).

`bitframe` raymarches analytic signed distance fields into 1-bit packed `u64` bitplanes (`v0.1`–`v0.4`) and renders layered procedural landscapes with separable bloom, atmospheric haze, planar water reflections, and truecolor semantic ASCII (`v0.5`) — streaming live to your terminal, exporting built-in 2-color/256-color GIFs, or running offline in your browser via WebAssembly while staying under **5 MB of runtime RAM**.

---

## Live Output Gallery — Engine v0.5.0 (Latest)

Rendered directly by **`bitframe v0.5.0`** (`pipeline color`, `160×90` native procedural frames exported via built-in 256-color Bayer GIF89a at `--scale 2` `320×180`; **4.5–4.8 MB peak RSS**):

| `scenes/v0.5/lakeside_seasons_24s.bscene` | `scenes/v0.5/weather_waterfall_20s.bscene` |
| :---: | :---: |
| ![v0.5 4-season willow lakeside 24s loop](assets/v0.5/lakeside_seasons.gif) | ![v0.5 moonlit canyon waterfall and fireflies 20s loop](assets/v0.5/weather_waterfall.gif) |
| **v0.5.0 · Four-Season Willow Lakeside (24s seamless loop)**<br>`307.8 fps` (`3.25 ms/f`), `fbm_2d` foliage + Bezier willow strands & pendulum swing, planar mirror ripple water reflection, phase-looping leaves/snow/fireflies, dual-radius bloom & haze across Spring → Summer → Autumn → Winter. | **v0.5.0 · Moonlit Canyon Waterfall & Fireflies (20s seamless loop)**<br>`473.2 fps` (`2.11 ms/f`), glowing canyon chute & plunge splash foam, wind-bent Bezier grass banks, rain streaks, ring ripples, and additive radial amber firefly point lights. |
| **`bitframe live scenes/v0.5/lakeside_seasons_24s.bscene --mode ascii-rgb`** | **`bitframe live scenes/v0.5/weather_waterfall_20s.bscene --mode half`** |

*(Older galleries from **`v0.4.0`**, **`v0.2.0`**, and **`v0.1.0`** are archived in [Archive: Earlier Engine Galleries](#archive-earlier-engine-galleries-v040-v020--v010) below.)*

---

## Core Architecture

- **Truecolor Atmospheric Painter & Post-Process (`src/color.rs`, `src/layers.rs`, `src/post.rs`):** Supports `pipeline color` scenes at arbitrary even resolutions (`160×90`) with layered 1D/2D `fbm` heightfields, Bezier trunks/grass, planar water reflections, deterministic phase-looping particles, O(1) `[f64; 3]` sliding-window separable box blur, HDR highlight bloom, and bit-identical `-t 1 == -t 4` threading via `std::thread::scope`.
- **Tile-Streaming Analytic SDF Kernel (`src/sdf.rs`, `src/accel.rs`, `src/render.rs`):** Renders `64×32` cache-resident tiles via work-stealing threads, over-relaxed sphere tracing (`omega = 1.2` with safe step-back fallback), pixel-cone termination, soft penumbra shadows, and 3-tap AO. Bounded primitives use a contiguous pre-order flat BVH (`left = parent + 1`), while infinite `forest`, `tunnel`, `rain`, and `monolith` biomes use seam-free `3×3` cell-hashed domain repetition.
- **3D Motion-Reprojected Blue-Noise Quantizer (`src/quantize.rs`):** Combines an embedded `64×64` toroidal void-and-cluster blue-noise rank matrix (`4×4` Bayer optional) with 3D world-space depth reprojection, disocclusion fallbacks, branchless temporal hysteresis, and MSB-first SWAR `u64` bit-packing.
- **Streaming `.bvid` v1/v2 Codec (`src/codec.rs`):** O(1)-RAM encoder/decoder keeping only a 2-frame `prev`/`curr` packed bit-buffer (`Vec<u64>`), adaptively picking the smallest packet among `8×8` tile-mask `P`-v2, scanline XOR-delta `P`-v1, intra `I`, and uncompressed `RAW` frames, with a `BVIX` trailing seek table. Includes pure-Rust FIPS 180-4 SHA-256 and Netpbm `P1`/`P4` `.pbm` diagnostics.
- **Synchronized Terminal Presenter (`src/present.rs`):** Reuses a single pre-allocated byte buffer with multiplexer-aware **DEC Mode 2026** (`--sync auto|on|off`), dirty-row / cell-span diffing, 5-bit RGB escape coalescing, RAII terminal restore & panic hooks, and outputs:
  - `ascii-rgb`: 24-bit semantic ANSI glyphs (`/` `\|` grass/rain, `~` `o` `*` water/foam, `.` `+` `*` fireflies/stars)
  - `bin`: bright `1` / dim `0` glyphs (`1bit`)
  - `braille`: `2×4` Unicode Braille (`U+2800..U+28FF`, 8× effective density)
  - `half`: `1×2` half-blocks (` `, `▀`, `▄`, `█`, supports both `1bit` and 24-bit `color`)
  - `sixel`: VT340/XTerm monochrome DCS Sixel with 6-row RLE bands
  - `kitty`: chunked Base64 Kitty graphics APC (`f=24`, `a=T`, `i=1`, supports both `1bit` and 24-bit `color`)
- **Pure-Rust 1-Bit & 256-Color GIF89a (`src/gif.rs`):** Built-in zero-dependency LZW GIF exporter supporting both 2-color `1bit` scenes and 256-color perceptual `6×7×6 + 4 neutral gray` Bayer-dithered `color` scenes (`GifColorWriter`).
- **Offline Scene & WASM Browser Studio ([`tools/studio.html`](tools/studio.html), `wasm/`):** Single-file, zero-dependency visual `.bscene` editor featuring live in-browser rendering for both `1bit` and `color` scenes via `./scripts/build-wasm.sh` -> `tools/bitframe.wasm` (`bf_render_rgba_frame`), offline file picker support for `file://`, and automatic XZ/ZY JS fallback preview.
- **External Ingest & Painterly Stream Filter (`src/ingest.rs`):** Streams sorted `.pgm`/`.ppm` frames or live `stdin` (`P5`/`P6`/`--raw-gray`) directly into `.bvid`, animated 256-color `.gif`, or live terminal playback (`--mode ascii-rgb|half|kitty`), with optional `--filter painterly` temporal trail accumulation (`0.35 * curr + 0.65 * prev`) + separable box smoothing.

---

## Quickstart

### Prebuilt Installers (SHA-256 Verified)

**Linux / macOS:**

```bash
curl -fsSL https://raw.githubusercontent.com/Cherie05/nullcast/main/install.sh | sh
```

**Windows (PowerShell):**

```powershell
irm https://raw.githubusercontent.com/Cherie05/nullcast/main/install.ps1 | iex
```

### Build from Source

Build with the cgroup-capped low-RAM wrapper (or `CARGO_BUILD_JOBS=2`):

```bash
./scripts/safe-cargo.sh build --release
```

### Live Terminal Playback

```bash
# Latest v0.5.0 truecolor atmospheric scenes (semantic ASCII-RGB & 24-bit half-blocks)
./target/release/bitframe live scenes/v0.5/lakeside_seasons_24s.bscene --mode ascii-rgb
./target/release/bitframe live scenes/v0.5/weather_waterfall_20s.bscene --mode half

# v0.4.0 1-bit SDF showcase scenes (pure 0/1 mode & 8x density Braille mode)
./target/release/bitframe live scenes/v0.4/skyline_colonnade_loop_6s.bscene --mode bin
./target/release/bitframe live scenes/v0.4/citadel_short_film_12s.bscene --mode braille --width 256 --height 144
./target/release/bitframe live scenes/v0.4/kinetic_array_orbit_8s.bscene --mode braille --width 256 --height 144

# Classic v0.1.0 seamless loops (press 'q' + Enter or Ctrl+C to quit)
./target/release/bitframe live scenes/v0.1/loop_rain_4s.bscene --mode bin
./target/release/bitframe live scenes/v0.1/loop_tunnel_4s.bscene --mode half --width 128 --height 72
./target/release/bitframe live scenes/v0.1/monolith_orbit_10s.bscene --mode braille --width 256 --height 144
```

### Bake, Export GIF, Stream Playback & Diagnostics

```bash
# Live hot-reload while editing color or 1-bit .bscene files
./target/release/bitframe watch scenes/v0.5/lakeside_seasons_24s.bscene --mode ascii-rgb

# Export a 256-color or 1-bit animated GIF directly (zero external tools, O(1) RAM)
./target/release/bitframe export scenes/v0.5/lakeside_seasons_24s.bscene -o lakeside.gif --scale 2 --loop
./target/release/bitframe export scenes/v0.4/skyline_colonnade_loop_6s.bscene -o colonnade.gif --scale 2 --loop

# Stream piped ffmpeg footage through --filter painterly live or to 256-color GIF
ffmpeg -i clip.mp4 -vf scale=160:90 -f image2pipe -vcodec ppm - | \
  ./target/release/bitframe ingest - --fps 24 --filter painterly --mode ascii-rgb

# Stream bake -> stdin inspect / pipe playback in O(1) memory
./target/release/bitframe bake scenes/v0.4/skyline_colonnade_loop_6s.bscene -o - | ./target/release/bitframe inspect-bvid -

# Build optional offline WASM engine (1bit + color) for tools/studio.html
./scripts/build-wasm.sh

# Bake to streaming .bvid (v2 adaptive tile codec default, or --codec v1)
./target/release/bitframe bake scenes/v0.1/forest_walk_30s.bscene -o forest.bvid

# Stream playback in bin/braille/half/sixel/kitty (--sync auto skips DEC 2026 inside tmux/screen/zellij)
./target/release/bitframe play forest.bvid --mode bin --loop

# Export diagnostic 1-bit .pbm passes (depth.pbm, luma.pbm, dither.pbm)
./target/release/bitframe inspect scenes/v0.4/citadel_short_film_12s.bscene --frame 150 --out-dir diag/

# Measure live frame time, bake speed, compression, and -t 1 == -t 4 SHA-256 determinism
./target/release/bitframe bench scenes/v0.4/skyline_colonnade_loop_6s.bscene
```

See [COMMANDS.md](COMMANDS.md) for all flags, interactive key bindings, and multi-shot timeline syntax.

---

## Measured Benchmarks & Determinism

Measured with `./bench.sh` (release build, `./scripts/safe-cargo.sh`, zero external crates):

| Engine | Scene | Resolution | Frames | Live Rate | Multi-Thread (`-t 4`) | Output / Compression | `-t 1 == -t 4` SHA-256 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `v0.5.0` | `scenes/v0.5/lakeside_seasons_24s.bscene` | `160×90` | `720 @ 30fps` | `307.8 fps` (`3.25 ms/f`) | `2.50 s` (render 720f) | `24,067 B/f` `ascii-rgb` · `5.3M` GIF | Match |
| `v0.5.0` | `scenes/v0.5/weather_waterfall_20s.bscene` | `160×90` | `600 @ 30fps` | `473.2 fps` (`2.11 ms/f`) | `1.31 s` (render 600f) | `36,202 B/f` `ascii-rgb` · `4.3M` GIF | Match |
| `v0.4.0` | `scenes/v0.4/skyline_colonnade_loop_6s.bscene` | `128×36` | `180 @ 30fps` | `86.4 fps` (`11.58 ms/f`) | `2.16 s` (bake) | `35,452 B` `.bvid` (`2.92×`, `7.4%` vs v1) | Match |
| `v0.4.0` | `scenes/v0.4/citadel_short_film_12s.bscene` | `128×36` | `360 @ 30fps` | `56.8 fps` (`17.61 ms/f`) | `6.68 s` (bake) | `17,760 B` `.bvid` (`11.68×`, `2.5%` vs v1) | Match |
| `v0.4.0` | `scenes/v0.4/kinetic_array_orbit_8s.bscene` | `128×36` | `240 @ 30fps` | `82.2 fps` (`12.16 ms/f`) | `2.81 s` (bake) | `33,062 B` `.bvid` (`4.18×`, `3.8%` vs v1) | Match |
| `v0.2.0` | `scenes/v0.2/forest_short_film_20s.bscene` | `128×36` | `600 @ 30fps` | `69.7 fps` (`14.34 ms/f`) | `8.27 s` (bake) | `98,506 B` `.bvid` (`3.51×`, `1.8%` vs v1) | Match |
| `v0.1.0` | `scenes/v0.1/forest_walk_30s.bscene` | `128×36` | `900 @ 30fps` | `95.6 fps` (`10.46 ms/f`) | `9.19 s` (bake) | `160,370 B` `.bvid` (`3.23×`) | Match |
| `v0.1.0` | `scenes/v0.1/loop_rain_4s.bscene` | `128×36` | `120 @ 30fps` | `54.5 fps` (`18.33 ms/f`) | `2.22 s` (bake) | `12,165 B` `.bvid` (`5.68×`) | Match |
| `v0.1.0` | `scenes/v0.1/loop_tunnel_4s.bscene` | `128×36` | `120 @ 30fps` | `438.7 fps` (`2.28 ms/f`) | `0.28 s` (bake) | `22,905 B` `.bvid` (`3.02×`) | Match |
| `v0.1.0` | `scenes/v0.1/monolith_orbit_10s.bscene` | `128×36` | `300 @ 30fps` | `76.4 fps` (`13.09 ms/f`) | `3.81 s` (bake) | `25,703 B` `.bvid` (`6.72×`) | Match |

Peak RSS measurements (`/usr/bin/time -v`): **~4.5–4.8 MB** for `v0.5.0` truecolor (`4,948 KB` benching `lakeside_seasons`, `4,636 KB` exporting `320×180` 256-color GIF) and **~4.0–4.3 MB** for 900-frame `1bit` bakes (`4,104 KB` at `128×36`, `4,420 KB` at `256×144`).

---

## Testing & Verification

See [TESTING.md](TESTING.md) for the 4-tier verification suite, or run the full automated gate:

```bash
./bench.sh
```

Or run workspace unit & integration tests (including codec hardening & WASM ABI):

```bash
./scripts/safe-cargo.sh test --workspace -- --test-threads=2
```

---

## Repository Layout

```text
.cargo/config.toml         # Compiler job cap (jobs = 2)
Cargo.toml                 # Zero external dependencies; thin LTO release profile
assets/
  v0.5/                    # Latest v0.5.0 truecolor atmospheric 256-color GIF renders
  v0.4/                    # v0.4.0 showcase 1-bit GIF renders
  v0.2/                    # v0.2.0 multi-shot timeline GIF render
  v0.1/                    # v0.1.0 canonical biome GIFs & terminal mode PNG
src/
  lib.rs                   # #![forbid(unsafe_code)], shared errors & modes
  main.rs                  # CLI (live, watch, bake, play, ingest, export, inspect, inspect-bvid, bench)
  color.rs                 # Linear Rgb, color ramps, seasonal blend, fbm_2d, MaterialTag glyphs
  post.rs                  # O(1) separable box blur, highlight bloom & atmospheric haze
  layers.rs                # 2D procedural painterly layers, planar reflection & deterministic particles
  math.rs                  # Vec3, Aabb, CameraBasis, integer hashes, loop phase
  dsl.rs                   # .bscene parser (1bit & color), timelines, ceilings, path checks
  sdf.rs                   # Analytic SDFs, CSG, 3x3 seam-free infinite biomes
  accel.rs                 # Contiguous pre-order FlatBvh + scene compiler
  render.rs                # Work-stealing tile renderer, temporal reprojection, rigs
  quantize.rs              # 64x64 blue-noise + Bayer LUTs, hysteresis, SWAR u64
  codec.rs                 # Streaming .bvid v1/v2 codec, BVIX seek table, hardened decoder
  ingest.rs                # Streaming P5/P6/raw ingest + --filter painterly to .bvid / .gif / live
  gif.rs                   # Pure-Rust 2-color & 256-color Bayer GIF89a + LZW exporter
  present.rs               # Mux-aware DEC 2026 presenter (ascii-rgb/bin/braille/half/sixel/kitty)
tests/
  codec_hardening.rs       # Adversarial & mutation tests for untrusted .bvid streams
wasm/                      # Zero-dependency cdylib WebAssembly engine (1bit & color) for tools/studio.html
scenes/
  v0.5/                    # Latest v0.5.0 truecolor atmospheric .bscene scenes
  v0.4/                    # v0.4.0 CSG/repeat/rot/multi-shot showcase scenes
  v0.2/                    # v0.2.0 multi-shot short-film .bscene
  v0.1/                    # v0.1.0 canonical infinite-biome .bscene scenes
tools/studio.html          # Zero-dependency offline 1-bit & color WASM browser studio
install.sh / install.ps1   # SHA-256 verified prebuilt binary installers
scripts/safe-cargo.sh      # Low-RAM cgroup-capped cargo wrapper
scripts/build-wasm.sh      # Builds tools/bitframe.wasm (when wasm32 target installed)
LICENSE                    # MIT License
COMMANDS.md                # Full CLI & multi-shot .bscene reference
TESTING.md                 # 4-tier testing & visual defect catalogue
bench.sh                   # Automated test, benchmark, RSS & determinism suite
```

---

## Archive: Earlier Engine Galleries (`v0.4.0`, `v0.2.0` & `v0.1.0`)

### Engine `v0.4.0` — CSG Rotation, Array Repeat & `.bvid` v2 (`scenes/v0.4/`)

| `scenes/v0.4/skyline_colonnade_loop_6s.bscene` | `scenes/v0.4/citadel_short_film_12s.bscene` | `scenes/v0.4/kinetic_array_orbit_8s.bscene` |
| :---: | :---: | :---: |
| ![v0.4 open-sky colonnade loop](assets/v0.4/skyline_colonnade_loop.gif) | ![v0.4 3-shot brutalist citadel short film](assets/v0.4/citadel_short_film.gif) | ![v0.4 modular courtyard & twisted obelisk orbit](assets/v0.4/kinetic_array_orbit.gif) |
| **v0.4.0 · Repeating Architecture Loop (6s)**<br>`biome none` + `CameraPath::Tunnel` (`loop true`), 3D `repeat`, Euler `rot`, `smooth_subtract` oculus skylights, `.bvid` v2 (`35,452 B`).<br>**`bitframe live scenes/v0.4/skyline_colonnade_loop_6s.bscene --mode braille --width 256 --height 144`** | **v0.4.0 · 3-Shot Citadel Short Film (12s)**<br>`walk` → `cut` low-angle → `dissolve` `orbit`, `rot 0 45 0` diamond slabs, `smooth_subtract` core, `.bvid` v2 (`17,760 B`, `11.68×`).<br>**`bitframe live scenes/v0.4/citadel_short_film_12s.bscene --mode bin`** | **v0.4.0 · Infinite Courtyard Obelisk Orbit (8s)**<br>`repeat 14 0 14` diamond obelisk perimeter (`±7, ±7`) around a 3-tier twisted `rot` monument + core orb (`33,062 B`, exact `f0 == f240`).<br>**`bitframe live scenes/v0.4/kinetic_array_orbit_8s.bscene --mode braille --width 256 --height 144`** |

### Engine `v0.2.0` — Multi-Shot Timeline (`scenes/v0.2/`)

| `scenes/v0.2/forest_short_film_20s.bscene` | Details |
| :---: | --- |
| ![v0.2 3-shot forest short film](assets/v0.2/forest_short_film.gif) | **v0.2.0 · 3-Shot Multi-Camera Film (20s)**<br>`establishing` walk → `canopy_tilt` dissolve (`1.2s`) → `clearing_reveal` orbit around carved monolith.<br>**`bitframe watch scenes/v0.2/forest_short_film_20s.bscene --mode bin`** |

### Engine `v0.1.0` — Canonical Biome Scenes & Terminal Modes (`scenes/v0.1/`)

#### Terminal Output Modes (`--mode bin` `0`/`1` & `--mode braille`)

![bitframe terminal modes preview](assets/v0.1/terminal_modes.png)

#### `v0.1.0` Scenes (`256×144` Blue-Noise + Temporal Hysteresis `.bvid` Streams)

| `scenes/v0.1/forest_walk_30s.bscene` | `scenes/v0.1/loop_rain_4s.bscene` |
| :---: | :---: |
| ![30s misty forest walk](assets/v0.1/forest_walk.gif) | ![4s seamless rain loop](assets/v0.1/loop_rain.gif) |
| **v0.1.0 · Misty Conifer Trail (30s)** — `walk` rig, swaying canopies<br>**`bitframe live scenes/v0.1/forest_walk_30s.bscene --mode bin`** | **v0.1.0 · Night Rain & Gate (4s)** — `rain` rig + smooth CSG<br>**`bitframe live scenes/v0.1/loop_rain_4s.bscene --mode braille --width 256 --height 144`** |

| `scenes/v0.1/loop_tunnel_4s.bscene` | `scenes/v0.1/monolith_orbit_10s.bscene` |
| :---: | :---: |
| ![4s seamless brutalist tunnel](assets/v0.1/loop_tunnel.gif) | ![10s seamless monolith orbit](assets/v0.1/monolith_orbit.gif) |
| **v0.1.0 · Brutalist Tunnel Corridor (4s)** — `tunnel` loop rig<br>**`bitframe live scenes/v0.1/loop_tunnel_4s.bscene --mode half --width 128 --height 72`** | **v0.1.0 · Carved Monolith Orbit (10s)** — `orbit` rig + soft shadows<br>**`bitframe live scenes/v0.1/monolith_orbit_10s.bscene --mode braille --width 256 --height 144`** |

## License

Released under the [MIT License](LICENSE).

