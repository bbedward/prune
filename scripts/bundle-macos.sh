#!/usr/bin/env bash
# Builds Prune.app and zips it as Prune-macos-<arch>.zip, in target/dist (or $CARGO_TARGET_DIR/dist).
# Needs a Mac with Rust and the target of each processor (rustup target add x86_64-apple-darwin).
#
#   scripts/bundle-macos.sh [arm64|x86_64|universal] [--bin path/to/prune] [--open]
#
# The version is the root Cargo.toml's (scripts/release-version.sh writes it for a release).
# PRUNE_SIGN_IDENTITY, if set, is the Developer ID certificate the app is signed with, for the
# hardened runtime and notarization (scripts/notarize-macos.sh); otherwise it is signed ad hoc.
# --bin bundles a prune binary that is already built instead of building one.
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT="$PWD"
ARCH="arm64"
BIN=""
OPEN=0
while [ $# -gt 0 ]; do
    case "$1" in
        arm64 | x86_64 | universal) ARCH="$1" ;;
        --bin) BIN="$2"; shift ;;
        --open) OPEN=1 ;;
        *) echo "bundle-macos: unknown argument $1" >&2; exit 1 ;;
    esac
    shift
done

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
OUT="$TARGET_DIR/dist"
APP="$OUT/Prune.app"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
export MACOSX_DEPLOYMENT_TARGET=13.0

build() {
    local triple="$1"
    echo "▸ Building Prune $VERSION for $triple" >&2
    rustup target add "$triple" >/dev/null 2>&1 || true
    cargo build --release -p prune --target "$triple" >&2 || exit 1
    echo "$TARGET_DIR/$triple/release/prune"
}

mkdir -p "$OUT"
if [ -z "$BIN" ]; then
    case "$ARCH" in
        arm64) BIN="$(build aarch64-apple-darwin)" ;;
        x86_64) BIN="$(build x86_64-apple-darwin)" ;;
        universal)
            ARM="$(build aarch64-apple-darwin)"
            INTEL="$(build x86_64-apple-darwin)"
            BIN="$OUT/prune-universal"
            lipo -create -output "$BIN" "$ARM" "$INTEL"
            ;;
    esac
fi
[ -x "$BIN" ] || { echo "bundle-macos: $BIN isn't a binary" >&2; exit 1; }

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/prune"
cp app/assets/Prune.icns "$APP/Contents/Resources/Prune.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Prune</string>
    <key>CFBundleDisplayName</key><string>Prune</string>
    <key>CFBundleExecutable</key><string>prune</string>
    <key>CFBundleIdentifier</key><string>eat.prune.Prune</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>CFBundleIconFile</key><string>Prune</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.music</string>
    <key>NSPrincipalClass</key><string>NSApplication</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSSupportsAutomaticTermination</key><false/>
    <key>NSHumanReadableCopyright</key><string>MIT License. Not affiliated with Google or YouTube.</string>
</dict>
</plist>
PLIST
plutil -lint "$APP/Contents/Info.plist" >/dev/null

if [ -n "${PRUNE_SIGN_IDENTITY:-}" ]; then
    codesign --force --options runtime --timestamp --sign "$PRUNE_SIGN_IDENTITY" "$APP"
else
    codesign --force --deep --sign - "$APP" >/dev/null
fi
codesign --verify --strict "$APP"

ZIP="$OUT/Prune-macos-$ARCH.zip"
rm -f "$ZIP"
ditto -c -k --keepParent "$APP" "$ZIP"
echo "✓ Built $APP and $ZIP"
if [ "$OPEN" = 1 ]; then open "$APP"; fi
