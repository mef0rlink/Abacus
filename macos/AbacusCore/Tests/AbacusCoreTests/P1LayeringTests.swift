import Foundation
import Testing

@testable import AbacusCore

/// P1 layering evidence (architecture §2): the dependency direction is fixed as
/// `UI → Application → Domain`, with `Application → Domain` allowed and the
/// reverse forbidden. Domain and Application share one production target, so the
/// compiler cannot enforce the directories; this test does.
///
/// It also pins the P1 decision that `ImpactPlanner` (a pure calculator) and the
/// `ChangePlan` value object it returns both live in Domain. The architecture
/// target tree lists `ChangePlan` under Application, but placing it there would
/// force a Domain → Application reference from `ImpactPlanner` and reverse the
/// dependency direction. Keeping both in Domain is the cycle-free resolution.
@Suite("P1 依赖方向与分层放置")
struct P1LayeringTests {
    private static var coreSourcesRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // AbacusCoreTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // AbacusCore
            .appendingPathComponent("Sources")
    }

    @Test("Domain 不引用 Application 专属类型，计划类型位于纯 Domain")
    func domainDoesNotReferenceApplicationTypes() throws {
        let domainRoot = Self.coreSourcesRoot.appendingPathComponent("Domain")
        // Application-only declarations. Domain must never name them, otherwise the
        // fixed UI → Application → Domain dependency direction would be reversed.
        let applicationOnlyTypes = ["LedgerStorePort", "LedgerErrorCode", "FixtureContract", "ApplicationError"]
        let domainFiles = try swiftFiles(under: domainRoot)
        #expect(!domainFiles.isEmpty, "应发现 Domain 源文件")
        for file in domainFiles {
            let code = Self.strippingComments(try String(contentsOf: file, encoding: .utf8))
            for type in applicationOnlyTypes {
                #expect(!code.contains(type), "\(file.lastPathComponent) 不应引用 Application 类型 \(type)")
            }
        }

        // `ImpactPlanner` is a pure calculator and `ChangePlan` is a pure value
        // object it returns; both stay in Domain so the planner never depends on
        // Application. Application may depend on Domain, never the reverse.
        let names = Set(domainFiles.map(\.lastPathComponent))
        #expect(names.contains("ChangePlan.swift"))
        #expect(names.contains("ImpactPlanner.swift"))
    }

    /// Removes `//`, `///` and `/* ... */` comments so the check looks at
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
