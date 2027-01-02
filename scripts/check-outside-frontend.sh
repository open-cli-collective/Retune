#!/usr/bin/env bash
# Builds the example frontend from outside this repository, as anyone else
# would: from a commit, with nothing but the public API.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
commit="$(git -C "$root" rev-parse HEAD)"
outside="$(mktemp -d)"
trap 'rm -r "$outside"' EXIT

cp -R "$root/examples/rust/src" "$outside/src"
cp "$root/Cargo.lock" "$outside/"
sed "s|path = \"../../crates/retune-app\"|git = \"file://$root\", rev = \"$commit\"|" \
  "$root/examples/rust/Cargo.toml" > "$outside/Cargo.toml"
grep -q "rev = \"$commit\"" "$outside/Cargo.toml"

cd "$outside"
# CI can reuse compiled dependencies without changing the external workspace,
# its feature resolution or the Git revision Cargo checks out.
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target/outside}" cargo check
