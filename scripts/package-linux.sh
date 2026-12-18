#!/bin/bash
# Build the workspace first, then run scripts/package-linux.sh VERSION.
# Makes a .deb, and a .tar.gz with the same files for other distributions.
set -euo pipefail
cd "$(dirname "$0")/.."

[[ $# == 1 && $1 =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[A-Za-z0-9][A-Za-z0-9.-]*)?$ ]] ||
    { echo "Usage: scripts/package-linux.sh 0.2.0" >&2; exit 1; }
bin=$(realpath "${SKYHAND_BIN_DIR:-target/release}")
arch=$(dpkg --print-architecture)
name="Skyhand-$1-linux-$(uname -m)"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root="$work/root"
lib="$root/usr/lib/skyhand"
share="$root/usr/share"
umask 022

install -d "$lib" "$root/usr/bin" "$root/DEBIAN" "$work/debian"
for program in skyhand-app skyhand skyhand-daemon; do
    install -m 755 "$bin/$program" "$lib/$program"
done
# The programs find each other through their real location in /usr/lib/skyhand.
ln -s ../lib/skyhand/skyhand-app ../lib/skyhand/skyhand "$root/usr/bin/"
install -Dm644 packaging/linux/com.nexttek.skyhand.desktop -t "$share/applications"
install -Dm644 assets/logo.svg "$share/icons/hicolor/scalable/apps/com.nexttek.skyhand.svg"
for size in 48 128 256; do
    icons="$share/icons/hicolor/${size}x$size/apps"
    install -d "$icons"
    rsvg-convert -w "$size" -o "$icons/com.nexttek.skyhand.png" assets/logo.svg
done
install -Dm644 LICENSE "$share/doc/skyhand/copyright"
install -Dm644 "$bin/THIRD_PARTY_NOTICES.txt" -t "$share/doc/skyhand"
desktop-file-validate "$share/applications/com.nexttek.skyhand.desktop"

mkdir -p dist
# Only prefix archive members. Rewriting the ../lib/... symlink targets breaks bin/.
tar -C "$root/usr" --owner=0 --group=0 --transform "flags=r;s,^\.,$name," -czf "dist/$name.tar.gz" \
    ./bin ./lib ./share

# Linked libraries come from the binaries. The rest are opened while running.
printf 'Source: skyhand\n\nPackage: skyhand\nArchitecture: any\n' > "$work/debian/control"
depends=$(cd "$work" && dpkg-shlibdeps -O "$lib"/skyhand* | sed -n 's/^shlibs:Depends=//p')
[[ $depends == *libc6* ]] || { echo "Cannot determine library dependencies" >&2; exit 1; }
cat > "$root/DEBIAN/control" <<CONTROL
Package: skyhand
Version: ${1/-/\~}
Architecture: $arch
Maintainer: Nexttek <itfidele@users.noreply.github.com>
Installed-Size: $(du -ks "$root/usr" | cut -f1)
Depends: $depends, at-spi2-core, libvulkan1 | libegl1, libxkbcommon-x11-0
Recommends: mesa-vulkan-drivers, gnome-keyring | kwalletmanager
Section: utils
Priority: optional
Homepage: https://skyhand.nexttek.io
Description: Control your desktop by typing or saying what you want
 Skyhand points out controls or, with your approval, operates them for you.
 Built-in commands work offline. Connecting an AI model is optional.
 .
 Desktop control requires an X11 session. Wayland sessions are unsupported.
CONTROL
dpkg-deb --root-owner-group --build "$root" "dist/$name.deb" >/dev/null
dpkg-deb --extract "dist/$name.deb" "$work/deb"
tar -xzf "dist/$name.tar.gz" -C "$work"
for prefix in "$work/deb/usr" "$work/$name"; do
    [[ $("$prefix/bin/skyhand" --version) == "skyhand $1" ]]
    [[ $("$prefix/bin/skyhand-app" --version) == "skyhand-app $1" ]]
    [[ -x $prefix/lib/skyhand/skyhand-daemon && -s $prefix/share/doc/skyhand/THIRD_PARTY_NOTICES.txt ]]
done
echo "Verified dist/$name.deb and dist/$name.tar.gz"
