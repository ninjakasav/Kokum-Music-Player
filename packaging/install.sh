#!/bin/sh
# Installs Kokum for the current user, or removes it with --uninstall.
# For everyone:  sudo PREFIX=/usr/local ./install.sh
# Your library, settings and passwords are never touched.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
prefix=${PREFIX:-$HOME/.local}
# For packagers: a folder that stands in for the system's root.
root=${DESTDIR:-}$prefix
binary=$root/bin/kokum
entry=$root/share/applications/kokum.desktop
icon=$root/share/icons/hicolor/scalable/apps/kokum.svg
licenses=$root/share/licenses/kokum

refresh() {
    [ -z "${DESTDIR:-}" ] || return 0
    update-desktop-database -q "$root/share/applications" 2>/dev/null || true
    # Only where there is a cache already: a new one would hide icons that are added later.
    if [ -f "$root/share/icons/hicolor/icon-theme.cache" ]; then
        gtk-update-icon-cache -qtf "$root/share/icons/hicolor" 2>/dev/null || true
    fi
}

case ${1:-} in
--uninstall)
    rm -f "$binary" "$entry" "$icon" "$licenses/LICENSE" "$licenses/THIRD-PARTY-LICENSES.txt"
    rmdir "$licenses" 2>/dev/null || true
    refresh
    echo "Kokum was removed from $prefix."
    exit
    ;;
"") ;;
*)
    echo "usage: $0 [--uninstall]" >&2
    exit 2
    ;;
esac

install -Dm755 "${KOKUM_BINARY:-$here/kokum}" "$binary"
install -Dm644 "$here/kokum.svg" "$icon"
install -Dm644 "$here/kokum.desktop" "$entry"
install -Dm644 "$here/LICENSE" "$licenses/LICENSE"
install -Dm644 "$here/THIRD-PARTY-LICENSES.txt" "$licenses/THIRD-PARTY-LICENSES.txt"
if [ "$prefix" != /usr ]; then
    # The menu may not search this folder for programs.
    sed -i "s|^Exec=.*|Exec=\"$prefix/bin/kokum\"|" "$entry"
fi
refresh

if [ -z "${DESTDIR:-}" ]; then
    echo "Kokum was installed in $prefix."
    if ldd "$binary" | grep "not found"; then
        echo "Install the libraries above first; libmpv usually comes with mpv." >&2
    fi
fi
