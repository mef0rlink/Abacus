import AbacusCore
import CryptoKit
import Foundation

public struct RestoredGeneration: Sendable {
    public let generation: LedgerGeneration
    public let key: SymmetricKey
}

public enum GenerationRestoreService {
    public static func restore(_ backup: PreparedBackup, current: SQLCipherDatabase,
                               access: LedgerAccessGate, paths: LedgerPaths,
                               backupPassword: String, safetyBackupURL: URL,
                               applicationPassword: String, recovery: RecoveryKey, now: Date = Date(),
                               fault: @Sendable (GenerationFaultPoint) throws -> Void = { _ in }) throws -> RestoredGeneration {
        let permit = try access.beginMaintenance()
        var closedCurrent = false
        defer { permit.release(lockLedger: closedCurrent) }
        let store = GenerationStore(paths: paths)
        let previous = try store.current()
        _ = try EncryptedBackupService.createAuthorized(source: current, password: backupPassword,
            destination: safetyBackupURL, temporaryRoot: paths.root.appendingPathComponent("temporary"), now: now)
        let id = UUID().uuidString
        let folder = try store.createDirectory(id: id)
        var completed = false
        defer {
            // Once the pointer names the new generation it is recoverable, even
            // if the following sync or process reopen was interrupted.
            if !completed, (try? store.current()?.id) != id { try? FileManager.default.removeItem(at: folder) }
        }
        let imported = try SQLCipherDatabase.open(path: backup.databaseURL.path,
                                                  passphrase: LedgerFactory.hexPassphrase(for: backup.key))
        defer { try? imported.close() }
        _ = try LedgerValidation.validate(imported)
        let key = SymmetricKey(size: .bits256)
        let envelope = try SecurityEnvelope.create(dek: key, password: applicationPassword, recovery: recovery,
                                                   generationID: id, now: now)
        try ConsistentExportService.exportDatabase(source: imported, to: folder.appendingPathComponent("ledger.db").path,
                                                  destinationPassphrase: LedgerFactory.hexPassphrase(for: key))
        try fault(.snapshotExported)
        let candidate = try SQLCipherDatabase.open(path: folder.appendingPathComponent("ledger.db").path,
                                                  passphrase: LedgerFactory.hexPassphrase(for: key))
        do {
            var settings = try SecuritySettingsStore.load(candidate)
            settings.requireAuthenticationAtLaunch = true
            settings.automaticBackup = false
            settings.lastBackupAt = nil
            settings.automaticBackupEnabledAt = nil
            try SecuritySettingsStore.saveAuthorized(settings, database: candidate, now: now)
            _ = try LedgerValidation.validate(candidate)
            guard try LedgerValidation.schemaDigest(imported) == LedgerValidation.schemaDigest(candidate) else {
                throw SecurityServiceError.validationFailed
            }
            try candidate.close()
        } catch { try? candidate.close(); throw error }
        try store.saveEnvelope(envelope)
        let passwordKey = try envelope.unwrap(password: applicationPassword)
        let recoveryKey = try envelope.unwrap(recovery: recovery)
        guard LedgerFactory.hexPassphrase(for: passwordKey) == LedgerFactory.hexPassphrase(for: key),
              LedgerFactory.hexPassphrase(for: recoveryKey) == LedgerFactory.hexPassphrase(for: key) else {
            throw SecurityServiceError.validationFailed
        }
        try fault(.generationValidated)
        try fault(.beforePointerSwitch)
        try current.close()
        closedCurrent = true
        let generation = LedgerGeneration(id: id, previousID: previous?.id)
        try store.activate(generation)
        try fault(.afterPointerSwitch)
        let reopened = try SQLCipherDatabase.open(path: folder.appendingPathComponent("ledger.db").path,
                                                 passphrase: LedgerFactory.hexPassphrase(for: passwordKey))
        do { _ = try LedgerValidation.validate(reopened); try reopened.close() }
        catch { try? reopened.close(); throw error }
        try fault(.afterReopen)
        completed = true
        // The previous generation and safety backup survive ordinary retention.
        return RestoredGeneration(generation: generation, key: key)
    }
}
