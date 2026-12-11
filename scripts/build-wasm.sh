#!/usr/bin/env bash
set -euo pipefail

if ! rustup target list --installed | grep -qx "wasm32-unknown-unknown"; then
  echo "error: rustup target 'wasm32-unknown-unknown' is not installed." >&2
  echo "Install it cleanly once with:" >&2
  echo "  rustup target add wasm32-unknown-unknown" >&2
  exit 1
fi

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

./scripts/safe-cargo.sh build -p nullcast-wasm --target wasm32-unknown-unknown --release

OUT_WASM="tools/nullcast.wasm"
cp target/wasm32-unknown-unknown/release/nullcast_wasm.wasm "$OUT_WASM"
echo "Built $OUT_WASM ($(du -h "$OUT_WASM" | cut -f1))"
