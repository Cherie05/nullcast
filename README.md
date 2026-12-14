# nullcast

**A clean-room, CPU-only photorealistic path tracer, 1-bit (`0`/`1`) SDF raymarcher, and 24-bit truecolor engine** written in pure Rust (`std` only, zero external crates, `#![forbid(unsafe_code)]`, zero AI weights).

`nullcast` combines a physically based Monte Carlo **path tracer** (`v0.9.0`: multi-bounce GI, glass/water refraction, Cook-Torrance GGX, volumetric sky/clouds/god-rays, triplanar PBR materials, 5-pass Edge-Avoiding À-Trous denoising, and ACES filmic grading for native HD/Full-HD `.png` stills) with composable 2D atmospheric layers, `AssetBank` stamps, color/1-bit 3D SDFs, live DEC Mode 2026 terminal rendering, built-in PNG/GIF89a/PBM/PPM/.bvid exporters, Gemini `.bscene` prompting, and an offline WebAssembly studio.

---

## Live Output Gallery — Engine v0.9.0 (CPU Still Path Tracer, `1280×720` PNG)

Rendered 100% locally on CPU (`target/release/nullcast`, zero GPUs, zero external crates, zero external textures) at **`1280×720`** using **~56.3–56.5 MB peak RAM** (`121.2 MB` at `1920×1080`):

| Sunset Mountain Fjord (`sunset_fjord_still.bscene`) | Rainy Neon Alley (`rainy_neon_alley_still.bscene`) |
| :---: | :---: |
| ![Sunset Mountain Fjord 720p CPU path-traced PNG](assets/v0.9/sunset_fjord.png) | ![Rainy Neon Cobblestone Alley 720p CPU path-traced PNG](assets/v0.9/rainy_neon_alley.png) |
| **Terrain FBM + Snow + `water_plane` Refraction** (`24 spp`, `204.9 s`, `56.3 MB` RSS) · Rayleigh sunset sky, soft volumetric clouds & pond reflection · [`sunset_fjord_still.bscene`](scenes/v0.9/sunset_fjord_still.bscene) | **Wet `cobble_wet` + `brick_aged` PBR & Neon Glow** (`36 spp`, `142.9 s`, `56.3 MB` RSS) · Specular neon puddles, volumetric fog portal & metallic bollards · [`rainy_neon_alley_still.bscene`](scenes/v0.9/rainy_neon_alley_still.bscene) |

| Studio Glass & Brushed Brass (`studio_glass_and_brass_still.bscene`) | Sunlit Marble Atrium (`sunlit_atrium_still.bscene`) |
| :---: | :---: |
| ![Studio Crystal Glass and Brass Torus 720p PNG](assets/v0.9/studio_glass_and_brass.png) | ![Sunlit Concrete and Marble Atrium 720p PNG](assets/v0.9/sunlit_atrium.png) |
| **Snell Refraction, Beer-Lambert Glass & GGX Brass** (`40 spp`, `140.9 s`, `56.5 MB` RSS) · Thin-lens bokeh DoF, `marble_veined` floor & `wood_oak` backdrop · [`studio_glass_and_brass_still.bscene`](scenes/v0.9/studio_glass_and_brass_still.bscene) | **Volumetric `god_rays`, Colonnade GI & Reflecting Pool** (`32 spp`, `136.9 s`, `56.4 MB` RSS) · Repeating `concrete_rough` columns, wet marble & mirror pool · [`sunlit_atrium_still.bscene`](scenes/v0.9/sunlit_atrium_still.bscene) |

*(Earlier engine generations — **`v0.8.0`**, **`v0.6.0`**, **`v0.5.0`**, **`v0.4.0`**, **`v0.2.0`**, and **`v0.1.0`** — live in [`archive/`](archive/) and [Archive: Earlier Versions](#archive-earlier-versions-v080-v060-v050-v040-v020--v010) below.)*

---

## Core Architecture

- **CPU Monte Carlo Path Tracer & Wavelet Denoiser (`src/pathtrace.rs`, `src/denoise.rs`, `src/post.rs`):** Supports `pipeline pathtrace` up to `1920×1080` (`2,500,000` still pixels) with Halton + Cranley-Patterson sub-pixel QMC sampling, thin-lens bokeh DoF, Cook-Torrance GGX + Fresnel-Schlick + clearcoat BRDF, dielectric Snell refraction + Beer absorption (`sphere`, `water_plane` with underwater `skip_water`), 4-octave FBM `terrain`, `torus`, `round_cone`, 3D procedural bump mapping, Welford adaptive stopping, direct sun + emissive NEE, Rayleigh/Mie clouds + `god_rays`, 3×3 normal-guarded despeckle, 5-pass Edge-Avoiding À-Trous denoising, HDR bloom, and Narkowicz ACES filmic grading with `-t 1 == -t 4` bit-exact SHA-256 parity.
- **5 Built-In Seamless Triplanar PBR Material Packs (`src/assets.rs`):** Procedurally generates tileable `128×128` albedo/roughness/bump maps in memory (`concrete_rough`, `wood_oak`, `cobble_wet`, `marble_veined`, `brick_aged`), plus sandboxed loading of external `materials` `.png` texture packs from `assets_bank/manifest.json`.

- **Truecolor Atmospheric Painter & Post-Process (`src/color.rs`, `src/layers.rs`, `src/post.rs`):** Supports `pipeline color` scenes across `150×42`, `160×90`, and native `1280×720` with layered 1D/2D `fbm` heightfields, Bezier trunks/grass/garlands, planar water reflections, deterministic phase-looping particles, O(1) `[f64; 3]` sliding-window separable box blur, HDR highlight bloom, and bit-identical `-t 1 == -t 4` threading via `std::thread::scope`.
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
- **Pure-Rust 1-Bit, 256-Color GIF89a, Lossless PNG, P6 PPM & ANSI (`src/gif.rs`, `src/png.rs`, `src/main.rs`):** Built-in zero-dependency LZW GIF exporter (`1bit` 2-color & `color` 256-color Bayer-dithered `GifColorWriter`), streaming uncompressed-DEFLATE lossless 24-bit RGB/32-bit RGBA `.png` exporter (`~64 KB` staging memory) + RFC 1951 Inflate `.png` decoder, plus binary Netpbm `P6` (`.ppm` / `-`) and DEC 2026 `.ansi` frame export.
- **Composable 2D Layers, Pixel Stamps & Full-Color 3D SDFs (`src/dsl.rs`, `src/layers.rs`, `src/sdf.rs`, `src/accel.rs`, `src/render.rs`):** Author arbitrary back-to-front color worlds directly in `.bscene` (`sky`, `ridge`, `ground`, `pattern`, `shape2d`, `sprite`, `water_mirror`, `particles`, `sdf3d`), define inline `stamp` pixel-art grids (`scale2x` EPX upscaling), and raymarch full-color 3D SDF geometry (`color "#hex"`, HDR `emissive`, `roughness`, `pattern grid|fbm|checker|rings`).
- **Global Asset Bank & Built-In `nullcast mcp` Server (`src/assets.rs`, `src/mcp.rs`, `src/json.rs`, `assets_bank/`):** Ships 16 clean-room built-in pixel stamps, 6 palettes, and 3 starter templates plus sandboxed `manifest.json` pack loading (`.png`, `.ppm`, `.pgm`, `.stamp`). Run `nullcast mcp` to expose `search_assets`, `list_palettes`, `get_scene_syntax`, `render_preview` (PNG + ASCII), and sandboxed `export_scene` over JSON-RPC 2.0 `stdin`/`stdout` so any AI client composes scenes in ~30 lines of text while CPU Rust renders pixels locally.
- **Offline Scene & WASM Browser Studio ([`tools/studio.html`](tools/studio.html), `wasm/`):** Single-file, zero-dependency visual `.bscene` editor featuring live in-browser editing & PNG saving for `1bit`, `color`, composable layers, and color 3D scenes via `./scripts/build-wasm.sh` -> `tools/nullcast.wasm` (`nc_render_rgba_frame`), offline file picker support for `file://`, and automatic XZ/ZY JS fallback preview.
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

### Render Photorealistic HD Stills, Live Terminal Playback & Exports

```bash
# Latest v0.9.0 photorealistic path-traced 720p & Full-HD 1080p PNG stills
./target/release/nullcast export scenes/v0.9/sunset_fjord_still.bscene -o fjord_720p.png --threads 4
./target/release/nullcast export scenes/v0.9/studio_glass_and_brass_still.bscene -o studio_1080p.png --width 1920 --height 1080 --samples 24 --threads 4
./target/release/nullcast export scenes/v0.9/rainy_neon_alley_still.bscene -o alley_720p.png --samples 36 --exposure 1.40

# Quick terminal preview of a pathtrace scene or v0.7/v0.8 interactive loop playback
./target/release/nullcast live scenes/v0.9/rainy_neon_alley_still.bscene --mode half --width 160 --height 90
./target/release/nullcast live archive/scenes/v0.7/cyberpunk_alley_4s.bscene --mode ascii-rgb
./target/release/nullcast live archive/scenes/v0.7/cozy_village_6s.bscene --mode half
./target/release/nullcast live archive/scenes/v0.7/neon_3d_orbit_6s.bscene --mode ascii-rgb

# Archived v0.5/v0.6 color atmospheric & v0.1-v0.4 1-bit SDF scenes
./target/release/nullcast live archive/scenes/v0.5/christmas_tree_12s.bscene --mode ascii-rgb
./target/release/nullcast live archive/scenes/v0.4/skyline_colonnade_loop_6s.bscene --mode bin
./target/release/nullcast live archive/scenes/v0.4/citadel_short_film_12s.bscene --mode braille --width 256 --height 144
```

### Hot-Reload Watch, GIF/PPM Exports, Gemini Prompting & Diagnostics

```bash
# Live hot-reload while editing pathtrace, color, or 1-bit .bscene files
./target/release/nullcast watch archive/scenes/v0.7/cyberpunk_alley_4s.bscene --mode ascii-rgb

# Export lossless 24-bit PNG stills, 256-color/1-bit GIFs, or stream P6 PPM
./target/release/nullcast export archive/scenes/v0.7/cozy_village_6s.bscene -o village_hd.png --width 1280 --height 720
./target/release/nullcast export archive/scenes/v0.7/cyberpunk_alley_4s.bscene -o alley.gif --scale 2 --loop
./target/release/nullcast export archive/scenes/v0.7/cyberpunk_alley_4s.bscene -o - --threads 4 > stream.ppm

# Browse built-in & external pixel stamps / PBR packs or verify assets_bank/
./target/release/nullcast assets list
./target/release/nullcast assets verify assets_bank

# Generate a photoreal pathtrace .bscene recipe using Gemini prompting (zero pip packages)
python3 tools/gemini_prompt.py --show-prompt "autumn mountain temple beside a calm lake"
# GEMINI_API_KEY=... python3 tools/gemini_prompt.py "moonlit marble temple beside a pool" -o temple.png --width 1280 --height 720 --samples 24

# Optional MCP stdio server for AI-assisted scene prompting (Antigravity / Claude Desktop / Cursor)
./target/release/nullcast mcp --asset-dir assets_bank --out-dir ./nullcast_out

# Stream piped ffmpeg footage through --filter painterly live or to 256-color GIF
ffmpeg -i clip.mp4 -vf scale=160:90 -f image2pipe -vcodec ppm - | \
  ./target/release/nullcast ingest - --fps 24 --filter painterly --mode ascii-rgb

# Stream bake -> stdin inspect / pipe playback in O(1) memory
./target/release/nullcast bake archive/scenes/v0.4/skyline_colonnade_loop_6s.bscene -o - | ./target/release/nullcast inspect-bvid -

# Build optional offline WASM engine (pathtrace + color + 1bit) for tools/studio.html
./scripts/build-wasm.sh

# Bake & play streaming .bvid (v2 adaptive tile codec default, or --codec v1)
./target/release/nullcast bake archive/scenes/v0.1/forest_walk_30s.bscene -o forest.bvid
./target/release/nullcast play forest.bvid --mode bin --loop

# Export diagnostic 1-bit .pbm passes & check -t 1 == -t 4 SHA-256 determinism
./target/release/nullcast inspect archive/scenes/v0.4/citadel_short_film_12s.bscene --frame 150 --out-dir diag/
./target/release/nullcast bench scenes/v0.9/sunset_fjord_still.bscene --width 160 --height 90 --samples 8
./target/release/nullcast bench archive/scenes/v0.7/cyberpunk_alley_4s.bscene
```

See [COMMANDS.md](COMMANDS.md) for all flags, interactive key bindings, `pipeline pathtrace` syntax, and multi-shot timelines.

### AI-Assisted Prompting Only (Gemini or Optional `nullcast mcp`)

`nullcast` contains **zero AI weights or neural inference** — all pixel synthesis happens deterministically on your CPU. You can use AI strictly to **prompt/author `.bscene` text recipes**, choosing either direct Gemini prompting or optional MCP:

1. **Direct Gemini Prompting (Recommended right now, zero MCP setup):**
   - **Gemini Web / AI Studio (no API key needed):** Copy the ready-to-use prompt guide in [`prompts/GEMINI_PROMPT.md`](prompts/GEMINI_PROMPT.md) (or print a filled prompt via `python3 tools/gemini_prompt.py --show-prompt "autumn shrine by a lake"`), paste Gemini's `.bscene` output into `scene.bscene`, and run `./target/release/nullcast export scene.bscene -o scene.png --width 1280 --height 720 --samples 24`.
   - **Gemini API (zero third-party Python packages, stdlib only):**
     ```bash
     export GEMINI_API_KEY="your-key"
     python3 tools/gemini_prompt.py "moonlit cyberpunk alley with puddles" -o out/alley.png --width 1280 --height 720 --samples 24 --scene-out out/alley.bscene
     ```
2. **Optional MCP Server (`nullcast mcp` — also prompting-only):** Add this entry to an MCP-capable client (Antigravity, Claude Desktop, Cursor) if you want the model to discover `assets_bank/` stamps, validate `.bscene` recipes, and invoke CPU `.png`/`.gif` exports directly:
   ```json
   {
     "mcpServers": {
       "nullcast": {
         "command": "/path/to/nullcast",
         "args": ["mcp", "--asset-dir", "/path/to/assets_bank", "--out-dir", "./nullcast_out"]
       }
     }
   }
   ```

---

## Measured Benchmarks & Determinism

Measured with `./bench.sh` (release build, `./scripts/safe-cargo.sh`, zero external crates):

| Engine | Scene | Resolution | Frames | Live Rate | Multi-Thread (`-t 4`) | Output / Compression | `-t 1 == -t 4` SHA-256 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `v0.9.0` | `scenes/v0.9/sunset_fjord_still.bscene` | `1280×720` | `1 @ 24 spp` | — (HD still) | `204.89 s` (`-t 4`) | `2.77 MB` lossless PNG · `56.3 MB` RSS | Match |
| `v0.9.0` | `scenes/v0.9/rainy_neon_alley_still.bscene` | `1280×720` | `1 @ 36 spp` | — (HD still) | `142.89 s` (`-t 4`) | `2.77 MB` lossless PNG · `56.3 MB` RSS | Match |
| `v0.9.0` | `scenes/v0.9/studio_glass_and_brass_still.bscene` | `1280×720` | `1 @ 40 spp` | — (HD still) | `140.95 s` (`-t 4`) | `2.77 MB` lossless PNG · `56.5 MB` RSS | Match |
| `v0.9.0` | `scenes/v0.9/sunlit_atrium_still.bscene` | `1280×720` | `1 @ 32 spp` | — (HD still) | `136.93 s` (`-t 4`) | `2.77 MB` lossless PNG · `56.4 MB` RSS | Match |
| `v0.8.0` | `archive/scenes/v0.7/cyberpunk_alley_4s.bscene` | `160×90` | `120 @ 30fps` | `357.2 fps` (`2.80 ms/f`) | `0.34 s` (render 120f) | `102,494 B/f` `ascii-rgb` · `5.2M` RSS | Match |
| `v0.8.0` | `archive/scenes/v0.7/cozy_village_6s.bscene` | `160×90` | `180 @ 30fps` | `278.9 fps` (`3.59 ms/f`) | `0.63 s` (render 180f) | `720p PNG` in `179.5 ms` (`48.3 MB` RSS) | Match |
| `v0.8.0` | `archive/scenes/v0.7/neon_3d_orbit_6s.bscene` | `160×90` | `180 @ 30fps` | `80.0 fps` (`12.50 ms/f`) | `2.24 s` (render 180f) | Color 3D SDF + shadows + grid + bloom | Match |
| `v0.6.0` | `archive/scenes/v0.5/christmas_tree_12s.bscene` | `160×90` | `360 @ 30fps` | `255.8 fps` (`3.91 ms/f`) | `1.41 s` (render 360f) | `51,403 B/f` `ascii-rgb` · `3.6M` GIF | Match |
| `v0.5.0` | `archive/scenes/v0.5/lakeside_seasons_24s.bscene` | `160×90` | `720 @ 30fps` | `308.1 fps` (`3.25 ms/f`) | `2.44 s` (render 720f) | `23,068 B/f` `ascii-rgb` · `5.3M` GIF | Match |
| `v0.5.0` | `archive/scenes/v0.5/weather_waterfall_20s.bscene` | `160×90` | `600 @ 30fps` | `469.2 fps` (`2.13 ms/f`) | `1.31 s` (render 600f) | `35,203 B/f` `ascii-rgb` · `4.3M` GIF | Match |
| `v0.4.0` | `archive/scenes/v0.4/skyline_colonnade_loop_6s.bscene` | `128×36` | `180 @ 30fps` | `86.4 fps` (`11.58 ms/f`) | `2.16 s` (bake) | `35,452 B` `.bvid` (`2.92×`, `7.4%` vs v1) | Match |
| `v0.4.0` | `archive/scenes/v0.4/citadel_short_film_12s.bscene` | `128×36` | `360 @ 30fps` | `56.8 fps` (`17.61 ms/f`) | `6.68 s` (bake) | `17,760 B` `.bvid` (`11.68×`, `2.5%` vs v1) | Match |
| `v0.4.0` | `archive/scenes/v0.4/kinetic_array_orbit_8s.bscene` | `128×36` | `240 @ 30fps` | `82.2 fps` (`12.16 ms/f`) | `2.81 s` (bake) | `33,062 B` `.bvid` (`4.18×`, `3.8%` vs v1) | Match |
| `v0.2.0` | `archive/scenes/v0.2/forest_short_film_20s.bscene` | `128×36` | `600 @ 30fps` | `69.7 fps` (`14.34 ms/f`) | `8.27 s` (bake) | `98,506 B` `.bvid` (`3.51×`, `1.8%` vs v1) | Match |
| `v0.1.0` | `archive/scenes/v0.1/forest_walk_30s.bscene` | `128×36` | `900 @ 30fps` | `95.6 fps` (`10.46 ms/f`) | `9.19 s` (bake) | `160,370 B` `.bvid` (`3.23×`) | Match |
| `v0.1.0` | `archive/scenes/v0.1/loop_rain_4s.bscene` | `128×36` | `120 @ 30fps` | `54.5 fps` (`18.33 ms/f`) | `2.22 s` (bake) | `12,165 B` `.bvid` (`5.68×`) | Match |
| `v0.1.0` | `archive/scenes/v0.1/loop_tunnel_4s.bscene` | `128×36` | `120 @ 30fps` | `438.7 fps` (`2.28 ms/f`) | `0.28 s` (bake) | `22,905 B` `.bvid` (`3.02×`) | Match |
| `v0.1.0` | `archive/scenes/v0.1/monolith_orbit_10s.bscene` | `128×36` | `300 @ 30fps` | `76.4 fps` (`13.09 ms/f`) | `3.81 s` (bake) | `25,703 B` `.bvid` (`6.72×`) | Match |

Peak RSS measurements (`/usr/bin/time -v`): **~4.9–5.3 MB** at `160×90` (`color` loops), **~4.2–4.8 MB** for 900-frame `1bit` bakes, **`48.3 MB`** for non-pathtraced `1280×720` PNG export, **`56.3–56.5 MB`** (`57,612–57,880 KB`) for full Monte Carlo path-traced `1280×720` PNG export, and **`121.2 MB`** (`124,144 KB`) for **`1920×1080` Full-HD** path-traced PNG export (`--samples 8`).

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
assets_bank/               # Sample external starter pack (manifest.json + .stamp sprites)
assets/
  v0.9/                    # v0.9.0 photorealistic 1280x720 path-traced PNG showcase stills
scenes/
  v0.9/                    # v0.9.0 photorealistic PBR path-traced .bscene still recipes
archive/
  assets/v0.{1,2,4,5,8}/   # Archived GIF & PNG renders from earlier versions
  assets/christmas/        # Archived v0.6.0 HD 720p MP4/GIF/PNG & ASCII-RGB showcases
  scenes/v0.{1,2,4,5,7}/   # Archived .bscene scenes from v0.1.0..v0.8.0
src/
  lib.rs                   # #![forbid(unsafe_code)], shared errors & modes
  main.rs                  # CLI (live, watch, bake, play, ingest, export, assets, mcp, inspect, inspect-bvid, bench)
  pathtrace.rs             # v0.9.0 QMC path tracer (GGX, Snell glass/water, NEE, sky/clouds, adaptive)
  denoise.rs               # 3x3 normal-guarded firefly despeckle + 5-pass Edge-Avoiding A-Trous denoiser
  color.rs                 # Linear Rgb, ramps, SpriteImage, EPX/Scale2x, fbm_2d & fbm_3d
  post.rs                  # O(1) separable box blur, dual-radius HDR bloom, ACES filmic grading & haze
  layers.rs                # Composable 2D layers, presets, planar reflection & deterministic particles
  png.rs                   # Zero-dep lossless PNG writer & bounded RFC 1951 DEFLATE PNG decoder
  json.rs                  # Zero-dep RFC 8259 JSON parser/encoder (shared by AssetBank & MCP)
  assets.rs                # Built-in stamps/palettes, 5 seamless triplanar PBR packs & sandboxed manifest loader
  mcp.rs                   # Zero-dep JSON-RPC 2.0 stdio MCP server (`nullcast mcp`)
  math.rs                  # Vec3, Aabb, CameraBasis, integer hashes, loop phase
  dsl.rs                   # .bscene parser (1bit, color, layers, stamps, timelines, security checks)
  sdf.rs                   # Analytic SDFs, 1-bit & RGB CSG materials, 3x3 seam-free infinite biomes
  accel.rs                 # Contiguous pre-order FlatBvh (1-bit & Color) + scene compiler
  render.rs                # Work-stealing 1-bit & Color 3D tile renderer, reprojection, rigs
  quantize.rs              # 64x64 blue-noise + Bayer LUTs, hysteresis, SWAR u64
  codec.rs                 # Streaming .bvid v1/v2 codec, BVIX seek table, hardened decoder
  ingest.rs                # Streaming/single P5/P6/raw loader & painterly ingest pipeline
  gif.rs                   # Pure-Rust 2-color & 256-color Bayer GIF89a + LZW exporter
  present.rs               # Mux-aware DEC 2026 presenter (ascii-rgb/bin/braille/half/sixel/kitty)
tests/
  codec_hardening.rs       # Adversarial & mutation tests for untrusted .bvid streams
wasm/                      # Zero-dependency cdylib WebAssembly engine (1bit & color) for tools/studio.html
prompts/GEMINI_PROMPT.md   # Copy-paste Gemini prompt specification for authoring .bscene recipes
tools/gemini_prompt.py     # Stdlib-only Python helper (Gemini API or --show-prompt -> nullcast export)
tools/studio.html          # Zero-dependency offline 1-bit & color WASM browser studio
install.sh / install.ps1   # SHA-256 verified prebuilt binary installers
scripts/safe-cargo.sh      # Low-RAM cgroup-capped cargo wrapper
scripts/build-wasm.sh      # Builds tools/nullcast.wasm (when wasm32 target installed)
LICENSE                    # MIT License (Copyright (c) 2026 V Pachaiah Pullaiah Arun Kumar)
THIRD_PARTY_NOTICES.md     # Prior art attributions, spec notices, showcase tooling credits & disclaimer
CHANGELOG.md               # Release history
CONTRIBUTING.md            # Contributor guidelines & determinism rules
SECURITY.md                # Security policy & parser ceilings
CODE_OF_CONDUCT.md         # Community conduct policy
COMMANDS.md                # Full CLI & multi-shot .bscene reference
TESTING.md                 # 4-tier testing & visual defect catalogue
bench.sh                   # Automated test, benchmark, RSS & determinism suite
```

---

## Archive: Earlier Versions (`v0.8.0`, `v0.6.0`, `v0.5.0`, `v0.4.0`, `v0.2.0` & `v0.1.0`)

Earlier versioned asset & scene sets live inside [`archive/scenes/`](archive/scenes/) and [`archive/assets/`](archive/assets/).

<details>
<summary><strong>Engine v0.8.0 — Global Asset Bank, Composable 2D Pixel Layers & Color 3D SDFs (3 scenes)</strong></summary>

| `archive/scenes/v0.7/cyberpunk_alley_4s.bscene` | `archive/scenes/v0.7/cozy_village_6s.bscene` | `archive/scenes/v0.7/neon_3d_orbit_6s.bscene` |
| :---: | :---: | :---: |
| ![Cyberpunk Alley](archive/assets/v0.8/cyberpunk_alley.gif) | ![Cozy Village](archive/assets/v0.8/cozy_village.gif) | ![Neon 3D Orbit](archive/assets/v0.8/neon_3d_orbit.gif) |
| **357.2 fps** (`160×90`, **5.3 MB RSS**) · [`320×180` GIF](archive/assets/v0.8/cyberpunk_alley.gif) · [`640×360` PNG](archive/assets/v0.8/cyberpunk_alley.png) | **278.9 fps** (`160×90`, `720p` PNG in `179 ms`) · [`320×180` GIF](archive/assets/v0.8/cozy_village.gif) · [`640×360` PNG](archive/assets/v0.8/cozy_village.png) | **80.0 fps** (`160×90`, color 3D SDF + glow) · [`320×180` GIF](archive/assets/v0.8/neon_3d_orbit.gif) · [`640×360` PNG](archive/assets/v0.8/neon_3d_orbit.png) |

</details>

<details>
<summary><strong>Engine v0.6.0 — Holiday Aurora Christmas Tree Showcase (1 scene, 720p + ASCII-RGB)</strong></summary>

| Terminal `--mode ascii-rgb` ↔ `1280×720` CPU Bloom | Native `1280×720` Procedural Holiday Showcase |
| :---: | :---: |
| ![nullcast christmas tree split ascii-rgb vs 720p bloom](archive/assets/christmas/christmas_tree_split_hero.png) | ![nullcast christmas tree 12s winter aurora loop](archive/assets/christmas/christmas_tree.gif) |
| **Seasonal Night Aurora & Christmas Tree (12s loop)**<br>Left: genuine `--mode ascii-rgb` (`*`, `+`, `/`, `\`, `~`, `o`); Right: native `1280×720` HDR bloom. Includes `1280×720` H.264 showcase videos ([HD](archive/assets/christmas/christmas_tree_hd.mp4), [ASCII-RGB](archive/assets/christmas/christmas_tree_ascii_hd.mp4), [Split](archive/assets/christmas/christmas_tree_showcase.mp4)) & [ASCII GIF](archive/assets/christmas/christmas_tree_ascii.gif).<br>**`nullcast live archive/scenes/v0.5/christmas_tree_12s.bscene --mode ascii-rgb`** | **Northern Lights, Tree Topper & Frozen Pond (12s)**<br>`255.8 fps` at `160×90` (`3.91 ms/f`), 6-tier conifer boughs, Bezier tinsel ribbons, 54 additive ornaments, wrapped gifts, phase snow, and planar reflection.<br>**`nullcast export archive/scenes/v0.5/christmas_tree_12s.bscene --scale 2 --loop -o tree.gif`** |

</details>

<details>
<summary><strong>Engine v0.5.0 — Truecolor Atmospheric Presets (2 scenes, dual-radius bloom & reflections)</strong></summary>

| `archive/scenes/v0.5/lakeside_seasons_24s.bscene` | `archive/scenes/v0.5/weather_waterfall_20s.bscene` |
| :---: | :---: |
| ![Four-season willow lakeside 24s loop](archive/assets/v0.5/lakeside_seasons.gif) | ![Moonlit canyon waterfall and fireflies 20s loop](archive/assets/v0.5/weather_waterfall.gif) |
| **Four-Season Willow Lakeside (24s seamless loop)**<br>`308.1 fps` (`3.25 ms/f`), `fbm_2d` foliage + Bezier willow strands & pendulum swing, planar mirror ripple water reflection, phase-looping leaves/snow/fireflies, dual-radius bloom & haze across Spring → Summer → Autumn → Winter.<br>**`nullcast live archive/scenes/v0.5/lakeside_seasons_24s.bscene --mode ascii-rgb`** | **Moonlit Canyon Waterfall & Fireflies (20s seamless loop)**<br>`469.2 fps` (`2.13 ms/f`), glowing canyon chute & plunge splash foam, wind-bent Bezier grass banks, rain streaks, ring ripples, and additive radial amber firefly point lights.<br>**`nullcast live archive/scenes/v0.5/weather_waterfall_20s.bscene --mode half`** |

</details>

<details>
<summary><strong>Engine v0.4.0 — CSG Rotation, Array Repeat & .bvid v2 (3 scenes)</strong></summary>

| `archive/scenes/v0.4/skyline_colonnade_loop_6s.bscene` | `archive/scenes/v0.4/citadel_short_film_12s.bscene` | `archive/scenes/v0.4/kinetic_array_orbit_8s.bscene` |
| :---: | :---: | :---: |
| ![v0.4 open-sky colonnade loop](archive/assets/v0.4/skyline_colonnade_loop.gif) | ![v0.4 3-shot brutalist citadel short film](archive/assets/v0.4/citadel_short_film.gif) | ![v0.4 modular courtyard & twisted obelisk orbit](archive/assets/v0.4/kinetic_array_orbit.gif) |
| **v0.4.0 · Repeating Architecture Loop (6s)**<br>`biome none` + `CameraPath::Tunnel` (`loop true`), 3D `repeat`, Euler `rot`, `smooth_subtract` oculus skylights, `.bvid` v2 (`35,452 B`).<br>**`nullcast live archive/scenes/v0.4/skyline_colonnade_loop_6s.bscene --mode braille --width 256 --height 144`** | **v0.4.0 · 3-Shot Citadel Short Film (12s)**<br>`walk` → `cut` low-angle → `dissolve` `orbit`, `rot 0 45 0` diamond slabs, `smooth_subtract` core, `.bvid` v2 (`17,760 B`, `11.68×`).<br>**`nullcast live archive/scenes/v0.4/citadel_short_film_12s.bscene --mode bin`** | **v0.4.0 · Infinite Courtyard Obelisk Orbit (8s)**<br>`repeat 14 0 14` diamond obelisk perimeter (`±7, ±7`) around a 3-tier twisted `rot` monument + core orb (`33,062 B`, exact `f0 == f240`).<br>**`nullcast live archive/scenes/v0.4/kinetic_array_orbit_8s.bscene --mode braille --width 256 --height 144`** |

</details>

<details>
<summary><strong>Engine v0.2.0 — Multi-Shot Timeline (1 scene)</strong></summary>

| `archive/scenes/v0.2/forest_short_film_20s.bscene` | Details |
| :---: | --- |
| ![v0.2 3-shot forest short film](archive/assets/v0.2/forest_short_film.gif) | **v0.2.0 · 3-Shot Multi-Camera Film (20s)**<br>`establishing` walk → `canopy_tilt` dissolve (`1.2s`) → `clearing_reveal` orbit around carved monolith.<br>**`nullcast watch archive/scenes/v0.2/forest_short_film_20s.bscene --mode bin`** |

</details>

<details>
<summary><strong>Engine v0.1.0 — Canonical Biome Scenes & Terminal Modes (4 scenes)</strong></summary>

#### Terminal Output Modes (`--mode bin` `0`/`1` & `--mode braille`)

![nullcast terminal modes preview](archive/assets/v0.1/terminal_modes.png)

#### `v0.1.0` Scenes (`256×144` Blue-Noise + Temporal Hysteresis `.bvid` Streams)

| `archive/scenes/v0.1/forest_walk_30s.bscene` | `archive/scenes/v0.1/loop_rain_4s.bscene` |
| :---: | :---: |
| ![30s misty forest walk](archive/assets/v0.1/forest_walk.gif) | ![4s seamless rain loop](archive/assets/v0.1/loop_rain.gif) |
| **v0.1.0 · Misty Conifer Trail (30s)** — `walk` rig, swaying canopies<br>**`nullcast live archive/scenes/v0.1/forest_walk_30s.bscene --mode bin`** | **v0.1.0 · Night Rain & Gate (4s)** — `rain` rig + smooth CSG<br>**`nullcast live archive/scenes/v0.1/loop_rain_4s.bscene --mode braille --width 256 --height 144`** |

| `archive/scenes/v0.1/loop_tunnel_4s.bscene` | `archive/scenes/v0.1/monolith_orbit_10s.bscene` |
| :---: | :---: |
| ![4s seamless brutalist tunnel](archive/assets/v0.1/loop_tunnel.gif) | ![10s seamless monolith orbit](archive/assets/v0.1/monolith_orbit.gif) |
| **v0.1.0 · Brutalist Tunnel Corridor (4s)** — `tunnel` loop rig<br>**`nullcast live archive/scenes/v0.1/loop_tunnel_4s.bscene --mode half --width 128 --height 72`** | **v0.1.0 · Carved Monolith Orbit (10s)** — `orbit` rig + soft shadows<br>**`nullcast live archive/scenes/v0.1/monolith_orbit_10s.bscene --mode braille --width 256 --height 144`** |

</details>

---

## Credits, Prior Art & Attributions

`nullcast` is a clean-room implementation (`std`-only, zero external Rust crates), and credits the published graphics techniques, terminal standards, and visual studies on which these ideas build:

- **Signed Distance Fields, Path Tracing & Denoising:** Analytic primitive SDFs and smooth CSG blending build on published foundations by **Inigo Quilez** ([iquilezles.org](https://iquilezles.org/articles/)), alongside over-relaxed sphere tracing by **John C. Hart** (1996), GGX microfacet BRDF by **Bruce Walter et al.** (*EGSR*, 2007), Fresnel reflectance by **Christophe Schlick** (1994), Halton QMC sampling (1960) with Cranley-Patterson scrambling, Welford variance estimation (1962), **Edge-Avoiding À-Trous Wavelet Denoising** by **Holger Dammertz et al.** (*HPG*, 2010), and ACES filmic tone mapping by **Krzysztof Narkowicz**.
- **Ordered Blue-Noise & Bayer Halftoning:** `64×64` blue-noise rank permutation implements the **Void-and-Cluster** method by **Robert Ulichney** (*Proc. SPIE 1913*, 1993); optional `4×4` threshold matrices implement **Bryce E. Bayer** (1973).
- **Procedural Noise & Atmospheric Creative Inspirations:** `2D fBm` value noise follows **Ken Perlin**'s octave synthesis tradition. The atmospheric truecolor ASCII renders (`lakeside_seasons`, `weather_waterfall`) and painterly ingest trail filter were inspired aesthetically by atmospheric terminal art & creative-coding studies including **lakeside.py**, **@GLYPH.REALMS**, and **@VINILS** (with zero copied source code or third-party media).
- **Open Specifications & Showcase Utilities:** GIF89a / LZW (expired patents), PNG (uncompressed DEFLATE), Netpbm, ANSI/DEC Mode 2026, VT340 Sixel, Kitty Graphics Protocol (Kovid Goyal), Unicode Braille, RFC 8259 JSON / JSON-RPC 2.0 MCP, and NIST FIPS 180-4 SHA-256. External local packaging utilities (`FFmpeg`/`libx264`, `DejaVu Sans Mono` under Bitstream Vera License, `Pillow` under MIT-CMU) are used solely out-of-process to generate the archived showcase assets in `archive/assets/christmas/`. Optional Gemini prompts ([`prompts/GEMINI_PROMPT.md`](prompts/GEMINI_PROMPT.md), [`tools/gemini_prompt.py`](tools/gemini_prompt.py)) write `.bscene` text recipes only; no neural weights live inside `nullcast`.

---

## License & Disclaimer

- **License:** Released under the [MIT License](LICENSE) (`Copyright (c) 2026 V Pachaiah Pullaiah Arun Kumar (Cherie05)`). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for complete attributions and notices.
- **Disclaimer:** Provided **"AS IS"**, without warranty of any kind per the [MIT License](LICENSE). Built-in exports (`.bvid`, `.pbm`, `.ppm`, `.ansi`, and `GIF89a`) run standalone with zero external codecs; pre-rendered `.mp4` showcase files are social/demo renders. `nullcast` refers solely to this Rust graphics & terminal engine (`Cherie05/nullcast`) and is unrelated to any other similarly named organizations or platforms.
