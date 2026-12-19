import Foundation
import Testing

@testable import AbacusCore

/// Proves the documented AbacusCore boundary directly against the sources:
/// no GRDB / SQLCipher / Security / SwiftUI / AppKit / CryptoKit imports and no
/// binary floating point in the money type.
///
/// The same check is also runnable from the shell (scripts/p0-verify.sh).
@Suite("P0 AbacusCore 依赖边界")
struct DependencyBoundaryTests {
    private static var coreSourcesRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // AbacusCoreTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // AbacusCore
            .appendingPathComponent("Sources")
    }

    @Test("AbacusCore 源码不导入被禁止的模块")
    func noForbiddenImports() throws {
        let files = try swiftFiles(under: Self.coreSourcesRoot)
        #expect(files.count >= 4, "应发现 Domain 与 Application 源文件")

        let forbidden = ["GRDB", "SQLCipher", "Security", "LocalAuthentication", "SwiftUI", "AppKit", "CryptoKit", "CommonCrypto"]
        for file in files {
            let text = try String(contentsOf: file, encoding: .utf8)
            for module in forbidden {
                #expect(
                    !text.contains("import \(module)"),
                    "\(file.lastPathComponent) 不应 import \(module)"
                )
            }
        }
    }

    @Test("Money 不包含二进制浮点类型")
    func moneyHasNoFloatingPoint() throws {
        let money = try String(
            contentsOf: Self.coreSourcesRoot.appendingPathComponent("Domain/Money.swift"),
            encoding: .utf8
        )
        let code = Self.strippingComments(money)
        #expect(!code.contains("Double"))
        #expect(!code.contains("Float"))
        #expect(!code.contains("Decimal"))
    }

    /// Removes `//`, `///` and `/* ... */` comments so the boundary check looks at
    /// executable code only.
    private static func strippingComments(_ text: String) -> String {
        var result: [String] = []
        var inBlockComment = false
        for rawLine in text.split(separator: "\n", omittingEmptySubsequences: false) {
            var line = String(rawLine)
            if inBlockComment {
                if let end = line.range(of: "*/") {
                    line = String(line[end.upperBound...])
                    inBlockComment = false
                } else {
                    continue
                }
            }
            while let start = line.range(of: "/*") {
                if let end = line.range(of: "*/", range: start.upperBound..<line.endIndex) {
                    line.removeSubrange(start.lowerBound..<end.upperBound)
                } else {
                    line = String(line[..<start.lowerBound])
                    inBlockComment = true
                    break
                }
            }
            if let slashes = line.range(of: "//") {
                line = String(line[..<slashes.lowerBound])
            }
            result.append(line)
        }
        return result.joined(separator: "\n")
    }

    @Test("Domain 与 Application 两个目录分层都存在")
    func layeringDirectoriesExist() throws {
        let files = try swiftFiles(under: Self.coreSourcesRoot)
        #expect(files.contains { $0.path.contains("/Domain/") })
        #expect(files.contains { $0.path.contains("/Application/") })
    }

    private func swiftFiles(under root: URL) throws -> [URL] {
        let enumerator = FileManager.default.enumerator(
            at: root,
            includingPropertiesForKeys: [.isRegularFileKey],
            options: [.skipsHiddenFiles]
        )
        var result: [URL] = []
        while let url = enumerator?.nextObject() as? URL {
            if url.pathExtension == "swift" {
                result.append(url)
            }
        }
        return result.sorted { $0.path < $1.path }
    }
}
