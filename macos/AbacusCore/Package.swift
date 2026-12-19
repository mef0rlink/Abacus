// swift-tools-version: 6.1
import PackageDescription

// AbacusCore is the pure-Swift core of Abacus.
//
// Boundary (enforced by AbacusCoreTests/DependencyBoundaryTests and scripts/p0-verify.sh):
//   * one production target only, layered by directory: Sources/Domain + Sources/Application
//   * MUST NOT import GRDB, SQLCipher, Security/Keychain, SwiftUI/AppKit or CryptoKit
//   * Swift 6 language mode (strict concurrency) everywhere
let package = Package(
    name: "AbacusCore",
    platforms: [
        .macOS(.v15),
    ],
    products: [
        .library(name: "AbacusCore", targets: ["AbacusCore"]),
    ],
    targets: [
        .target(
            name: "AbacusCore",
            path: "Sources",
            swiftSettings: [
                .swiftLanguageMode(.v6),
            ]
        ),
        .testTarget(
            name: "AbacusCoreTests",
            dependencies: ["AbacusCore"],
            path: "Tests/AbacusCoreTests",
            swiftSettings: [
                .swiftLanguageMode(.v6),
            ]
        ),
    ]
)
