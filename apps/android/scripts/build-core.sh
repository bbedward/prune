#!/usr/bin/env bash
# Builds Prune's core (crates/prune-mobile) for Android as libprune_mobile.so, into
# app/src/main/jniLibs/<abi>, which Gradle packs into the app. Gradle runs it before it builds.
#
#   PRUNE_ABIS=arm64-v8a scripts/build-core.sh
#
# PRUNE_ABIS lists the ABIs, arm64-v8a and x86_64 without it. Needs cargo-ndk, an Android NDK
# (ANDROID_NDK_HOME, else the newest under ANDROID_HOME) and Rust's Android targets.
set -euo pipefail
cd "$(dirname "$0")/.."
ANDROID="$(pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
if [ -z "${ANDROID_NDK_HOME:-}" ]; then
    ANDROID_NDK_HOME="$(find "$ANDROID_HOME/ndk" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -1)"
    export ANDROID_NDK_HOME
fi
# A target folder of its own, so this build doesn't wait on the desktop's for Cargo's lock.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ANDROID/../../target/android}"

ABIS="$(echo "${PRUNE_ABIS:-arm64-v8a,x86_64}" | tr ',' ' ')"
targets=()
for abi in $ABIS; do targets+=(-t "$abi"); done
cd ../..
cargo ndk "${targets[@]}" --platform 29 build --release -p prune-mobile

# Only the core: cargo-ndk would copy every library the build made.
JNI="$ANDROID/app/src/main/jniLibs"
rm -rf "$JNI"
for abi in $ABIS; do
    case "$abi" in
        arm64-v8a) triple=aarch64-linux-android ;;
        x86_64) triple=x86_64-linux-android ;;
        *) echo "Unknown ABI $abi" >&2; exit 1 ;;
    esac
    mkdir -p "$JNI/$abi"
    cp "$CARGO_TARGET_DIR/$triple/release/libprune_mobile.so" "$JNI/$abi/"
done
