#!/bin/sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
prefix="$HOME/.local"
data="${XDG_DATA_HOME:-$prefix/share}"
bin="$prefix/bin/iconnect"
lib="$prefix/lib/iconnect"
entry="$data/applications/iconnect.desktop"
icon="$data/icons/hicolor/scalable/apps/iconnect.svg"

refresh() {
    if command -v update-desktop-database >/dev/null; then
        update-desktop-database -q "$data/applications" || true
    fi
}

case "${1:-}" in
--remove)
    rm -f "$bin" "$entry" "$icon"
    rm -rf "$lib"
    refresh
    echo "Removed IConnect. Settings are still in ${XDG_CONFIG_HOME:-$HOME/.config}/iconnect,"
    echo "and Wi-Fi pairings in $data/iconnect."
    exit
    ;;
"") ;;
*)
    echo "Usage: $0 [--remove]" >&2
    exit 2
    ;;
esac

[ -x "$here/bin/iconnect" ] || { echo "Run this from the unpacked IConnect folder." >&2; exit 1; }
mkdir -p "$prefix/bin" "$prefix/lib"
cp "$here/bin/iconnect" "$bin.new"
chmod 755 "$bin.new"
rm -rf "$lib"
cp -R "$here/lib/iconnect" "$lib"
mv -f "$bin.new" "$bin"
mkdir -p "$(dirname "$entry")" "$(dirname "$icon")"
cp "$here/share/icons/hicolor/scalable/apps/iconnect.svg" "$icon"
sed "s|^Exec=.*|Exec=\"$bin\"|" "$here/share/applications/iconnect.desktop" >"$entry"
refresh

if ! "$bin" --version >/dev/null; then
    echo "IConnect was copied, but doesn't start on this system. See the message above." >&2
    exit 1
fi
echo "Installed. Look for IConnect in your app menu, or run $bin"
if ! command -v usbmuxd >/dev/null && [ ! -x /usr/sbin/usbmuxd ] && [ ! -S /var/run/usbmuxd ]; then
    echo "One thing is missing: install the 'usbmuxd' package, which talks to iPhones over USB."
fi
