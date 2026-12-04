# bitframe

**A clean-room, CPU-only 1-bit (`0`/`1`) procedural SDF scene & streaming video engine** written in pure Rust (`std` only, zero external crates, `#![forbid(unsafe_code)]`).

`bitframe` raymarches analytic signed distance fields directly into 1-bit packed `u64` bitplanes and renders live to your terminal or streams compact `.bvid` video files from disk while staying under **4 MB of runtime RAM**.

---

## Live Output Gallery (Rendered Directly by `bitframe`)

### Terminal Output Modes (`--mode bin` `0`/`1` & `--mode braille`)

![bitframe terminal modes preview](assets/terminal_modes.png)

### Canonical Scenes (`256×144` Blue-Noise + Temporal Hysteresis `.bvid` Streams)

| `scenes/forest_walk_30s.bscene` | `scenes/loop_rain_4s.bscene` |
| :---: | :---: |
| ![30s misty forest walk](assets/forest_walk.gif) | ![4s seamless rain loop](assets/loop_rain.gif) |
| Winding misty conifer trail (`walk` rig, swaying canopies) | Seamless night rain & torii silhouette (`rain` rig + CSG) |
| **`bitframe live scenes/forest_walk_30s.bscene --mode bin`** | **`bitframe live scenes/loop_rain_4s.bscene --mode braille --width 256 --height 144`** |

| `scenes/loop_tunnel_4s.bscene` | `scenes/monolith_orbit_10s.bscene` |
| :---: | :---: |
| ![4s seamless brutalist tunnel](assets/loop_tunnel.gif) | ![10s seamless monolith orbit](assets/monolith_orbit.gif) |
| Brutalist arch corridor with rails (`tunnel` loop rig) | Carved brutalist monolith, orb & soft shadows (`orbit` rig) |
| **`bitframe live scenes/loop_tunnel_4s.bscene --mode half --width 128 --height 72`** | **`bitframe live scenes/monolith_orbit_10s.bscene --mode braille --width 256 --height 144`** |

---

## Core Architecture

- **Tile-Streaming Analytic SDF Kernel (`src/sdf.rs`, `src/accel.rs`, `src/render.rs`):** Renders `64×32` cache-resident tiles via work-stealing `std::thread::scope` threads, over-relaxed sphere tracing (`omega = 1.2` with safe step-back fallback), pixel-cone termination, soft penumbra shadows, and 3-tap AO. Bounded primitives use a contiguous pre-order flat BVH (`left = parent + 1`), while infinite `forest`, `tunnel`, `rain`, and `monolith` biomes use seam-free `3×3` cell-hashed domain repetition.
- **3D Motion-Reprojected Blue-Noise Quantizer (`src/quantize.rs`):** Combines an embedded `64×64` toroidal void-and-cluster blue-noise rank matrix (`4×4` Bayer optional) with 3D world-space depth reprojection, disocclusion fallbacks, branchless temporal hysteresis, and MSB-first SWAR `u64` bit-packing.
- **Streaming `.bvid` v1/v2 Codec (`src/codec.rs`):** O(1)-RAM encoder/decoder keeping only a 2-frame `prev`/`curr` packed bit-buffer (`Vec<u64>`), adaptively picking the smallest packet among `8×8` tile-mask `P`-v2, scanline XOR-delta `P`-v1, intra `I`, and uncompressed `RAW` frames, with a `BVIX` trailing seek table. Includes pure-Rust FIPS 180-4 SHA-256 and Netpbm `P1`/`P4` `.pbm` diagnostics.
- **Synchronized Terminal Presenter (`src/present.rs`):** Reuses a single pre-allocated byte buffer with multiplexer-aware **DEC Mode 2026** (`--sync auto|on|off`), skips unchanged terminal rows via dirty-row XOR diffing, restores terminal state via RAII `Drop` and panic hooks (including Kitty graphic cleanup), and outputs:
  - `bin`: bright `1` / dim `0` glyphs
  - `braille`: `2×4` Unicode Braille (`U+2800..U+28FF`, 8× effective density)
  - `half`: `1×2` half-blocks (` `, `▀`, `▄`, `█`)
  - `sixel`: VT340/XTerm 2-color monochrome DCS Sixel with 6-row RLE bands
  - `kitty`: chunked Base64 Kitty graphics APC (`f=24`, `a=T`, `i=1`)
- **Offline Scene & WASM Browser Studio ([`tools/studio.html`](tools/studio.html), `wasm/`):** Single-file, zero-dependency visual `.bscene` editor featuring live in-browser 1-bit rendering via a pure-Rust `wasm32-unknown-unknown` core (`./scripts/build-wasm.sh` -> `tools/bitframe.wasm`), offline file picker support for `file://`, and automatic XZ/ZY JS fallback preview.
- **External Ingest & Unix Pipe Streaming (`src/ingest.rs`):** Quantizes `.pgm`/`.ppm` sequences or live `stdin` (`P5`/`P6`/`--raw-gray`, e.g. from `ffmpeg`) directly into `.bvid` (`-o -` stdout / `-` stdin piping across `bake`, `play`, `ingest`, and `inspect-bvid`).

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
# Pure 0/1 mode
./target/release/bitframe live scenes/forest_walk_30s.bscene --mode bin

# 8x density Braille mode
./target/release/bitframe live scenes/forest_walk_30s.bscene --mode braille --width 256 --height 144

# Seamless looping scenes (press 'q' + Enter or Ctrl+C to quit)
./target/release/bitframe live scenes/loop_rain_4s.bscene --mode bin
./target/release/bitframe live scenes/loop_tunnel_4s.bscene --mode half --width 128 --height 72
./target/release/bitframe live scenes/monolith_orbit_10s.bscene --mode braille --width 256 --height 144
```

### Bake, Export GIF, Stream Playback & Diagnostics

```bash
# Live hot-reload while editing a .bscene file
./target/release/bitframe watch scenes/forest_short_film_20s.bscene --mode bin

# Export a 1-bit animated GIF directly (zero external tools, O(1) RAM)
./target/release/bitframe export scenes/loop_rain_4s.bscene -o rain.gif --scale 2 --loop

# Stream bake -> stdin inspect / pipe playback in O(1) memory
./target/release/bitframe bake scenes/loop_rain_4s.bscene -o - | ./target/release/bitframe inspect-bvid -

# Ingest Netpbm (.pgm/.ppm) frames or piped ffmpeg video into 1-bit .bvid
./target/release/bitframe ingest ./frames_pgm -o clip.bvid --fps 24 --dither blue

# Build optional offline WASM engine for tools/studio.html
./scripts/build-wasm.sh

# Bake to streaming .bvid (v2 adaptive tile codec default, or --codec v1)
./target/release/bitframe bake scenes/forest_walk_30s.bscene -o forest.bvid

# Stream playback in bin/braille/half/sixel/kitty (--sync auto skips DEC 2026 inside tmux/screen/zellij)
./target/release/bitframe play forest.bvid --mode bin --loop

# Export diagnostic 1-bit .pbm passes (depth.pbm, luma.pbm, dither.pbm)
./target/release/bitframe inspect scenes/monolith_orbit_10s.bscene --frame 0 --out-dir diag/

# Measure live frame time, bake speed, compression, and -t 1 == -t 4 SHA-256 determinism
./target/release/bitframe bench scenes/forest_walk_30s.bscene
```

See [COMMANDS.md](COMMANDS.md) for all flags, interactive key bindings, and multi-shot timeline syntax.

---

## Measured Benchmarks & Determinism

Measured with `./bench.sh` (release build, `./scripts/safe-cargo.sh`, zero external crates):

| Scene | Resolution | Frames | Live Rate | Bake (`-t 4`) | `.bvid` v2 Size | `-t 1 == -t 4` SHA-256 |
| --- | --- | --- | --- | --- | --- | --- |
| `scenes/forest_walk_30s.bscene` | `128×36` | `900 @ 30fps` | `96.2 fps` (`10.39 ms/f`) | `9.04 s` | `160,370 B` (`3.23×`) | Match |
| `scenes/loop_rain_4s.bscene` | `128×36` | `120 @ 30fps` | `54.2 fps` (`18.47 ms/f`) | `2.22 s` | `12,165 B` (`5.68×`) | Match |
| `scenes/loop_tunnel_4s.bscene` | `128×36` | `120 @ 30fps` | `412.1 fps` (`2.43 ms/f`) | `0.29 s` | `22,905 B` (`3.02×`) | Match |
| `scenes/monolith_orbit_10s.bscene` | `128×36` | `300 @ 30fps` | `78.8 fps` (`12.68 ms/f`) | `3.72 s` | `25,703 B` (`6.72×`) | Match |

Peak RSS during 900-frame `forest_walk_30s.bscene` bakes: **~3.9–4.2 MB** (`3,944 KB` at `128×36`, `4,276 KB` at `256×144`).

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
assets/                    # Rendered GIFs & terminal mode demo image for README
src/
  lib.rs                   # #![forbid(unsafe_code)], shared errors & modes
  main.rs                  # CLI (live, watch, bake, play, ingest, export, inspect, inspect-bvid, bench)
  math.rs                  # Vec3, Aabb, CameraBasis, integer hashes, loop phase
  dsl.rs                   # .bscene parser, timelines, ceilings, path checks
  sdf.rs                   # Analytic SDFs, CSG, 3x3 seam-free infinite biomes
  accel.rs                 # Contiguous pre-order FlatBvh + scene compiler
  render.rs                # Work-stealing tile renderer, temporal reprojection, rigs
  quantize.rs              # 64x64 blue-noise + Bayer LUTs, hysteresis, SWAR u64
  codec.rs                 # Streaming .bvid v1/v2 codec, BVIX seek table, hardened decoder
  ingest.rs                # Streaming P5/P6 Netpbm & raw-gray frame ingest to .bvid
  gif.rs                   # Pure-Rust streaming GIF89a + binary LZW exporter
  present.rs               # Mux-aware DEC 2026 presenter (bin/braille/half/sixel/kitty)
tests/
  codec_hardening.rs       # Adversarial & mutation tests for untrusted .bvid streams
wasm/                      # Zero-dependency cdylib WebAssembly engine for tools/studio.html
scenes/                    # 5 canonical .bscene scenes (including multi-shot short film)
tools/studio.html          # Zero-dependency offline .bscene & WASM 1-bit pixel studio
install.sh / install.ps1   # SHA-256 verified prebuilt binary installers
scripts/safe-cargo.sh      # Low-RAM cgroup-capped cargo wrapper
scripts/build-wasm.sh      # Builds tools/bitframe.wasm (when wasm32 target installed)
LICENSE                    # MIT License
COMMANDS.md                # Full CLI & multi-shot .bscene reference
TESTING.md                 # 4-tier testing & visual defect catalogue
bench.sh                   # Automated test, benchmark, RSS & determinism suite
```

## License

Released under the [MIT License](LICENSE).

