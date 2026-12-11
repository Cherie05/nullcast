#!/usr/bin/env bash
set -euo pipefail

export CARGO_BUILD_JOBS=2
export RAYON_NUM_THREADS=2
export RUSTFLAGS="${RUSTFLAGS:-} -C codegen-units=4"

# Prevent concurrent cargo invocations from stacking RAM
LOCK_FILE="${TMPDIR:-/tmp}/nullcast-cargo.lock"
exec 9>"$LOCK_FILE"
if ! flock -n 9; then
  echo "Another safe-cargo build is already running. Wait for it to finish." >&2
  exit 1
fi

if command -v systemd-run >/dev/null 2>&1 && systemctl --user is-active default.target >/dev/null 2>&1; then
  exec systemd-run --user --scope --quiet \
    -p MemoryHigh=2200M \
    -p MemoryMax=3200M \
    -p CPUQuota=180% \
    nice -n 10 ionice -c 3 cargo "$@"
else
  exec nice -n 10 cargo "$@"
fi
