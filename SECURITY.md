# Security Policy

## Scope & Hardening Model

`nullcast` treats untrusted `.bscene` files, external PNG/Netpbm images (`.png` / `.pgm` / `.ppm` / raw gray), `.bvid` binary containers, `assets_bank/manifest.json` packs, `nullcast mcp` JSON-RPC inputs, and WASM buffers defensively:

- `#![forbid(unsafe_code)]` across `src/`, `wasm/`, and integration tests.
- Strict parser/codec resource ceilings in `src/dsl.rs`, `src/png.rs`, and `src/codec.rs` (`MAX_WIDTH = 2048`, `MAX_HEIGHT = 2048`, `MAX_PIXELS = 2_000_000`, `MAX_STILL_PIXELS = 2_500_000` for `pipeline pathtrace`, `MAX_FRAMES = 18_000`, `MAX_FPS = 240`, `MAX_PRIMITIVES = 4096`, `MAX_STEPS_LIMIT = 384`, `MAX_SAMPLES_LIMIT = 512`, `MAX_BOUNCES_LIMIT = 8`, `MAX_SCENE_FILE_BYTES = 1 MiB`, `MAX_PNG_FILE_BYTES = 24 MiB`).
- Path-traversal rejection (`..` and escaping symlinks/paths rejected) via `validate_output_path` and sandboxed `AssetBank` / `nullcast mcp` resolvers.
- Bounds-checked `.bvid` packet length decoding, RFC 1951 Inflate decompression limits, and trailing `BVIX` seek-table verification covered by adversarial mutation tests in `tests/codec_hardening.rs`.

## Reporting a Vulnerability

If you discover a crash, unbounded allocation, panic on untrusted `.bscene` / `.bvid` / Netpbm input, or security bug:

1. **Do not** disclose exploit details publicly before a fix is ready.
2. Open a private GitHub Security Advisory on `https://github.com/Cherie05/nullcast/security/advisories/new` (or contact the maintainer via GitHub `@Cherie05`).
3. Include the minimal failing `.bscene`, `.bvid`, or command flags and `nullcast --version` / OS details.
