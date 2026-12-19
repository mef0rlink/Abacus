import Foundation

#if canImport(Abacus)
import Abacus
#else
import AbacusInfrastructure
#endif

/// Shared helpers for the P0 app-target tests (real SQLCipher + key envelope).
enum P0TestSupport {
    /// `.../AbacusAppTests/TestSupport.swift` -> repository root.
    static var repositoryRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // AbacusAppTests
            .deletingLastPathComponent() // repository root
    }

    /// Deterministic, workspace-local artifact directory.
    ///
    /// Override with `ABACUS_P0_ARTIFACTS`; otherwise `.p0-artifacts/<name>` under
    /// the repository root (gitignored) so the sandbox never writes to system temp.
    static func makeArtifactsDirectory(_ name: String) throws -> URL {
        let base: URL
        if let override = ProcessInfo.processInfo.environment["ABACUS_P0_ARTIFACTS"] {
            base = URL(fileURLWithPath: override)
        } else {
            base = repositoryRoot.appendingPathComponent(".p0-artifacts")
        }
        let directory = base.appendingPathComponent(name)
        // Tests assert exact row counts / schema and the export refuses to
        // overwrite an existing destination, so every run must start clean.
        if FileManager.default.fileExists(atPath: directory.path) {
            try FileManager.default.removeItem(at: directory)
        }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory
    }

    /// A unique plaintext marker that must never appear in any encrypted artifact.
    static func uniqueCanary(_ label: String) -> String {
        "P0-PLAINTEXT-CANARY-\(label)-\(UUID().uuidString)"
    }
}

/// Result of scanning one file for a plaintext marker.
struct FileScanResult: Sendable {
    let path: String
    let existed: Bool
    let matchCount: Int

    var hasHit: Bool { matchCount > 0 }
}

/// Byte-level plaintext scanner used as P0 evidence.
///
/// The positive control (`plaintext-control`) proves the scanner actually finds a
/// marker, so "zero hits" on encrypted artifacts is meaningful rather than vacuous.
enum PlaintextScanner {
    static func scanFile(atPath path: String, marker: Data) -> FileScanResult {
        guard FileManager.default.fileExists(atPath: path) else {
            return FileScanResult(path: path, existed: false, matchCount: 0)
        }
        guard let data = FileManager.default.contents(atPath: path) else {
            return FileScanResult(path: path, existed: true, matchCount: 0)
        }
        return FileScanResult(path: path, existed: true, matchCount: countOccurrences(of: marker, in: data))
    }

    static func scanDirectory(atPath path: String, marker: Data) -> [FileScanResult] {
        guard let enumerator = FileManager.default.enumerator(atPath: path) else { return [] }
        var results: [FileScanResult] = []
        while let relative = enumerator.nextObject() as? String {
            let full = (path as NSString).appendingPathComponent(relative)
            var isDirectory: ObjCBool = false
            guard FileManager.default.fileExists(atPath: full, isDirectory: &isDirectory),
                  !isDirectory.boolValue
            else { continue }
            results.append(scanFile(atPath: full, marker: marker))
        }
        return results.sorted { $0.path < $1.path }
    }

    static func countOccurrences(of needle: Data, in haystack: Data) -> Int {
        guard !needle.isEmpty, haystack.count >= needle.count else { return 0 }
        var count = 0
        var searchRange = haystack.startIndex..<haystack.endIndex
        while let range = haystack.range(of: needle, in: searchRange) {
            count += 1
            searchRange = range.upperBound..<haystack.endIndex
        }
        return count
    }
}
