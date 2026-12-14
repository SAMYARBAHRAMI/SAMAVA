#!/bin/sh
# Install Samava on Linux: binary + .desktop entry + hicolor icons +
# AppStream metainfo, so Samava appears in the app launcher with its
# icon and can open audio files from the file manager.
#
# Usage:
#   ./install.sh [--prefix DIR] [--destdir DIR] [--binary PATH]
#   ./install.sh --uninstall [--prefix DIR] [--destdir DIR]
#
# Defaults: --prefix "$HOME/.local" (no root needed), --binary
# ./Samava next to this script (the release tarball layout; in a
# source checkout use --binary target/release/Samava).
# System-wide: sudo ./install.sh --prefix /usr/local
# Packaging (deb/rpm/Flatpak/AppImage staging): --destdir "$pkgdir"
# with --prefix /usr; cache refreshes are skipped under DESTDIR.
set -eu

APP_ID="io.github.samyarbahrami.samava"
# Keep in sync with packaging/linux/share/icons/hicolor (the checker
# in scripts/check-linux-packaging.py verifies this list). Hardcoded
# so --uninstall also works from a lone copy of this script, after
# the extracted tarball (and its share/ tree) has been deleted.
ICON_SIZES="16 24 32 48 64 128 256 512"
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

PREFIX="${HOME:-/usr/local}/.local"
[ -n "${HOME:-}" ] || PREFIX="/usr/local"
DESTDIR=""
BINARY=""
UNINSTALL=0

# A value-taking option with no value must fail cleanly, not with a
# shell "parameter not set" (set -u) or by swallowing the next flag.
need_value() {
    if [ $# -lt 2 ] || [ -z "$2" ]; then
        echo "install.sh: $1 needs a value (try --help)" >&2
        exit 2
    fi
}

while [ $# -gt 0 ]; do
    case "$1" in
        --prefix) need_value "$@"; PREFIX=$2; shift 2 ;;
        --prefix=*) PREFIX=${1#--prefix=}; shift ;;
        --destdir) need_value "$@"; DESTDIR=$2; shift 2 ;;
        --destdir=*) DESTDIR=${1#--destdir=}; shift ;;
        --binary) need_value "$@"; BINARY=$2; shift 2 ;;
        --binary=*)
            BINARY=${1#--binary=}
            [ -n "$BINARY" ] || {
                echo "install.sh: --binary needs a value (try --help)" >&2
                exit 2
            }
            shift ;;
        --uninstall) UNINSTALL=1; shift ;;
        -h|--help)
            sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "install.sh: unknown argument: $1 (try --help)" >&2
            exit 2
            ;;
    esac
done

# DESTDIR+PREFIX is plain concatenation, so PREFIX must be absolute
# (a relative or empty prefix would install into surprising places,
# and --uninstall would then delete from them). Strip trailing
# slashes so "/usr/local/" and "/usr/local" mean the same thing.
case "$PREFIX" in
    /*) ;;
    *)
        echo "install.sh: --prefix must be an absolute path: '$PREFIX'" >&2
        exit 2
        ;;
esac
# The prefix is written into the installed .desktop file (Exec=/
# TryExec= below), where a newline would corrupt the entry.
case "$PREFIX" in
    *"
"*)
        echo "install.sh: --prefix must not contain a newline" >&2
        exit 2
        ;;
esac
while [ "$PREFIX" != "/" ] && [ "${PREFIX%/}" != "$PREFIX" ]; do
    PREFIX=${PREFIX%/}
done
DESTDIR=${DESTDIR%/}

BIN_DIR="$DESTDIR$PREFIX/bin"
SHARE_DIR="$DESTDIR$PREFIX/share"
# With PREFIX=/ the paths above gain a double slash (//bin); harmless
# on Linux, but normalise for readable output.
BIN_DIR=$(printf '%s' "$BIN_DIR" | sed 's|^//|/|')
SHARE_DIR=$(printf '%s' "$SHARE_DIR" | sed 's|^//|/|')

refresh_caches() {
    # Only for a live install; under DESTDIR the packager's triggers
    # (or the target system) own the caches.
    [ -z "$DESTDIR" ] || return 0
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$SHARE_DIR/applications" 2>/dev/null || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -q -t -f "$SHARE_DIR/icons/hicolor" 2>/dev/null || true
    fi
}

if [ "$UNINSTALL" -eq 1 ]; then
    rm -f "$BIN_DIR/Samava"
    rm -f "$SHARE_DIR/applications/$APP_ID.desktop"
    rm -f "$SHARE_DIR/metainfo/$APP_ID.metainfo.xml"
    for size in $ICON_SIZES; do
        rm -f "$SHARE_DIR/icons/hicolor/${size}x${size}/apps/$APP_ID.png"
    done
    refresh_caches
    echo "Samava uninstalled from $PREFIX (settings in ~/.config/samava kept)."
    exit 0
fi

# The share/ tree sits next to this script in the tarball and in the
# repo (packaging/linux/share). Allow running from the repo root too.
if [ -d "$SCRIPT_DIR/share/applications" ]; then
    SHARE_SRC="$SCRIPT_DIR/share"
elif [ -d "$SCRIPT_DIR/packaging/linux/share/applications" ]; then
    SHARE_SRC="$SCRIPT_DIR/packaging/linux/share"
else
    echo "install.sh: cannot find share/applications next to $0" >&2
    exit 1
fi

if [ -z "$BINARY" ]; then
    if [ -x "$SCRIPT_DIR/Samava" ]; then
        BINARY="$SCRIPT_DIR/Samava"
    elif [ -x "$SCRIPT_DIR/target/release/Samava" ]; then
        BINARY="$SCRIPT_DIR/target/release/Samava"
    else
        echo "install.sh: no Samava binary found; pass --binary PATH" >&2
        exit 1
    fi
fi
[ -f "$BINARY" ] || { echo "install.sh: binary not found: $BINARY" >&2; exit 1; }

# Preflight every file we are about to install, so a truncated
# tarball fails here instead of leaving a half-installed Samava
# (binary without icons, or a launcher entry without a binary).
for src in "$SHARE_SRC/applications/$APP_ID.desktop" \
    "$SHARE_SRC/metainfo/$APP_ID.metainfo.xml"; do
    [ -f "$src" ] || { echo "install.sh: missing file: $src" >&2; exit 1; }
done
for size in $ICON_SIZES; do
    icon="$SHARE_SRC/icons/hicolor/${size}x${size}/apps/$APP_ID.png"
    [ -f "$icon" ] || { echo "install.sh: missing file: $icon" >&2; exit 1; }
done

install -Dm755 "$BINARY" "$BIN_DIR/Samava"
# The shipped .desktop says Exec=Samava %F / TryExec=Samava, which
# only works when $PREFIX/bin is on the desktop session's PATH.
# That is not true for the default ~/.local prefix on every distro,
# and a failing TryExec hides the entry from the launcher entirely
# -- Samava would install "successfully" and never appear. The
# installed copy therefore names the binary by its final absolute
# path ($PREFIX, not $DESTDIR$PREFIX: under DESTDIR staging the
# prefix is where the package lives once installed). Flatpak and
# AppImage use the shipped file unchanged; their runtimes rewrite
# Exec themselves.
BIN_PATH="$PREFIX/bin/Samava"
BIN_PATH=$(printf '%s' "$BIN_PATH" | sed 's|^//|/|')
# Desktop-entry Exec quoting: the path is one quoted argument, so
# escape \, ", ` and $ inside the quotes and double % (field codes).
EXEC_PATH=$(printf '%s' "$BIN_PATH" | sed \
    -e 's/\\/\\\\/g' -e 's/"/\\"/g' -e 's/`/\\`/g' \
    -e 's/\$/\\$/g' -e 's/%/%%/g')
mkdir -p "$SHARE_DIR/applications"
DESKTOP_TMP=$(mktemp "$SHARE_DIR/applications/.$APP_ID.desktop.tmp.XXXXXX")
trap 'rm -f "$DESKTOP_TMP"' EXIT INT TERM
SAMAVA_EXEC="\"$EXEC_PATH\" %F" SAMAVA_TRYEXEC="$BIN_PATH" awk '
    /^Exec=/ { print "Exec=" ENVIRON["SAMAVA_EXEC"]; next }
    /^TryExec=/ { print "TryExec=" ENVIRON["SAMAVA_TRYEXEC"]; next }
    { print }
' "$SHARE_SRC/applications/$APP_ID.desktop" > "$DESKTOP_TMP"
chmod 644 "$DESKTOP_TMP"
mv "$DESKTOP_TMP" "$SHARE_DIR/applications/$APP_ID.desktop"
trap - EXIT INT TERM
install -Dm644 "$SHARE_SRC/metainfo/$APP_ID.metainfo.xml" \
    "$SHARE_DIR/metainfo/$APP_ID.metainfo.xml"
for size in $ICON_SIZES; do
    install -Dm644 \
        "$SHARE_SRC/icons/hicolor/${size}x${size}/apps/$APP_ID.png" \
        "$SHARE_DIR/icons/hicolor/${size}x${size}/apps/$APP_ID.png"
done
refresh_caches

echo "Samava installed to $PREFIX"
echo "  binary:  $BIN_DIR/Samava"
echo "  desktop: $SHARE_DIR/applications/$APP_ID.desktop"
case ":$PATH:" in
    *":$PREFIX/bin:"*) ;;
    *) echo "  note: $PREFIX/bin is not on your PATH; the launcher entry"
       echo "        still works, but 'Samava' in a terminal may not." ;;
esac
