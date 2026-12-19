#!/usr/bin/env bash
set -euo pipefail
guard="$(cd "$(dirname "$0")" && pwd)/release-current.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
git init -q -b main
git config user.name Test
git config user.email test@example.invalid
git config commit.gpgsign false
export GITHUB_OUTPUT="$tmp/output"
expect() {
  : > "$GITHUB_OUTPUT"
  bash "$guard" "$1" "$2"
  grep -Fxq "current=$3" "$GITHUB_OUTPUT" || { echo "Unexpected decision for $1 at $2"; exit 1; }
}
git commit -qm base --allow-empty
git tag v0.3.9
git checkout -qb other
git commit -qm unrelated --allow-empty
git tag v0.4.0
git checkout -q main
git commit -qm cumulative --allow-empty
git tag v0.3.11-rc1
git update-ref refs/remotes/origin/main HEAD
expect v0.3.9 HEAD~1 true
git tag -a v0.3.10 -m release
expect v0.3.9 HEAD~1 false
expect v0.3.10 HEAD true
expect v0.3.11 HEAD true
expect v0.3.9 other true
