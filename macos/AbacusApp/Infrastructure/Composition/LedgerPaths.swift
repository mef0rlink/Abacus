import AbacusCore
import Foundation

/// Where the encrypted ledger and its out-of-database key envelope live.
///
/// Production uses the app-support container; the DEBUG UI fixture uses a unique
/// temporary directory so it can never touch real data (architecture §2.2/§12).
public struct LedgerPaths: Sendable, Equatable {
    public let root: URL

    public init(root: URL) {
        self.root = root
    }

    public var databaseURL: URL { root.appendingPathComponent("ledger.db") }
    public var envelopeURL: URL { root.appendingPathComponent("key-envelope.json") }

    public var hasLedger: Bool {
        let manager = FileManager.default
        return manager.fileExists(atPath: root.appendingPathComponent("current-generation.json").path)
            || manager.fileExists(atPath: databaseURL.path)
            && manager.fileExists(atPath: envelopeURL.path)
    }

    /// `~/Library/Application Support/Abacus`.
    public static func production() -> LedgerPaths {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Application Support")
        return LedgerPaths(root: base.appendingPathComponent("Abacus", isDirectory: true))
    }

    /// A fresh, process-unique temporary directory for the deterministic UI fixture.
    public static func isolatedFixture() -> LedgerPaths {
        let base = FileManager.default.temporaryDirectory
            .appendingPathComponent("AbacusUIFixture", isDirectory: true)
        return LedgerPaths(root: base.appendingPathComponent(UUID().uuidString, isDirectory: true))
    }
}
