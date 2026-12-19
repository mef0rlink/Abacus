// swift-tools-version: 6.1
import PackageDescription

// Root SwiftPM verification entry ("same-source dual track").
//
// The Xcode project (Abacus.xcodeproj) builds the real macOS app target plus the
// real AbacusAppTests / AbacusUITests bundles; scripts/p0-verify.sh runs those
// with xcodebuild when full Xcode is installed.
//
// This manifest is the headless track: it compiles the SAME AbacusApp/Infrastructure
// sources as the `AbacusInfrastructure` library and runs the SAME AbacusAppTests
// sources with Swift Testing, so the SQLCipher integration suite is executable
// without launching a GUI test host.
//
// AbacusUITests is deliberately NOT a SwiftPM test target. XCUITest needs the Xcode
// test host / TEST_TARGET_NAME wiring, so SwiftPM would run the UI bundle as a
// plain unit test and fail with "No target application path specified". The UI
// smoke test is built and executed only by the Abacus Xcode scheme.
//
// Only two external project dependencies are allowed: GRDB and SQLCipher.swift,
// both pinned to exact versions.
let package = Package(
    name: "AbacusWorkspace",
    platforms: [
        .macOS(.v15),
    ],
    dependencies: [
        .package(path: "AbacusCore"),
        .package(url: "https://github.com/sqlcipher/GRDB.swift.git", exact: "7.11.1"),
        .package(url: "https://github.com/sqlcipher/SQLCipher.swift.git", exact: "4.19.0"),
    ],
    targets: [
        .target(
            name: "AbacusInfrastructure",
            dependencies: [
                "AbacusCore",
                .product(name: "GRDB", package: "GRDB.swift"),
                .product(name: "SQLCipher", package: "SQLCipher.swift"),
            ],
            path: "AbacusApp/Infrastructure",
            swiftSettings: [
                .define("ABACUS_LOCAL_SELF_USE", .when(configuration: .release)),
                .swiftLanguageMode(.v6),
            ]
        ),
        // SharedUI tokens, navigation and feature view models. It depends only on
        // AbacusCore (Application ports) plus SwiftUI/Observation, so it stays free
        // of SQL and is unit-testable without a database. The Xcode app target
        // compiles these same sources directly into the `Abacus` module.
        .target(
            name: "AbacusUI",
            dependencies: ["AbacusCore"],
            path: "AbacusApp",
            exclude: ["App", "Infrastructure", "Resources", "Info.plist", "Abacus.entitlements"],
            sources: ["SharedUI", "Features", "Navigation"],
            swiftSettings: [
                .swiftLanguageMode(.v6),
            ]
        ),
        .executableTarget(
            name: "P6AcceptanceProbe",
            dependencies: ["AbacusInfrastructure", "AbacusCore"],
            path: "Tests/P6AcceptanceProbe",
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
        .testTarget(
            name: "AbacusAppTests",
            dependencies: [
                "AbacusInfrastructure",
                "AbacusUI",
                "AbacusCore",
                .product(name: "GRDB", package: "GRDB.swift"),
            ],
            path: "AbacusAppTests",
            swiftSettings: [
                .swiftLanguageMode(.v6),
            ]
        ),
    ]
)
