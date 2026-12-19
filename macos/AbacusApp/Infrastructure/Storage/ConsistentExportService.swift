import Foundation
import GRDB

/// A comparable fingerprint of the P0 probe database, used to prove the
/// export/restore round trip preserved schema, `user_version` and rows.
public struct DatabaseFingerprint: Sendable, Equatable {
    public let userVersion: Int
    public let schemaStatements: [String]
    public let probeCount: Int
    public let probeLabels: [String]

    public init(userVersion: Int, schemaStatements: [String], probeCount: Int, probeLabels: [String]) {
        self.userVersion = userVersion
        self.schemaStatements = schemaStatements
        self.probeCount = probeCount
        self.probeLabels = probeLabels
    }
}

/// Encrypted snapshot export built on SQLCipher's `sqlcipher_export`.
///
/// Transaction boundary (verified by `ExportRestoreTests`):
/// `ATTACH` runs outside any transaction; a single explicit `BEGIN IMMEDIATE`
/// transaction then copies schema/rows with `sqlcipher_export` and reads
/// `PRAGMA user_version` from the source so the same snapshot's version is
/// written onto the attached destination. After `COMMIT`, the destination is
/// `DETACH`ed outside the transaction. SQLite refuses to `DETACH` a database
/// that is still part of an active transaction ("database ... is locked"), so
/// this ordering is load-bearing.
///
/// `sqlcipher_export` does not copy `user_version`; the service reads and
/// propagates it itself from the same transaction snapshot, so callers cannot
/// supply a stale or mismatched value.
public enum ConsistentExportService {
    /// Exports `source` to a brand-new encrypted file and returns the fingerprint
    /// read back from the destination.
    ///
    /// Throws ``InfrastructureError/exportDestinationExists(_:)`` rather than
    /// overwriting an existing file.
    @discardableResult
    public static func export(
        source: SQLCipherDatabase,
        to destinationPath: String,
        destinationPassphrase: String
    ) throws -> DatabaseFingerprint {
        try exportDatabase(source: source, to: destinationPath, destinationPassphrase: destinationPassphrase)
        let restored = try SQLCipherDatabase.open(path: destinationPath, passphrase: destinationPassphrase)
        defer { try? restored.close() }
        return try fingerprint(of: restored)
    }

    public static func exportDatabase(source: SQLCipherDatabase, to destinationPath: String,
                                      destinationPassphrase: String) throws {
        guard !FileManager.default.fileExists(atPath: destinationPath) else {
            throw InfrastructureError.exportDestinationExists(destinationPath)
        }

        do { try source.writeWithoutTransaction { db in
            do {
                // ATTACH must be outside a transaction, and DETACH must come after
                // COMMIT: a DETACH inside the transaction fails with
                // "database p0export is locked".
                try db.execute(
                    sql: "ATTACH DATABASE ? AS p0export KEY ?",
                    arguments: [destinationPath, destinationPassphrase]
                )
                try db.beginTransaction(.immediate)
                try db.execute(sql: "SELECT sqlcipher_export('p0export')")
                // user_version is NOT copied by sqlcipher_export. Read it from the
                // source inside this same snapshot and write it to the destination.
                let sourceUserVersion = try Int.fetchOne(db, sql: "PRAGMA user_version") ?? 0
                try db.execute(sql: "PRAGMA p0export.user_version = \(sourceUserVersion)")
                try db.commit()
                try db.execute(sql: "DETACH DATABASE p0export")
            } catch {
                // Any failure path: roll back first, then best-effort DETACH, and
                // report the original error (not a secondary DETACH failure).
                try? db.rollback()
                try? db.execute(sql: "DETACH DATABASE p0export")
                throw InfrastructureError.exportFailed("encrypted snapshot export failed")
            }
        } } catch {
            for suffix in ["", "-wal", "-shm", "-journal"] {
                try? FileManager.default.removeItem(atPath: destinationPath + suffix)
            }
            throw error
        }
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: destinationPath)
    }

    public static func fingerprint(of database: SQLCipherDatabase) throws -> DatabaseFingerprint {
        DatabaseFingerprint(
            userVersion: try database.userVersion(),
            schemaStatements: try database.schemaStatements(),
            probeCount: try database.probeCount(),
            probeLabels: try database.probeLabels()
        )
    }

    /// Reads a fingerprint from an existing snapshot with the given passphrase.
    /// A wrong passphrase surfaces as ``InfrastructureError/databaseOpenFailed(_:)``.
    public static func readFingerprint(
        snapshotPath: String,
        passphrase: String
    ) throws -> DatabaseFingerprint {
        let database = try SQLCipherDatabase.open(path: snapshotPath, passphrase: passphrase)
        return try fingerprint(of: database)
    }
}
