import AbacusCore
import AppKit
import Foundation
import GRDB
import Testing

#if canImport(Abacus)
@testable import Abacus
#else
@testable import AbacusInfrastructure
import AbacusUI
#endif

@Suite("P7 recurring system integration", .serialized)
struct P7RecurringIntegrationTests {
    let date = P3.date(2026, 10, 10)
    var now: Date { P3.instant(2026, 10, 10) }

    @Test func automaticCatchUpUsesOriginalDatesAndUpdatesBudgetExactlyOnce() async throws {
        let runtime = try await P3Runtime.make(name: "automatic-catchup", fixedNow: now)
        let service = RecurringService(database: runtime.services.database, access: runtime.access, writer: runtime.coordinator)
        _ = try await runtime.coordinator.commit(try await runtime.coordinator.prepare(command:
            P3.createBudget(id: "rent-budget", name: "房租预算", cents: 100000,
                start: P3.date(2026, 1, 1), end: P3.date(2026, 12, 31), on: date)))
        let rule = RecurringTemplate(id: "rent-auto", name: "房租", amount: Money(cents: 10000), cadence: .monthly,
            startDate: P3.date(2026, 8, 10), budgetIDs: ["rent-budget"], note: "fixed-rent", postingMode: .automatic)
        try await service.save(rule, now: now)
        async let first = service.processDue(now: now)
        async let concurrent = service.processDue(now: now)
        let results = try await (first, concurrent)
        #expect(results.0.failures.isEmpty && results.1.failures.isEmpty)
        let snapshot = try await runtime.coordinator.ledgerSnapshot()
        let expenses = snapshot.transactions.filter { $0.type == .expense }.sorted { $0.accountingDate < $1.accountingDate }
        #expect(expenses.map(\.accountingDate.iso8601) == ["2026-08-10", "2026-09-10", "2026-10-10"])
        #expect(expenses.allSatisfy { $0.amount == rule.amount && $0.note == rule.note && $0.recordedAt == now })
        #expect(try await runtime.coordinator.budgetBalances().first?.remaining == Money(cents: 70000))
        #expect(try await service.pending().isEmpty)
        #expect(try await service.processDue(now: now.addingTimeInterval(3600)).transactionIDs.isEmpty)
        #expect(try await runtime.coordinator.ledgerSnapshot() == snapshot)
        runtime.access.lock()
        await #expect(throws: LedgerCoordinatorError.databaseLocked) { try await service.processDue(now: now) }
    }

    @Test func automaticOverdraftAndInvalidCategoryStayPendingWhileOtherRulesProceed() async throws {
        let runtime = try await P3Runtime.make(name: "automatic-blocked", fixedNow: now)
        let service = RecurringService(database: runtime.services.database, access: runtime.access, writer: runtime.coordinator)
        _ = try await runtime.coordinator.commit(try await runtime.coordinator.prepare(command:
            P3.createBudget(id: "small", name: "预算", cents: 100,
                start: date, end: date, on: date)))
        let rules = [
            RecurringTemplate(id: "overdraft", name: "超支", amount: Money(cents: 200), cadence: .monthly,
                startDate: date, budgetIDs: ["small"], postingMode: .automatic),
            RecurringTemplate(id: "category", name: "失效分类", amount: Money(cents: 100), cadence: .monthly,
                startDate: date, categoryID: "missing", postingMode: .automatic),
            RecurringTemplate(id: "valid", name: "有效", amount: Money(cents: 10), cadence: .monthly,
                startDate: date, postingMode: .automatic)
        ]
        for rule in rules { try await service.save(rule, now: now) }
        let result = try await service.processDue(now: now)
        #expect(result.transactionIDs == ["recurring-valid-2026-10-10"])
        #expect(result.failures.count == 2)
        #expect(result.failures["recurring-overdraft-2026-10-10"]?.contains("超支") == true)
        #expect(try await runtime.coordinator.transactions().filter { $0.type == .expense }.count == 1)
        #expect(try await runtime.coordinator.budgetBalances().first?.remaining == Money(cents: 100))
        #expect(try await service.pending().count == 2)
        var corrected = rules[1]; corrected.categoryID = nil
        try await service.save(corrected, now: now)
        #expect(try await service.processDue(now: now).transactionIDs == ["recurring-category-2026-10-10"])
    }

    @Test func pauseSkipsPausedMonthsAndEditsAffectFutureEntries() async throws {
        let runtime = try await P3Runtime.make(name: "automatic-pause-edit", fixedNow: now)
        let service = RecurringService(database: runtime.services.database, access: runtime.access, writer: runtime.coordinator)
        var rule = RecurringTemplate(id: "monthly", name: "订阅", amount: Money(cents: 500), cadence: .monthly,
            startDate: date, postingMode: .automatic)
        try await service.save(rule, now: now)
        #expect(try await service.processDue(now: now).transactionIDs.count == 1)
        rule.enabled = false
        try await service.save(rule, now: now)
        #expect(try await service.rules().isEmpty)
        #expect(try await service.rulesIncludingPaused() == [rule])
        let november = P3.instant(2026, 11, 10)
        #expect(try await service.processDue(now: november).transactionIDs.isEmpty)
        rule.enabled = true; rule.amount = Money(cents: 600)
        let december = P3.instant(2026, 12, 10)
        try await service.save(rule, now: december)
        #expect(try await service.processDue(now: december).transactionIDs.count == 1)
        let expenses = try await runtime.coordinator.transactions().filter { $0.type == .expense }
        #expect(expenses.count == 2)
        #expect(expenses.first { $0.accountingDate == date }?.amount == Money(cents: 500))
        #expect(expenses.first { $0.accountingDate == P3.date(2026, 12, 10) }?.amount == Money(cents: 600))
        try await service.delete(ruleID: rule.id)
        #expect(try await service.rulesIncludingPaused().isEmpty)
        #expect(try await service.processDue(now: P3.instant(2027, 1, 10)).transactionIDs.isEmpty)
        // Older releases removed reminders with only is_enabled=0, while their
        // JSON still said enabled=true. The upgrade must keep them removed.
        try runtime.services.database.execute("UPDATE recurring_rules SET template_json = ?, is_enabled = 0 WHERE id = ?",
            arguments: [String(decoding: try JSONEncoder().encode(rule), as: UTF8.self), rule.id])
        #expect(try await service.rulesIncludingPaused().isEmpty)
    }

    @Test func automaticMonthEndAndCrashGapNeverRecreateDeletedEntry() async throws {
        let runtime = try await P3Runtime.make(name: "automatic-crash", fixedNow: now)
        let service = RecurringService(database: runtime.services.database, access: runtime.access, writer: runtime.coordinator)
        let rule = RecurringTemplate(id: "month-end", name: "月末", amount: Money(cents: 100), cadence: .monthly,
            startDate: P3.date(2026, 1, 31), postingMode: .automatic)
        try await service.save(rule, now: now)
        let january = P3.instant(2026, 1, 31)
        let occurrence = try #require(try await service.materialize(now: january).first)
        let draft = try #require(try await service.draft(ruleID: rule.id, on: occurrence.dueDate))
        _ = try await runtime.coordinator.commit(try await runtime.coordinator.prepare(
            command: draft.buildCommand(id: occurrence.id, recordedAt: january), idempotencyKey: occurrence.id))
        // Lose the metadata confirmation, then delete the transaction before reopening.
        _ = try await runtime.coordinator.commit(try await runtime.coordinator.prepare(command:
            .deleteExpense(DeleteExpenseCommand(id: "delete-january", expenseID: occurrence.id, recordedAt: now))))
        let reopened = RecurringService(database: runtime.services.database, access: runtime.access, writer: runtime.coordinator)
        let march = P3.instant(2026, 3, 31)
        #expect(try await reopened.processDue(now: march).transactionIDs.count == 2)
        let expenses = try await runtime.coordinator.transactions().filter { $0.type == .expense && $0.isLive }
        #expect(Set(expenses.map(\.accountingDate.iso8601)) == Set(["2026-02-28", "2026-03-31"]))
        #expect(try await reopened.processDue(now: march).transactionIDs.isEmpty)
    }

    @Test func automaticEntryStopsWhenLockedBetweenPrepareAndCommitAndRetriesStalePlans() async throws {
        let runtime = try await P3Runtime.make(name: "automatic-session", fixedNow: now)
        let lockingWriter = AutomaticEntryTestWriter(coordinator: runtime.coordinator, access: runtime.access, lockAfterPrepare: true)
        let service = RecurringService(database: runtime.services.database, access: runtime.access, writer: lockingWriter)
        let rule = RecurringTemplate(id: "session", name: "订阅", amount: Money(cents: 100), cadence: .monthly,
            startDate: date, postingMode: .automatic)
        try await service.save(rule, now: now)
        await #expect(throws: (any Error).self) { try await service.processDue(now: now) }
        runtime.access.unlock()
        #expect(try await runtime.coordinator.transactions().isEmpty)
        let staleWriter = AutomaticEntryTestWriter(coordinator: runtime.coordinator, access: runtime.access, lockAfterPrepare: false)
        let reopened = RecurringService(database: runtime.services.database, access: runtime.access, writer: staleWriter)
        #expect(try await reopened.processDue(now: now).transactionIDs == ["recurring-session-2026-10-10"])
        #expect(await staleWriter.commitAttempts == 2)
        #expect(try await runtime.coordinator.transactions().filter { $0.type == .expense }.count == 1)
    }

    @Test func templatesAndElapsedDatesNeverCreateFinancialEntries() async throws {
        let runtime = try await P3Runtime.make(name: "p7-template", fixedNow: now)
        let service = RecurringService(database: runtime.services.database, access: runtime.access)
        let before = try await runtime.coordinator.ledgerSnapshot()
        let rule = RecurringTemplate(id: "rent", name: "private-template-name", amount: Money(cents: 120000),
                                     cadence: .monthly, startDate: P3.date(2026, 8, 10), note: "private-template-note")
        try await service.save(rule)
        #expect(try await service.rules() == [rule])
        let pending = try await service.materialize(now: now)
        #expect(pending.map(\.dueDate.iso8601) == ["2026-08-10", "2026-09-10", "2026-10-10"])
        #expect(try await service.materialize(now: now) == pending)
        let draft = try #require(try await service.draft(ruleID: rule.id, on: date))
        #expect(draft.amountText == "1200.00" && draft.note == rule.note)
        let after = try await runtime.coordinator.ledgerSnapshot()
        #expect(after.transactions == before.transactions && after.postings == before.postings)
        #expect(after.lots == before.lots && after.movements == before.movements && after.revision == before.revision)
        let file = try Data(contentsOf: URL(fileURLWithPath: runtime.services.database.path))
        #expect(file.range(of: Data(rule.name.utf8)) == nil)
        #expect(file.range(of: Data(rule.note.utf8)) == nil)
        runtime.access.lock()
        await #expect(throws: LedgerCoordinatorError.databaseLocked) { try await service.rules() }
        await #expect(throws: LedgerCoordinatorError.databaseLocked) { try await service.draft(ruleID: rule.id, on: date) }
    }

    @Test @MainActor func commitCrashGapAndDeletedConfirmationDoNotRecreate() async throws {
        let runtime = try await P3Runtime.make(name: "p7-idempotent", fixedNow: now)
        let service = RecurringService(database: runtime.services.database, access: runtime.access)
        let rule = RecurringTemplate(id: "subscription", name: "订阅", amount: Money(cents: 1200), cadence: .monthly, startDate: date)
        try await service.save(rule)
        let occurrence = try #require(try await service.materialize(now: now).first)
        let draft = try #require(try await service.draft(ruleID: rule.id, on: date))
        let session = LedgerSession(); session.markUnlocked()
        let model = QuickEntryViewModel(queries: runtime.query, writer: runtime.coordinator, session: session, now: { now })
        model.startRecurring(draft, occurrenceID: occurrence.id)
        await model.save()
        #expect(model.lastCommit?.createdTransactionIDs == [occurrence.id])
        // Deliberately omit service.confirm: simulate process loss after COMMIT.
        #expect(try await service.draft(ruleID: rule.id, on: date) == nil)
        #expect(try await service.confirmedOccurrenceIDs().contains(occurrence.id))
        #expect(try await runtime.coordinator.transactions().count == 1)
        let deletion = LedgerCommand.deleteExpense(DeleteExpenseCommand(id: "delete", expenseID: occurrence.id, recordedAt: now))
        _ = try await runtime.coordinator.commit(try await runtime.coordinator.prepare(command: deletion))
        #expect(try await service.materialize(now: now).isEmpty)
        #expect(try await service.draft(ruleID: rule.id, on: date) == nil)
        model.resetForLock()
        #expect(model.recurringOccurrenceID == nil && model.draft.amountText.isEmpty)
    }

    @Test func encryptedExportKeepsTemplatesAndConfirmationMetadata() async throws {
        let runtime = try await P3Runtime.make(name: "p7-export", fixedNow: now)
        let service = RecurringService(database: runtime.services.database, access: runtime.access)
        let rule = RecurringTemplate(id: "r", name: "房租", amount: Money(cents: 1), cadence: .monthly, startDate: date)
        try await service.save(rule)
        _ = try await service.materialize(now: now)
        let export = runtime.root.appendingPathComponent("metadata-export.db")
        try ConsistentExportService.exportDatabase(source: runtime.services.database, to: export.path, destinationPassphrase: "p7-export-key")
        let restored = try SQLCipherDatabase.open(path: export.path, passphrase: "p7-export-key")
        defer { try? restored.close() }
        let access = LedgerAccessGate(locked: false)
        let restoredService = RecurringService(database: restored, access: access)
        #expect(try await restoredService.rules() == [rule])
        #expect(try await restoredService.pending().count == 1)
        _ = try LedgerValidation.validate(restored, now: now)
    }

    @Test func v4MigrationLeavesEveryFinancialFactUnchanged() async throws {
        let runtime = try await P3Runtime.make(name: "p7-migration", fixedNow: now)
        _ = try await runtime.coordinator.commit(try await runtime.coordinator.prepare(command: P2.income(id: "i", cents: 10000,
            on: date, allocations: [(poolID: LedgerPoolIDs.savings, cents: 10000)])))
        let before = try await runtime.coordinator.ledgerSnapshot()
        let database = runtime.services.database
        try database.execute("ALTER TABLE recurring_rules DROP COLUMN template_json")
        try database.execute("ALTER TABLE recurring_rules DROP COLUMN is_enabled")
        try database.execute("DELETE FROM grdb_migrations WHERE identifier = ?", arguments: [LedgerSchema.Migration.recurringTemplates])
        try database.execute("UPDATE ledger_meta SET schema_version = 4")
        try database.setUserVersion(4)
        try LedgerSchema.migrate(database.dbQueue)
        let after = try await runtime.coordinator.ledgerSnapshot()
        #expect(after.transactions == before.transactions && after.postings == before.postings)
        #expect(after.lots == before.lots && after.movements == before.movements)
        #expect(after.pools == before.pools && after.budgets == before.budgets && after.revision == before.revision)
        _ = try LedgerValidation.validate(database, now: now)
    }

    @Test @MainActor func realCarbonRegistrationReportsConflictAndRecovers() throws {
        _ = NSApplication.shared
        let first = GlobalHotkey(); let second = GlobalHotkey()
        defer { first.stop(); second.stop() }
        #expect(first.configure(.controlOptionCommandK) == nil)
        #expect(second.configure(.controlOptionCommandK) != nil)
        first.stop()
        #expect(second.configure(.controlOptionCommandK) == nil)
    }

    #if DEBUG
    @Test @MainActor func tenThousandRowsQueryAndAggregateOffMainThread() async throws {
        let runtime = try await P3Runtime.make(name: "p7-performance", fixedNow: now)
        try await UIFixtureSeeder.seedPerformanceReadFixture(runtime.services.database)
        let ranOnMain = try await runtime.services.database.readAsync { _ in Thread.isMainThread }
        #expect(!ranOnMain)
        let start = Date()
        let entries = try await runtime.query.ledgerEntries()
        let ledgerSeconds = Date().timeIntervalSince(start)
        #expect(entries.count == 10_000)
        let overviewStart = Date()
        _ = try await runtime.query.overview()
        let overviewSeconds = Date().timeIntervalSince(overviewStart)
        let statisticsStart = Date()
        _ = try await runtime.query.detailedStatistics(.month(P3.date(2026, 9, 1)))
        let statisticsSeconds = Date().timeIntervalSince(statisticsStart)
        #expect(await runtime.query.aggregationEvidence().allSatisfy { !$0.ranOnMainThread })
        print("P7 measured 10000 synthetic read rows: ledger=\(ledgerSeconds)s overview=\(overviewSeconds)s statistics=\(statisticsSeconds)s databaseMainThread=\(ranOnMain)")
    }
    #endif
}

private actor AutomaticEntryTestWriter: LedgerWriting {
    let coordinator: LedgerCoordinator
    let access: LedgerAccessGate
    let lockAfterPrepare: Bool
    private(set) var commitAttempts = 0

    init(coordinator: LedgerCoordinator, access: LedgerAccessGate, lockAfterPrepare: Bool) {
        self.coordinator = coordinator; self.access = access; self.lockAfterPrepare = lockAfterPrepare
    }

    func prepare(command: LedgerCommand, idempotencyKey: String?) async throws -> PreparedChange {
        let prepared = try await coordinator.prepare(command: command, idempotencyKey: idempotencyKey)
        if lockAfterPrepare { access.lock() }
        return prepared
    }

    func commit(_ prepared: PreparedChange, confirmation: UserConfirmation) async throws -> CommitResult {
        commitAttempts += 1
        if commitAttempts == 1 {
            let other = P2.income(id: "competing-entry", cents: 1, on: P3.date(2026, 10, 10),
                                  allocations: [(poolID: LedgerPoolIDs.unallocated, cents: 1)])
            _ = try await coordinator.commit(try await coordinator.prepare(command: other))
        }
        return try await coordinator.commit(prepared, confirmation: confirmation)
    }
}
