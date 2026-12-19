import AbacusCore
import CryptoKit
import Foundation
import GRDB
import Testing

#if canImport(Abacus)
@testable import Abacus
#else
import AbacusInfrastructure
#endif

private enum P6 {
    static func root() throws -> URL {
        let result = P3.artifactsRoot().appendingPathComponent("p6-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: result, withIntermediateDirectories: true)
        return result
    }
    static let now = P3.instant(2026, 10, 9)
    static let day = P3.date(2026, 10, 9)

    static func runtime(root: URL) throws -> LedgerFactory.SecureOpen {
        try LedgerFactory.createSecureLedger(paths: LedgerPaths(root: root), password: "local-test-password",
            recovery: RecoveryKey(), access: LedgerAccessGate(), clock: FixedLedgerClock(fixedNow: now))
    }

    static func commit(_ coordinator: LedgerCoordinator, _ command: LedgerCommand) async throws {
        _ = try await coordinator.commit(coordinator.prepare(command: command), confirmation: .confirmed)
    }
}

@Suite("P6 encrypted backups and generation restore")
struct P6BackupRestoreTests {
    @Test func inconsistentCurrentSchemaIsRejectedWithoutMigratingOriginal() throws {
        let root = try P6.root(), paths = LedgerPaths(root: root)
        let runtime = try P6.runtime(root: root)
        try runtime.services.database.execute("DELETE FROM grdb_migrations WHERE identifier = ?", arguments: [LedgerSchema.Migration.budgetSettlements])
        try runtime.services.database.close()
        let before = try Data(contentsOf: URL(fileURLWithPath: runtime.services.database.path))
        #expect(throws: (any Error).self) {
            try LedgerFactory.openSecureLedger(paths: paths, key: runtime.key, access: LedgerAccessGate(), clock: FixedLedgerClock(fixedNow: P6.now))
        }
        #expect(try Data(contentsOf: URL(fileURLWithPath: runtime.services.database.path)) == before)
    }
    @Test func tamperedBackupNeverProducesAnAuthenticatedSummary() throws {
        let root = try P6.root(), runtime = try P6.runtime(root: root)
        defer { try? runtime.services.database.close() }
        let file = root.appendingPathComponent("backup.abacusbackup"), temporary = root.appendingPathComponent("tmp")
        try EncryptedBackupService.create(source: runtime.services.database, access: LedgerAccessGate(locked: false),
            password: "backup-test-password", destination: file, temporaryRoot: temporary)
        var bytes = try Data(contentsOf: file)
        bytes[bytes.count - 1] ^= 1
        try bytes.write(to: file)
        #expect(throws: (any Error).self) { try EncryptedBackupService.prepare(file: file, password: "backup-test-password", temporaryRoot: temporary) }
        #expect(try FileManager.default.contentsOfDirectory(atPath: temporary.path).isEmpty)
    }

    @Test func retentionKeepsSafetyBackupsAndUnrelatedFiles() throws {
        let root = try P6.root()
        let safety = root.appendingPathComponent(BackupRetention.fileName(at: P6.now, safety: true))
        let unrelated = root.appendingPathComponent("family-backup.abacusbackup")
        try Data([1]).write(to: safety); try Data([1]).write(to: unrelated)
        for day in 0..<40 {
            let date = P6.now.addingTimeInterval(-Double(day) * 86400)
            try Data([1]).write(to: root.appendingPathComponent(BackupRetention.fileName(at: date)))
        }
        try BackupRetention.prune(directory: root)
        let names = try FileManager.default.contentsOfDirectory(atPath: root.path)
        #expect(names.contains(safety.lastPathComponent))
        #expect(names.contains(unrelated.lastPathComponent))
        #expect((7...11).contains(names.filter { $0.hasPrefix("abacus-auto-") }.count))
    }

    @Test func scenarioHIncludesWALRefundsTransfersAndSettings() async throws {
        let root = try P6.root(), paths = LedgerPaths(root: root)
        let access = LedgerAccessGate(locked: false)
        let runtime = try LedgerFactory.createSecureLedger(paths: paths, password: "local-test-password",
            recovery: RecoveryKey(), access: access, clock: FixedLedgerClock(fixedNow: P6.now))
        defer { try? runtime.services.database.close() }
        let coordinator = runtime.services.coordinator
        try runtime.services.database.setJournalMode("WAL")
        try await P6.commit(coordinator, P2.createBudget(id: "budget-h", name: "H", cents: 10000,
            start: P6.day, end: P3.date(2026, 10, 31), on: P6.day))
        try await P6.commit(coordinator, P2.income(id: "income-h", cents: 50000, on: P6.day,
            allocations: [(LedgerPoolIDs.unallocated, 50000)], note: "P6-secret-canary"))
        try await P6.commit(coordinator, P2.expense(id: "expense-h", cents: 1000, on: P6.day, budgetIDs: ["budget-h"]))
        try await P6.commit(coordinator, P2.refund(id: "refund-h", cents: 200, on: P6.day, originalExpenseID: "expense-h"))
        try await P6.commit(coordinator, P2.transfer(id: "transfer-h", cents: 15000, on: P6.day,
            from: LedgerPoolIDs.unallocated, to: LedgerPoolIDs.savings))
        var settings = SecuritySettings(); settings.autoLock = .fifteenMinutes
        try SecuritySettingsStore.save(settings, database: runtime.services.database, access: access, now: P6.now)
        let expected = try await coordinator.ledgerSnapshot()
        let file = root.appendingPathComponent("manual.abacusbackup")
        let summary = try EncryptedBackupService.create(source: runtime.services.database, access: access,
            password: "backup-test-password", destination: file, temporaryRoot: root.appendingPathComponent("tmp"), now: P6.now)
        #expect(summary.transactionCount == expected.transactions.filter(\.isLive).count)
        let bytes = try Data(contentsOf: file)
        #expect(bytes.range(of: Data("P6-secret-canary".utf8)) == nil)
        #expect(throws: (any Error).self) {
            try EncryptedBackupService.prepare(file: file, password: "wrong-password", temporaryRoot: root.appendingPathComponent("tmp"))
        }
        let prepared = try EncryptedBackupService.prepare(file: file, password: "backup-test-password", temporaryRoot: root.appendingPathComponent("tmp"))
        defer { prepared.discard() }
        let recovery = try RecoveryKey()
        let result = try GenerationRestoreService.restore(prepared, current: runtime.services.database, access: access,
            paths: paths, backupPassword: "backup-test-password", safetyBackupURL: root.appendingPathComponent("safety.abacusbackup"),
            applicationPassword: "restored-local-password", recovery: recovery, now: P6.now)
        #expect(!access.isUnlocked)
        #expect(LedgerFactory.hexPassphrase(for: runtime.key) != LedgerFactory.hexPassphrase(for: result.key))
        let restoredAccess = LedgerAccessGate(locked: false)
        let restored = try LedgerFactory.openSecureLedger(paths: paths, key: result.key, access: restoredAccess, clock: FixedLedgerClock(fixedNow: P6.now))
        defer { try? restored.services.database.close() }
        #expect(try await restored.services.coordinator.ledgerSnapshot() == expected)
        #expect(try SecuritySettingsStore.load(restored.services.database).autoLock == .fifteenMinutes)
        let envelope = try GenerationStore(paths: paths).envelope(for: result.generation)
        #expect(try LedgerFactory.hexPassphrase(for: envelope.unwrap(recovery: recovery)) == LedgerFactory.hexPassphrase(for: result.key))
        #expect(FileManager.default.fileExists(atPath: GenerationStore(paths: paths).directory(runtime.generation.id).path))
        #expect(throws: (any Error).self) {
            try SQLCipherDatabase.open(path: restored.services.database.path, passphrase: LedgerFactory.hexPassphrase(for: runtime.key))
        }
    }

    @Test(arguments: [GenerationFaultPoint.snapshotExported, .generationValidated, .beforePointerSwitch, .afterPointerSwitch, .afterReopen])
    func interruptedRestoreLeavesCompleteOldOrNewGeneration(point: GenerationFaultPoint) throws {
        let root = try P6.root(), paths = LedgerPaths(root: root)
        let access = LedgerAccessGate(locked: false)
        let runtime = try LedgerFactory.createSecureLedger(paths: paths, password: "old-local-password",
            recovery: RecoveryKey(), access: access, clock: FixedLedgerClock(fixedNow: P6.now))
        defer { try? runtime.services.database.close() }
        let file = root.appendingPathComponent("backup.abacusbackup")
        try EncryptedBackupService.create(source: runtime.services.database, access: access, password: "backup-test-password",
            destination: file, temporaryRoot: root.appendingPathComponent("tmp"), now: P6.now)
        let prepared = try EncryptedBackupService.prepare(file: file, password: "backup-test-password", temporaryRoot: root.appendingPathComponent("tmp"))
        defer { prepared.discard() }
        #expect(throws: (any Error).self) {
            try GenerationRestoreService.restore(prepared, current: runtime.services.database, access: access, paths: paths,
                backupPassword: "backup-test-password", safetyBackupURL: root.appendingPathComponent("safety.abacusbackup"),
                applicationPassword: "new-local-password", recovery: RecoveryKey(), fault: { observed in
                    if observed == point { throw SecurityServiceError.operationCancelled }
                })
        }
        let generations = GenerationStore(paths: paths)
        let generation = try #require(try generations.current())
        let envelope = try generations.envelope(for: generation)
        let key = try envelope.unwrap(password: generation.id == runtime.generation.id ? "old-local-password" : "new-local-password")
        let reopened = try SQLCipherDatabase.open(path: generations.directory(generation.id).appendingPathComponent("ledger.db").path,
                                                  passphrase: LedgerFactory.hexPassphrase(for: key))
        defer { try? reopened.close() }
        _ = try LedgerValidation.validate(reopened)
        #expect(FileManager.default.fileExists(atPath: root.appendingPathComponent("safety.abacusbackup").path))
    }

    @Test func exportInterruptionPreservesExistingFileAndLockedCSVIsRefused() throws {
        let root = try P6.root()
        let runtime = try P6.runtime(root: root)
        defer { try? runtime.services.database.close() }
        let access = LedgerAccessGate(locked: false)
        let file = root.appendingPathComponent("backup.abacusbackup")
        let original = Data("existing encrypted backup placeholder".utf8)
        try original.write(to: file)
        #expect(throws: (any Error).self) {
            try EncryptedBackupService.create(source: runtime.services.database, access: access, password: "backup-test-password",
                destination: file, temporaryRoot: root.appendingPathComponent("tmp"), fault: { _ in throw SecurityServiceError.operationCancelled })
        }
        #expect(try Data(contentsOf: file) == original)
        access.lock()
        let csv = root.appendingPathComponent("forbidden.csv")
        #expect(throws: LedgerCoordinatorError.databaseLocked) { try CSVExportService.export(database: runtime.services.database, access: access, to: csv) }
        #expect(!FileManager.default.fileExists(atPath: csv.path))
    }

    @Test func newerSchemaIsRejectedWithoutChangingPointer() throws {
        let root = try P6.root(), paths = LedgerPaths(root: root)
        let runtime = try P6.runtime(root: root)
        try runtime.services.database.setUserVersion(LedgerSchema.currentVersion + 1)
        try runtime.services.database.close()
        let originalPointer = try Data(contentsOf: GenerationStore(paths: paths).pointerURL)
        #expect(throws: (any Error).self) {
            try LedgerFactory.openSecureLedger(paths: paths, key: runtime.key, access: LedgerAccessGate(), clock: FixedLedgerClock(fixedNow: P6.now))
        }
        #expect(try Data(contentsOf: GenerationStore(paths: paths).pointerURL) == originalPointer)
    }

    @Test func failedCloneMigrationLeavesOriginalBytesAndPointerUnchanged() throws {
        let root = try P6.root(), paths = LedgerPaths(root: root)
        let runtime = try P6.runtime(root: root)
        try runtime.services.database.execute("DELETE FROM grdb_migrations WHERE identifier = ?", arguments: [LedgerSchema.Migration.budgetSettlements])
        try runtime.services.database.setUserVersion(3)
        try runtime.services.database.execute("UPDATE ledger_meta SET schema_version = 3")
        try runtime.services.database.close()
        let before = try Data(contentsOf: URL(fileURLWithPath: runtime.services.database.path))
        let pointer = try Data(contentsOf: GenerationStore(paths: paths).pointerURL)
        #expect(throws: (any Error).self) {
            try LedgerFactory.openSecureLedger(paths: paths, key: runtime.key, access: LedgerAccessGate(), clock: FixedLedgerClock(fixedNow: P6.now), fault: { point in
                if point == .generationValidated { throw SecurityServiceError.operationCancelled }
            })
        }
        #expect(try Data(contentsOf: URL(fileURLWithPath: runtime.services.database.path)) == before)
        #expect(try Data(contentsOf: GenerationStore(paths: paths).pointerURL) == pointer)
    }
}
