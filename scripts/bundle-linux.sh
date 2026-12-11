#!/usr/bin/env bash
# Builds Prune for Linux as an AppImage: target/dist/Prune-linux-<arch>.AppImage (or under
# $CARGO_TARGET_DIR). Runs on the machine's own processor, x86_64 or aarch64.
#
#   scripts/bundle-linux.sh [--bin path/to/prune]
#
# The version is the root Cargo.toml's (scripts/release-version.sh writes it for a release). Rune
# loads libxkbcommon, libwayland-client or X11, Vulkan and the sound libraries from the system at
# run time, so the AppImage carries only Prune; the install script says what a system lacks.
# Build on the oldest glibc the AppImage should run on: it needs the glibc it was built against.
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT="$PWD"
BIN=""
while [ $# -gt 0 ]; do
    case "$1" in
        --bin) BIN="$2"; shift ;;
        *) echo "bundle-linux: unknown argument $1" >&2; exit 1 ;;
    esac
    shift
done

case "$(uname -m)" in
    x86_64 | amd64) ARCH=x86_64 ;;
    aarch64 | arm64) ARCH=aarch64 ;;
    *) echo "bundle-linux: no AppImage for $(uname -m)" >&2; exit 1 ;;
esac
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
OUT="$TARGET_DIR/dist"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"

if [ -z "$BIN" ]; then
    echo "▸ Building Prune $VERSION for Linux $ARCH"
    cargo build --release -p prune
    BIN="$TARGET_DIR/release/prune"
fi

APPDIR="$OUT/AppDir"
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" \
    "$APPDIR/usr/share/icons/hicolor/256x256/apps" "$APPDIR/usr/share/icons/hicolor/scalable/apps"
cp "$BIN" "$APPDIR/usr/bin/prune"
strip "$APPDIR/usr/bin/prune" 2>/dev/null || true
cp app/assets/prune.png "$APPDIR/prune.png"
cp app/assets/prune.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/prune.png"
cp app/assets/icon.svg "$APPDIR/usr/share/icons/hicolor/scalable/apps/prune.svg"
ln -sf prune.png "$APPDIR/.DirIcon"
cat > "$APPDIR/prune.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Prune
GenericName=Music Player
Comment=YouTube Music as a real app
Exec=prune %U
Icon=prune
Terminal=false
Categories=AudioVideo;Audio;Player;
Keywords=YouTube;Music;Player;Lyrics;
StartupWMClass=prune
X-AppImage-Version=$VERSION
DESKTOP
cp "$APPDIR/prune.desktop" "$APPDIR/usr/share/applications/prune.desktop"

cat > "$APPDIR/AppRun" <<'APPRUN'
#!/bin/sh
exec "$(dirname "$(readlink -f "$0")")/usr/bin/prune" "$@"
APPRUN
chmod +x "$APPDIR/AppRun"

TOOL="$OUT/appimagetool-$ARCH.AppImage"
if [ ! -x "$TOOL" ]; then
    echo "▸ Downloading appimagetool"
    curl -fsSL -o "$TOOL" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$ARCH.AppImage"
    chmod +x "$TOOL"
fi

IMAGE="$OUT/Prune-linux-$ARCH.AppImage"
rm -f "$IMAGE"
# Extracted rather than mounted, so the build needs no FUSE.
ARCH="$ARCH" "$TOOL" --appimage-extract-and-run --no-appstream "$APPDIR" "$IMAGE"
echo "✓ Built $IMAGE"
