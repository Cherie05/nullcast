# Contributing to `nullcast`

Contributions, bug reports, new `.bscene` scenes, and performance improvements are welcome!

## Engineering Rules

1. **Zero External Crates:** `[dependencies]` in `Cargo.toml` and `wasm/Cargo.toml` (aside from the path dependency on `nullcast`) MUST remain empty (`std` only).
2. **Zero Unsafe Code:** Keep `#![forbid(unsafe_code)]` on `src/lib.rs`, `src/main.rs`, and `tests/`.
3. **Bit-Exact Determinism:** Multi-threaded renders (`--threads 4`) MUST produce the exact same SHA-256 frame/stream output as `--threads 1`. Never introduce nondeterministic hash seeds or race-dependent float reduction order across thread strips.
4. **O(1) Hot-Loop Streaming Memory:** Pre-allocate and reuse frame/codec buffers outside render/export loops.
5. **Preserve Backward Compatibility:** Keep existing `pipeline 1bit` `.bscene` specs, `.bvid` v1/v2 decoding, and existing tests working cleanly.

## Local Build & Test Gate

Always run workspace checks via the cgroup/thread-capped wrapper so workstation RAM stays bounded:

```bash
./scripts/safe-cargo.sh clippy --workspace --all-targets -- -D warnings
./scripts/safe-cargo.sh test --workspace -- --test-threads=2
./bench.sh
./scripts/build-wasm.sh   # when wasm32-unknown-unknown target is installed
```

See [TESTING.md](TESTING.md) for the full 4-tier test & verification breakdown.
