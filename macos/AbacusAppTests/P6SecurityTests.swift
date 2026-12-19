import AbacusCore
import AppKit
import CryptoKit
import Foundation
import LocalAuthentication
import Testing

#if canImport(Abacus)
@testable import Abacus
#else
@testable import AbacusInfrastructure
import AbacusUI
#endif

@Suite("P6 security")
struct P6SecurityTests {
    @Test @MainActor func automaticUnlockSuccessUnavailableAndFailureLimit() async {
        let flow = UnlockFlow()
        var requests = 0
        await flow.startAutomatically(available: true) { requests += 1; return .unlocked }
        await flow.startAutomatically(available: true) { requests += 1; return .unlocked }
        #expect(requests == 1 && !flow.showsPassword && !flow.isAuthenticating)
        flow.reset(automatic: true)
        await flow.startAutomatically(available: true) { requests += 1; return .authenticationFailed }
        #expect(requests == 4 && flow.failedRequests == 3 && flow.showsPassword)
        await flow.startAutomatically(available: true) { requests += 1; return .unlocked }
        #expect(requests == 4)
        flow.reset(automatic: true)
        await flow.startAutomatically(available: false) { requests += 1; return .unlocked }
        #expect(requests == 4 && flow.showsPassword)
        flow.reset(automatic: true)
        await flow.startAutomatically(available: true) { requests += 1; return .usePassword }
        #expect(requests == 5 && flow.showsPassword && flow.failedRequests == 0)
        flow.reset(automatic: false)
        await flow.startAutomatically(available: true) { requests += 1; return .unlocked }
        #expect(requests == 5 && flow.showsPassword)
    }

    @Test @MainActor func automaticUnlockCoalescesWindowsAndDiscardsLateResultAfterLock() async {
        let flow = UnlockFlow()
        var continuation: CheckedContinuation<BiometricUnlockResult, Never>?
        var requests = 0
        let task = Task {
            await flow.startAutomatically(available: true) {
                requests += 1
                return await withCheckedContinuation { continuation = $0 }
            }
        }
        while continuation == nil { await Task.yield() }
        await flow.startAutomatically(available: true) { requests += 1; return .unlocked }
        await flow.requestBiometrics(available: true) { requests += 1; return .unlocked }
        #expect(requests == 1 && flow.isAuthenticating)
        flow.reset(automatic: false)
        continuation?.resume(returning: .authenticationFailed)
        await task.value
        #expect(requests == 1 && flow.showsPassword && !flow.isAuthenticating && flow.failedRequests == 0)
    }

    @Test @MainActor func lifecycleRelockWaitsForPresentationAndSharesMainAndQuickEntryRequest() async {
        let flow = UnlockFlow()
        var requests = 0
        await flow.startAutomatically(available: true) { requests += 1; return .unlocked }
        // The locked main view mounts in the background before the user returns.
        flow.reset(automatic: true)
        await flow.startAutomatically(available: true, isPresented: false) { requests += 1; return .unlocked }
        #expect(requests == 1)
        // Either the main window or the menu-bar panel can consume the request.
        await flow.startAutomatically(available: true) { requests += 1; return .authenticationFailed }
        #expect(requests == 4 && flow.failedRequests == 3 && flow.showsPassword)
        await flow.startAutomatically(available: true) { requests += 1; return .unlocked }
        #expect(requests == 4)
        // A new automatic lock gets a fresh attempt, even after password fallback.
        flow.reset(automatic: true)
        await flow.startAutomatically(available: true) { requests += 1; return .unlocked }
        #expect(requests == 5 && flow.failedRequests == 0 && !flow.showsPassword)
    }

    @Test @MainActor func choosingPasswordStopsRetryAndIgnoresLateBiometricResult() async {
        let flow = UnlockFlow()
        var continuation: CheckedContinuation<BiometricUnlockResult, Never>?
        var requests = 0
        let task = Task {
            await flow.startAutomatically(available: true) {
                requests += 1
                return await withCheckedContinuation { continuation = $0 }
            }
        }
        while continuation == nil { await Task.yield() }
        flow.usePassword()
        #expect(flow.showsPassword && !flow.isAuthenticating)
        continuation?.resume(returning: .authenticationFailed)
        await task.value
        await flow.startAutomatically(available: true) { requests += 1; return .unlocked }
        #expect(requests == 1 && flow.failedRequests == 0 && flow.showsPassword)
        await flow.requestBiometrics(available: true) { requests += 1; return .unlocked }
        #expect(requests == 2 && !flow.showsPassword)
    }

    @Test @MainActor func choosingPasswordBeforePresentationPreventsAutomaticPrompt() async {
        let flow = UnlockFlow()
        flow.usePassword()
        var requests = 0
        await flow.startAutomatically(available: true) { requests += 1; return .unlocked }
        #expect(requests == 0 && flow.showsPassword)
    }

    @Test @MainActor func manualLockWaitsForReentryAndPasswordFallbackSurvivesWindowChanges() async {
        let flow = UnlockFlow()
        var requests = 0
        flow.reset(automatic: false)
        await flow.startAutomatically(available: true) { requests += 1; return .unlocked }
        #expect(requests == 0 && flow.showsPassword)
        flow.prepareForUserPresentation()
        await flow.startAutomatically(available: true) { requests += 1; return .authenticationFailed }
        #expect(requests == 3 && flow.showsPassword)
        flow.prepareForUserPresentation()
        await flow.startAutomatically(available: true) { requests += 1; return .unlocked }
        #expect(requests == 3 && flow.showsPassword)
        flow.reset(automatic: false)
        flow.usePassword()
        flow.prepareForUserPresentation()
        await flow.startAutomatically(available: true) { requests += 1; return .unlocked }
        #expect(requests == 3 && flow.showsPassword)
    }
    @Test @MainActor func localBiometricKeyRequiresAuthenticationAndMatchingEnrollment() async throws {
        let auth = P6TestBiometricAuthentication()
        let credentials = LocalKeychain(namespace: "local-signing-test-" + UUID().uuidString,
            protection: .applicationGate, authentication: auth)
        defer { credentials.removeGeneration("one"); credentials.removeGeneration("two") }
        let key = SymmetricKey(size: .bits256)
        #expect(throws: SecurityServiceError.self) {
            try credentials.bindBiometric(key, generation: "one")
        }
        try await credentials.authenticateBiometrics()
        try credentials.bindBiometric(key, generation: "one")
        credentials.invalidate()
        #expect(try await LedgerFactory.hexPassphrase(for: credentials.biometricKey(generation: "one"))
            == LedgerFactory.hexPassphrase(for: key))
        await #expect(throws: SecurityServiceError.self) {
            try await credentials.biometricKey(generation: "two")
        }
        auth.state = Data([9, 9, 9])
        await #expect(throws: SecurityServiceError.self) {
            try await credentials.biometricKey(generation: "one")
        }
    }

    @Test @MainActor func localBiometricCancellationAndLateCompletionCannotReturnKey() async throws {
        let auth = P6TestBiometricAuthentication()
        let credentials = LocalKeychain(namespace: "local-signing-test-" + UUID().uuidString,
            protection: .applicationGate, authentication: auth)
        defer { credentials.removeGeneration("one") }
        try await credentials.authenticateBiometrics()
        try credentials.bindBiometric(SymmetricKey(size: .bits256), generation: "one")
        auth.cancel = true
        await #expect(throws: SecurityServiceError.self) {
            try await credentials.biometricKey(generation: "one")
        }
        auth.cancel = false
        auth.suspend = true
        let pending = Task { try await credentials.biometricKey(generation: "one") }
        while auth.continuation == nil { await Task.yield() }
        credentials.invalidate()
        auth.continuation?.resume(); auth.continuation = nil
        await #expect(throws: SecurityServiceError.self) { try await pending.value }
    }

    @Test @MainActor func localBiometricMissingOrCorruptItemRefusesAccess() async throws {
        let auth = P6TestBiometricAuthentication()
        let credentials = LocalKeychain(namespace: "local-signing-test-" + UUID().uuidString,
            protection: .applicationGate, authentication: auth)
        defer { credentials.removeGeneration("one") }
        try await credentials.authenticateBiometrics()
        try credentials.bindBiometric(SymmetricKey(size: .bits256), generation: "one")
        try credentials.set(Data(repeating: 0, count: 32), account: "biometric-one")
        await #expect(throws: SecurityServiceError.self) {
            try await credentials.biometricKey(generation: "one")
        }
        try credentials.removeBiometricKey(generation: "one")
        #expect(try credentials.data(account: "biometric-enrolled-one") != nil)
        await #expect(throws: SecurityServiceError.self) {
            try await credentials.biometricKey(generation: "one")
        }
    }

    @Test @MainActor func localBiometricEnrollmentDoesNotReuseProtectedEnrollmentMarker() async throws {
        let namespace = "local-signing-test-" + UUID().uuidString
        let protected = LocalKeychain(namespace: namespace, protection: .systemProtected)
        let local = LocalKeychain(namespace: namespace, protection: .applicationGate,
            authentication: P6TestBiometricAuthentication())
        defer { try? protected.set(nil, account: "biometric-enrolled-one"); local.removeGeneration("one") }
        try protected.set(Data([1]), account: "biometric-enrolled-one")
        #expect(try local.data(account: "biometric-enrolled-one") == nil)
        try await local.authenticateBiometrics()
        try local.bindBiometric(SymmetricKey(size: .bits256), generation: "one")
        #expect(try local.data(account: "biometric-enrolled-one") != nil)
    }
    @Test @MainActor func applicationForegroundAndSystemLockOverrideNever() async throws {
        _ = NSApplication.shared
        var locks = 0
        let monitor = AppLifecycleMonitor { locks += 1 }
        monitor.start()
        defer { monitor.stop() }
        monitor.setForeground(true)
        monitor.update(unlocked: true, interval: .immediately)
        #expect(locks == 0)
        monitor.setForeground(false)
        #expect(locks == 1)
        monitor.update(unlocked: true, interval: .never)
        monitor.setForeground(true); monitor.setForeground(false)
        #expect(locks == 1)
        NSWorkspace.shared.notificationCenter.post(name: NSWorkspace.sessionDidResignActiveNotification, object: nil)
        try await Task.sleep(for: .milliseconds(50))
        #expect(locks == 2)
    }

    @Test func closedDatabaseRejectsLateAsynchronousReadsWithoutCrashing() async throws {
        let root = P3.artifactsRoot().appendingPathComponent("p6-" + UUID().uuidString)
        let runtime = try LedgerFactory.createSecureLedger(paths: LedgerPaths(root: root), password: "test-local-password",
            recovery: RecoveryKey(), access: LedgerAccessGate(), clock: SystemLedgerClock())
        try runtime.services.database.close()
        await #expect(throws: LedgerCoordinatorError.databaseLocked) { try await runtime.services.store.readSnapshot() }
        #expect(throws: LedgerCoordinatorError.databaseLocked) { try runtime.services.database.userVersion() }
    }

    @Test @MainActor func machineAuthorizationDoesNotBypassManualLock() async throws {
        let root = P3.artifactsRoot().appendingPathComponent("p6-" + UUID().uuidString)
        let credentials = P6MemoryCredentials()
        let paths = LedgerPaths(root: root)
        let composition = AppComposition(paths: paths, credentials: credentials)
        try await composition.createLedger(password: "test-local-password", recovery: RecoveryKey())
        var settings = composition.settings
        settings.requireAuthenticationAtLaunch = false
        try await composition.saveSettings(settings)
        let reader = try #require(composition.services?.coordinator)
        let database = try #require(composition.services?.database)
        composition.lock()
        await #expect(throws: LedgerCoordinatorError.databaseLocked) { try await reader.ledgerSnapshot() }
        #expect(throws: (any Error).self) { try database.userVersion() }
        #expect(composition.services == nil)
        let relaunched = AppComposition(paths: paths, credentials: credentials)
        #expect(try await relaunched.unlockAtLaunchIfAuthorized())
        settings = relaunched.settings
        settings.requireAuthenticationAtLaunch = true
        try await relaunched.saveSettings(settings)
        relaunched.lock()
        let protectedLaunch = AppComposition(paths: paths, credentials: credentials)
        #expect(try await !protectedLaunch.unlockAtLaunchIfAuthorized())
        #expect(!protectedLaunch.access.isUnlocked)
    }

    @Test @MainActor func changedBiometricSetRefusesAccessAndRecoveryStillWorks() async throws {
        let root = P3.artifactsRoot().appendingPathComponent("p6-" + UUID().uuidString)
        let credentials = P6MemoryCredentials()
        let composition = AppComposition(paths: LedgerPaths(root: root), clock: FixedLedgerClock(fixedNow: P3.instant(2026, 10, 9)),
                                         credentials: credentials)
        let recovery = try RecoveryKey()
        try await composition.createLedger(password: "test-local-password", recovery: recovery)
        composition.lock()
        credentials.biometricKeys.removeAll()
        await #expect(throws: (any Error).self) { try await composition.unlockWithBiometrics() }
        #expect(!composition.access.isUnlocked)
        #expect(composition.services == nil)
        try await composition.unlock(recovery: recovery.formatted)
        #expect(composition.access.isUnlocked)
        let newRecovery = try RecoveryKey()
        try await composition.resetCredentials(password: "reset-local-password", recovery: newRecovery)
        composition.lock()
        await #expect(throws: (any Error).self) { try await composition.unlock(passphrase: "test-local-password") }
        try await composition.unlock(passphrase: "reset-local-password")
        composition.lock()
    }

    @Test func independentPasswordAndRecoveryPaths() throws {
        let recovery = try RecoveryKey()
        let parsed = try RecoveryKey(formatted: recovery.formatted.lowercased())
        #expect(parsed == recovery)
        let key = SymmetricKey(size: .bits256)
        let envelope = try SecurityEnvelope.create(dek: key, password: "test-application-password", recovery: recovery,
                                                   generationID: UUID().uuidString)
        #expect(try LedgerFactory.hexPassphrase(for: envelope.unwrap(password: "test-application-password")) == LedgerFactory.hexPassphrase(for: key))
        #expect(try LedgerFactory.hexPassphrase(for: envelope.unwrap(recovery: parsed)) == LedgerFactory.hexPassphrase(for: key))
        #expect(throws: (any Error).self) { try envelope.unwrap(password: "incorrect-password") }
        #expect(throws: (any Error).self) { try envelope.unwrap(recovery: RecoveryKey()) }
        let data = try JSONEncoder().encode(envelope)
        #expect(!String(decoding: data, as: UTF8.self).contains(recovery.formatted))
        #expect(!String(decoding: data, as: UTF8.self).contains("test-application-password"))
    }

    @Test func recoveryChecksumAndEnvelopeTamperingAreRejected() throws {
        let recovery = try RecoveryKey()
        let malformed = "A" + recovery.formatted.dropFirst()
        if malformed != recovery.formatted {
            #expect(throws: (any Error).self) { try RecoveryKey(formatted: malformed) }
        }
        #expect(throws: (any Error).self) { try RecoveryKey(formatted: "short") }
        let envelope = try SecurityEnvelope.create(dek: SymmetricKey(size: .bits256), password: "test-password",
                                                   recovery: recovery, generationID: UUID().uuidString)
        var json = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(envelope)) as? [String: Any])
        json["recoveryWrappedDEK"] = Data(repeating: 1, count: 60).base64EncodedString()
        let changed = try JSONDecoder().decode(SecurityEnvelope.self, from: JSONSerialization.data(withJSONObject: json))
        #expect(throws: (any Error).self) { try changed.unwrap(recovery: recovery) }
        #expect(try changed.unwrap(password: "test-password").bitCount == 256)
    }

    @Test @MainActor func lockClearsRegisteredStateSynchronously() {
        let session = LedgerSession()
        var draft = "sensitive note"
        session.registerLockCleanup { draft = "" }
        session.markUnlocked()
        let generation = session.generation
        session.lock()
        #expect(draft.isEmpty)
        #expect(session.isLocked)
        #expect(session.generation > generation)
    }

    @Test func maintenancePinsSessionAndRefusesNewWrites() throws {
        let access = LedgerAccessGate(locked: false)
        let permit = try access.beginMaintenance()
        #expect(throws: LedgerCoordinatorError.writeBarrierActive) { try access.authorizeWrite() }
        permit.release(lockLedger: true)
        #expect(throws: LedgerCoordinatorError.databaseLocked) { try access.authorizeRead() }
        permit.release()
        access.unlock()
        #expect(throws: (any Error).self) { try access.validateSession(permit.session) }
    }

    @Test func backupScheduleCatchesUpOnlyAfterDueTime() {
        var settings = SecuritySettings()
        let before = P3.instant(2026, 10, 9, 21, 59)
        let after = P3.instant(2026, 10, 9, 22, 1)
        #expect(!settings.backupIsDue(at: after))
        settings.automaticBackup = true
        #expect(!settings.backupIsDue(at: before))
        #expect(settings.backupIsDue(at: after))
        settings.lastBackupAt = after
        #expect(!settings.backupIsDue(at: after.addingTimeInterval(60)))
        #expect(settings.backupIsDue(at: P3.instant(2026, 10, 10, 22, 1)))
        settings.backupFrequency = .weekly
        #expect(!settings.backupIsDue(at: P3.instant(2026, 10, 10, 22, 1)))
        #expect(settings.backupIsDue(at: P3.instant(2026, 10, 12, 22, 1)))
        settings.backupFrequency = .daily
        settings.lastBackupAt = P3.instant(2026, 10, 7, 22, 1)
        #expect(settings.backupIsDue(at: P3.instant(2026, 10, 9, 12)))
        settings.lastBackupAt = nil
        settings.automaticBackupEnabledAt = P3.instant(2026, 10, 8, 20)
        #expect(settings.backupIsDue(at: P3.instant(2026, 10, 9, 12)))
        settings.automaticBackupEnabledAt = P3.instant(2026, 10, 9, 12)
        #expect(!settings.backupIsDue(at: P3.instant(2026, 10, 9, 12)))
        #expect(AutoLockInterval.never.seconds == nil)
        #expect(AutoLockInterval.fiveMinutes.seconds == 300)
    }

    @Test func csvFormatAndFormulaDefense() throws {
        let transaction = try Transaction(id: "csv-row", type: .expense, amount: Money(cents: 12345),
            occurredAt: P3.instant(2026, 10, 9, 12), recordedAt: P3.instant(2026, 10, 9, 12),
            category: CategorySnapshot(categoryID: nil, name: "=1+1"), note: " \t@SUM(1,2)\r\n\"quoted\"")
        let data = CSVExportService.encode(LedgerSnapshot(revision: LedgerRevision(0), transactions: [transaction]))
        #expect(data.prefix(3) == Data([0xEF, 0xBB, 0xBF]))
        let csv = String(decoding: data.dropFirst(3), as: UTF8.self)
        #expect(csv.contains("2026-10-09T12:00:00+08:00"))
        #expect(csv.contains("\"123.45\""))
        #expect(csv.contains("\"'=1+1\""))
        #expect(csv.contains("\"' \t@SUM(1,2)\r\n\"\"quoted\"\"\""))
        #expect(csv.hasSuffix("\r\n"))
    }
}

@MainActor private final class P6TestBiometricAuthentication: BiometricAuthenticating {
    var available = true
    var context: LAContext?
    var isAuthenticated = false
    var state: Data? = Data([1, 2, 3])
    var domainState: Data? { state }
    var cancel = false
    var suspend = false
    var continuation: CheckedContinuation<Void, Never>?
    func authenticate() async throws {
        context = LAContext()
        if suspend { await withCheckedContinuation { continuation = $0 } }
        if cancel { throw SecurityServiceError.operationCancelled }
        isAuthenticated = true
    }
    func invalidate() { context?.invalidate(); context = nil; isAuthenticated = false }
}

@MainActor
private final class P6MemoryCredentials: LocalCredentialStoring {
    var biometricAvailable = true
    var biometricKeys: [String: SymmetricKey] = [:]
    private var items: [String: Data] = [:]
    func authenticateBiometrics() async throws {}
    func bindBiometric(_ key: SymmetricKey, generation: String) throws {
        biometricKeys[generation] = key
        items["biometric-enrolled-" + generation] = Data([1])
    }
    func biometricKey(generation: String) async throws -> SymmetricKey {
        guard let key = biometricKeys[generation] else { throw SecurityServiceError.biometricUnavailable }
        return key
    }
    func invalidate() {}
    func set(_ data: Data?, account: String) throws { items[account] = data }
    func data(account: String) throws -> Data? { items[account] }
}
