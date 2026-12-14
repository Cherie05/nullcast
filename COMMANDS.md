# COMMANDS.md — `nullcast` CLI & `.bscene` Reference

## CLI Subcommands

### `live` — Render directly to terminal
```bash
nullcast live <scene.bscene> [--mode bin|braille|half|sixel|kitty|ascii-rgb] [--sync auto|on|off] [--reproject on|off] [--loop] [--threads|-t N] [--fps N] [--width W] [--height H]
```
Interactive TTY key controls (`stty` raw/non-echo with RAII restore):
- `Space`: pause / resume
- `Left` / `,` and `Right` / `.`: step backward / forward 1 frame
- `m`: cycle mode (`bin` → `braille` → `half` → `sixel` → `kitty` → `ascii-rgb`)
- `[` / `]`: playback speed (`0.25x`, `0.50x`, `1.00x`, `2.00x`)
- `s`: save current frame to `snapshot_f<frame>.pbm` (`1bit`) or `snapshot_f<frame>.ppm` (`color`)
- `q` / `Esc`: quit and restore terminal

### `watch` — Live Hot-Reload Scene Authoring
```bash
nullcast watch <scene.bscene> [--mode bin|braille|half|sixel|kitty|ascii-rgb] [--sync auto|on|off] [--reproject on|off] [--loop] [--threads|-t N] [--fps N] [--width W] [--height H]
```
Polls `.bscene` modification every ~100 ms. Valid edits swap immediately without leaving alternate screen; invalid edits preserve the last working frame and show the parse error in the bottom HUD line.

### `bake` — Stream Scene to `.bvid` (File or `stdout`)
```bash
nullcast bake <scene.bscene> -o <out.bvid|-> [--codec v2|v1] [--reproject on|off] [--threads|-t N] [--width W] [--height H] [--fps N]
```
Pass `-o -` to emit `.bvid` binary packets straight to `stdout` (summary prints to `stderr`).

### `play` — Stream `.bvid` Playback (File or `stdin`)
```bash
nullcast play <in.bvid|-> [--mode bin|braille|half|sixel|kitty|ascii-rgb] [--sync auto|on|off] [--loop]
```
Supports all interactive key controls on files including `.bvid` keyframe seek-table stepping, plus sequential non-seekable `stdin` streaming (`play -`). `--sync auto` automatically disables DEC Mode 2026 inside `tmux`, GNU `screen`, and `Zellij`.

### `ingest` — Quantize or Paint External Frames / Raw Video
```bash
nullcast ingest <frames_dir|-> [-o <out.bvid|out.gif|-> | --mode ascii-rgb|half|kitty] [--filter none|painterly] [--fps N] [--width W --height H] [--frames N] [--scale 1|2|3] [--sync auto|on|off] [--dither blue|bayer] [--codec v2|v1] [--hysteresis F] [--contrast F] [--raw-gray] [--loop]
```
Streams sorted `.pgm` (`P5`) / `.ppm` (`P6`) directories or piped `stdin` (`P5`/`P6` frames or `--raw-gray --width W --height H`) directly into `.bvid`, animated 256-color `.gif`, or live 24-bit terminal playback (`--mode ascii-rgb|half|kitty`). `--filter painterly` blends an O(1)-RAM temporal trail accumulator (`0.35 * curr + 0.65 * prev`) with separable box softening across frames.

### `export` — Built-In Pure-Rust PNG, GIF89a, PPM (`P6`) & ANSI (`ascii-rgb`/`bin`)
```bash
nullcast export <in.bvid|scene.bscene> -o <out.png|out.gif|out.ppm|out.ansi|-> [--scale 1|2|3] [--loop] [--frame N | --time T] [--width W --height H] [--samples N] [--exposure F] [--threads|-t N] [--asset-dir <dir>]
```
- **`.png`**: Writes a lossless 24-bit RGB PNG still cleanly on CPU (`BTYPE=00` stored DEFLATE stream + Adler-32 + CRC-32) for frame `--frame N` or timestamp `--time T` (`--samples N` and `--exposure F` override `pipeline pathtrace` settings).
- **`.gif`**: Streams `1bit` scenes/`.bvid` through a 2-color LZW encoder and `pipeline color` scenes through a 256-color perceptual `6×7×6 + 4 grays` Bayer-dithered GIF89a encoder in O(1) RAM.
- **`.ppm` or `-` (`stdout`)**: Streams binary Netpbm `P6` (`RGB`, scaled by `--scale 1|2|3`) straight to file or pipe (e.g., `ffmpeg -f image2pipe -vcodec ppm`).
- **`.ansi`**: Streams DEC 2026 synchronized `--mode ascii-rgb` (`color`) or `--mode bin` (`1bit`) ANSI sequences cleanly without interactive pacing delay.

### `assets` — Global Pixel/Stamp Asset Bank & External Pack Verifier
```bash
nullcast assets list [--tag <tag>] [--query <q>] [--asset-dir <dir>]
nullcast assets verify [<dir>]
```
Lists built-in clean-room pixel stamps, curated palettes, and scene templates, and validates local `manifest.json` asset packs (`.png`, `.ppm`, `.pgm`, `.stamp`) against sandbox/traversal and size rules.

### `mcp` — Built-In AI MCP Server (`stdin`/`stdout` JSON-RPC 2.0)
```bash
nullcast mcp [--asset-dir <dir>] [--out-dir <dir>]
```
Runs a zero-dependency MCP server on `stdin`/`stdout` exposing `search_assets`, `list_palettes`, `get_scene_syntax`, `render_preview` (PNG + ASCII), and sandboxed `export_scene`.

### `inspect` — Diagnostic 1-Bit `.pbm` Passes
```bash
nullcast inspect <scene.bscene> --frame F --out-dir <dir>
```
Exports `depth.pbm`, `luma.pbm`, and `dither.pbm` (Netpbm `P4`).

### `inspect-bvid` — Stream & Validate `.bvid` Packets
```bash
nullcast inspect-bvid <in.bvid|->
```
Decodes and validates headers, `I`/`P_v1`/`P_v2`/`RAW` packets, trailing `BVIX` seek tables (on files), and decoded bitplane SHA-256 checksums cleanly from files or `stdin` (`-`).

### `bench` — Performance & Determinism Gate
```bash
nullcast bench <scene.bscene> [--asset-dir <dir>] [--samples N] [--exposure F] [--width W --height H]
```
Measures live microseconds/frame (or single still render time for `pipeline pathtrace`), `-t 1` and `-t 4` timings, `.bvid` compression ratio, and enforces identical SHA-256 hashes between `-t 1` and `-t 4`.

---

## Multi-Shot Timeline (`.bscene`)

Scenes may optionally define ordered `shot <name> { ... }` blocks:

```text
shot establishing {
    duration 7.0
    camera walk
    pos 0.0 1.65 0.0
    target 0.0 1.45 -4.8
    speed 1.65
    bob 0.07
    sway 0.32
    fov 60.0
    transition cut
}

shot clearing_reveal {
    duration 7.0
    camera orbit
    pos 0.38 2.15 -18.2
    target 0.38 1.75 -24.0
    radius 5.8
    transition dissolve
    transition_secs 1.2
}
```

- `transition`: `cut` or `dissolve` (incoming transition from previous shot).
- `transition_secs`: dissolve duration (`0.0 <= transition_secs <= duration`).

---

## Color Atmospheric Pipeline (`v0.5.0`)

Set `pipeline color` (top-level or inside `render { ... }`) to use the 2D layered procedural RGB painter + separable bloom/haze compositor (`160×90` defaults to `--mode ascii-rgb`; also works cleanly with `--mode half` and `--mode kitty`):

```text
pipeline color
scene_preset custom            # omit or use custom for 2D layers & color 3D SDFs

render {
    width 160                   # any even W,H in 16..=2048
    height 90
    fps 30
    duration 6.0
    loop true
}

stamp mini_lamp {
    tag firefly
    map "." transparent
    map "g" "#fde047"
    map "m" "#334155"
    row ".g."
    row ".m."
    row "mmm"
}

layer sky { top "#030816" horizon "#1f456e" stars 0.7 aurora 0.5 moon 0.8 0.2 }
layer ridge { y 0.58 amp 0.14 color "#0a1428" ridge_color "#456e9c" }
layer ground { y 0.64 grass 0.0 snow 0.9 }
layer pattern { kind circuit x 0 y 0 w 1 h 1 scale 6 color_b "#00f5d4" blend add opacity 0.2 }
layer shape2d { kind glow_disc x 0.5 y 0.45 rx 0.08 ry 0.08 color "#ff8822" blend add }
layer sprite { asset pine_snow x 0.3 y 0.64 scale 1.3 anchor bottom_center epx true }
layer water_mirror { y 0.64 tint "#0b2238" glint 0.6 sun_x 0.8 }
layer particles { kind snow count 100 color "#eef6ff" }
layer sdf3d { bg_transparent true opacity 1.0 }
```

### Color 3D SDF Primitives & Lights (`v0.7.0`)
Any `sphere`, `box`, `capsule`, `cylinder`, `cone`, or `plane` accepts optional RGB material fields:
`color "#ff2e6e"`, `emissive 0.2 1.2 1.5`, `roughness 0.2`, `pattern solid|checker|fbm|grid|rings`.
`light { ... }` accepts `color`, `sky_top`, `sky_horizon`, and `fog_color`.

---

## Photorealistic Still Path Tracer (`v0.9.0`)

Set `pipeline pathtrace` to render high-detail, physically inspired HD/Full-HD `.png` stills (`up to 2,500,000 pixels`, e.g., `1280×720` or `1920×1080`) cleanly on CPU with multi-bounce GI, thin-lens depth of field, Cook-Torrance GGX, dielectric glass/water refraction, volumetric sky/clouds/god-rays, triplanar PBR materials, and 5-pass Edge-Avoiding À-Trous denoising:

```text
pipeline pathtrace

render {
    width 1280
    height 720
    samples 24                  # 1..=512 spp (Halton + Cranley-Patterson QMC)
    max_bounces 4               # 1..=8 GI/reflection/refraction bounces
    max_steps 180               # up to 384 sphere-trace steps
    max_dist 140.0
    aperture 0.015              # thin-lens bokeh aperture (0 = pinhole)
    focus_dist 8.0
    exposure 1.20
    adaptive_tol 0.015          # Welford variance early-stop threshold
    denoise true                # normal-guarded despeckle + 5-pass À-Trous wavelet denoiser
}

light {
    dir 0.24 0.24 -0.94
    color 2.25 1.48 0.96
    sky_top "#0b2458"
    sky_horizon "#f2945a"
    sun_size 0.036
    cloud_coverage 0.44
    cloud_density 0.78
    god_rays 0.16
    sky_exposure 1.15
}
```

### `pipeline pathtrace` Shapes & PBR Properties
- **Additional shapes:** `torus { pos x y z rot rx ry rz major R minor r }`, `round_cone { pos x y z r1 R1 r2 R2 height h }`, `terrain { y y0 height amp freq f octaves 4 snow_height h seed s bump_amp 0.42 bump_scale 2.0 }`, `water_plane { y y0 wave_amp 0.018 wave_freq 1.5 seed s absorption "#0c4252" ior 1.333 transmission 0.90 }`.
- **PBR material fields:** `material "marble_veined"|"wood_oak"|"cobble_wet"|"concrete_rough"|"brick_aged"` (built-in `128×128` seamless triplanar maps + optional `materials` entries in `assets_bank/manifest.json`), `metallic`, `roughness`, `ior`, `transmission`, `clearcoat`, `absorption`, `wetness`, `bump_amp`, `bump_scale`, `emissive r g b`, and `pattern marble|wood|rock|brick|sand|water`.

---

## AI-Assisted Prompting (Gemini & Optional MCP)

Use AI strictly for **prompting `.bscene` text recipes** — all rendering stays 100% deterministic on CPU:

- **Gemini Web / AI Studio (zero API key):** Copy [`prompts/GEMINI_PROMPT.md`](prompts/GEMINI_PROMPT.md) or run `python3 tools/gemini_prompt.py --show-prompt "<your idea>"`, paste Gemini's `.bscene` response into a file, and run `nullcast export scene.bscene -o out.png --width 1280 --height 720 --samples 24`.
- **Gemini REST API (`GEMINI_API_KEY`, stdlib-only Python):** `python3 tools/gemini_prompt.py "<your idea>" -o out.png [--width 1280 --height 720] [--samples 24] [--exposure 1.2] [--scale 1|2|3] [--scene-out scene.bscene]` (pass `-o out.gif` for an animated GIF89a loop).
- **Optional MCP Server (`nullcast mcp`):** For MCP clients that prefer structured tool discovery (`search_assets`, `list_palettes`, `get_scene_syntax`, `render_preview`, `export_scene`) while still only authoring `.bscene` recipes on top of the CPU engine.
