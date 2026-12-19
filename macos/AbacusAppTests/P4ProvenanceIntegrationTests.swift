import Foundation
import GRDB
import Testing

#if canImport(Abacus)
import Abacus
#else
import AbacusInfrastructure
#endif
import AbacusCore

/// P4 integration coverage against **real file SQLCipher** databases: transfer and
/// refund provenance persisting and reopening consistently, globally unique deficit
/// ids at commit, and the v2 -> v3 backfill migration (write-order replay,
/// idempotency and failure rollback).
@Suite("P4 真实 SQLCipher 来源与迁移")
struct P4ProvenanceIntegrationTests {
    // MARK: - v2 legacy fixture

    private struct LegacyFixture {
        let directory: URL
        let path: String
        let passphrase: String
        let database: SQLCipherDatabase
    }

    /// Creates a real encrypted file and installs the P2 core schema at version 2,
    /// recording `v2_core_ledger` exactly as a previously shipped build would.
    private func makeV2Legacy(_ name: String) throws -> LegacyFixture {
        let directory = try P2.makeArtifactsDirectory(name)
        let path = directory.appendingPathComponent("legacy.db").path
        let passphrase = "p4-legacy-passphrase"
        let database = try SQLCipherDatabase.open(path: path, passphrase: passphrase)
        try database.dbQueue.write { db in
            for statement in LedgerSchema.coreSchemaStatements {
                try db.execute(sql: statement)
            }
            try db.execute(sql: "UPDATE ledger_meta SET schema_version = 2 WHERE id = 1")
            try db.execute(sql: "PRAGMA user_version = 2")
            try db.execute(
                sql: "CREATE TABLE IF NOT EXISTS grdb_migrations (identifier TEXT NOT NULL PRIMARY KEY)"
            )
            try db.execute(sql: "INSERT INTO grdb_migrations (identifier) VALUES ('v2_core_ledger')")
        }
        return LegacyFixture(directory: directory, path: path, passphrase: passphrase, database: database)
    }

    private func insertBudgetPool(_ db: Database, budgetID: String, poolID: String) throws {
        try db.execute(
            sql: "INSERT INTO pools (id, kind, budget_id) VALUES (?, 'budget', ?)",
            arguments: [poolID, budgetID]
        )
        try db.execute(
            sql: """
                INSERT INTO budgets (
                    id, name, pool_id, start_date, end_date, status,
                    lifecycle_generation, deleted_at, created_at, updated_at
                ) VALUES (?, ?, ?, ?, ?, 'active', 1, NULL, 0, 0)
                """,
            arguments: [budgetID, budgetID, poolID, "2026-01-01", "2026-12-31"]
        )
    }

    private func insertOperation(
        _ db: Database,
        id: String,
        kind: String,
        resultRevision: Int64,
        recordedAt: Double,
        createdTransactionIDs: [String]
    ) throws {
        let summary = try #require(
            String(
                data: JSONEncoder().encode(["createdTransactionIDs": createdTransactionIDs]),
                encoding: .utf8
            )
        )
        try db.execute(
            sql: """
                INSERT INTO operations (
                    id, command_fingerprint, idempotency_key, command_kind,
                    audit_summary, before_summary, after_summary,
                    recorded_at, result_revision, result_summary
                ) VALUES (?, ?, ?, ?, '{}', '{}', '{}', ?, ?, ?)
                """,
            arguments: [id, "fp-\(id)", "key-\(id)", kind, recordedAt, resultRevision, summary]
        )
    }

    private func insertTransaction(
        _ db: Database,
        id: String,
        type: String,
        cents: Int64,
        accountingDate: String,
        recordedAt: Double,
        originalExpenseID: String? = nil
    ) throws {
        try db.execute(
            sql: """
                INSERT INTO transactions (
                    id, type, amount_cents, occurred_at, accounting_date, recorded_at,
                    category_id, category_name_snapshot, original_expense_id, note,
                    revision, deleted_at
                ) VALUES (?, ?, ?, ?, ?, ?, NULL, NULL, ?, NULL, 1, NULL)
                """,
            arguments: [id, type, cents, recordedAt, accountingDate, recordedAt, originalExpenseID]
        )
    }

    private func insertLink(_ db: Database, expenseID: String, budgetID: String, cents: Int64, operationID: String) throws {
        try db.execute(
            sql: """
                INSERT INTO expense_budget_links (expense_id, budget_id, deducted_amount_cents, operation_id)
                VALUES (?, ?, ?, ?)
                """,
            arguments: [expenseID, budgetID, cents, operationID]
        )
    }

    private func insertPosting(
        _ db: Database,
        id: String,
        operationID: String,
        poolID: String,
        cents: Int64,
        effectiveDate: String
    ) throws {
        try db.execute(
            sql: """
                INSERT INTO postings (
                    id, operation_id, pool_id, delta_cents, effective_date,
                    reverses_posting_id, settlement_id, created_at
                ) VALUES (?, ?, ?, ?, ?, NULL, NULL, 0)
                """,
            arguments: [id, operationID, poolID, cents, effectiveDate]
        )
    }

    // MARK: - Transfer / refund persistence

    @Test("转移与部分退款落库后重开来源一致，余额与统计保持")
    func transferAndRefundProvenanceSurvivesReopen() async throws {
        let harness = try P2Harness.make(name: "p4-reopen")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(
                    id: "b1", name: "日常", cents: 100_000,
                    start: P2.date(2026, 9, 1), end: P2.date(2026, 9, 30), on: P2.date(2026, 9, 1)
                )
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.income(
                    id: "i1", cents: 200_000, on: P2.date(2026, 9, 2),
                    allocations: [(poolID: "pool-savings", cents: 200_000)]
                )
            )
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.transfer(id: "t1", cents: 80_000, on: P2.date(2026, 9, 3), from: "pool-savings", to: "pool-unallocated")
            )
        )
        let expense = P2.expense(id: "e1", cents: 60_000, on: P2.date(2026, 9, 4), budgetIDs: ["b1"])
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(command: expense)
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.refund(id: "r1", cents: 20_000, on: P2.date(2026, 9, 5), originalExpenseID: "e1")
            )
        )

        let before = try await harness.store.readSnapshot()
        try ProvenanceBackfill.validateExisting(before)

        // Reopen an independent connection: migration is recorded, so this is a
        // read-only no-op and provenance must match exactly.
        let reopened = try SQLCipherDatabase.open(path: harness.databasePath, passphrase: harness.passphrase)
        let reopenedStore = try GRDBLedgerStore(database: reopened)
        let after = try await reopenedStore.readSnapshot()
        try ProvenanceBackfill.validateExisting(after)
        #expect(after.lots.count == before.lots.count)
        #expect(after.movements.count == before.movements.count)
        #expect(Set(after.lots.map(\.id)) == Set(before.lots.map(\.id)))
        #expect(Set(after.movements.map(\.id)) == Set(before.movements.map(\.id)))
        #expect(try await reopenedStore.currentRevision() == before.revision)

        // The refund released the original consume and one transfer child kept the
        // remainder; the pool math still conserves.
        #expect(after.movements.contains { $0.kind == .release && $0.consumedExpenseID == "e1" })
        #expect(try LedgerCalculator.poolBalance(poolID: "pool-savings", postings: after.postings) == Money(cents: 120_000))
        #expect(try LedgerCalculator.poolBalance(poolID: "pool-unallocated", postings: after.postings) == Money(cents: 80_000))
        #expect(try LedgerCalculator.poolBalance(poolID: "pool-budget-b1", postings: after.postings) == Money(cents: 60_000))
    }

    @Test("多笔独立缺口的 deficitID 在提交时全局唯一，后续填补引用正确")
    func committedDeficitIDsAreGloballyUnique() async throws {
        let harness = try P2Harness.make(name: "p4-gap-ids")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.createBudget(
                    id: "b1", name: "预算", cents: 10_000,
                    start: P2.date(2026, 9, 1), end: P2.date(2026, 9, 30), on: P2.date(2026, 9, 1)
                )
            )
        )
        // Two expenses overspend the 100 budget pool: e1 creates a 50 gap, e2 a 30 gap.
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e1", cents: 15_000, on: P2.date(2026, 9, 2), budgetIDs: ["b1"])
            ),
            confirmation: .confirmed
        )
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e2", cents: 3_000, on: P2.date(2026, 9, 3), budgetIDs: ["b1"])
            ),
            confirmation: .confirmed
        )

        let snapshot = try await harness.store.readSnapshot()
        let gaps = snapshot.movements.filter { $0.kind == .deficit && $0.amount.isPositive }
        #expect(gaps.count == 2)
        let gapIDs = gaps.compactMap(\.deficitID)
        #expect(gapIDs.count == 2)
        #expect(Set(gapIDs).count == 2)
        #expect(gaps.map(\.consumedExpenseID) == ["e1", "e2"])

        // A later income fills the first gap; the fill must reference that exact id.
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.income(
                    id: "i1", cents: 4_000, on: P2.date(2026, 9, 4),
                    allocations: [(poolID: "pool-budget-b1", cents: 4_000)]
                )
            )
        )
        let after = try await harness.store.readSnapshot()
        try ProvenanceBackfill.validateExisting(after)
        let e1GapID = try #require(after.movements.first { $0.kind.isDeficit && $0.amount.isPositive && $0.consumedExpenseID == "e1" }?.deficitID)
        let fill = try #require(after.movements.first { $0.kind.isDeficit && $0.amount.isNegative && $0.deficitID == e1GapID })
        #expect(fill.amount == Money(cents: -4_000))
        // The income's root lot was consumed to fill the gap (precise chain).
        #expect(after.movements.contains { $0.kind == .consume && $0.deficitID == e1GapID && $0.consumedExpenseID == "e1" })

        // Reopen: the deficit id and its fill must survive unchanged.
        let reopened = try SQLCipherDatabase.open(path: harness.databasePath, passphrase: harness.passphrase)
        let reopenedStore = try GRDBLedgerStore(database: reopened)
        let reopenedSnapshot = try await reopenedStore.readSnapshot()
        try ProvenanceBackfill.validateExisting(reopenedSnapshot)
        let reopenedFill = try #require(
            reopenedSnapshot.movements.first { $0.kind.isDeficit && $0.amount.isNegative }
        )
        #expect(reopenedFill.deficitID == e1GapID)
        #expect(reopenedFill.sourceMovementID != nil)
    }

    // MARK: - v2 -> v3 migration

    @Test("v2 真实加密库回放为 v3：保留 posting/统计/余额，重开幂等")
    func migratesV2LegacyLedgerAndIsIdempotent() async throws {
        let fixture = try makeV2Legacy("p4-migrate")
        try await fixture.database.dbQueue.write { db in
            try self.insertBudgetPool(db, budgetID: "b1", poolID: "pool-budget-b1")
            try self.insertOperation(
                db, id: "op1", kind: "createBudget", resultRevision: 1,
                recordedAt: P2.instant(on: P2.date(2026, 1, 1)).timeIntervalSince1970,
                createdTransactionIDs: []
            )
            try self.insertPosting(db, id: "p1", operationID: "op1", poolID: "pool-budget-b1", cents: 100_000, effectiveDate: "2026-01-01")
            try self.insertOperation(
                db, id: "op2", kind: "recordExpense", resultRevision: 2,
                recordedAt: P2.instant(on: P2.date(2026, 1, 5)).timeIntervalSince1970,
                createdTransactionIDs: ["e1"]
            )
            try self.insertTransaction(
                db, id: "e1", type: "expense", cents: 30_000, accountingDate: "2026-01-05",
                recordedAt: P2.instant(on: P2.date(2026, 1, 5)).timeIntervalSince1970
            )
            try self.insertLink(db, expenseID: "e1", budgetID: "b1", cents: 30_000, operationID: "op2")
            try self.insertPosting(db, id: "p2", operationID: "op2", poolID: "pool-budget-b1", cents: -30_000, effectiveDate: "2026-01-05")
            try self.insertOperation(
                db, id: "op3", kind: "recordRefund", resultRevision: 3,
                recordedAt: P2.instant(on: P2.date(2026, 2, 1)).timeIntervalSince1970,
                createdTransactionIDs: ["r1"]
            )
            try self.insertTransaction(
                db, id: "r1", type: "refund", cents: 10_000, accountingDate: "2026-02-01",
                recordedAt: P2.instant(on: P2.date(2026, 2, 1)).timeIntervalSince1970,
                originalExpenseID: "e1"
            )
            try self.insertPosting(db, id: "p3", operationID: "op3", poolID: "pool-budget-b1", cents: 10_000, effectiveDate: "2026-01-05")
        }

        let store = try GRDBLedgerStore(database: fixture.database)
        #expect(try fixture.database.userVersion() == LedgerSchema.currentVersion)
        let schemaVersion = try await fixture.database.dbQueue.read { db in
            try Int.fetchOne(db, sql: "SELECT schema_version FROM ledger_meta WHERE id = 1") ?? 0
        }
        #expect(schemaVersion == LedgerSchema.currentVersion)

        let snapshot = try await store.readSnapshot()
        try ProvenanceBackfill.validateExisting(snapshot)
        #expect(snapshot.transactions.count == 2)
        #expect(snapshot.postings.count == 3)
        #expect(snapshot.lots.count == 1)
        #expect(snapshot.movements.contains { $0.kind == .issue && $0.amount == Money(cents: 100_000) })
        #expect(snapshot.movements.contains { $0.kind == .consume && $0.consumedExpenseID == "e1" })
        #expect(snapshot.movements.contains { $0.kind == .release && $0.consumedExpenseID == "e1" })
        #expect(try LedgerCalculator.poolBalance(poolID: "pool-budget-b1", postings: snapshot.postings) == Money(cents: 80_000))

        let january = try LedgerDateRange(start: P2.date(2026, 1, 1), end: P2.date(2026, 1, 31))
        #expect(try LedgerCalculator.statistics(in: january, transactions: snapshot.transactions).expense == Money(cents: 20_000))
        let february = try LedgerDateRange(start: P2.date(2026, 2, 1), end: P2.date(2026, 2, 28))
        #expect(try LedgerCalculator.statistics(in: february, transactions: snapshot.transactions).refundReceived == Money(cents: 10_000))

        // Reopen: the recorded v3 migration is not applied again.
        let reopened = try SQLCipherDatabase.open(path: fixture.path, passphrase: fixture.passphrase)
        let reopenedStore = try GRDBLedgerStore(database: reopened)
        let reopenedSnapshot = try await reopenedStore.readSnapshot()
        #expect(reopenedSnapshot.lots.count == snapshot.lots.count)
        #expect(reopenedSnapshot.movements.count == snapshot.movements.count)
        let reopenedLotCount = try await reopened.dbQueue.read { db in
            try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM fund_lots") ?? 0
        }
        #expect(reopenedLotCount == 1)
    }

    @Test("v2 回放按 result_revision/写序而非 recorded_at/accounting_date")
    func migrationReplaysInPersistedWriteOrder() async throws {
        let fixture = try makeV2Legacy("p4-write-order")
        try await fixture.database.dbQueue.write { db in
            try self.insertBudgetPool(db, budgetID: "b1", poolID: "pool-budget-b1")
            // Budget created later in wall-clock time but written first.
            try self.insertOperation(
                db, id: "op1", kind: "createBudget", resultRevision: 1,
                recordedAt: P2.instant(on: P2.date(2026, 3, 1)).timeIntervalSince1970,
                createdTransactionIDs: []
            )
            try self.insertPosting(db, id: "p1", operationID: "op1", poolID: "pool-budget-b1", cents: 100_000, effectiveDate: "2026-03-01")
            // Expense backdated in time but written second: it must still see the
            // budget lot issued by op1.
            try self.insertOperation(
                db, id: "op2", kind: "recordExpense", resultRevision: 2,
                recordedAt: P2.instant(on: P2.date(2026, 1, 5)).timeIntervalSince1970,
                createdTransactionIDs: ["e1"]
            )
            try self.insertTransaction(
                db, id: "e1", type: "expense", cents: 30_000,
                accountingDate: "2026-01-05",
                recordedAt: P2.instant(on: P2.date(2026, 1, 5)).timeIntervalSince1970
            )
            try self.insertLink(db, expenseID: "e1", budgetID: "b1", cents: 30_000, operationID: "op2")
            try self.insertPosting(db, id: "p2", operationID: "op2", poolID: "pool-budget-b1", cents: -30_000, effectiveDate: "2026-01-05")
        }

        let store = try GRDBLedgerStore(database: fixture.database)
        let snapshot = try await store.readSnapshot()
        // Correct write order: the expense consumed a real lot, so there is no
        // deficit for e1. A recordedAt/accountingDate replay would have produced one.
        #expect(snapshot.movements.contains { $0.kind == .consume && $0.consumedExpenseID == "e1" })
        #expect(!snapshot.movements.contains { $0.kind.isDeficit && $0.consumedExpenseID == "e1" })
    }

    @Test("非法 v2 数据迁移失败：新来源与 schema_version 全部回滚")
    func failedMigrationRollsBackEverything() throws {
        let fixture = try makeV2Legacy("p4-rollback")
        try fixture.database.dbQueue.write { db in
            try self.insertBudgetPool(db, budgetID: "b1", poolID: "pool-budget-b1")
            try self.insertOperation(db, id: "op1", kind: "createBudget", resultRevision: 1, recordedAt: 1, createdTransactionIDs: [])
            try self.insertPosting(db, id: "p1", operationID: "op1", poolID: "pool-budget-b1", cents: 100_000, effectiveDate: "2026-01-01")
            // The expense operation points at a transaction that does not exist.
            try self.insertOperation(db, id: "op2", kind: "recordExpense", resultRevision: 2, recordedAt: 2, createdTransactionIDs: ["ghost"])
            try self.insertPosting(db, id: "p2", operationID: "op2", poolID: "pool-budget-b1", cents: -30_000, effectiveDate: "2026-01-05")
        }

        #expect(throws: (any Error).self) {
            _ = try GRDBLedgerStore(database: fixture.database)
        }

        // Everything the failed v3 migration attempted must be rolled back.
        #expect(try fixture.database.userVersion() == LedgerSchema.coreVersion)
        #expect(try fixture.database.dbQueue.read { db in
            try Int.fetchOne(db, sql: "SELECT schema_version FROM ledger_meta WHERE id = 1") ?? 0
        } == LedgerSchema.coreVersion)
        #expect(try fixture.database.dbQueue.read { db in
            try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM fund_lots") ?? 0
        } == 0)
        #expect(try fixture.database.dbQueue.read { db in
            try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM lot_movements") ?? 0
        } == 0)
        #expect(try fixture.database.dbQueue.read { db in
            try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM grdb_migrations WHERE identifier = 'v3_provenance_backfill'") ?? 0
        } == 0)
    }

    @Test("已有但部分/不一致的 provenance 不被跳过，而是拒绝")
    func partialProvenanceIsRejected() throws {
        let fixture = try makeV2Legacy("p4-partial")
        try fixture.database.dbQueue.write { db in
            try self.insertBudgetPool(db, budgetID: "b1", poolID: "pool-budget-b1")
            try self.insertOperation(db, id: "op1", kind: "createBudget", resultRevision: 1, recordedAt: 1, createdTransactionIDs: [])
            try self.insertPosting(db, id: "p1", operationID: "op1", poolID: "pool-budget-b1", cents: 100_000, effectiveDate: "2026-01-01")
            // A lot with no movements at all: partial provenance that must not be
            // silently trusted just because *some* lot rows exist.
            try db.execute(
                sql: """
                    INSERT INTO fund_lots (id, pool_id, original_amount_cents, origin_operation_id, parent_lot_id, settlement_id, issued_on)
                    VALUES ('lot-orphan', 'pool-budget-b1', 100_000, 'op1', NULL, NULL, '2026-01-01')
                    """
            )
        }
        #expect(throws: (any Error).self) {
            _ = try GRDBLedgerStore(database: fixture.database)
        }
        #expect(try fixture.database.userVersion() == LedgerSchema.coreVersion)
        #expect(try fixture.database.dbQueue.read { db in
            try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM grdb_migrations WHERE identifier = 'v3_provenance_backfill'") ?? 0
        } == 0)
    }
}
