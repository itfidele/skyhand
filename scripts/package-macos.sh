#!/bin/bash
# Build the workspace first, then run scripts/package-macos.sh VERSION BUILD_NUMBER.
set -euo pipefail
cd "$(dirname "$0")/.."

fail() { printf '%s\n' "$*" >&2; exit 1; }
[[ $# == 2 && $1 =~ ^([0-9]+\.[0-9]+\.[0-9]+)(-[A-Za-z0-9][A-Za-z0-9.-]*)?$ ]] ||
    fail "Usage: scripts/package-macos.sh 0.2.0-build.123 123"
short_version=${BASH_REMATCH[1]}
[[ $2 =~ ^[1-9][0-9]*$ ]] || fail "Use a positive integer build number."
bin=${SKYHAND_BIN_DIR:-target/release}
case "$(lipo -archs "$bin/skyhand-app")" in
    arm64) arch=aarch64 ;;
    x86_64) arch=x86_64 ;;
    *) fail "Expected a native single-architecture macOS build." ;;
esac

case "${REQUIRE_SIGNING:-false}" in
    true|1) signed=true ;;
    false|0) signed=false ;;
    *) fail "REQUIRE_SIGNING must be true or false." ;;
esac
if [[ -n ${APPLE_CERTIFICATE_BASE64:-}${APPLE_CERTIFICATE_PASSWORD:-}${APPLE_ID:-}${APPLE_TEAM_ID:-}${APPLE_APP_SPECIFIC_PASSWORD:-} ]]; then
    signed=true
fi
preview_identity=${SKYHAND_PREVIEW_SIGN_IDENTITY:-}
if $signed; then
    [[ -z $preview_identity ]] || fail "Preview signing cannot be combined with release signing."
    : "${APPLE_CERTIFICATE_BASE64:?Missing Developer ID Application P12}"
    : "${APPLE_CERTIFICATE_PASSWORD:?Missing P12 password}"
    : "${APPLE_ID:?Missing Apple ID}"
    : "${APPLE_APP_SPECIFIC_PASSWORD:?Missing app-specific password}"
    [[ ${APPLE_TEAM_ID:-} =~ ^[A-Z0-9]{10}$ ]] || fail "Invalid APPLE_TEAM_ID"
elif [[ -n $preview_identity ]]; then
    [[ $preview_identity =~ ^[a-fA-F0-9]{40}$ ]] ||
        fail "Use the 40-digit fingerprint of an Apple Development identity for local previews."
else
    echo "Building an ad hoc preview without Developer ID or notarization."
fi
# Do not pass signing credentials to subprocesses in their environment.
export -n APPLE_CERTIFICATE_BASE64 APPLE_CERTIFICATE_PASSWORD APPLE_ID APPLE_TEAM_ID APPLE_APP_SPECIFIC_PASSWORD

work=$(mktemp -d)
keychain="$work/skyhand.keychain-db"
cleanup() {
    if [[ -f $keychain ]]; then
        security delete-keychain "$keychain" || echo "Could not unregister temporary keychain." >&2
    fi
    rm -rf "$work"
}
trap cleanup EXIT
app="$work/image/Skyhand.app"
exe="$app/Contents/MacOS"
resources="$app/Contents/Resources"
plist="$app/Contents/Info.plist"
mkdir -p "$exe" "$resources"
ln -s /Applications "$work/image/Applications"

for name in skyhand-app skyhand skyhand-daemon; do
    lipo "$bin/$name" -verify_arch "$(uname -m)"
    # Reject accidental Homebrew or local build dependencies.
    otool -L "$bin/$name" | awk 'NR > 1 && $1 !~ /^\/(System\/Library|usr\/lib)\// {
        print "Unexpected linked library: " $1; exit 1
    }'
    install -m 755 "$bin/$name" "$exe/$name"
done
[[ -s "$bin/THIRD_PARTY_NOTICES.txt" ]] || fail "Generate THIRD_PARTY_NOTICES.txt with scripts/notices.py first."
# The icon is made from assets/logo.svg with rsvg-convert and iconutil. It is stored
# because Homebrew no longer provides librsvg for Intel Macs.
cp LICENSE "$bin/THIRD_PARTY_NOTICES.txt" packaging/macos/Skyhand.icns "$resources/"
cp packaging/macos/Info.plist "$plist"
# An isolated development binary must never replace the installed app's
# privacy identity or share its background agent.
case "$("$exe/skyhand-app" --bundle-id)" in
    com.nexttek.skyhand)
        [[ -z $preview_identity ]] || fail "Development signing requires an isolated preview."
        ;;
    com.nexttek.skyhand.preview)
        [[ "$signed" == false && $1 == *-preview.* ]] || fail "Isolated previews are for local testing only."
        plutil -replace CFBundleIdentifier -string com.nexttek.skyhand.preview "$plist"
        plutil -replace CFBundleName -string "Skyhand Preview" "$plist"
        plutil -replace CFBundleDisplayName -string "Skyhand Preview" "$plist"
        ;;
    *) fail "Unexpected Skyhand bundle identity" ;;
esac
plutil -replace CFBundleShortVersionString -string "$short_version" "$plist"
plutil -replace CFBundleVersion -string "$2" "$plist"
plutil -insert SkyhandVersion -string "$1" "$plist"
plutil -lint "$plist" packaging/macos/Skyhand.entitlements
bundle_id=$(plutil -extract CFBundleIdentifier raw "$plist")

sign=(--sign - --timestamp=none)
if $signed; then
    password=$(openssl rand -hex 32)
    security create-keychain -p "$password" "$keychain"
    security unlock-keychain -p "$password" "$keychain"
    printf %s "$APPLE_CERTIFICATE_BASE64" | base64 -D > "$work/developer.p12"
    security import "$work/developer.p12" -k "$keychain" -P "$APPLE_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
    security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain" >/dev/null
    identity=$(security find-identity -v -p codesigning "$keychain" |
        awk -v team="($APPLE_TEAM_ID)" '/"Developer ID Application:/ && index($0, team) { print $2 }')
    [[ $identity =~ ^[a-fA-F0-9]{40}$ ]] || fail "Expected one valid Developer ID Application identity for this team."
    sign=(--keychain "$keychain" --sign "$identity" --timestamp)
elif [[ -n $preview_identity ]]; then
    # Use one explicit development identity across local builds. Never silently
    # fall back to a new ad hoc identity if a selected certificate is missing.
    identity=$(security find-identity -v -p codesigning |
        awk -v fingerprint="$preview_identity" '/"Apple Development:/ && toupper($2) == toupper(fingerprint) { print $2 }')
    [[ $identity =~ ^[a-fA-F0-9]{40}$ ]] || fail "Expected one valid Apple Development identity for the preview."
    sign=(--sign "$identity" --timestamp=none)
fi

for helper in skyhand skyhand-daemon; do
    codesign --force "${sign[@]}" --options runtime --identifier "$bundle_id.$helper" "$exe/$helper"
done
codesign --force "${sign[@]}" --options runtime --entitlements packaging/macos/Skyhand.entitlements "$app"
codesign --verify --deep --strict --verbose=2 "$app"
if [[ -n ${SKYHAND_PREVIOUS_APP:-} ]]; then
    # Explicit upgrade checks fail before producing a disk image.
    bash scripts/check-macos-update.sh "$SKYHAND_PREVIOUS_APP" "$app"
elif [[ -z ${CI:-} ]]; then
    previous="/Applications/$(plutil -extract CFBundleName raw "$plist").app"
    if [[ -d $previous ]] && ! bash scripts/check-macos-update.sh "$previous" "$app"; then
        echo "Warning: could not confirm continuity with $previous. Packaging only. The installed copy is unchanged." >&2
    fi
fi
for name in skyhand skyhand-app skyhand-daemon; do
    version=$(SKYHAND_HOME="$work/test-home" "$exe/$name" --version)
    [[ $version == *" $1" ]] || fail "Expected $name version $1, got '$version'."
done
[[ ! -e "$work/test-home" ]] || fail "Version check wrote user data."

dmg="$work/Skyhand-$1-macos-$arch.dmg"
hdiutil create -quiet -volname Skyhand -srcfolder "$work/image" -fs HFS+ -format UDZO "$dmg"
if $signed; then
    codesign "${sign[@]}" --identifier "$bundle_id.dmg" "$dmg"
    codesign --verify --strict --verbose=2 "$dmg"
    xcrun notarytool submit "$dmg" --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" \
        --password "$APPLE_APP_SPECIFIC_PASSWORD" --wait --timeout 30m --output-format json > "$work/status.json"
    [[ $(plutil -extract status raw "$work/status.json") == Accepted ]] ||
        { cat "$work/status.json" >&2; fail "Apple rejected the disk image."; }
    xcrun stapler staple "$dmg"
    xcrun stapler validate "$dmg"
    spctl --assess --type open --context context:primary-signature -v "$dmg"
fi
hdiutil verify -quiet "$dmg"
dist=${SKYHAND_DIST_DIR:-dist}
mkdir -p "$dist"
mv "$dmg" "$dist/"
echo "Verified $dist/$(basename "$dmg")"
