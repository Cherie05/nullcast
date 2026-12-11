---
name: Feature / Scene Proposal
about: Propose a new procedural preset, terminal mode improvement, or CLI feature
title: "[Feature]: "
labels: enhancement
---

## Summary

## Constraints Check
- [ ] Keeps `[dependencies]` empty (`std`-only) and `#![forbid(unsafe_code)]`
- [ ] Preserves `-t 1 == -t 4` SHA-256 determinism
- [ ] Maintains bounded streaming memory in hot loops
