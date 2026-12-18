#!/bin/bash
# Print the version to release from this commit, or nothing if it has one already.
# Every release takes the next patch number. To start a new series, raise the
# version in Cargo.toml, for example to 0.3.0. Needs the repository's tags.
set -euo pipefail
cd "$(dirname "$0")/.."

pattern='^v[0-9]+\.[0-9]+\.[0-9]+$'
if git tag --points-at HEAD | grep -qE "$pattern"; then exit 0; fi
base=$(sed -n '/^\[workspace\.package\]/,/^\[[^w]/s/^version = "\([0-9]*\.[0-9]*\.[0-9]*\)"$/\1/p' Cargo.toml)
[[ -n $base ]] || { echo "No version in Cargo.toml" >&2; exit 1; }
series=${base%.*}
patch=${base##*.}
last=$(git tag --list "v$series.*" | { grep -E "$pattern" || true; } | sort -V | tail -1)
if [[ -n $last && ${last##*.} -ge $patch ]]; then patch=$((${last##*.} + 1)); fi
echo "$series.$patch"
