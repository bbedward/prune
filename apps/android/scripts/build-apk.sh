#!/usr/bin/env bash
# Builds the core and a release APK at build/Prune.apk, signed with the key the variables
# ANDROID_KEYSTORE_PATH, ANDROID_KEYSTORE_PASSWORD, ANDROID_KEY_ALIAS and ANDROID_KEY_PASSWORD
# give, else with the debug key.
set -euo pipefail
cd "$(dirname "$0")/.."
./gradlew --no-daemon :app:assembleRelease
mkdir -p build
cp app/build/outputs/apk/release/app-release.apk build/Prune.apk
echo "Built $(pwd)/build/Prune.apk"
