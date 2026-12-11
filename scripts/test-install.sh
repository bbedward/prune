#!/bin/sh
# Tries apps/site/public/install without the network: which file it picks for each system and
# processor (with uname stubbed), the package hints, and whole installs on Linux and on a Mac from
# made-up releases in a folder (PRUNE_DOWNLOAD_URL=file://...), into a throwaway HOME.
#
#   scripts/test-install.sh
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SCRIPT="$ROOT/apps/site/public/install"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
failures=0

check() {
    if [ "$2" = "$3" ]; then
        echo "ok   $1"
    else
        echo "FAIL $1: expected '$3', got '$2'"
        failures=$((failures + 1))
    fi
}

# A uname, and a sysctl that says whether this is Rosetta, that answer as told.
stub() {
    mkdir -p "$WORK/bin-$1-$2-$3"
    cat >"$WORK/bin-$1-$2-$3/uname" <<STUB
#!/bin/sh
case "\$1" in -s) echo $1 ;; -m) echo $2 ;; *) echo $1 ;; esac
STUB
    cat >"$WORK/bin-$1-$2-$3/sysctl" <<STUB
#!/bin/sh
echo $3
STUB
    chmod +x "$WORK/bin-$1-$2-$3/uname" "$WORK/bin-$1-$2-$3/sysctl"
    echo "$WORK/bin-$1-$2-$3"
}

asset() {
    bin="$(stub "$1" "$2" "${3:-0}")"
    PATH="$bin:$PATH" PRUNE_INSTALL_TEST=1 sh -c ". '$SCRIPT'; asset_for \"\$(uname -s)\" \"\$(uname -m)\"" 2>&1 || true
}

check "Mac, Apple silicon" "$(asset Darwin arm64)" Prune-macos-arm64.zip
check "Mac, Intel" "$(asset Darwin x86_64)" Prune-macos-x86_64.zip
check "Mac, Apple silicon under Rosetta" "$(asset Darwin x86_64 1)" Prune-macos-arm64.zip
check "Linux, x86_64" "$(asset Linux x86_64)" Prune-linux-x86_64.AppImage
check "Linux, amd64" "$(asset Linux amd64)" Prune-linux-x86_64.AppImage
check "Linux, aarch64" "$(asset Linux aarch64)" Prune-linux-aarch64.AppImage
check "Linux, arm64" "$(asset Linux arm64)" Prune-linux-aarch64.AppImage
check "Linux, 32-bit ARM" "$(asset Linux armv7l)" "prune: there is no Linux build for armv7l; Prune runs on x86_64 and aarch64"
check "Windows' Git Bash" "$(asset MINGW64_NT-10.0 x86_64)" "prune: on Windows, run this in PowerShell: irm https://prune.eat/install.ps1 | iex"
check "FreeBSD" "$(asset FreeBSD amd64)" "prune: unsupported machine: FreeBSD amd64"

hint() {
    PRUNE_INSTALL_TEST=1 sh -c ". '$SCRIPT'; echo \"\$(install_command $1) \$(package_for $1 $2)\""
}
check "apt hint" "$(hint apt libxkbcommon.so.0)" "sudo apt install libxkbcommon0"
check "dnf hint" "$(hint dnf libwayland-client.so.0)" "sudo dnf install libwayland-client"
check "pacman hint" "$(hint pacman libvulkan.so.1)" "sudo pacman -S vulkan-icd-loader"
check "zypper hint" "$(hint zypper libpulse-simple.so.0)" "sudo zypper install libpulse0"
check "apk hint" "$(hint apk fusermount)" "sudo apk add fuse3"

# A made-up release: an "AppImage" that unpacks its icon like the real one, and on a Mac a
# zipped Prune.app.
release="$WORK/release"
mkdir -p "$release"
cat >"$release/Prune-linux-x86_64.AppImage" <<'APPIMAGE'
#!/bin/sh
if [ "${1:-}" = --appimage-extract ]; then
    mkdir -p squashfs-root && echo png > squashfs-root/prune.png
    exit 0
fi
echo "prune $*"
APPIMAGE

home="$WORK/home-linux"
mkdir -p "$home"
bin="$(stub Linux x86_64 0)"
HOME="$home" XDG_DATA_HOME="" PATH="$bin:$PATH" PRUNE_DOWNLOAD_URL="file://$release" PRUNE_INSTALL_DENO=0 \
    sh "$SCRIPT" >"$WORK/linux.log" 2>&1 || { cat "$WORK/linux.log"; failures=$((failures + 1)); }
check "Linux: the AppImage is in ~/.local/bin" "$("$home/.local/bin/prune" hi)" "prune hi"
check "Linux: the icon is installed" "$(cat "$home/.local/share/icons/hicolor/256x256/apps/prune.png")" png
check "Linux: the desktop file opens it" \
    "$(grep -c "^Exec=.*$home/.local/bin/prune\" %U$" "$home/.local/share/applications/prune.desktop")" 1
check "Linux: it says it is installed" "$(grep -c 'Prune is installed' "$WORK/linux.log")" 1
[ -n "${VERBOSE:-}" ] && cat "$WORK/linux.log"

if [ "$(uname -s)" = Darwin ]; then
    mkdir -p "$WORK/mac/Prune.app/Contents/MacOS"
    printf '#!/bin/sh\n' >"$WORK/mac/Prune.app/Contents/MacOS/prune"
    chmod +x "$WORK/mac/Prune.app/Contents/MacOS/prune"
    (cd "$WORK/mac" && ditto -c -k --keepParent Prune.app "$release/Prune-macos-arm64.zip")
    home="$WORK/home-mac"
    mkdir -p "$home" "$WORK/Applications"
    bin="$(stub Darwin arm64 0)"
    HOME="$home" PATH="$bin:$PATH" PRUNE_DOWNLOAD_URL="file://$release" PRUNE_APPLICATIONS="$WORK/Applications" \
        PRUNE_INSTALL_DENO=0 PRUNE_NO_OPEN=1 sh "$SCRIPT" >"$WORK/mac.log" 2>&1 ||
        { cat "$WORK/mac.log"; failures=$((failures + 1)); }
    check "Mac: Prune.app is in Applications" "$(test -x "$WORK/Applications/Prune.app/Contents/MacOS/prune" && echo yes)" yes
    HOME="$home" PATH="$bin:$PATH" PRUNE_DOWNLOAD_URL="file://$release" PRUNE_APPLICATIONS="$WORK/Applications" \
        PRUNE_INSTALL_DENO=0 PRUNE_NO_OPEN=1 sh "$SCRIPT" >"$WORK/mac.log" 2>&1 ||
        { cat "$WORK/mac.log"; failures=$((failures + 1)); }
    check "Mac: installing again replaces it" "$(find "$WORK/Applications" -mindepth 1 -maxdepth 1 | sed 's|.*/||' | tr '\n' ' ')" "Prune.app "
fi

[ "$failures" = 0 ] || { echo "$failures failed"; exit 1; }
echo "All passed."
