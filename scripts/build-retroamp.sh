#!/usr/bin/env bash
# Build Retroamp for the Mac app and the Linux packages. Tauri runs this before it packs the bundle.
# RETROAMP_FEATURES and the Last.fm variables apply as they do to Retune.
set -euo pipefail

project="$(cd "$(dirname "$0")/../prototypes/retroamp" && pwd)"
cargo build --release --locked --manifest-path "$project/Cargo.toml" \
  --target-dir "$project/target" --features "${RETROAMP_FEATURES:-}"
