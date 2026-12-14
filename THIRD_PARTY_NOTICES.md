# Third-Party Notices, Attributions, Prior Art & Disclaimer

## 1. Core `nullcast` Software (`MIT License`)

- **Project:** `nullcast` and `nullcast-wasm`
- **Copyright:** `Copyright (c) 2026 V Pachaiah Pullaiah Arun Kumar (Cherie05)`
- **License:** [MIT License](LICENSE)
- **Dependency & Clean-Room Guarantee:**
  - `[dependencies]` in `Cargo.toml` is completely empty (`std` only) and `src/lib.rs` enforces `#![forbid(unsafe_code)]`.
  - No external Rust crates are compiled into or linked by `nullcast`.
  - No third-party stock photos, audio tracks, textures, or prebuilt video clips are distributed with this repository; all visual assets are generated procedurally by `nullcast`'s own codebase.

---

## 2. Prior Art, Foundational Graphics Algorithms & Visual Inspirations

Every module inside `nullcast` is an original clean-room Rust implementation, and gratefully attributes the researchers, authors, protocol designers, and creative coders whose published algorithms or visual studies shaped the field:

- **Signed Distance Fields (SDFs), Smooth CSG, Soft Penumbra Shadows & Raymarching (`src/sdf.rs`, `src/render.rs`):**
  - Analytic SDF primitive distance equations, polynomial smooth-minimum CSG blending (`smooth_union` / `smooth_subtract`), ambient occlusion heuristics, and penumbra shadow estimation follow the published mathematical techniques of **Inigo Quilez** ([iquilezles.org](https://iquilezles.org/articles/)).
  - Over-relaxed sphere tracing (`omega = 1.2` with safe step-back fallback) draws from **John C. Hart**, *"Sphere Tracing: A Geometric Method for the Antialiased Ray Tracing of Implicit Surfaces"* (*The Visual Computer*, 1996).
- **Ordered Halftoning & Blue-Noise Dithering (`src/quantize.rs`):**
  - The toroidal `64×64` blue-noise permutation table (`BLUE_NOISE_64X64`) uses the **Void-and-Cluster** dither array method introduced by **Robert Ulichney**, *"The Void-and-Cluster Method for Dither Array Generation"* (*Proc. SPIE 1913*, 1993).
  - Optional `4×4` threshold ordered dithering implements the standard matrix by **Bryce E. Bayer**, *"An Optimum Method for Two-Level Rendition of Continuous-Tone Pictures"* (*IEEE ICC*, 1973).
- **Procedural Noise, Bloom & Atmospheric Aesthetic Inspirations (`src/color.rs`, `src/layers.rs`, `src/post.rs`, `src/ingest.rs`):**
  - Multi-octave fractal Brownian motion (`fbm_2d`) builds on the procedural noise and octave summation heritage pioneered by **Ken Perlin**.
  - Separable O(1)-per-pixel sliding-window box blur follows the classic iterated box-to-Gaussian approximation used across CPU software post-processing pipelines.
  - The atmospheric truecolor ASCII scenes (`lakeside_seasons`, `weather_waterfall`) and painterly ingest trail mode (`--filter painterly`) were inspired aesthetically by atmospheric terminal/creative-coding visuals — including **lakeside.py** (seasonal terminal landscape animation studies), **@GLYPH.REALMS** (bloom-lit atmospheric glyph scenes), and **@VINILS** (painterly misty motion-trailed footage aesthetics). No source code, scripts, or copyrighted footage from those works are used or redistributed here.
- **Open Formats, Terminal Protocols & Cryptography (`src/gif.rs`, `src/present.rs`, `src/codec.rs`, `src/ingest.rs`):**
  - **GIF89a & LZW:** Implemented cleanly from the 1989 CompuServe GIF89a public specification (all historical LZW compression patents expired worldwide in 2003–2004).
  - **Netpbm (`P1` / `P4` / `P5` / `P6`):** Open portable bitmap, graymap, and pixmap formats.
  - **Terminal Display Specs:** ANSI X3.64 / ECMA-48 24-bit SGR escapes, DEC Private Mode 2026 synchronized frame brackets, VT340/XTerm monochrome DCS Sixel, **Kitty Graphics Protocol** (created by **Kovid Goyal**, `kitty`, chunked `a=T,f=24`), and Unicode Braille Patterns (`U+2800..U+28FF`).
  - **SHA-256 Digest (`src/codec.rs`):** Clean-room Rust implementation matching **NIST FIPS 180-4** test vectors.

- **Built-In Lossless PNG, RFC 8259 JSON & JSON-RPC 2.0 MCP (`src/png.rs`, `src/json.rs`, `src/mcp.rs`):**
  - **PNG:** Implements the public W3C Portable Network Graphics specification (uncompressed RFC 1951 DEFLATE `BTYPE=00` writer + full Inflate decoder with Adler-32 and CRC-32) with zero external crates.
  - **Optional AI Prompting Only (`prompts/GEMINI_PROMPT.md`, `tools/gemini_prompt.py`, `src/mcp.rs`):** `nullcast` contains **zero neural weights, ML models, or GPU shaders**. External Gemini prompting and the optional `nullcast mcp` STDIO server exist solely to write `.bscene` text recipes referencing built-in/user-supplied pixel stamps and PBR materials while all image/GIF synthesis runs deterministically on local CPU.
- **Physically Based Path Tracing, QMC Sampling, Tone Mapping & Denoising (`src/pathtrace.rs`, `src/denoise.rs`, `src/post.rs`, `src/assets.rs`):**
  - **Microfacet BRDF & Dielectrics:** Implements GGX Trowbridge-Reitz normal distribution & Smith masking-shadowing (Bruce Walter et al., *EGSR*, 2007), Fresnel reflectance approximation (Christophe Schlick, *Computer Graphics Forum*, 1994), and classical Snell's law + Beer-Lambert volume absorption.
  - **Monte Carlo QMC & Adaptive Variance:** Deterministic Halton radical-inverse sequence (J. H. Halton, 1960) with Cranley-Patterson toroidal scrambling and streaming variance estimation (B. P. Welford, 1962).
  - **Edge-Avoiding À-Trous Wavelet Denoiser (`src/denoise.rs`):** Implements the multi-pass 5×5 à-trous B3-spline bilateral wavelet filter guided by albedo, world-space normal, and depth buffers following **Holger Dammertz, Daniel Sewtz, Johannes Hanika & Hendrik P. A. Lensch**, *"Edge-Avoiding À-Trous Wavelet Transform for Fast Global Illumination Filtering"* (*HPG*, 2010).
  - **Filmic Tone Mapping & Procedural Sky (`src/post.rs`, `src/pathtrace.rs`):** Applies the scalar ACES filmic tone curve approximation published by **Krzysztof Narkowicz** alongside analytical Rayleigh/Mie sky scattering approximations and procedural seamless triplanar textures generated locally with zero external texture packs.

---

## 3. External CLI Tools Used to Package Showcase Assets Only

The showcase media files under `archive/assets/christmas/` were generated by streaming raw pixels and ANSI sequences out of `nullcast`. The external utilities below are **not** linked into, required by, or redistributed with the `nullcast` binary:

### A. FFmpeg & `libx264` (MP4 & Palette-GIF Packaging for `archive/assets/christmas/*.mp4`, `*.gif`)
- Used externally via shell pipe (`nullcast export ... -o - | ffmpeg ...`) to encode raw `P6` streams into showcase `.mp4` and 2-pass palette `.gif` files.
- **FFmpeg:** Copyright (c) 2000–2025 the FFmpeg developers (local system build `8.0.1-3ubuntu2`, GPL build with `--enable-gpl --enable-libx264`). Neither FFmpeg nor `libx264` source or libraries are included in `nullcast`.
- **Built-in Unencumbered Exports:** `nullcast export ... -o *.gif`, `*.ppm`, `*.ansi`, and `nullcast bake` (`.bvid`) execute cleanly with zero external tools and no H.264/HEVC/AAC codecs.

### B. DejaVu Fonts — Bitstream Vera License (`archive/assets/christmas/*_ascii_*` & `*_split_*` Only)
- Used solely as the rasterized monospace typeface (`DejaVuSansMono-Bold.ttf`, system package `fonts-dejavu-mono`) when rendering `nullcast`'s `--mode ascii-rgb` ANSI text output into showcase terminal cards. Not used in `christmas_tree_hd.mp4` and no `.ttf` files are distributed in this repository.

```text
Copyright (c) 2003 by Bitstream, Inc. All Rights Reserved.
Bitstream Vera is a trademark of Bitstream, Inc.
DejaVu changes are in public domain.

Permission is hereby granted, free of charge, to any person obtaining a copy
of the fonts accompanying this license ("Fonts") and associated
documentation files (the "Font Software"), to reproduce and distribute the
Font Software, including without limitation the rights to use, copy, merge,
publish, distribute, sublicense, and/or sell copies of the Fonts, and to
permit persons to whom the Font Software is furnished to do so, subject to the
following conditions:

The above copyright notice and trademark notices and this permission notice shall
be included in all copies of one or more of the Font Software typefaces.

The Font Software may be modified, altered, or added to, and in particular
the designs of glyphs or characters in the Fonts may be modified and
additional glyphs or characters may be added to the Fonts, only if the fonts
are renamed to names not containing either the words "Bitstream" or the word
"Vera".

The Font Software may be sold as part of a larger software package but no
copy of one or more of the Font Software typefaces may be sold by itself.

THE FONT SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF COPYRIGHT, PATENT,
TRADEMARK, OR OTHER RIGHT. IN NO EVENT SHALL BITSTREAM OR THE GNOME
FOUNDATION BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, INCLUDING
ANY GENERAL, SPECIAL, INDIRECT, OR CONSEQUENTIAL DAMAGES, WHETHER IN AN ACTION
OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE
FONT SOFTWARE OR THE USE OR OTHER DEALINGS IN THE FONT SOFTWARE.
```

### C. Pillow (`PIL`) — MIT-CMU (`archive/assets/christmas/*_ascii_*` & `*_split_*` Only)
- Used solely as a local developer compositing script utility (`MIT-CMU` license) to render ANSI frame cards into showcase videos/stills. Not required to build or run `nullcast`.

---

## 4. Disclaimers

- **Warranty & Liability ("AS IS"):** Per the [MIT License](LICENSE), `nullcast` and all sample scenes, assets, WebAssembly studio artifacts, and documentation are provided **"AS IS"**, without warranty of any kind, express or implied, including merchantability, fitness for a particular purpose, or non-infringement.
- **Name Distinction:** `nullcast` in this repository refers strictly to this zero-dependency Rust procedural terminal graphics & animation engine (`Cherie05/nullcast`) and is unrelated to any other similarly named platforms, blogs, or educational communities.
- **No Formal Legal Advice:** Notice details above are provided for open-source engineering transparency. Users redistributing pre-encoded H.264 `.mp4` streams in commercial pipelines are responsible for verifying compliance with applicable codec/platform terms in their jurisdiction.
