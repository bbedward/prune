#!/usr/bin/env bash
# Builds the tests, then runs them, with the given xcodebuild arguments (a project or package,
# a scheme, a destination and a derived data path). The logs go to build/; what failed is printed.
# A build that Xcode stops with "Some model objects have changed" is tried again once.
#
#   scripts/xcode-test.sh -scheme Prune -destination 'platform=iOS Simulator,name=iPhone 17' …
set -uo pipefail
mkdir -p build

# Runs one xcodebuild action into build/<action>.log; on failure prints what went wrong.
run() {
    local action="$1"
    shift
    xcodebuild "$action" "$@" > "build/$action.log" 2>&1 && return 0
    grep -E "error:|failed|XCTAssert" "build/$action.log" | head -100
    tail -60 "build/$action.log"
    return 1
}

BUILD_ARGS=()
for arg in "$@"; do
    case "$arg" in -resultBundlePath) break ;; esac
    BUILD_ARGS+=("$arg")
done

if ! run build-for-testing "${BUILD_ARGS[@]}"; then
    grep -q "model objects have changed" build/build-for-testing.log || exit 1
    echo "Building again"
    run build-for-testing "${BUILD_ARGS[@]}" || exit 1
fi
run test-without-building "$@" || exit 1
grep -E "Test Case|Executed" build/test-without-building.log | tail -40
