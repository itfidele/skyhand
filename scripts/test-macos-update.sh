#!/bin/bash
# Ad hoc fixtures reproduce a local rebuild without touching a real install.
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
old="$work/Installed Skyhand.app"
new="$work/New Skyhand.app"
id=com.nexttek.skyhand
mkdir -p "$old/Contents/MacOS"
cp packaging/macos/Info.plist "$old/Contents/"
printf 'int main(void) { return 0; }\n' | xcrun clang -x c - -o "$work/fixture"
for name in skyhand-app skyhand skyhand-daemon; do
    cp "$work/fixture" "$old/Contents/MacOS/$name"
done

sign() {
    for helper in skyhand skyhand-daemon; do
        codesign --force --sign - --identifier "$id.$helper" "$1/Contents/MacOS/$helper"
    done
    codesign --force --sign - "$1"
}
reject() {
    if bash scripts/check-macos-update.sh "$old" "$new" >"$work/result" 2>&1; then
        echo 'Unexpectedly accepted an incompatible update' >&2
        exit 1
    fi
    grep -Fq "$1" "$work/result" || { cat "$work/result" >&2; exit 1; }
}
sign "$old"
ditto "$old" "$new"
bash scripts/check-macos-update.sh "$old" "$new"

plutil -replace CFBundleVersion -string 2 "$new/Contents/Info.plist"
sign "$new"
reject "Signing identity changed"

plutil -replace CFBundleIdentifier -string "$id.preview" "$new/Contents/Info.plist"
sign "$new"
reject "separate permissions"
echo "macOS update checks passed."
