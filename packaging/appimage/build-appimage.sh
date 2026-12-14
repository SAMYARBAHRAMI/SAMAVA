#!/bin/sh
# Assemble a Samava AppDir and, when the tools are available, build
# an AppImage from it. Nothing is downloaded: install linuxdeploy
# and appimagetool yourself (https://github.com/linuxdeploy/
# linuxdeploy, https://github.com/AppImage/appimagetool) and put
# them on PATH. Readiness audit: docs/LINUX_PACKAGING.md.
#
# Usage:
#   packaging/appimage/build-appimage.sh [--binary PATH]
#       [--appdir DIR] [--output FILE] [--appdir-only]
#
# Defaults: --binary target/release/Samava, --appdir
# target/appimage/Samava.AppDir, --output
# target/appimage/Samava-1.0.0-<host-arch>.AppImage.
# Build the binary on the oldest glibc you want to support
# (the release CI uses Ubuntu 22.04 / glibc 2.35). The binary must
# match the host architecture: linuxdeploy/appimagetool bundle for
# the machine they run on, so this is not a cross-build path.
set -eu

APP_ID="io.github.samyarbahrami.samava"
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd)
SHARE_SRC="$ROOT/packaging/linux/share"
ARCH=$(uname -m)

BINARY="$ROOT/target/release/Samava"
APPDIR="$ROOT/target/appimage/Samava.AppDir"
OUTPUT="$ROOT/target/appimage/Samava-1.0.0-$ARCH.AppImage"
APPDIR_ONLY=0

need_value() {
    if [ $# -lt 2 ] || [ -z "$2" ]; then
        echo "build-appimage.sh: $1 needs a value (try --help)" >&2
        exit 2
    fi
}

while [ $# -gt 0 ]; do
    case "$1" in
        --binary) need_value "$@"; BINARY=$2; shift 2 ;;
        --binary=*) BINARY=${1#--binary=}; shift ;;
        --appdir) need_value "$@"; APPDIR=$2; shift 2 ;;
        --appdir=*) APPDIR=${1#--appdir=}; shift ;;
        --output) need_value "$@"; OUTPUT=$2; shift 2 ;;
        --output=*) OUTPUT=${1#--output=}; shift ;;
        --appdir-only) APPDIR_ONLY=1; shift ;;
        -h|--help)
            sed -n '2,18p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "build-appimage.sh: unknown argument: $1 (try --help)" >&2
            exit 2
            ;;
    esac
done

[ -f "$BINARY" ] || {
    echo "build-appimage.sh: binary not found: $BINARY" >&2
    echo "Build it first: cargo build --release --locked" >&2
    exit 1
}
[ -n "$APPDIR" ] && [ -n "$OUTPUT" ] || {
    echo "build-appimage.sh: --appdir/--output must not be empty" >&2
    exit 2
}
# Absolutise before the guards below: they compare paths as strings,
# so a relative --binary inside a relative --appdir (or a relative
# --appdir naming $HOME/the repo) would otherwise slip past and the
# rm -rf would delete the binary -- or worse -- before failing.
abs_path() {
    case "$1" in
        /*) printf '%s\n' "$1" ;;
        *) printf '%s/%s\n' "$PWD" "$1" ;;
    esac
}
BINARY=$(abs_path "$BINARY")
APPDIR=$(abs_path "$APPDIR")
OUTPUT=$(abs_path "$OUTPUT")
# Resolve the binary's directory physically too, so a --binary that
# reaches into the AppDir through a symlink or ".." is still caught.
BINARY_DIR=$(CDPATH= cd -- "$(dirname -- "$BINARY")" 2>/dev/null && pwd -P) ||
    BINARY_DIR=$(dirname -- "$BINARY")
BINARY="$BINARY_DIR/$(basename -- "$BINARY")"
[ "$APPDIR" = "/" ] || APPDIR=${APPDIR%/}
case "$APPDIR" in
    */. | */..)
        echo "build-appimage.sh: refusing --appdir '$APPDIR'" >&2
        echo "  (pass the directory itself, not '.' or '..')" >&2
        exit 2
        ;;
esac
# The AppDir is deleted and recreated below, so refuse anything that
# is not clearly a disposable AppDir: /, $HOME, the repo root, the
# current directory, or an existing non-empty directory that does
# not look like a previous Samava AppDir (no AppRun marker).
case "$APPDIR" in
    "" | "/" | "." | ".." | "${HOME:-/nonexistent}" | "$ROOT")
        echo "build-appimage.sh: refusing --appdir '$APPDIR'" >&2
        exit 2
        ;;
esac
if [ -d "$APPDIR" ] && [ -n "$(ls -A "$APPDIR" 2>/dev/null)" ] &&
    [ ! -e "$APPDIR/AppRun" ]; then
    echo "build-appimage.sh: $APPDIR exists, is not empty and has no" >&2
    echo "  AppRun marker; refusing to delete it. Pick another --appdir." >&2
    exit 2
fi
case "$OUTPUT" in
    "$APPDIR"/*)
        echo "build-appimage.sh: --output must not be inside --appdir" >&2
        exit 2
        ;;
esac
case "$BINARY" in
    "$APPDIR"/*)
        echo "build-appimage.sh: --binary must not be inside --appdir" >&2
        echo "  (the AppDir is recreated from scratch)" >&2
        exit 2
        ;;
esac

# --- Assemble the AppDir (mirrors the /usr layout install.sh uses) ---
rm -rf "$APPDIR"
install -Dm755 "$BINARY" "$APPDIR/usr/bin/Samava"
install -Dm644 "$SHARE_SRC/applications/$APP_ID.desktop" \
    "$APPDIR/usr/share/applications/$APP_ID.desktop"
install -Dm644 "$SHARE_SRC/metainfo/$APP_ID.metainfo.xml" \
    "$APPDIR/usr/share/metainfo/$APP_ID.metainfo.xml"
for icon in "$SHARE_SRC"/icons/hicolor/*/apps/"$APP_ID".png; do
    size=$(basename "$(dirname "$(dirname "$icon")")")
    install -Dm644 "$icon" "$APPDIR/usr/share/icons/hicolor/$size/apps/$APP_ID.png"
done
# AppImage entry points: a desktop file and icon at the AppDir root
# (named after Icon= in the desktop file) plus .DirIcon.
cp "$APPDIR/usr/share/applications/$APP_ID.desktop" "$APPDIR/$APP_ID.desktop"
cp "$APPDIR/usr/share/icons/hicolor/256x256/apps/$APP_ID.png" "$APPDIR/$APP_ID.png"
ln -s "$APP_ID.png" "$APPDIR/.DirIcon"
# AppRun: linuxdeploy replaces this with its own launcher when it
# bundles libraries; this fallback keeps a bare AppDir runnable
# against host libraries and forwards file arguments (%F opens).
cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
export LD_LIBRARY_PATH="$HERE/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec "$HERE/usr/bin/Samava" "$@"
EOF
chmod +x "$APPDIR/AppRun"
echo "AppDir assembled: $APPDIR"

if [ "$APPDIR_ONLY" -eq 1 ]; then
    exit 0
fi

# --- Bundle libraries + pack (requires external tools, no downloads) ---
for tool in linuxdeploy appimagetool; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "build-appimage.sh: $tool not on PATH; AppDir is ready at" >&2
        echo "  $APPDIR" >&2
        echo "Install linuxdeploy + appimagetool, then re-run." >&2
        exit 1
    }
done

# Samava links only libasound/libc/libm/libgcc_s directly (ldd);
# the windowing/GL stack (libX11, libxkbcommon[-x11],
# libwayland-client/egl, libEGL/libGL, libXcursor, libXi,
# libXrender) is dlopen()ed by winit/glutin, so linuxdeploy cannot
# discover it from DT_NEEDED. The GL/EGL/Wayland libraries must
# come from the host (drivers/compositor) and are on the AppImage
# excludelist; libxkbcommon + libxkbcommon-x11 are the pair most
# often missing on minimal installs (Samava exits at startup
# without the latter on X11), so bundle them explicitly when the
# build host has them.
EXTRA_LIBS=""
for lib in libxkbcommon.so.0 libxkbcommon-x11.so.0; do
    for dir in "/usr/lib/$ARCH-linux-gnu" /usr/lib64 /usr/lib; do
        if [ -e "$dir/$lib" ]; then
            EXTRA_LIBS="$EXTRA_LIBS --library $dir/$lib"
            break
        fi
    done
done
# shellcheck disable=SC2086 # EXTRA_LIBS is a deliberate word list
linuxdeploy --appdir "$APPDIR" \
    --executable "$APPDIR/usr/bin/Samava" \
    --desktop-file "$APPDIR/$APP_ID.desktop" \
    --icon-file "$APPDIR/$APP_ID.png" \
    $EXTRA_LIBS

mkdir -p "$(dirname -- "$OUTPUT")"
ARCH=$ARCH appimagetool "$APPDIR" "$OUTPUT"
echo "AppImage built: $OUTPUT"
echo "Test it on a clean system (X11 and Wayland) before shipping:"
echo "  $OUTPUT --help && $OUTPUT /path/to/song.mp3"
