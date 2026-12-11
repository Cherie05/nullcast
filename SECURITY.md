# Security Policy

## Scope & Hardening Model

`nullcast` treats untrusted `.bscene` files, external Netpbm streams (`.pgm` / `.ppm` / raw gray), `.bvid` binary containers, and `Bit-Exact` WASM buffers defensively:

- `#![forbid(unsafe_code)]` across `src/` and integration tests.
- Strict parser/codec resource ceilings in `src/dsl.rs` and `src/codec.rs` (`MAX_WIDTH = 2048`, `MAX_HEIGHT = 2048`, `MAX_PIXELS = 2_000_000`, `MAX_FRAMES = 18_000`, `MAX_FPS = 240`, `MAX_PRIMITIVES = 4096`, `MAX_SCENE_FILE_BYTES = 1 MiB`).
- Path-traversal rejection (`..` components rejected) via `validate_output_path` for generated output artifacts.
- Bounds-checked `.bvid` packet length decoding and trailing `BVIX` seek-table verification covered by adversarial mutation tests in `tests/codec_hardening.rs`.

## Reporting a Vulnerability

If you discover a crash, unbounded allocation, panic on untrusted `.bscene` / `.bvid` / Netpbm input, or security bug:

1. **Do not** disclose exploit details publicly before a fix is ready.
2. Open a private GitHub Security Advisory on `https://github.com/Cherie05/nullcast/security/advisories/new` (or contact the maintainer via GitHub `@Cherie05`).
3. Include the minimal failing `.bscene`, `.bvid`, or command flags and `nullcast --version` / OS details.
