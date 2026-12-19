import AbacusCore
import CryptoKit
import Foundation

public struct PreparedBackup: Sendable {
    public let summary: BackupSummary
    public let directory: URL
    let key: SymmetricKey
    public var databaseURL: URL { directory.appendingPathComponent("ledger.db") }

    public func discard() { try? FileManager.default.removeItem(at: directory) }
}

public enum EncryptedBackupService {
    private static let magic = Data("ABACUSB1".utf8)
    private static let maximumDatabaseBytes: UInt64 = 4 * 1024 * 1024 * 1024

    private struct Header: Codable {
        let formatVersion: Int
        let envelope: KeyEnvelope
        let encryptedManifest: Data
    }

    private struct Manifest: Codable {
        let summary: BackupSummary
        let databaseDigest: Data
        let schemaDigest: Data
        let databaseByteCount: UInt64
    }

    @discardableResult
    public static func create(source: SQLCipherDatabase, access: LedgerAccessGate, password: String,
                              destination: URL, temporaryRoot: URL, now: Date = Date(),
                              fault: @Sendable (GenerationFaultPoint) throws -> Void = { _ in }) throws -> BackupSummary {
        let permit = try access.beginMaintenance()
        defer { permit.release() }
        return try createAuthorized(source: source, password: password, destination: destination,
                                    temporaryRoot: temporaryRoot, now: now, fault: fault)
    }

    static func createAuthorized(source: SQLCipherDatabase, password: String, destination: URL,
                                 temporaryRoot: URL, now: Date,
                                 fault: @Sendable (GenerationFaultPoint) throws -> Void = { _ in }) throws -> BackupSummary {
        guard password.count >= 8 else { throw SecurityServiceError.passwordTooShort }
        let folder = temporaryRoot.appendingPathComponent("backup-" + UUID().uuidString, isDirectory: true)
        try DurableFile.privateDirectory(folder)
        defer { try? FileManager.default.removeItem(at: folder) }
        let databaseURL = folder.appendingPathComponent("ledger.db")
        let (envelope, key) = try KeyEnvelopeService().createEnvelope(passphrase: password,
            iterations: KeyEnvelopeService.calibratedIterations(), now: now)
        try ConsistentExportService.exportDatabase(source: source, to: databaseURL.path,
                                                  destinationPassphrase: LedgerFactory.hexPassphrase(for: key))
        try fault(.snapshotExported)
        let exported = try SQLCipherDatabase.open(path: databaseURL.path, passphrase: LedgerFactory.hexPassphrase(for: key))
        let summary: BackupSummary
        let schemaDigest: Data
        do {
            summary = try LedgerValidation.validate(exported, now: now)
            schemaDigest = try LedgerValidation.schemaDigest(exported)
            guard try LedgerValidation.schemaDigest(source) == schemaDigest else { throw SecurityServiceError.validationFailed }
            try exported.close()
        } catch { try? exported.close(); throw error }
        let size = try databaseURL.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
        guard size > 0, UInt64(size) <= maximumDatabaseBytes else { throw SecurityServiceError.invalidBackup }
        let manifest = Manifest(summary: summary, databaseDigest: try LedgerValidation.fileDigest(databaseURL),
                                schemaDigest: schemaDigest, databaseByteCount: UInt64(size))
        let sealed = try AES.GCM.seal(JSONEncoder().encode(manifest), using: manifestKey(key), authenticating: magic)
        let header = try JSONEncoder().encode(Header(formatVersion: 1, envelope: envelope, encryptedManifest: sealed.combined!))
        guard header.count <= 1024 * 1024 else { throw SecurityServiceError.invalidBackup }
        let temporary = destination.deletingLastPathComponent().appendingPathComponent(".abacus-pending-" + UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: temporary) }
        guard FileManager.default.createFile(atPath: temporary.path, contents: nil, attributes: [.posixPermissions: 0o600]) else {
            throw SecurityServiceError.directoryUnavailable
        }
        let output = try FileHandle(forWritingTo: temporary)
        do {
            try output.write(contentsOf: magic)
            var length = UInt32(header.count).bigEndian
            try output.write(contentsOf: withUnsafeBytes(of: &length) { Data($0) })
            try output.write(contentsOf: header)
            let input = try FileHandle(forReadingFrom: databaseURL)
            defer { try? input.close() }
            try copy(input: input, output: output)
            try output.synchronize()
            try output.close()
        } catch { try? output.close(); throw error }
        // Authenticate and inspect the completed container before publishing it.
        let verified = try prepare(file: temporary, password: password, temporaryRoot: temporaryRoot)
        verified.discard()
        try DurableFile.sync(temporary)
        try DurableFile.replace(temporary, with: destination)
        return summary
    }

    public static func prepare(file: URL, password: String, temporaryRoot: URL) throws -> PreparedBackup {
        let folder = temporaryRoot.appendingPathComponent("restore-" + UUID().uuidString, isDirectory: true)
        try DurableFile.privateDirectory(folder)
        do {
            let input = try FileHandle(forReadingFrom: file)
            defer { try? input.close() }
            guard try readExactly(8, from: input) == magic else { throw SecurityServiceError.invalidBackup }
            let lengthData = try readExactly(4, from: input)
            let length = lengthData.reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }
            guard length > 0, length <= 1024 * 1024 else { throw SecurityServiceError.invalidBackup }
            let header = try JSONDecoder().decode(Header.self, from: readExactly(Int(length), from: input))
            guard header.formatVersion == 1 else { throw SecurityServiceError.invalidBackup }
            let key = try KeyEnvelopeService().unwrapDEK(passphrase: password, envelope: header.envelope)
            let manifestData = try AES.GCM.open(AES.GCM.SealedBox(combined: header.encryptedManifest),
                                               using: manifestKey(key), authenticating: magic)
            let manifest = try JSONDecoder().decode(Manifest.self, from: manifestData)
            guard manifest.summary.schemaVersion > 0, manifest.summary.schemaVersion <= LedgerSchema.currentVersion else {
                throw SecurityServiceError.unsupportedSchema(manifest.summary.schemaVersion)
            }
            guard manifest.databaseByteCount > 0, manifest.databaseByteCount <= maximumDatabaseBytes else {
                throw SecurityServiceError.invalidBackup
            }
            let url = folder.appendingPathComponent("ledger.db")
            guard FileManager.default.createFile(atPath: url.path, contents: nil, attributes: [.posixPermissions: 0o600]) else {
                throw SecurityServiceError.ioFailure
            }
            let output = try FileHandle(forWritingTo: url)
            do { try copy(input: input, output: output, limit: manifest.databaseByteCount); try output.close() }
            catch { try? output.close(); throw error }
            guard try LedgerValidation.fileDigest(url) == manifest.databaseDigest else { throw SecurityServiceError.invalidBackup }
            let database = try SQLCipherDatabase.open(path: url.path, passphrase: LedgerFactory.hexPassphrase(for: key))
            defer { try? database.close() }
            guard try database.userVersion() == manifest.summary.schemaVersion,
                  try LedgerValidation.schemaDigest(database) == manifest.schemaDigest else { throw SecurityServiceError.invalidBackup }
            // Older compatible backups are migrated only in this encrypted isolation directory.
            if try database.userVersion() < LedgerSchema.currentVersion { try LedgerSchema.migrate(database.dbQueue) }
            let actual = try LedgerValidation.validate(database, now: manifest.summary.createdAt)
            guard actual.transactionCount == manifest.summary.transactionCount,
                  actual.budgetCount == manifest.summary.budgetCount,
                  actual.categoryCount == manifest.summary.categoryCount,
                  actual.revision == manifest.summary.revision else { throw SecurityServiceError.invalidBackup }
            return PreparedBackup(summary: manifest.summary, directory: folder, key: key)
        } catch {
            try? FileManager.default.removeItem(at: folder)
            if let securityError = error as? SecurityServiceError { throw securityError }
            throw SecurityServiceError.invalidBackup
        }
    }

    private static func manifestKey(_ key: SymmetricKey) -> SymmetricKey {
        HKDF<SHA256>.deriveKey(inputKeyMaterial: key, salt: magic,
                              info: Data("Abacus authenticated backup manifest v1".utf8), outputByteCount: 32)
    }

    private static func readExactly(_ count: Int, from input: FileHandle) throws -> Data {
        guard let data = try input.read(upToCount: count), data.count == count else { throw SecurityServiceError.invalidBackup }
        return data
    }

    private static func copy(input: FileHandle, output: FileHandle, limit: UInt64? = nil) throws {
        var total: UInt64 = 0
        while let chunk = try input.read(upToCount: 1024 * 1024), !chunk.isEmpty {
            total += UInt64(chunk.count)
            guard total <= (limit ?? maximumDatabaseBytes) else { throw SecurityServiceError.invalidBackup }
            try output.write(contentsOf: chunk)
        }
        if let limit, total != limit { throw SecurityServiceError.invalidBackup }
    }
}
