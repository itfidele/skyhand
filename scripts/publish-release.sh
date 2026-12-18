#!/bin/bash
# Runs only in the protected publishing job, after all native jobs have passed.
set -euo pipefail
cd "$(dirname "$0")/../dist"

[[ ${GITHUB_EVENT_NAME:-} == push && ${GITHUB_REF:-} == refs/heads/main ]] ||
    { echo "Publishing requires a push to main." >&2; exit 1; }
[[ ${SKYHAND_VERSION:-} =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && ${GITHUB_SHA:-} =~ ^[0-9a-f]{40}$ ]] ||
    { echo "Invalid version or source commit." >&2; exit 1; }

tag="v$SKYHAND_VERSION"
prefix="Skyhand-$SKYHAND_VERSION"
downloads=(
    "$prefix-linux-x86_64.deb"
    "$prefix-linux-x86_64.tar.gz"
    "$prefix-macos-aarch64.dmg"
    "$prefix-macos-x86_64.dmg"
    "$prefix-windows-x86_64-setup.exe"
)
for asset in "${downloads[@]}"; do
    [[ -f $asset && -s $asset && ! -L $asset ]] ||
        { echo "Missing or invalid release file: $asset" >&2; exit 1; }
done
sha256sum "${downloads[@]}" > SHA256SUMS
sha256sum -c SHA256SUMS

# Never attach builds to a pre-existing tag, even on a partial workflow rerun.
refs=$(gh api "repos/$GITHUB_REPOSITORY/git/matching-refs/tags/$tag" --jq '.[].ref')
if grep -Fxq "refs/tags/$tag" <<< "$refs"; then
    echo "Tag $tag already exists. Refusing to overwrite it." >&2
    exit 1
fi
notes="Choose the download for your system. Linux desktop control requires an X11 session. Compare your download with SHA256SUMS before installing. See [installation and first steps](https://github.com/$GITHUB_REPOSITORY/blob/$GITHUB_SHA/README.md#installation)."
# gh stages all attachments on a draft before publishing the release.
gh release create "$tag" "${downloads[@]}" SHA256SUMS \
    --repo "$GITHUB_REPOSITORY" --target "$GITHUB_SHA" \
    --title "Skyhand $SKYHAND_VERSION" --generate-notes --notes "$notes"
