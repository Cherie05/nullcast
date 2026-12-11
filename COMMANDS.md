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

### `export` — Built-In Pure-Rust GIF89a, PPM (`P6`) & ANSI (`ascii-rgb`/`bin`)
```bash
nullcast export <in.bvid|scene.bscene> -o <out.gif|out.ppm|out.ansi|-> [--scale 1|2|3] [--loop] [--threads|-t N]
```
- **`.gif`**: Streams `1bit` scenes/`.bvid` through a 2-color LZW encoder and `pipeline color` scenes through a 256-color perceptual `6×7×6 + 4 grays` Bayer-dithered GIF89a encoder in O(1) RAM.
- **`.ppm` or `-` (`stdout`)**: Streams binary Netpbm `P6` (`RGB`, scaled by `--scale 1|2|3`) straight to file or pipe (e.g., `ffmpeg -f image2pipe -vcodec ppm`).
- **`.ansi`**: Streams DEC 2026 synchronized `--mode ascii-rgb` (`color`) or `--mode bin` (`1bit`) ANSI sequences cleanly without interactive pacing delay.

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
nullcast bench <scene.bscene>
```
Measures live microseconds/frame, `-t 1` and `-t 4` bake timings, `.bvid` compression ratio, and enforces identical SHA-256 hashes between `-t 1` and `-t 4`.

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
scene_preset lakeside_seasons   # or weather_waterfall | christmas_tree

render {
    width 160                   # any even W,H in 16..=2048
    height 90
    fps 30
    duration 24.0
    loop true
}

atmosphere {
    palette auto                # auto | warm_autumn | winter_frost | summer_dusk | moonlit_storm
    season_cycle true           # true | false
    seed 2026
    water_level 0.62            # 0.25..0.85 normalized horizon fraction
    wind 0.70
    rain 0.0
    snow 0.75
    fireflies 22                # particle count (0..=256)
    bloom_threshold 0.66
    bloom_strength 0.90
    haze_strength 0.22
}
```
