#!/usr/bin/env bash
# Requires a full checkout with tags and origin/main. Fail closed on Git errors.
set -euo pipefail
candidate=${1:?expected a release tag}
sha=${2:?expected a release commit}
stable='^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'
[[ $candidate =~ $stable ]] || { echo "Invalid release tag: $candidate" >&2; exit 1; }
# Only a cumulative release on main can supersede this commit.
tags=$(git tag --list 'v*' --contains "$sha" --merged origin/main --sort=-version:refname)
while IFS= read -r tag; do
  [[ $tag =~ $stable ]] || continue
  newest=$(printf '%s\n' "$candidate" "$tag" | LC_ALL=C sort -V | tail -1)
  if [[ $newest != "$candidate" ]]; then
    echo "::notice::Skipping $candidate because $tag already includes $sha"
    echo 'current=false' >> "$GITHUB_OUTPUT"
    exit 0
  fi
  break
done <<< "$tags"
echo 'current=true' >> "$GITHUB_OUTPUT"
