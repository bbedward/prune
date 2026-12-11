// swift-tools-version:5.10
import PackageDescription

// The iOS app's code: the bridge to the Rust core, the state and the views. The core itself is
// PruneCore.xcframework, which apps/ios/scripts/build-core.sh builds from crates/prune-mobile.
let package = Package(
    name: "PruneUI",
    platforms: [.iOS(.v17)],
    products: [
        .library(name: "PruneUI", targets: ["PruneUI"]),
    ],
    targets: [
        .binaryTarget(name: "PruneCore", path: "PruneCore.xcframework"),
        .target(
            name: "CPruneCore",
            dependencies: ["PruneCore"],
            path: "Sources/CPruneCore",
            linkerSettings: [
                .linkedFramework("Security"),
                .linkedFramework("CoreFoundation"),
                .linkedFramework("AVFAudio"),
                .linkedFramework("AudioToolbox"),
                .linkedFramework("CoreAudio"),
                .linkedLibrary("objc"),
                .linkedLibrary("iconv"),
            ]
        ),
        // cacert.pem is Mozilla's CA bundle (MPL-2.0, from curl.se): the roots the core's HTTPS
        // trusts, as rustls finds no system store on iOS.
        .target(name: "PruneUI", dependencies: ["CPruneCore"], path: "Sources/PruneUI", resources: [.copy("Resources/cacert.pem")]),
        .testTarget(name: "ModelTests", dependencies: ["PruneUI"], path: "Tests/ModelTests", resources: [.copy("Fixtures")]),
    ],
    swiftLanguageVersions: [.v5]
)
