import Foundation
import Testing

#if canImport(Abacus)
import Abacus
#else
import AbacusInfrastructure
#endif
import AbacusCore

@Suite("P2 核心 schema、迁移与加密（真实 SQLCipher）")
struct P2SchemaIntegrationTests {
    @Test("迁移一次性建齐核心表、索引与单行 ledger_meta，且没有第二份可写余额列")
    func migrationCreatesCoreSchema() throws {
        let harness = try P2Harness.make(name: "schema-core")

        let tables = try harness.tableNames()
        let expectedTables = [
            "budget_changes", "budget_settlements", "budgets", "categories",
            "expense_budget_links", "fund_lots", "income_allocations", "ledger_meta",
            "lot_movements", "operations", "pools", "postings", "recurring_occurrences",
            "recurring_rules", "settings", "transactions", "trash_groups",
        ]
        for table in expectedTables {
            #expect(tables.contains(table), "缺少核心表 \(table)")
        }

        let indexes = try harness.indexNames()
        let expectedIndexes = [
            "idx_transactions_accounting_date",
            "idx_transactions_original_expense",
            "idx_transactions_deleted_at",
            "idx_postings_pool",
            "idx_expense_budget_links_budget",
            "idx_fund_lots_parent",
            "idx_lot_movements_source",
            "idx_lot_movements_reverses",
        ]
        for index in expectedIndexes {
            #expect(indexes.contains(index), "缺少索引 \(index)")
        }

        // Single-row ledger_meta + the two singleton pools.
        #expect(try harness.scalarInt("SELECT COUNT(*) FROM ledger_meta") == 1)
        #expect(try harness.scalarInt("SELECT COUNT(*) FROM pools WHERE kind IN ('savings','unallocated')") == 2)

        // No second writable balance: no balance column on pools, no remaining
        // column on fund_lots, no stored amount on budgets.
        let poolColumns = try harness.columns(of: "pools")
        #expect(!poolColumns.contains("balance"))
        #expect(!poolColumns.contains("balance_cents"))
        let lotColumns = try harness.columns(of: "fund_lots")
        #expect(!lotColumns.contains("remaining"))
        #expect(!lotColumns.contains("remaining_cents"))
        #expect(!(try harness.columns(of: "budgets")).contains("amount_cents"))

        #expect(try harness.scalarInt("PRAGMA user_version") == LedgerSchema.currentVersion)
        #expect(try harness.scalarInt("SELECT schema_version FROM ledger_meta WHERE id = 1") == LedgerSchema.currentVersion)
    }

    @Test("迁移可重入：再次迁移不报错、不重复 seed、不丢已写数据")
    func migrationIsReentrant() async throws {
        let harness = try P2Harness.make(name: "schema-reentrant")
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(command: P2.expense(id: "e1", cents: 100, on: P2.date(2026, 9, 1)))
        )
        let countsBefore = try await harness.store.businessTableCounts()

        try LedgerSchema.migrate(harness.database.dbQueue)
        try LedgerSchema.migrate(harness.database.dbQueue)

        let countsAfter = try await harness.store.businessTableCounts()
        #expect(countsAfter == countsBefore)
        #expect(try harness.scalarInt("SELECT COUNT(*) FROM pools WHERE kind IN ('savings','unallocated')") == 2)
        #expect(try harness.scalarInt("SELECT COUNT(*) FROM ledger_meta") == 1)
        #expect(try harness.scalarInt("PRAGMA user_version") == LedgerSchema.currentVersion)
    }

    @Test("兼容已有 P0 加密库：p0_probe 数据保留，迁移补齐业务表且 ledger_meta 仍单行")
    func migratesP0Database() throws {
        let directory = try P2.makeArtifactsDirectory("schema-p0-compat")
        let path = directory.appendingPathComponent("ledger.db").path
        let p0 = try SQLCipherDatabase.open(path: path, passphrase: "p0-passphrase")
        try p0.createP0ProbeSchema()
        try p0.insertProbe(label: "p0-row", amountCents: 42)

        // Applying the P2 core migration to an existing P0 file must not fail.
        _ = try GRDBLedgerStore(database: p0)

        #expect(try p0.probeCount() == 1)
        #expect(try p0.probeLabels() == ["p0-row"])
        let tables = try p0.dbQueue.read { db in
            try String.fetchAll(db, sql: "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        }
        #expect(tables.contains("transactions"))
        #expect(tables.contains("postings"))
        #expect(tables.contains("fund_lots"))
        #expect(try p0.dbQueue.read { db in
            try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM ledger_meta")
        } == 1)
        #expect(try p0.dbQueue.read { db in
            try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM pools WHERE kind IN ('savings','unallocated')")
        } == 2)
    }

    @Test("schema 约束：单行 meta、金额>0、退款父子、外键、日期顺序、单例池")
    func schemaConstraints() throws {
        let harness = try P2Harness.make(name: "schema-constraints")

        func expectSQLFailure(_ label: String, _ sql: String) {
            #expect(throws: (any Error).self) {
                try harness.database.execute(sql)
            }
        }

        // ledger_meta is strictly single-row.
        expectSQLFailure(
            "ledger_meta second row",
            "INSERT INTO ledger_meta (id, revision, schema_version) VALUES (2, 0, 2)"
        )
        // savings/unallocated pools are unique.
        expectSQLFailure(
            "duplicate savings pool",
            "INSERT INTO pools (id, kind, budget_id) VALUES ('pool-savings-2', 'savings', NULL)"
        )
        // budget pools require a budget id.
        expectSQLFailure(
            "savings pool with budget id",
            "INSERT INTO pools (id, kind, budget_id) VALUES ('pool-bad', 'savings', 'b-x')"
        )
        // transaction amounts must be > 0.
        expectSQLFailure(
            "zero-amount expense",
            "INSERT INTO transactions (id, type, amount_cents, occurred_at, accounting_date, recorded_at) VALUES ('bad-expense','expense',0,0,'2026-09-01',0)"
        )
        // refund requires an original expense.
        expectSQLFailure(
            "refund without parent",
            "INSERT INTO transactions (id, type, amount_cents, occurred_at, accounting_date, recorded_at) VALUES ('bad-refund','refund',100,0,'2026-09-01',0)"
        )
        // non-refund must not carry an original expense.
        expectSQLFailure(
            "expense with parent",
            "INSERT INTO transactions (id, type, amount_cents, occurred_at, accounting_date, recorded_at, original_expense_id) VALUES ('bad-expense-parent','expense',100,0,'2026-09-01',0,'missing')"
        )
        // foreign keys on the economy graph are enforced.
        expectSQLFailure(
            "link with unknown references",
            "INSERT INTO expense_budget_links (expense_id, budget_id, deducted_amount_cents, operation_id) VALUES ('missing','missing',1,'missing')"
        )
        // budget start <= end.
        expectSQLFailure(
            "reversed budget dates",
            "INSERT INTO budgets (id, name, pool_id, start_date, end_date, status, lifecycle_generation) VALUES ('b-bad','x','pool-savings','2026-09-30','2026-09-01','active',1)"
        )
    }

    @Test("真实文件加密：错钥拒开、WAL/SHM 无账目明文，正对照有效")
    func encryptionWrongKeyAndNoPlaintext() async throws {
        let harness = try P2Harness.make(name: "schema-encryption")
        try harness.database.setJournalMode("WAL")
        #expect(try harness.database.journalMode()?.lowercased() == "wal")

        let canary = P0TestSupport.uniqueCanary("p2-ledger")
        let marker = Data(canary.utf8)
        _ = try await harness.coordinator.commit(
            try await harness.coordinator.prepare(
                command: P2.expense(id: "e1", cents: 3_800, on: P2.date(2026, 9, 22), note: canary)
            )
        )

        // Scan while the connection is open so -wal/-shm exist.
        let databaseScan = PlaintextScanner.scanFile(atPath: harness.databasePath, marker: marker)
        let walScan = PlaintextScanner.scanFile(atPath: harness.databasePath + "-wal", marker: marker)
        let shmScan = PlaintextScanner.scanFile(atPath: harness.databasePath + "-shm", marker: marker)

        // Wrong passphrase is refused at open time.
        var wrongKeyError: (any Error)?
        do {
            _ = try harness.reopen(passphrase: "definitely-wrong-passphrase")
        } catch {
            wrongKeyError = error
        }
        #expect(wrongKeyError is InfrastructureError)

        // The right passphrase still reads the encrypted row.
        let reopened = try GRDBLedgerStore(database: try harness.reopen())
        let facts = try await reopened.readTransactions()
        #expect(facts.contains { $0.note == canary })

        // Positive control: the scanner really finds the marker in plaintext.
        let controlPath = harness.directory.appendingPathComponent("plaintext-control.txt").path
        try Data("positive-control \(canary) positive-control".utf8).write(to: URL(fileURLWithPath: controlPath))
        let controlScan = PlaintextScanner.scanFile(atPath: controlPath, marker: marker)

        #expect(controlScan.matchCount >= 1, "扫描器正对照必须命中")
        #expect(databaseScan.existed && walScan.existed && shmScan.existed)
        #expect(databaseScan.matchCount == 0)
        #expect(walScan.matchCount == 0)
        #expect(shmScan.matchCount == 0)
        #expect(try harness.database.cipherVersion().isEmpty == false)
    }
}
