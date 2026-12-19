import AbacusCore
import Foundation
import GRDB

/// Thin, test-oriented wrapper around a real file-backed SQLCipher database.
///
/// * Opening always sets the passphrase through `Database.usePassphrase` before any
///   other statement, so the file is created/opened encrypted.
/// * SQLCipher is linked through the `sqlcipher/GRDB.swift` fork; on Apple
///   platforms its crypto provider is `commoncrypto` (confirmed at runtime by
///   `PRAGMA cipher_provider`). `cipherVersion()` throws
///   ``InfrastructureError/sqlCipherUnavailable`` when the process is *not*
///   linked against SQLCipher, which is the runtime guard against silently using
///   the system SQLite.
/// * The P0 probe schema (`ledger_meta` single row + `p0_probe`) is deliberately
///   minimal. The full business schema/migrations belong to P2.
public final class SQLCipherDatabase: Sendable {
    public let path: String
    public let dbQueue: DatabaseQueue
    private let openingSecret: OpeningSecret

    public func close() throws {
        defer { openingSecret.clear() }
        try dbQueue.close()
    }

    // Check on GRDB's serial queue before entering a transaction: a read
    // admitted before lock may arrive after the connection has been closed.
    public func read<T>(_ body: (Database) throws -> T) throws -> T {
        try dbQueue.unsafeRead { db in try Self.readOpen(db, body) }
    }

    public func readAsync<T: Sendable>(_ body: @Sendable (Database) throws -> T) async throws -> T {
        try await dbQueue.unsafeRead { db in try Self.readOpen(db, body) }
    }

    public func write<T>(_ body: (Database) throws -> T) throws -> T {
        try writeWithoutTransaction { db in try Self.writeOpen(db, body) }
    }

    public func writeAsync<T: Sendable>(_ body: @Sendable (Database) throws -> T) async throws -> T {
        try await dbQueue.writeWithoutTransaction { db in
            guard db.sqliteConnection != nil else { throw LedgerCoordinatorError.databaseLocked }
            return try Self.writeOpen(db, body)
        }
    }

    public func writeWithoutTransaction<T>(_ body: (Database) throws -> T) throws -> T {
        try dbQueue.writeWithoutTransaction { db in
            guard db.sqliteConnection != nil else { throw LedgerCoordinatorError.databaseLocked }
            return try body(db)
        }
    }

    private static func readOpen<T>(_ db: Database, _ body: (Database) throws -> T) throws -> T {
        guard db.sqliteConnection != nil else { throw LedgerCoordinatorError.databaseLocked }
        var result: T?
        try db.readOnly {
            try db.inSavepoint { result = try body(db); return .commit }
        }
        return result!
    }

    private static func writeOpen<T>(_ db: Database, _ body: (Database) throws -> T) throws -> T {
        var result: T?
        try db.inTransaction { result = try body(db); return .commit }
        return result!
    }

    private init(path: String, dbQueue: DatabaseQueue, openingSecret: OpeningSecret) {
        self.path = path
        self.dbQueue = dbQueue
        self.openingSecret = openingSecret
    }

    /// Opens (creating if needed) the encrypted database at `path`.
    ///
    /// A wrong passphrase is detected here: opening forces the first page read,
    /// which fails with SQLCipher's "file is encrypted or is not a database".
    public static func open(path: String, passphrase: String) throws -> SQLCipherDatabase {
        let secret = OpeningSecret(passphrase)
        var configuration = Configuration()
        configuration.prepareDatabase { db in
            try db.usePassphrase(secret.value())
            try db.execute(sql: "PRAGMA foreign_keys = ON")
            // Keep transient pages/sorting out of plaintext temp files.
            try db.execute(sql: "PRAGMA temp_store = MEMORY")
        }

        let queue: DatabaseQueue
        do {
            queue = try DatabaseQueue(path: path, configuration: configuration)
        } catch {
            secret.clear()
            throw InfrastructureError.databaseOpenFailed(String(describing: error))
        }

        let database = SQLCipherDatabase(path: path, dbQueue: queue, openingSecret: secret)
        // Force a read so a wrong passphrase (or missing SQLCipher) fails at open time.
        do {
            _ = try database.cipherVersion()
        } catch let error as InfrastructureError {
            try? database.close()
            throw error
        } catch {
            try? database.close()
            throw InfrastructureError.databaseOpenFailed(String(describing: error))
        }
        return database
    }

    // GRDB retains its configuration even after close. Do not retain the DEK
    // string in that configuration's connection-setup closure indefinitely.
    private final class OpeningSecret: @unchecked Sendable {
        private let lock = NSLock()
        private var passphrase: String?
        init(_ value: String) { passphrase = value }
        func value() throws -> String {
            lock.lock(); defer { lock.unlock() }
            guard let passphrase else { throw SecurityServiceError.operationCancelled }
            return passphrase
        }
        func clear() { lock.lock(); passphrase = nil; lock.unlock() }
    }

    // MARK: - SQLCipher identity

    /// Non-empty `PRAGMA cipher_version`; proves SQLCipher (not system SQLite) is active.
    public func cipherVersion() throws -> String {
        let version = try read { try String.fetchOne($0, sql: "PRAGMA cipher_version") }
        guard let version, !version.isEmpty else {
            throw InfrastructureError.sqlCipherUnavailable
        }
        return version
    }

    public func cipherProvider() throws -> String? {
        try read { try String.fetchOne($0, sql: "PRAGMA cipher_provider") }
    }

    public func cipherProviderVersion() throws -> String? {
        try read { try String.fetchOne($0, sql: "PRAGMA cipher_provider_version") }
    }

    public func compileOptions() throws -> [String] {
        try read { try String.fetchAll($0, sql: "PRAGMA compile_options") }
    }

    public func sqliteVersion() throws -> String? {
        try read { try String.fetchOne($0, sql: "SELECT sqlite_version()") }
    }

    // MARK: - Schema / probe helpers

    /// Creates the minimal P0 probe schema. Not the P2 business schema.
    public func createP0ProbeSchema() throws {
        try executeScript(
            """
            CREATE TABLE IF NOT EXISTS ledger_meta (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                revision INTEGER NOT NULL,
                schema_version INTEGER NOT NULL
            );
            INSERT OR IGNORE INTO ledger_meta (id, revision, schema_version) VALUES (1, 0, 1);
            CREATE TABLE IF NOT EXISTS p0_probe (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                label TEXT NOT NULL,
                amount_cents INTEGER NOT NULL
            );
            """
        )
    }

    public func journalMode() throws -> String? {
        try read { try String.fetchOne($0, sql: "PRAGMA journal_mode") }
    }

    public func setJournalMode(_ mode: String) throws {
        // `PRAGMA journal_mode` must not run inside a transaction.
        try writeWithoutTransaction { db in
            _ = try String.fetchOne(db, sql: "PRAGMA journal_mode = \(mode)")
        }
    }

    public func userVersion() throws -> Int {
        try read { try Int.fetchOne($0, sql: "PRAGMA user_version") ?? 0 }
    }

    public func setUserVersion(_ value: Int) throws {
        try write { db in
            try db.execute(sql: "PRAGMA user_version = \(value)")
        }
    }

    public func executeScript(_ sql: String) throws {
        try write { db in
            try db.execute(sql: sql)
        }
    }

    public func execute(_ sql: String, arguments: StatementArguments = []) throws {
        try write { db in
            try db.execute(sql: sql, arguments: arguments)
        }
    }

    public func insertProbe(label: String, amountCents: Int64) throws {
        try execute(
            "INSERT INTO p0_probe (label, amount_cents) VALUES (?, ?)",
            arguments: [label, amountCents]
        )
    }

    public func probeCount() throws -> Int {
        try read { try Int.fetchOne($0, sql: "SELECT COUNT(*) FROM p0_probe") ?? 0 }
    }

    public func probeLabels() throws -> [String] {
        try read { try String.fetchAll($0, sql: "SELECT label FROM p0_probe ORDER BY id") }
    }

    /// `CREATE TABLE`/index statements from `sqlite_master`, ordered by name.
    public func schemaStatements() throws -> [String] {
        try read {
            try String.fetchAll(
                $0,
                sql: "SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY type, name"
            )
        }
    }
}
