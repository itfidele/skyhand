#!/bin/bash
# Verify identity continuity without launching either app or touching TCC.
set -euo pipefail
fail() { printf '%s\n' "$*" >&2; exit 1; }
[[ $# == 2 ]] || fail 'Usage: check-macos-update.sh OLD.app NEW.app'
old=$1
new=$2

bundle_id() {
    /usr/bin/plutil -extract CFBundleIdentifier raw "$1/Contents/Info.plist"
}
id=$(bundle_id "$old")
case "$id" in
    com.nexttek.skyhand|com.nexttek.skyhand.preview) ;;
    *) fail "Expected an installed Skyhand app or preview." ;;
esac
[[ $(bundle_id "$new") == "$id" ]] || fail "Skyhand and Skyhand Preview have separate permissions."

for app in "$old" "$new"; do
    /usr/bin/codesign --verify --deep --strict "$app"
done

# Ask macOS to evaluate the actual requirement. Comparing file hashes would
# incorrectly reject a normal signed update, and a bundle ID alone is unsafe.
matches() {
    local requirement
    requirement=$(/usr/bin/codesign -d -r- "$1" 2>&1 | sed -n 's/^#* *designated => //p')
    [[ -n $requirement ]] || fail "Missing signing requirement for $1"
    /usr/bin/codesign --verify --strict -R="($requirement) and identifier \"$3\"" "$2" ||
        fail "Signing identity changed for $3. macOS may need fresh grants. Keep the current copy or sign the update with the same Apple identity."
}
check_pair() {
    matches "$old$1" "$new$1" "$2"
    matches "$new$1" "$old$1" "$2"
}
check_pair "" "$id"
for helper in skyhand skyhand-daemon; do
    check_pair "/Contents/MacOS/$helper" "$id.$helper"
done
echo "Verified matching signing requirements for $id and its helpers."
