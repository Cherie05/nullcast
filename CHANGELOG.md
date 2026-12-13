# Changelog

All notable changes to **`nullcast`** are documented in this file.

## [0.8.0] — Global Asset Bank, Color 3D SDF, Lossless PNG & Gemini/MCP Prompting (`2026-12-13`)

### Added
- **Lossless Zero-Crate PNG Codec (`src/png.rs`):** Streaming `BTYPE=00` uncompressed-DEFLATE PNG writer (`~64 KB` staging memory even at `1280×720`) plus full RFC 1951 DEFLATE Inflate decoder (`PNG` types 0/2/3/4/6) and `nullcast export -o out.png [--frame N | --time T] [--width W --height H]`.
- **Composable 2D Scene Language & Pixel Stamps (`src/dsl.rs`, `src/color.rs`, `src/layers.rs`):** Added quoted strings & `"#rrggbb"` hex colors to `.bscene`, `stamp <name>` pixel-art grids, `ColorFrame::blit_sprite` with 2x EPX/Scale2x upscaling, and arbitrary back-to-front `layer sky|ridge|ground|pattern|shape2d|sprite|water_mirror|particles|sdf3d` composition.
- **Full-Color 3D SDF Pipeline (`src/sdf.rs`, `src/accel.rs`, `src/render.rs`, `wasm/`):** Added 24-bit RGB `color`, HDR `emissive`, `roughness` Blinn-Phong specular, and `pattern solid|checker|fbm|grid|rings` to all 3D primitives and procedural biomes, plus live `.bscene` text editing & PNG saving in `tools/studio.html`.
- **Global Asset Bank & Shared RFC 8259 JSON Codec (`src/json.rs`, `src/assets.rs`, `assets_bank/`):** Added 16 clean-room built-in pixel stamps, 6 palettes, 3 templates, verified `assets_bank/manifest.json` loading (`.png`, `.ppm`, `.pgm`, `.stamp` with sandbox traversal checks), `--asset-dir`, and `nullcast assets list|verify`.
- **AI-Assisted Prompting Only (`prompts/GEMINI_PROMPT.md`, `tools/gemini_prompt.py`, `src/mcp.rs`):** Added a zero-dependency stdlib Python helper and one-shot Gemini prompt guide for generating `.bscene` text recipes via Gemini Web or `GEMINI_API_KEY`, alongside an optional zero-dependency JSON-RPC 2.0 `stdio` MCP server (`nullcast mcp`) exposing `search_assets`, `list_palettes`, `get_scene_syntax`, `render_preview`, and sandboxed `export_scene` while CPU Rust renders all pixels locally.
- **Canonical Scenes & Showcase Assets:** Added `scenes/v0.7/cyberpunk_alley_4s.bscene`, `scenes/v0.7/cozy_village_6s.bscene`, `scenes/v0.7/neon_3d_orbit_6s.bscene`, and rendered showcases under `assets/v0.8/`.
- **Reduced 720p Bloom Peak RSS (`src/post.rs`):** Reused a 3-buffer blur layout (down from 4), cutting `1280×720` PNG export RSS to ~`48 MB` while keeping bloom output bit-identical.

### Changed
- Moved `v0.5.0` (`assets/v0.5/`) and `v0.6.0` (`assets/christmas/`, `scenes/v0.5/`) showcase assets and scenes into `archive/` alongside `v0.1.0`, `v0.2.0`, and `v0.4.0`.

## [0.6.0] — Unified `nullcast` Release & Holiday Showcase

### Changed
- Unified repository, Cargo crates (`nullcast`, `nullcast-wasm`), CLI binary, installer scripts, GitHub Actions release artifacts, WASM C ABI (`nc_*`), and browser studio (`tools/studio.html`) under the **`nullcast`** name *(formerly prototyped as `bitframe` in `v0.1`–`v0.5`)*.
- Reorganized repository documentation, license notices, prior-art attributions, and contributor/security governance files for public release.

### Added
- **Seasonal `christmas_tree` procedural preset (`src/dsl.rs`, `src/layers.rs`):** Winter night aurora, crescent moon, 5-pointed star topper with cross-flare, 6-tier conifer boughs, Bezier tinsel ribbons, 54 multi-color fairy lights, wrapped gift boxes, snowfall, frozen pond reflection, and scale-aware bloom across `150×42`, `160×90`, and `1280×720`.
- **Canonical Scene & Showcase Assets:** Added `scenes/v0.5/christmas_tree_12s.bscene` and `assets/christmas/` (`1280×720` H.264 `.mp4`s, looping `.gif`s, and `.png` keyframe hero banners).
- **Streaming `.ppm` & `.ansi` Export (`src/main.rs`):** Extended `nullcast export` to support binary Netpbm `P6` (`-o -` / `*.ppm`) and DEC 2026 synchronized ANSI (`*.ansi`) streams alongside built-in `.gif`.
- **Governance & Attributions:** Added `THIRD_PARTY_NOTICES.md`, `CONTRIBUTING.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`, `.gitattributes`, and GitHub issue/PR templates.

## [0.5.0]
- Added the parallel `pipeline color` atmospheric truecolor engine (`src/color.rs`, `src/layers.rs`, `src/post.rs`) featuring O(1) separable dual-radius bloom, atmospheric haze, planar water reflections, and `--mode ascii-rgb`.
- Added 256-color Bayer-dithered GIF89a export (`GifColorWriter`), `--filter painterly` external ingest, `lakeside_seasons` & `weather_waterfall` presets, and color WASM rendering (`nc_render_rgba_frame`).
- Archived `v0.1`, `v0.2`, and `v0.4` scenes/assets under `archive/`.

## [0.4.0]
- Added Euler primitive rotation, `3D` array repetition, `.bvid` v2 `8×8` tile-mask adaptive delta codec with trailing `BVIX` seek table, streaming `ingest`, stdin/stdout pipes, adversarial codec hardening tests, and standalone offline WASM Studio (`tools/studio.html`).

## [0.3.0]
- Added 3D depth motion reprojection, multiplexer-aware DEC Mode 2026 synchronization (`tmux` / `screen` / `Zellij`), and Sixel / Kitty terminal image output.

## [0.2.0]
- Added live hot-reloading (`watch`), raw TTY playback controls, built-in 1-bit GIF89a exporter, and multi-shot timeline transitions (`cut` / `dissolve`).

## [0.1.0]
- Initial clean-room 1-bit CPU SDF renderer, contiguous pre-order flat BVH, `64×64` void-and-cluster blue-noise dithering, `.bvid` v1 codec, and `bin` / `braille` / `half` terminal presenter.
