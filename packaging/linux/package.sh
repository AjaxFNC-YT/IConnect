#!/bin/sh
set -eu
cd "$(dirname "$0")/../.."
: "${FFMPEG_DIR:?set it to the shared FFmpeg build that IConnect was built with}"
built="${CARGO_TARGET_DIR:-target}/release/iconnect"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p dist

fill() {
    install -Dm755 "$built" "$1/bin/iconnect"
    mkdir -p "$1/lib/iconnect"
    for library in avcodec avutil swresample; do
        for file in "$FFMPEG_DIR/lib/lib$library.so."*; do
            case "${file##*.so.}" in *.*) ;; *) install -m644 "$file" "$1/lib/iconnect/" ;; esac
        done
    done
    install -Dm644 packaging/linux/iconnect.desktop "$1/share/applications/iconnect.desktop"
    install -Dm644 assets/icon.svg "$1/share/icons/hicolor/scalable/apps/iconnect.svg"
    install -Dm644 LICENSE "$1/share/doc/iconnect/copyright"
    install -Dm644 "$FFMPEG_DIR/LICENSE.txt" "$1/share/doc/iconnect/FFmpeg-LICENSE.txt"
}

name="IConnect-$version-linux-x86_64"
fill "$work/$name"
install -m755 packaging/linux/install.sh "$work/$name/install.sh"
install -m644 README.md "$work/$name/README.md"
tar -C "$work" --owner=0 --group=0 --numeric-owner -czf "dist/$name.tar.gz" "$name"

fill "$work/deb/usr"
glibc=$(objdump -T "$work/deb/usr/bin/iconnect" "$work/deb/usr/lib/iconnect/"* |
    grep -o 'GLIBC_2\.[0-9]*' | sort -uV | tail -n 1 | cut -d_ -f2)
mkdir "$work/control"
cat >"$work/control/control" <<CONTROL
Package: iconnect
Version: $version
Architecture: amd64
Maintainer: AjaxFNC-YT <AjaxFNC-YT@users.noreply.github.com>
Homepage: https://github.com/AjaxFNC-YT/IConnect
Installed-Size: $(du -sk "$work/deb" | cut -f1)
Depends: libc6 (>= $glibc), libgcc-s1, libasound2t64 | libasound2, usbmuxd
Recommends: libvulkan1, mesa-vulkan-drivers, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libx11-6, libx11-xcb1, libxcursor1, libxi6
Section: utils
Priority: optional
Description: See and control your iPhone
 Shows the screen of an iPhone with iOS 27 or newer in a window, and passes on
 mouse, keyboard, sound and clipboard. Works by cable and over Wi-Fi.
CONTROL
echo 2.0 >"$work/debian-binary"
tar -C "$work/control" --owner=0 --group=0 --numeric-owner -czf "$work/control.tar.gz" ./control
tar -C "$work/deb" --owner=0 --group=0 --numeric-owner -cJf "$work/data.tar.xz" ./usr
deb="$PWD/dist/iconnect_${version}_amd64.deb"
rm -f "$deb"
(cd "$work" && ar rcD "$deb" debian-binary control.tar.gz data.tar.xz)
echo "Needs glibc $glibc or newer."
ls -lh "dist/$name.tar.gz" "$deb"
