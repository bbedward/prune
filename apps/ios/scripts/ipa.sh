#!/usr/bin/env bash
# Builds Prune.ipa for devices, unsigned, for sideloading with AltStore or SideStore (which sign
# it with the user's own Apple ID), into build/Prune.ipa. The version is the one in Cargo.toml
# (scripts/release-version.sh sets it in a release) and the build number the commit count.
#
#   scripts/ipa.sh
set -euo pipefail
cd "$(dirname "$0")/.."

ROOT="$(cd ../.. && pwd)"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"
BUILD="$(git rev-list --count HEAD)"

scripts/build-core.sh device
xcodegen generate
xcodebuild archive -project Prune.xcodeproj -scheme Prune -configuration Release \
    -destination 'generic/platform=iOS' -archivePath build/Prune.xcarchive -derivedDataPath build/derived \
    MARKETING_VERSION="$VERSION" CURRENT_PROJECT_VERSION="$BUILD" \
    CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO CODE_SIGN_IDENTITY="" | tail -20
test "${PIPESTATUS[0]}" -eq 0

rm -rf build/ipa build/Prune.ipa
mkdir -p build/ipa/Payload
cp -R build/Prune.xcarchive/Products/Applications/Prune.app build/ipa/Payload/
(cd build/ipa && zip -qry ../Prune.ipa Payload)
echo "Built build/Prune.ipa ($VERSION, $BUILD)"
