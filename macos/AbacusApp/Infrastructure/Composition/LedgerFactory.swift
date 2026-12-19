import AbacusCore
import CryptoKit
import Foundation

/// The assembled, read/write ledger stack. Every member is `Sendable`, so a
/// detached task can build it off the main thread and hand it back.
public struct LedgerServices: Sendable {
    public let database: SQLCipherDatabase
    public let store: GRDBLedgerStore
    public let coordinator: LedgerCoordinator
    public let query: LedgerQueryService

    public init(
        database: SQLCipherDatabase,
        store: GRDBLedgerStore,
        coordinator: LedgerCoordinator,
        query: LedgerQueryService
    ) {
        self.database = database
        self.store = store
        self.coordinator = coordinator
        self.query = query
    }
}

/// Builds the real SQLCipher + GRDB + coordinator + query stack.
///
/// The database passphrase is the hex form of the random 256-bit DEK that the
/// P0 key envelope protects; no password or DEK is ever hard-coded
/// (architecture §11/§12).
public enum LedgerFactory {
    public struct SecureOpen: Sendable {
        public let services: LedgerServices
        public let generation: LedgerGeneration
        public let key: SymmetricKey
    }

    public static func createSecureLedger(paths: LedgerPaths, password: String, recovery: RecoveryKey,
                                          access: LedgerAccessGate, clock: any LedgerClock,
                                          legacyPassword: String? = nil, initialSettings: SecuritySettings? = nil) throws -> SecureOpen {
        let store = GenerationStore(paths: paths)
        if let first = initialSettings?.pendingFirstBudget {
            guard first.amount.isPositive, first.start <= first.end,
                  !first.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw SecurityServiceError.validationFailed
            }
        }
        guard try store.current() == nil else { throw SecurityServiceError.invalidGeneration }
        if paths.hasLedger, legacyPassword == nil { throw SecurityServiceError.invalidGeneration }
        let id = UUID().uuidString
        let directory = try store.createDirectory(id: id)
        var activated = false
        defer { if !activated, (try? store.current()?.id) != id { try? FileManager.default.removeItem(at: directory) } }
        let key = SymmetricKey(size: .bits256)
        let envelope = try SecurityEnvelope.create(dek: key, password: password, recovery: recovery, generationID: id, now: clock.now)
        let databaseURL = directory.appendingPathComponent("ledger.db")
        if let legacyPassword {
            let legacyEnvelope = try KeyEnvelopeFileStore().load(from: paths.envelopeURL)
            let legacyKey = try KeyEnvelopeService().unwrapDEK(passphrase: legacyPassword, envelope: legacyEnvelope)
            let original = try SQLCipherDatabase.open(path: paths.databaseURL.path, passphrase: hexPassphrase(for: legacyKey))
            defer { try? original.close() }
            guard try original.userVersion() <= LedgerSchema.currentVersion else {
                throw SecurityServiceError.unsupportedSchema(try original.userVersion())
            }
            try ConsistentExportService.exportDatabase(source: original, to: databaseURL.path, destinationPassphrase: hexPassphrase(for: key))
        }
        let database = try SQLCipherDatabase.open(path: databaseURL.path, passphrase: hexPassphrase(for: key))
        do {
            try LedgerSchema.migrate(database.dbQueue)
            if legacyPassword == nil {
                var settings = initialSettings ?? SecuritySettings()
                settings.requireAuthenticationAtLaunch = true
                settings.automaticBackup = false
                settings.needsPresetCategories = true
                try SecuritySettingsStore.saveAuthorized(settings, database: database, now: clock.now)
            }
            if legacyPassword != nil, let initialSettings {
                var existing = try SecuritySettingsStore.load(database)
                existing.appearanceTheme = initialSettings.appearanceTheme
                try SecuritySettingsStore.saveAuthorized(existing, database: database, now: clock.now)
            }
            _ = try LedgerValidation.validate(database, now: clock.now)
            try database.close()
        } catch { try? database.close(); throw error }
        try store.saveEnvelope(envelope)
        try Task.checkCancellation()
        let generation = LedgerGeneration(id: id)
        try store.activate(generation)
        activated = true
        return try openSecureLedger(paths: paths, key: key, access: access, clock: clock)
    }

    public static func openSecureLedger(paths: LedgerPaths, key: SymmetricKey, access: LedgerAccessGate,
                                        clock: any LedgerClock,
                                        fault: @Sendable (GenerationFaultPoint) throws -> Void = { _ in }) throws -> SecureOpen {
        let generations = GenerationStore(paths: paths)
        guard var generation = try generations.current() else { throw SecurityServiceError.invalidGeneration }
        var path = generations.directory(generation.id).appendingPathComponent("ledger.db")
        let original = try SQLCipherDatabase.open(path: path.path, passphrase: hexPassphrase(for: key))
        defer { try? original.close() }
        try Task.checkCancellation()
        let version = try original.userVersion()
        guard version <= LedgerSchema.currentVersion, version >= LedgerSchema.coreVersion else {
            try? original.close()
            throw SecurityServiceError.unsupportedSchema(version)
        }
        if version < LedgerSchema.currentVersion {
            let id = UUID().uuidString
            let folder = try generations.createDirectory(id: id)
            defer {
                if (try? generations.current()?.id) != id { try? FileManager.default.removeItem(at: folder) }
            }
            do {
                let nextPath = folder.appendingPathComponent("ledger.db")
                try ConsistentExportService.exportDatabase(source: original, to: nextPath.path, destinationPassphrase: hexPassphrase(for: key))
                try fault(.snapshotExported)
                let clone = try SQLCipherDatabase.open(path: nextPath.path, passphrase: hexPassphrase(for: key))
                do {
                    try LedgerSchema.migrate(clone.dbQueue)
                    _ = try LedgerValidation.validate(clone, now: clock.now)
                    try clone.close()
                } catch { try? clone.close(); throw error }
                try generations.saveEnvelope(generations.envelope(for: generation).reassigned(to: id))
                try fault(.generationValidated)
                try Task.checkCancellation()
                try fault(.beforePointerSwitch)
                try original.close()
                generation = LedgerGeneration(id: id, previousID: generation.id)
                try generations.activate(generation)
                try fault(.afterPointerSwitch)
                path = nextPath
            } catch { try? original.close(); throw error }
        } else {
            _ = try LedgerValidation.validate(original, now: clock.now)
            try original.close()
        }
        let services = try makeServices(paths: LedgerPaths(root: path.deletingLastPathComponent()),
                                        databasePassphrase: hexPassphrase(for: key), access: access, clock: clock)
        do {
            try Task.checkCancellation()
            _ = try LedgerValidation.validate(services.database, now: clock.now)
            try Task.checkCancellation()
        }
        catch { try? services.database.close(); throw error }
        return SecureOpen(services: services, generation: generation, key: key)
    }

    /// Creates a brand-new encrypted ledger and saves its key envelope.
    public static func createLedger(
        paths: LedgerPaths,
        passphrase: String,
        access: LedgerAccessGate,
        clock: any LedgerClock
    ) async throws -> LedgerServices {
        try await Task.detached(priority: .userInitiated) {
            try FileManager.default.createDirectory(at: paths.root, withIntermediateDirectories: true)
            let (envelope, dek) = try KeyEnvelopeService().createEnvelope(passphrase: passphrase)
            try KeyEnvelopeFileStore().save(envelope, to: paths.envelopeURL)
            return try makeServices(
                paths: paths,
                databasePassphrase: hexPassphrase(for: dek),
                access: access,
                clock: clock
            )
        }.value
    }

    /// Unlocks the existing ledger by unwrapping its DEK and opening the database.
    public static func unlockLedger(
        paths: LedgerPaths,
        passphrase: String,
        access: LedgerAccessGate,
        clock: any LedgerClock
    ) async throws -> LedgerServices {
        try await Task.detached(priority: .userInitiated) {
            let envelope = try KeyEnvelopeFileStore().load(from: paths.envelopeURL)
            let dek = try KeyEnvelopeService().unwrapDEK(passphrase: passphrase, envelope: envelope)
            return try makeServices(
                paths: paths,
                databasePassphrase: hexPassphrase(for: dek),
                access: access,
                clock: clock
            )
        }.value
    }

    /// The stored DB passphrase is always the hex encoding of the random DEK.
    public static func hexPassphrase(for key: SymmetricKey) -> String {
        key.withUnsafeBytes { Data($0) }.map { String(format: "%02x", $0) }.joined()
    }

    private static func makeServices(
        paths: LedgerPaths,
        databasePassphrase: String,
        access: LedgerAccessGate,
        clock: any LedgerClock
    ) throws -> LedgerServices {
        let database = try SQLCipherDatabase.open(path: paths.databaseURL.path, passphrase: databasePassphrase)
        let store = try GRDBLedgerStore(database: database)
        let coordinator = LedgerCoordinator(store: store, access: access, clock: clock)
        let query = LedgerQueryService(reader: coordinator, clock: clock)
        return LedgerServices(
            database: database,
            store: store,
            coordinator: coordinator,
            query: query
        )
    }
}
