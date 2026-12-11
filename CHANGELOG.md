# Changelog

All notable changes to **`nullcast`** are documented in this file.

## [0.6.0] — Unreleased (`main`)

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
