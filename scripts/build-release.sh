#!/usr/bin/env bash
# Build one release bundle (app, nsis or deb) with the release version and
# Last.fm credentials. Runs on every release platform, including bash 3.2.
set -euo pipefail
bundle=${1:?expected a bundle type}
for name in VERSION RETUNE_LASTFM_API_KEY RETUNE_LASTFM_SHARED_SECRET; do
  [[ ${!name:-} =~ [^[:space:]] ]] || { echo "::error::$name is required for release packaging"; exit 1; }
done
cd "$(dirname "$0")/../apps/desktop"
printf '{"version":"%s"}\n' "$VERSION" > src-tauri/tauri.release.conf.json
npx tauri build --config src-tauri/tauri.release.conf.json --bundles "$bundle"
