// swift-tools-version: 6.0
import PackageDescription

// The engine is Rust (crates/sweeper-core). Run scripts/build-rust.sh first: it builds
// build/SweeperFFI.xcframework and the Swift bindings in Sources/NZBsweeperEngine/Generated/.
let package = Package(
    name: "NZBsweeper",
    platforms: [.macOS(.v15)],
    products: [
        .executable(name: "NZBsweeper", targets: ["NZBsweeper"]),
        .library(name: "NZBsweeperEngine", targets: ["NZBsweeperEngine"]),
    ],
    targets: [
        .binaryTarget(name: "SweeperFFI", path: "build/SweeperFFI.xcframework"),
        .target(
            name: "NZBsweeperEngine",
            dependencies: ["SweeperFFI"],
            swiftSettings: [.swiftLanguageMode(.v5)],
            linkerSettings: [
                .linkedFramework("CoreFoundation"),
                .linkedFramework("Foundation"),
                .linkedFramework("IOKit"),
                .linkedFramework("Security"),
                .linkedFramework("SystemConfiguration"),
                .linkedLibrary("iconv"),
            ]
        ),
        .executableTarget(name: "NZBsweeper", dependencies: ["NZBsweeperEngine"]),
        .testTarget(name: "NZBsweeperEngineTests", dependencies: ["NZBsweeperEngine"]),
    ]
)
