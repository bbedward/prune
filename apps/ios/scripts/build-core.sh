#!/usr/bin/env bash
# Builds the Rust core (crates/prune-mobile) for iOS as packages/apple/PruneCore.xcframework, the
# static library the PruneUI package links: a slice for devices and one for the simulator (Apple
# silicon, and Intel too when the x86_64-apple-ios target is installed). Run it before building
# the app, and again after the Rust changes.
#
#   scripts/build-core.sh [all|device|simulator]
set -euo pipefail

cd "$(dirname "$0")/../../.."
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"

# Xcode's variables are for the app's own compiler; they would send cargo's build scripts, which
# run on this Mac, to the iOS SDK.
unset SDKROOT LIBRARY_PATH
export IPHONEOS_DEPLOYMENT_TARGET=17.0

build() {
    cargo rustc --release --lib -p prune-mobile --target "$1" --crate-type staticlib
}

LIBRARIES=()
case "${1:-all}" in
    device | all)
        build aarch64-apple-ios
        LIBRARIES+=(-library target/aarch64-apple-ios/release/libprune_mobile.a)
        ;;
esac
case "${1:-all}" in
    simulator | all)
        build aarch64-apple-ios-sim
        SIMULATOR=target/aarch64-apple-ios-sim/release/libprune_mobile.a
        if grep -qx x86_64-apple-ios <<<"$(rustup target list --installed)"; then
            build x86_64-apple-ios
            mkdir -p target/ios-simulator
            lipo -create "$SIMULATOR" target/x86_64-apple-ios/release/libprune_mobile.a -output target/ios-simulator/libprune_mobile.a
            SIMULATOR=target/ios-simulator/libprune_mobile.a
        fi
        LIBRARIES+=(-library "$SIMULATOR")
        ;;
esac

OUT=packages/apple/PruneCore.xcframework
rm -rf "$OUT"
xcodebuild -create-xcframework "${LIBRARIES[@]}" -output "$OUT" >/dev/null
echo "Built $OUT"
