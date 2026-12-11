## Summary

## Checklist
- [ ] Zero external crates added (`Cargo.toml` `[dependencies]` stays empty)
- [ ] `#![forbid(unsafe_code)]` preserved
- [ ] `./scripts/safe-cargo.sh clippy --workspace --all-targets -- -D warnings` passes (`0` warnings)
- [ ] `./scripts/safe-cargo.sh test --workspace -- --test-threads=2` passes
- [ ] `./bench.sh` passes with `-t 1 == -t 4` SHA-256 determinism match
