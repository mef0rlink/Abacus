import AbacusCore
import AbacusInfrastructure
import AppKit
import CryptoKit
import Darwin
import Foundation
import Security
import UserNotifications

// A disposable process harness, never linked into the shipped application.
@main
struct P6AcceptanceProbe {
    static let password = "P6-probe-local-password"
    static let backupPassword = "P6-probe-backup-password"
    static let restoredPassword = "P6-probe-restored-password"
    static let now = Date(timeIntervalSince1970: 1791518400)

    static func main() async {
        do { try await run() }
        catch {
            FileHandle.standardError.write(Data("P6 probe failed: \(error.localizedDescription)\n".utf8))
            if case SecurityServiceError.keychain(let status) = error {
                FileHandle.standardError.write(Data("Keychain OSStatus=\(status)\n".utf8))
            }
            Darwin.exit(1)
        }
    }

    static func run() async throws {
        let arguments = CommandLine.arguments
        guard arguments.count >= 3 else { throw SecurityServiceError.validationFailed }
        let mode = arguments[1], root = URL(fileURLWithPath: arguments[2]).standardizedFileURL
        guard root.lastPathComponent.hasPrefix("abacus-p6-probe-"),
              root.path.hasPrefix("/tmp/") || root.path.hasPrefix("/private/tmp/") else {
            throw SecurityServiceError.directoryUnavailable
        }
        let paths = LedgerPaths(root: root), access = LedgerAccessGate(locked: false)
        let store = GenerationStore(paths: paths)
        let backup = root.appendingPathComponent("snapshot.abacusbackup")
        let temporary = root.appendingPathComponent("temporary")
        let clock = FixedLedgerClock(fixedNow: now)
        if mode == "local-notification-check" {
            let settings = await UNUserNotificationCenter.current().notificationSettings()
            print("local notification authorization: \(settings.authorizationStatus.rawValue)")
            guard settings.authorizationStatus == .authorized else { throw SecurityServiceError.validationFailed }
            let identifier = "abacus-local-signing-check-" + UUID().uuidString
            let content = UNMutableNotificationContent()
            content.title = "Abacus 本机签名验证"
            content.body = "长期自用版本的通知功能已送达测试提醒。"
            let center = UNUserNotificationCenter.current()
            defer { center.removePendingNotificationRequests(withIdentifiers: [identifier]); center.removeDeliveredNotifications(withIdentifiers: [identifier]) }
            try await center.add(UNNotificationRequest(identifier: identifier, content: content,
                trigger: UNTimeIntervalNotificationTrigger(timeInterval: 1, repeats: false)))
            try await Task.sleep(for: .seconds(3))
            guard await center.deliveredNotifications().contains(where: { $0.request.identifier == identifier }) else {
                throw SecurityServiceError.validationFailed
            }
            print("unprofiled local notification delivered and disposable reminder cleaned up")
            return
        }
        if mode == "biometric-flow" {
            try await biometricFlow(paths: paths)
            return
        }
        if mode == "create" {
            let runtime = try LedgerFactory.createSecureLedger(paths: paths, password: password,
                recovery: RecoveryKey(), access: access, clock: clock)
            try runtime.services.database.setJournalMode("WAL")
            try await expense("in-backup", coordinator: runtime.services.coordinator)
            let wal = URL(fileURLWithPath: runtime.services.database.path + "-wal")
            guard (try wal.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0) > 0 else {
                throw SecurityServiceError.validationFailed
            }
            _ = try EncryptedBackupService.create(source: runtime.services.database, access: access,
                password: backupPassword, destination: backup, temporaryRoot: temporary, now: now)
            try await expense("after-backup", coordinator: runtime.services.coordinator)
            try runtime.services.database.close()
            print("created: committed WAL, backup=1 transaction, current=2 transactions")
            return
        }
        guard let generation = try store.current() else { throw SecurityServiceError.invalidGeneration }
        let envelope = try store.envelope(for: generation)
        let isRestored = generation.previousID != nil
        let key = try envelope.unwrap(password: isRestored ? restoredPassword : password)
        let runtime = try LedgerFactory.openSecureLedger(paths: paths, key: key, access: access, clock: clock)
        defer { try? runtime.services.database.close() }
        switch mode {
        case "restore-crash":
            let point = try faultPoint(arguments)
            let prepared = try EncryptedBackupService.prepare(file: backup, password: backupPassword, temporaryRoot: temporary)
            defer { prepared.discard() }
            _ = try GenerationRestoreService.restore(prepared, current: runtime.services.database, access: access, paths: paths,
                backupPassword: backupPassword, safetyBackupURL: root.appendingPathComponent("safety.abacusbackup"),
                applicationPassword: restoredPassword, recovery: RecoveryKey(), now: now, fault: { observed in
                    if observed == point { Darwin.kill(Darwin.getpid(), SIGKILL) }
                })
            throw SecurityServiceError.validationFailed
        case "export-crash":
            _ = try EncryptedBackupService.create(source: runtime.services.database, access: access, password: backupPassword,
                destination: backup, temporaryRoot: temporary, now: now, fault: { _ in Darwin.kill(Darwin.getpid(), SIGKILL) })
            throw SecurityServiceError.validationFailed
        case "verify":
            let summary = try LedgerValidation.validate(runtime.services.database)
            guard summary.transactionCount == (isRestored ? 1 : 2) else { throw SecurityServiceError.validationFailed }
            let prepared = try EncryptedBackupService.prepare(file: backup, password: backupPassword, temporaryRoot: temporary)
            defer { prepared.discard() }
            guard prepared.summary.transactionCount == 1 else { throw SecurityServiceError.validationFailed }
            if let previous = generation.previousID {
                let old = try store.envelope(for: LedgerGeneration(id: previous)).unwrap(password: password)
                guard LedgerFactory.hexPassphrase(for: old) != LedgerFactory.hexPassphrase(for: key) else {
                    throw SecurityServiceError.validationFailed
                }
            }
            print("reopened: \(isRestored ? "new" : "old") complete generation, transactions=\(summary.transactionCount), backup authenticated")
        case "biometric":
            try await biometric(key: key, generation: generation.id, namespace: root.path)
        case "external-backup":
            guard arguments.count == 4 else { throw SecurityServiceError.directoryUnavailable }
            let destination = URL(fileURLWithPath: arguments[3])
            guard destination.path.hasPrefix("/Volumes/"), destination.lastPathComponent.hasPrefix("abacus-p6-acceptance-") else {
                throw SecurityServiceError.directoryUnavailable
            }
            _ = try EncryptedBackupService.create(source: runtime.services.database, access: access, password: backupPassword,
                destination: destination, temporaryRoot: temporary, now: now)
            let prepared = try EncryptedBackupService.prepare(file: destination, password: backupPassword, temporaryRoot: temporary)
            defer { prepared.discard() }
            guard prepared.summary.transactionCount == 2 else { throw SecurityServiceError.validationFailed }
            print("external backup saved, reopened and authenticated: 2 transactions")
        default: throw SecurityServiceError.validationFailed
        }
    }

    static func faultPoint(_ arguments: [String]) throws -> GenerationFaultPoint {
        guard arguments.count == 4, let point = GenerationFaultPoint(rawValue: arguments[3]) else {
            throw SecurityServiceError.validationFailed
        }
        return point
    }

    static func expense(_ id: String, coordinator: LedgerCoordinator) async throws {
        let command = LedgerCommand.recordExpense(ExpenseCommand(id: id, amount: Money(cents: 12345),
            occurredAt: now, recordedAt: now, note: "P6 disposable crash canary"))
        let plan = try await coordinator.prepare(command: command)
        _ = try await coordinator.commit(plan, confirmation: .confirmed)
    }

    @MainActor
    static func biometricFlow(paths: LedgerPaths) async throws {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        app.activate(ignoringOtherApps: true)
        guard !paths.hasLedger else { throw SecurityServiceError.validationFailed }
        let credentials = LocalKeychain(namespace: paths.root.path)
        print("biometric key protection: \(BiometricKeyProtection.packageDefault)")
        guard credentials.biometricAvailable else { throw SecurityServiceError.biometricUnavailable }
        let recovery = try RecoveryKey()
        let composition = AppComposition(paths: paths, credentials: credentials)
        defer { composition.lock() }
        print("application composition enrollment requested for disposable ledger")
        try await composition.createLedger(password: password, recovery: recovery)
        guard let generation = try GenerationStore(paths: paths).current() else {
            throw SecurityServiceError.invalidGeneration
        }
        defer { credentials.removeGeneration(generation.id) }
        guard composition.authorizationNotice == nil,
              try credentials.data(account: "biometric-enrolled-" + generation.id) != nil,
              let services = composition.services else { throw SecurityServiceError.validationFailed }
        try await expense("biometric-flow", coordinator: services.coordinator)
        composition.lock()
        print("application composition Touch ID unlock requested after lock")
        try await composition.unlockWithBiometrics()
        guard composition.access.isUnlocked, let reopened = composition.services,
              try LedgerValidation.validate(reopened.database).transactionCount == 1 else {
            throw SecurityServiceError.validationFailed
        }
        composition.lock()

        // Remove only the disposable biometric item; preserve its enrollment marker.
        try credentials.removeBiometricKey(generation: generation.id)
        print("biometric item invalidated; Touch ID must now refuse ledger access")
        do {
            try await composition.unlockWithBiometrics()
            throw SecurityServiceError.validationFailed
        } catch SecurityServiceError.biometricUnavailable {}
        guard !composition.access.isUnlocked, composition.services == nil else {
            throw SecurityServiceError.validationFailed
        }
        try await composition.unlock(passphrase: password)
        guard composition.access.isUnlocked, let passwordServices = composition.services,
              try LedgerValidation.validate(passwordServices.database).transactionCount == 1 else {
            throw SecurityServiceError.validationFailed
        }
        composition.lock()
        try await composition.unlock(recovery: recovery.formatted)
        guard composition.access.isUnlocked, let recoveryServices = composition.services,
              try LedgerValidation.validate(recoveryServices.database).transactionCount == 1 else {
            throw SecurityServiceError.validationFailed
        }
        print("real biometric Keychain invalidation refused access; password and recovery fallbacks independently passed")
    }

    @MainActor
    static func biometric(key: SymmetricKey, generation: String, namespace: String) async throws {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        app.activate(ignoringOtherApps: true)
        let credentials = LocalKeychain(namespace: namespace)
        defer { credentials.invalidate(); credentials.removeGeneration(generation) }
        guard credentials.biometricAvailable else { throw SecurityServiceError.biometricUnavailable }
        FileHandle.standardOutput.write(Data("Touch ID enrollment authorization requested\n".utf8))
        try await credentials.authenticateBiometrics()
        try credentials.bindBiometric(key, generation: generation)
        credentials.invalidate()
        FileHandle.standardOutput.write(Data("Touch ID unlock requested after invalidating the first LAContext\n".utf8))
        let unlocked = try await credentials.biometricKey(generation: generation)
        guard LedgerFactory.hexPassphrase(for: key) == LedgerFactory.hexPassphrase(for: unlocked) else {
            throw SecurityServiceError.validationFailed
        }
        credentials.invalidate()
        print("real Touch ID protected Keychain DEK roundtrip passed; temporary items removed on exit")
    }
}
