# COMMANDS.md — `bitframe` CLI & `.bscene` Reference

## CLI Subcommands

### `live` — Render directly to terminal
```bash
bitframe live <scene.bscene> [--mode bin|braille|half|sixel|kitty] [--sync auto|on|off] [--reproject on|off] [--loop] [--threads|-t N] [--fps N] [--width W] [--height H]
```
Interactive TTY key controls (`stty` raw/non-echo with RAII restore):
- `Space`: pause / resume
- `Left` / `,` and `Right` / `.`: step backward / forward 1 frame
- `m`: cycle mode (`bin` → `braille` → `half` → `sixel` → `kitty`)
- `[` / `]`: playback speed (`0.25x`, `0.50x`, `1.00x`, `2.00x`)
- `s`: save current frame to `snapshot_f<frame>.pbm`
- `q` / `Esc`: quit and restore terminal

### `watch` — Live Hot-Reload Scene Authoring
```bash
bitframe watch <scene.bscene> [--mode bin|braille|half|sixel|kitty] [--sync auto|on|off] [--reproject on|off] [--loop] [--threads|-t N] [--fps N] [--width W] [--height H]
```
Polls `.bscene` modification every ~100 ms. Valid edits swap immediately without leaving alternate screen; invalid edits preserve the last working frame and show the parse error in the bottom HUD line.

### `bake` — Stream Scene to `.bvid` (File or `stdout`)
```bash
bitframe bake <scene.bscene> -o <out.bvid|-> [--codec v2|v1] [--reproject on|off] [--threads|-t N] [--width W] [--height H] [--fps N]
```
Pass `-o -` to emit `.bvid` binary packets straight to `stdout` (summary prints to `stderr`).

### `play` — Stream `.bvid` Playback (File or `stdin`)
```bash
bitframe play <in.bvid|-> [--mode bin|braille|half|sixel|kitty] [--sync auto|on|off] [--loop]
```
Supports all interactive key controls on files including `.bvid` keyframe seek-table stepping, plus sequential non-seekable `stdin` streaming (`play -`). `--sync auto` automatically disables DEC Mode 2026 inside `tmux`, GNU `screen`, and `Zellij`.

### `ingest` — Quantize External Frames / Raw Video to `.bvid`
```bash
bitframe ingest <frames_dir|-> -o <out.bvid|-> [--fps N] [--width W --height H] [--frames N] [--dither blue|bayer] [--codec v2|v1] [--hysteresis F] [--contrast F] [--raw-gray] [--loop]
```
Streams sorted `.pgm` (`P5`) / `.ppm` (`P6`) directories or piped `stdin` (`P5`/`P6` frames or `--raw-gray --width W --height H`) through BT.709 luminance + spatiotemporal blue-noise/Bayer quantization directly into `.bvid` in O(1) RAM.

### `export` — Built-In Pure-Rust 1-Bit GIF89a
```bash
bitframe export <in.bvid|scene.bscene> -o <out.gif> [--scale 1|2|3] [--loop] [--threads|-t N]
```
Streams frames directly through a 2-color GIF89a + variable-code-width LZW encoder in O(1) RAM.

### `inspect` — Diagnostic 1-Bit `.pbm` Passes
```bash
bitframe inspect <scene.bscene> --frame F --out-dir <dir>
```
Exports `depth.pbm`, `luma.pbm`, and `dither.pbm` (Netpbm `P4`).

### `inspect-bvid` — Stream & Validate `.bvid` Packets
```bash
bitframe inspect-bvid <in.bvid|->
```
Decodes and validates headers, `I`/`P_v1`/`P_v2`/`RAW` packets, trailing `BVIX` seek tables (on files), and decoded bitplane SHA-256 checksums cleanly from files or `stdin` (`-`).

### `bench` — Performance & Determinism Gate
```bash
bitframe bench <scene.bscene>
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
