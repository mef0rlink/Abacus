import AbacusCore
import CryptoKit
import Foundation

@MainActor
public final class AppComposition {
    public let paths: LedgerPaths
    public let access: LedgerAccessGate
    public let clock: any LedgerClock
    public let fixtureMode: AppLaunchOptions.FixtureMode?
    public private(set) var services: LedgerServices?
    public private(set) var settings = SecuritySettings()
    public private(set) var authorizationNotice: String?

    private let keychain: any LocalCredentialStoring
    private var unlockedKey: SymmetricKey?
    private var generation: LedgerGeneration?
    private var epoch = 0
    private var preparedBackup: PreparedBackup?
    private var restoreInProgress = false
    private var previewEpoch = 0
    private var authenticationTask: Task<LedgerFactory.SecureOpen, Error>?

    public init(paths: LedgerPaths, clock: any LedgerClock = SystemLedgerClock(),
                fixtureMode: AppLaunchOptions.FixtureMode? = nil, credentials: (any LocalCredentialStoring)? = nil) {
        self.paths = paths
        self.clock = clock
        self.fixtureMode = fixtureMode
        access = LedgerAccessGate(locked: true)
        keychain = credentials ?? LocalKeychain(namespace: paths.root.path)
    }

    public var hasExistingLedger: Bool { paths.hasLedger }
    public var requiresSecurityUpgrade: Bool {
        paths.hasLedger && !FileManager.default.fileExists(atPath: GenerationStore(paths: paths).pointerURL.path)
    }
    public var biometricAvailable: Bool { keychain.biometricAvailable && fixtureMode == nil }
    public var biometricUnlockAvailable: Bool {
        guard biometricAvailable, let generation = try? GenerationStore(paths: paths).current() else { return false }
        return (try? keychain.data(account: "biometric-enrolled-" + generation.id)) != nil
    }
    public var backupDirectoryName: String? {
        guard let data = try? keychain.data(account: "backup-directory"),
              let url = try? resolveDirectory(data) else { return nil }
        return url.lastPathComponent
    }

    public func createLedger(passphrase: String) async throws {
        #if DEBUG
        if let fixtureMode {
            let token = beginAuthentication()
            let paths = self.paths, access = self.access, clock = self.clock
            let opened = try await Task.detached {
                try LedgerFactory.createSecureLedger(paths: paths, password: UUID().uuidString + UUID().uuidString,
                    recovery: RecoveryKey(), access: access, clock: clock)
            }.value
            let result = opened.services
            guard token == epoch else { try? result.database.close(); throw SecurityServiceError.operationCancelled }
            access.unlock()
            do {
                try await UIFixtureSeeder.seed(result, mode: fixtureMode, now: clock.now)
                try SecuritySettingsStore.save(SecuritySettings(), database: result.database, access: access, now: clock.now)
                guard token == epoch else { throw SecurityServiceError.operationCancelled }
                services = result
                unlockedKey = opened.key
                generation = opened.generation
            } catch { access.lock(); try? result.database.close(); throw error }
            return
        }
        #endif
        throw SecurityServiceError.recoveryConfirmationRequired
    }

    public func createLedger(password: String, recovery: RecoveryKey, legacyPassword: String? = nil,
                             initialSettings: SecuritySettings? = nil) async throws {
        let token = beginAuthentication()
        let paths = self.paths, access = self.access, clock = self.clock
        let task = Task.detached(priority: .userInitiated) {
            try LedgerFactory.createSecureLedger(paths: paths, password: password, recovery: recovery,
                                                  access: access, clock: clock, legacyPassword: legacyPassword, initialSettings: initialSettings)
        }
        authenticationTask = task
        defer { if token == epoch { authenticationTask = nil } }
        let opened = try await task.value
        if token == epoch { authenticationTask = nil }
        try await install(opened, token: token)
        try await bindLocalAuthorization()
    }

    public func unlock(passphrase: String) async throws {
        let token = beginAuthentication()
        let paths = self.paths, access = self.access, clock = self.clock
        let task = Task.detached(priority: .userInitiated) {
            let store = GenerationStore(paths: paths)
            guard let generation = try store.current() else { throw SecurityServiceError.recoveryConfirmationRequired }
            let key = try store.envelope(for: generation).unwrap(password: passphrase)
            return try LedgerFactory.openSecureLedger(paths: paths, key: key, access: access, clock: clock)
        }
        authenticationTask = task
        defer { if token == epoch { authenticationTask = nil } }
        let opened = try await task.value
        if token == epoch { authenticationTask = nil }
        try await install(opened, token: token)
        try await bindLocalAuthorization()
    }

    public func unlock(recovery: String) async throws {
        let token = beginAuthentication()
        let paths = self.paths, access = self.access, clock = self.clock
        let task = Task.detached(priority: .userInitiated) {
            let store = GenerationStore(paths: paths)
            guard let generation = try store.current() else { throw SecurityServiceError.invalidGeneration }
            let key = try store.envelope(for: generation).unwrap(recovery: RecoveryKey(formatted: recovery))
            return try LedgerFactory.openSecureLedger(paths: paths, key: key, access: access, clock: clock)
        }
        authenticationTask = task
        defer { if token == epoch { authenticationTask = nil } }
        let opened = try await task.value
        if token == epoch { authenticationTask = nil }
        try await install(opened, token: token)
        try await bindLocalAuthorization()
    }

    public func unlockWithBiometrics() async throws {
        let token = beginAuthentication()
        guard let generation = try GenerationStore(paths: paths).current() else { throw SecurityServiceError.invalidGeneration }
        let key = try await keychain.biometricKey(generation: generation.id)
        guard token == epoch else { throw SecurityServiceError.operationCancelled }
        try await open(key: key, token: token)
        try await bindLocalAuthorization()
    }

    /// Only the first process bootstrap may use noninteractive authorization.
    public func unlockAtLaunchIfAuthorized() async throws -> Bool {
        guard let generation = try GenerationStore(paths: paths).current(),
              let data = try keychain.data(account: "automatic-" + generation.id), data.count == 32 else { return false }
        let token = beginAuthentication()
        let databaseURL = GenerationStore(paths: paths).directory(generation.id).appendingPathComponent("ledger.db")
        let launchSettings = try await Task.detached {
            let database = try SQLCipherDatabase.open(path: databaseURL.path,
                                                      passphrase: LedgerFactory.hexPassphrase(for: SymmetricKey(data: data)))
            defer { try? database.close() }
            return try SecuritySettingsStore.load(database)
        }.value
        guard token == epoch else { throw SecurityServiceError.operationCancelled }
        guard !launchSettings.requireAuthenticationAtLaunch else {
            try keychain.set(nil, account: "automatic-" + generation.id)
            return false
        }
        try await open(key: SymmetricKey(data: data), token: token)
        guard !settings.requireAuthenticationAtLaunch else { lock(); return false }
        if let current = self.generation, current.id != generation.id {
            try keychain.set(data, account: "automatic-" + current.id)
            try keychain.set(nil, account: "automatic-" + generation.id)
        }
        return true
    }

    public func lock() {
        epoch += 1
        authenticationTask?.cancel()
        authenticationTask = nil
        keychain.invalidate()
        access.lock()
        try? services?.database.close()
        services = nil
        unlockedKey = nil
        generation = nil
        settings = SecuritySettings()
        authorizationNotice = nil
        discardRestorePreview()
    }

    public func saveSettings(_ newSettings: SecuritySettings) async throws {
        guard let services, let generation, let key = unlockedKey else { throw LedgerCoordinatorError.databaseLocked }
        let token = epoch
        var newSettings = newSettings
        if newSettings.automaticBackup && !settings.automaticBackup {
            newSettings.automaticBackupEnabledAt = clock.now
        }
        if newSettings.automaticBackup {
            guard try keychain.data(account: "backup-password") != nil,
                  try keychain.data(account: "backup-directory") != nil else { throw SecurityServiceError.backupCredentialsRequired }
        }
        if newSettings.requireAuthenticationAtLaunch {
            try keychain.set(nil, account: "automatic-" + generation.id)
        } else {
            try keychain.set(key.withUnsafeBytes { Data($0) }, account: "automatic-" + generation.id)
        }
        let access = self.access, now = clock.now, savedSettings = newSettings
        try await Task.detached {
            try SecuritySettingsStore.save(savedSettings, database: services.database, access: access, now: now)
        }.value
        guard token == epoch else { throw SecurityServiceError.operationCancelled }
        settings = newSettings
    }

    public func enableBiometrics() async throws {
        _ = try access.authorizeRead()
        guard let key = unlockedKey, let generation else { throw LedgerCoordinatorError.databaseLocked }
        let token = epoch
        try await keychain.authenticateBiometrics()
        guard token == epoch, access.isUnlocked else { throw SecurityServiceError.operationCancelled }
        try keychain.bindBiometric(key, generation: generation.id)
        authorizationNotice = "Touch ID 已启用"
    }

    public func resetCredentials(password: String, recovery: RecoveryKey) async throws {
        _ = try access.authorizeRead()
        guard let key = unlockedKey, let generation else { throw LedgerCoordinatorError.databaseLocked }
        let token = epoch, paths = self.paths, now = clock.now, access = self.access
        try await Task.detached {
            let permit = try access.beginMaintenance()
            defer { permit.release() }
            let envelope = try SecurityEnvelope.create(dek: key, password: password, recovery: recovery,
                                                       generationID: generation.id, now: now)
            try GenerationStore(paths: paths).saveEnvelope(envelope)
        }.value
        guard token == epoch else { throw SecurityServiceError.operationCancelled }
    }

    public func configureBackup(password: String, rememberPassword: Bool, directory: URL) throws {
        _ = try access.authorizeRead()
        try validateExternalDestination(directory)
        guard password.count >= 8 else { throw SecurityServiceError.passwordTooShort }
        let scoped = directory.startAccessingSecurityScopedResource()
        defer { if scoped { directory.stopAccessingSecurityScopedResource() } }
        let bookmark = try directory.bookmarkData(options: [.withSecurityScope], includingResourceValuesForKeys: nil, relativeTo: nil)
        try keychain.set(bookmark, account: "backup-directory")
        try keychain.set(rememberPassword ? Data(password.utf8) : nil, account: "backup-password")
    }

    public func createBackup(password: String?, destination: URL) async throws -> BackupSummary {
        guard let services else { throw LedgerCoordinatorError.databaseLocked }
        try validateExternalDestination(destination)
        let password = try backupPassword(provided: password)
        let token = epoch, access = self.access, temporaryRoot = paths.root.appendingPathComponent("temporary"), now = clock.now
        let result = try await Task.detached(priority: .userInitiated) {
            try EncryptedBackupService.create(source: services.database, access: access, password: password,
                destination: destination, temporaryRoot: temporaryRoot, now: now)
        }.value
        guard token == epoch else { throw SecurityServiceError.operationCancelled }
        return result
    }

    public func runAutomaticBackupIfDue() async throws {
        guard access.isUnlocked, settings.backupIsDue(at: clock.now) else { return }
        guard let data = try keychain.data(account: "backup-directory") else { throw SecurityServiceError.backupCredentialsRequired }
        let directory = try resolveDirectory(data)
        let scoped = directory.startAccessingSecurityScopedResource()
        defer { if scoped { directory.stopAccessingSecurityScopedResource() } }
        guard FileManager.default.fileExists(atPath: directory.path) else { throw SecurityServiceError.directoryUnavailable }
        let now = clock.now
        _ = try await createBackup(password: nil, destination: directory.appendingPathComponent(BackupRetention.fileName(at: now)))
        var updated = settings
        updated.lastBackupAt = now
        try await saveSettings(updated)
        try await Task.detached { try BackupRetention.prune(directory: directory) }.value
    }

    public func prepareRestore(file: URL, password: String) async throws -> BackupSummary {
        _ = try access.authorizeRead()
        discardRestorePreview()
        let token = epoch, temporaryRoot = paths.root.appendingPathComponent("temporary")
        let previewToken = previewEpoch
        let backup = try await Task.detached(priority: .userInitiated) {
            try EncryptedBackupService.prepare(file: file, password: password, temporaryRoot: temporaryRoot)
        }.value
        guard token == epoch, previewToken == previewEpoch, access.isUnlocked else {
            backup.discard(); throw SecurityServiceError.operationCancelled
        }
        preparedBackup = backup
        return backup.summary
    }

    public func discardRestorePreview() {
        guard !restoreInProgress else { return }
        previewEpoch += 1
        preparedBackup?.discard(); preparedBackup = nil
    }

    public func restore(backupPassword: String, applicationPassword: String, recovery: RecoveryKey) async throws {
        guard let backup = preparedBackup, let services else { throw LedgerCoordinatorError.databaseLocked }
        restoreInProgress = true
        defer { restoreInProgress = false; discardRestorePreview() }
        let token = epoch, paths = self.paths, access = self.access, now = clock.now
        let safetyDirectory = paths.root.appendingPathComponent("safety-backups", isDirectory: true)
        try DurableFile.privateDirectory(safetyDirectory)
        let result = try await Task.detached(priority: .userInitiated) {
            try GenerationRestoreService.restore(backup, current: services.database, access: access, paths: paths,
                backupPassword: backupPassword, safetyBackupURL: safetyDirectory.appendingPathComponent(BackupRetention.fileName(at: now, safety: true)),
                applicationPassword: applicationPassword, recovery: recovery, now: now)
        }.value
        guard token == epoch else { throw SecurityServiceError.operationCancelled }
        self.services = nil
        unlockedKey = nil
        generation = nil
        keychain.invalidate()
        discardRestorePreview()
        try await open(key: result.key, token: token)
        try await bindLocalAuthorization()
    }

    public func exportCSV(to url: URL) async throws {
        guard let services else { throw LedgerCoordinatorError.databaseLocked }
        try validateExternalDestination(url)
        let access = self.access
        try await Task.detached(priority: .userInitiated) {
            try CSVExportService.export(database: services.database, access: access, to: url)
        }.value
    }

    private func beginAuthentication() -> Int {
        authenticationTask?.cancel()
        authenticationTask = nil
        epoch += 1; authorizationNotice = nil
        return epoch
    }

    private func open(key: SymmetricKey, token: Int) async throws {
        let paths = self.paths, access = self.access, clock = self.clock
        let task = Task.detached(priority: .userInitiated) {
            try LedgerFactory.openSecureLedger(paths: paths, key: key, access: access, clock: clock)
        }
        authenticationTask = task
        defer { if token == epoch { authenticationTask = nil } }
        let result = try await task.value
        if token == epoch { authenticationTask = nil }
        try await install(result, token: token)
    }

    private func install(_ result: LedgerFactory.SecureOpen, token: Int) async throws {
        guard token == epoch else { try? result.services.database.close(); throw SecurityServiceError.operationCancelled }
        access.unlock()
        services = result.services
        unlockedKey = result.key
        generation = result.generation
        do {
            let database = result.services.database
            var loadedSettings = try await Task.detached { try SecuritySettingsStore.load(database) }.value
            if loadedSettings.needsPresetCategories {
                let coordinator = result.services.coordinator
                let existing = Set(try await coordinator.categories(includeDeleted: true).map(\.id))
                for preset in LedgerPresetCategories.all where !existing.contains(preset.id) {
                    let command = LedgerCommand.createCategory(CreateCategoryCommand(id: preset.id, name: preset.name,
                        icon: preset.icon, occurredAt: clock.now, recordedAt: clock.now))
                    let prepared = try await coordinator.prepare(command: command, idempotencyKey: "onboarding-" + preset.id)
                    _ = try await coordinator.commit(prepared)
                }
                if let first = loadedSettings.pendingFirstBudget,
                   !((try await coordinator.budgets()).contains { $0.id == "budget-onboarding" }) {
                    let command = LedgerCommand.createBudget(CreateBudgetCommand(id: "budget-onboarding", name: first.name,
                        amount: first.amount, startDate: first.start, endDate: first.end, occurredAt: clock.now, recordedAt: clock.now))
                    let prepared = try await coordinator.prepare(command: command, idempotencyKey: "onboarding-first-budget")
                    _ = try await coordinator.commit(prepared)
                }
                loadedSettings.pendingFirstBudget = nil
                loadedSettings.needsPresetCategories = false
                let initialized = loadedSettings, access = self.access, now = clock.now
                try await Task.detached {
                    try SecuritySettingsStore.save(initialized, database: database, access: access, now: now)
                }.value
            }
            _ = try await LedgerMaintenance(reader: result.services.coordinator, writer: result.services.coordinator, clock: clock).run()
            guard token == epoch else { throw SecurityServiceError.operationCancelled }
            services = result.services
            unlockedKey = result.key
            generation = result.generation
            settings = loadedSettings
        } catch {
            if token == epoch { lock() }
            try? result.services.database.close()
            throw error
        }
    }

    private func bindLocalAuthorization() async throws {
        guard let generation, let key = unlockedKey else { return }
        let token = epoch
        do {
            if biometricAvailable, try keychain.data(account: "biometric-enrolled-" + generation.id) == nil {
                try await keychain.authenticateBiometrics()
                guard token == epoch, access.isUnlocked else { throw SecurityServiceError.operationCancelled }
                try keychain.bindBiometric(key, generation: generation.id)
            }
            if !settings.requireAuthenticationAtLaunch {
                try keychain.set(key.withUnsafeBytes { Data($0) }, account: "automatic-" + generation.id)
            }
        } catch {
            guard token == epoch, access.isUnlocked else { throw SecurityServiceError.operationCancelled }
            authorizationNotice = error.localizedDescription
        }
    }

    private func backupPassword(provided: String?) throws -> String {
        if let provided, !provided.isEmpty { return provided }
        guard let data = try keychain.data(account: "backup-password"),
              let value = String(data: data, encoding: .utf8) else { throw SecurityServiceError.backupCredentialsRequired }
        return value
    }

    private func resolveDirectory(_ data: Data) throws -> URL {
        var stale = false
        let url = try URL(resolvingBookmarkData: data, options: [.withSecurityScope, .withoutUI], relativeTo: nil, bookmarkDataIsStale: &stale)
        guard !stale else { throw SecurityServiceError.directoryUnavailable }
        return url
    }

    private func validateExternalDestination(_ url: URL) throws {
        let managed = paths.root.resolvingSymlinksInPath().standardizedFileURL.path
        let target = url.resolvingSymlinksInPath().standardizedFileURL.path
        guard target != managed, !target.hasPrefix(managed + "/") else { throw SecurityServiceError.directoryUnavailable }
    }
}
