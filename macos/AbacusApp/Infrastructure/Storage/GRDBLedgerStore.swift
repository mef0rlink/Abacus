import AbacusCore
import Foundation
import CryptoKit
import GRDB

/// The real GRDB + SQLCipher implementation of ``LedgerStorePort``.
///
/// It opens a **file-backed encrypted** database, applies the P2 core migration and
/// maps between the SQL rows and the pure domain values. Balances are never read
/// from a stored column: every balance query aggregates `postings.delta_cents`.
///
/// Write-entry constraint (architecture §8): the coordinator is the one business
/// write entry. ``performWrite(authorizedBy:_:)`` is only callable with the
/// ``LedgerWriteAuthorization`` capability that ``LedgerCoordinator`` mints, and
/// the raw database handle is kept **internal** so no UI caller can reach it to
/// write business facts around the coordinator. Tests that need the raw handle
/// hold their own ``SQLCipherDatabase`` reference opened for diagnostics.
public final class GRDBLedgerStore: LedgerStorePort, Sendable {
    /// Raw encrypted handle. Deliberately internal: diagnostics only, never a
    /// business write route around ``LedgerCoordinator``.
    let database: SQLCipherDatabase

    /// Wraps an already-open encrypted database and applies pending migrations.
    public init(database: SQLCipherDatabase) throws {
        self.database = database
        try LedgerSchema.migrate(database.dbQueue)
    }

    /// Opens (creating if needed) the encrypted database at `path` and migrates it.
    public static func open(path: String, passphrase: String) throws -> GRDBLedgerStore {
        let database = try SQLCipherDatabase.open(path: path, passphrase: passphrase)
        return try GRDBLedgerStore(database: database)
    }

    // MARK: - Reads

    public func currentRevision() async throws -> LedgerRevision {
        try await database.readAsync { db in try Self.currentRevision(in: db) }
    }

    public func readSnapshot() async throws -> LedgerSnapshot {
        try await database.readAsync { db in try Self.snapshot(in: db) }
    }

    public func readCategories(includeDeleted: Bool) async throws -> [CategoryDefinition] {
        try await database.readAsync { db in
            try Self.fetchCategories(db, includeDeleted: includeDeleted)
        }
    }

    public func readBudgets(includeDeleted: Bool) async throws -> [Budget] {
        try await database.readAsync { db in
            try Self.fetchBudgets(db, includeDeleted: includeDeleted)
        }
    }

    public func readTransactions() async throws -> [Transaction] {
        try await database.readAsync { db in try Self.fetchTransactions(db) }
    }

    public func poolBalances() async throws -> [PoolBalance] {
        try await database.readAsync { db in
            let rows = try Row.fetchAll(
                db,
                sql: """
                    SELECT p.id AS id, p.kind AS kind, COALESCE(SUM(po.delta_cents), 0) AS balance
                    FROM pools p
                    LEFT JOIN postings po ON po.pool_id = p.id
                    GROUP BY p.id, p.kind
                    ORDER BY p.id
                    """
            )
            return try rows.map { row in
                let kindText: String = row["kind"]
                guard let kind = PoolKind(rawValue: kindText) else {
                    throw InfrastructureError.ledgerDataCorrupt("unknown pool kind \(kindText)")
                }
                let balance: Int64 = row["balance"]
                return PoolBalance(poolID: row["id"], kind: kind, balance: Money(cents: balance))
            }
        }
    }

    // MARK: - Writes

    public func performWrite<T: Sendable>(
        authorizedBy authorization: LedgerWriteAuthorization,
        _ body: @Sendable (any LedgerWriteTransaction) throws -> T
    ) async throws -> T {
        // The capability is opaque proof that the coordinator authorized this
        // transaction; the adapter only needs to run the body atomically.
        _ = authorization
        return try await database.writeAsync { db in
            try body(GRDBLedgerTransaction(db: db))
        }
    }

    // MARK: - Diagnostics (zero-write evidence)

    public func businessTableCounts() async throws -> [String: Int] {
        try await database.readAsync { db in
            var counts: [String: Int] = [:]
            for table in Self.businessTables {
                counts[table] = try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM \(table)") ?? 0
            }
            return counts
        }
    }

    public func postingDeltaSum() async throws -> Money {
        try await database.readAsync { db in
            let total = try Int64.fetchOne(
                db,
                sql: "SELECT COALESCE(SUM(delta_cents), 0) FROM postings"
            ) ?? 0
            return Money(cents: total)
        }
    }

    /// Every table that participates in business facts. `ledger_meta` is excluded:
    /// its revision is asserted separately.
    static let businessTables = [
        "transactions",
        "expense_budget_links",
        "income_allocations",
        "budgets",
        "categories",
        "pools",
        "operations",
        "postings",
        "fund_lots",
        "lot_movements",
        "budget_settlements",
        "budget_changes",
        "trash_groups",
    ]

    // MARK: - Snapshot reads

    static func currentRevision(in db: Database) throws -> LedgerRevision {
        guard let value = try Int64.fetchOne(db, sql: "SELECT revision FROM ledger_meta WHERE id = 1") else {
            throw InfrastructureError.ledgerDataCorrupt("ledger_meta single row is missing")
        }
        return LedgerRevision(value)
    }

    static func snapshot(in db: Database) throws -> LedgerSnapshot {
        let operations = try fetchOperationBindings(db)
        return LedgerSnapshot(
            revision: try currentRevision(in: db),
            pools: try fetchPools(db),
            budgets: try fetchBudgets(db, includeDeleted: true),
            categories: try fetchCategories(db, includeDeleted: true),
            transactions: try fetchTransactions(db),
            expenseBudgetLinks: try fetchLinks(db),
            postings: try fetchPostings(db),
            lots: try fetchLots(db),
            movements: try fetchMovements(db),
            settlements: try fetchSettlements(db),
            trashGroups: try fetchTrashGroups(db),
            incomeAllocations: try fetchIncomeAllocations(db),
            operationKinds: operations.kinds,
            incomeOperationIDs: operations.incomeIDs,
            incomeRetractions: operations.retractions,
            transactionOperationIDs: operations.transactionIDs
        )
    }

    static func fetchIncomeAllocations(_ db: Database) throws -> [IncomeAllocation] {
        try Row.fetchAll(db, sql: "SELECT income_id, target_pool, amount_cents FROM income_allocations ORDER BY income_id, target_pool").map { row in
            try IncomeAllocation(incomeID: row["income_id"], poolID: row["target_pool"], amount: Money(cents: row["amount_cents"]))
        }
    }

    static func fetchOperationBindings(_ db: Database) throws -> (kinds: [String: LedgerCommandKind], transactionIDs: [String: String], incomeIDs: [String: [String]], retractions: [String: Money]) {
        struct Summary: Decodable { let createdTransactionIDs: [String]? }
        struct Audit: Decodable { let fundingTransactionIDs: [String]?; let incomeRecoveries: [IncomeRecoveryAudit]? }
        var kinds: [String: LedgerCommandKind] = [:]
        var transactionIDs: [String: String] = [:]
        var incomeIDs: [String: [String]] = [:]
        var retractions: [String: Money] = [:]
        for row in try Row.fetchAll(db, sql: "SELECT id, command_kind, result_summary, audit_summary FROM operations ORDER BY rowid") {
            let id: String = row["id"]
            let kind: String = row["command_kind"]
            guard let decodedKind = LedgerCommandKind(rawValue: kind) else {
                throw InfrastructureError.ledgerDataCorrupt("unknown operation kind \(kind)")
            }
            kinds[id] = decodedKind
            let json: String = row["result_summary"]
            let summary = try JSONDecoder().decode(Summary.self, from: Data(json.utf8))
            for transactionID in summary.createdTransactionIDs ?? [] {
                transactionIDs[transactionID] = id
                if decodedKind == .recordIncome { incomeIDs[transactionID, default: []].append(id) }
            }
            let auditJSON: String = row["audit_summary"]
            let audit = try JSONDecoder().decode(Audit.self, from: Data(auditJSON.utf8))
            for transactionID in audit.fundingTransactionIDs ?? [] {
                transactionIDs[transactionID] = id
                incomeIDs[transactionID, default: []].append(id)
            }
            for recovery in audit.incomeRecoveries ?? [] {
                retractions[recovery.rootLotID] = try (retractions[recovery.rootLotID] ?? .zero).adding(recovery.amount)
            }
        }
        return (kinds, transactionIDs, incomeIDs, retractions)
    }

    static func decodeDate(_ value: Double?) -> Date? {
        value.map { Date(timeIntervalSince1970: $0) }
    }

    static func fetchTrashGroups(_ db: Database) throws -> [TrashGroup] {
        let rows = try Row.fetchAll(db, sql: "SELECT group_id, member_refs, deleted_at, purge_after FROM trash_groups ORDER BY deleted_at, group_id")
        return try rows.map { row in
            let json: String = row["member_refs"]
            let members = try JSONDecoder().decode([TrashMember].self, from: Data(json.utf8))
            let deleted: Double = row["deleted_at"]
            let purge: Double = row["purge_after"]
            guard !members.isEmpty, Set(members).count == members.count, purge >= deleted else {
                throw InfrastructureError.ledgerDataCorrupt("invalid trash group payload")
            }
            return TrashGroup(id: row["group_id"], members: members,
                              deletedAt: Date(timeIntervalSince1970: deleted),
                              purgeAfter: Date(timeIntervalSince1970: purge))
        }
    }

    static func decodeLocalDate(_ text: String, column: String) throws -> LocalDate {
        guard let date = LocalDate(iso8601: text) else {
            throw InfrastructureError.ledgerDataCorrupt("\(column) has invalid date \(text)")
        }
        return date
    }

    static func fetchPools(_ db: Database) throws -> [Pool] {
        let rows = try Row.fetchAll(db, sql: "SELECT id, kind, budget_id FROM pools ORDER BY id")
        return try rows.map { row in
            let kindText: String = row["kind"]
            guard let kind = PoolKind(rawValue: kindText) else {
                throw InfrastructureError.ledgerDataCorrupt("unknown pool kind \(kindText)")
            }
            let budgetID: String? = row["budget_id"]
            return try Pool(id: row["id"], kind: kind, budgetID: budgetID)
        }
    }

    static func fetchBudgets(_ db: Database, includeDeleted: Bool) throws -> [Budget] {
        let filter = includeDeleted ? "" : "WHERE status <> 'deleted' AND deleted_at IS NULL"
        let rows = try Row.fetchAll(
            db,
            sql: """
                SELECT id, name, pool_id, start_date, end_date, status, lifecycle_generation
                FROM budgets \(filter)
                ORDER BY id
                """
        )
        return try rows.map { row in
            let statusText: String = row["status"]
            guard let status = BudgetStatus(rawValue: statusText) else {
                throw InfrastructureError.ledgerDataCorrupt("unknown budget status \(statusText)")
            }
            return try Budget(
                id: row["id"],
                name: row["name"],
                poolID: row["pool_id"],
                startDate: try decodeLocalDate(row["start_date"], column: "budgets.start_date"),
                endDate: try decodeLocalDate(row["end_date"], column: "budgets.end_date"),
                status: status,
                lifecycleGeneration: row["lifecycle_generation"]
            )
        }
    }

    static func fetchCategories(_ db: Database, includeDeleted: Bool) throws -> [CategoryDefinition] {
        let filter = includeDeleted ? "" : "WHERE deleted_at IS NULL"
        let rows = try Row.fetchAll(
            db,
            sql: "SELECT id, name, icon, deleted_at FROM categories \(filter) ORDER BY id"
        )
        return try rows.map { row in
            let deletedAt: Double? = row["deleted_at"]
            return try CategoryDefinition(
                id: row["id"],
                name: row["name"],
                icon: row["icon"],
                deletedAt: decodeDate(deletedAt)
            )
        }
    }

    static func fetchTransactions(_ db: Database) throws -> [Transaction] {
        let rows = try Row.fetchAll(
            db,
            sql: """
                SELECT id, type, amount_cents, occurred_at, recorded_at, category_id,
                       category_name_snapshot, original_expense_id, note, revision, deleted_at
                FROM transactions
                ORDER BY recorded_at, id
                """
        )
        return try rows.map { row in
            let typeText: String = row["type"]
            guard let type = TransactionType(rawValue: typeText) else {
                throw InfrastructureError.ledgerDataCorrupt("unknown transaction type \(typeText)")
            }
            let categoryID: String? = row["category_id"]
            let categoryName: String? = row["category_name_snapshot"]
            let originalExpenseID: String? = row["original_expense_id"]
            let note: String? = row["note"]
            let deletedAt: Double? = row["deleted_at"]
            return try Transaction(
                id: row["id"],
                type: type,
                amount: Money(cents: row["amount_cents"]),
                occurredAt: Date(timeIntervalSince1970: row["occurred_at"]),
                recordedAt: Date(timeIntervalSince1970: row["recorded_at"]),
                category: CategorySnapshot(categoryID: categoryID, name: categoryName),
                originalExpenseID: originalExpenseID,
                note: note,
                revision: row["revision"],
                deletedAt: decodeDate(deletedAt)
            )
        }
    }

    static func fetchLinks(_ db: Database) throws -> [ExpenseBudgetLink] {
        let rows = try Row.fetchAll(
            db,
            sql: """
                SELECT expense_id, budget_id, deducted_amount_cents
                FROM expense_budget_links
                ORDER BY expense_id, budget_id
                """
        )
        return try rows.map { row in
            try ExpenseBudgetLink(
                expenseID: row["expense_id"],
                budgetID: row["budget_id"],
                deductedAmount: Money(cents: row["deducted_amount_cents"])
            )
        }
    }

    static func fetchPostings(_ db: Database) throws -> [Posting] {
        let rows = try Row.fetchAll(
            db,
            sql: """
                SELECT id, operation_id, pool_id, delta_cents, effective_date,
                       reverses_posting_id, settlement_id
                FROM postings
                ORDER BY rowid
                """
        )
        return try rows.map { row in
            let reversesPostingID: String? = row["reverses_posting_id"]
            let settlementID: String? = row["settlement_id"]
            return try Posting(
                id: row["id"],
                operationID: row["operation_id"],
                poolID: row["pool_id"],
                delta: Money(cents: row["delta_cents"]),
                effectiveDate: try decodeLocalDate(row["effective_date"], column: "postings.effective_date"),
                reversesPostingID: reversesPostingID,
                settlementID: settlementID
            )
        }
    }

    static func fetchLots(_ db: Database) throws -> [FundLot] {
        let rows = try Row.fetchAll(
            db,
            sql: """
                SELECT id, pool_id, original_amount_cents, origin_operation_id,
                       parent_lot_id, settlement_id, issued_on
                FROM fund_lots
                ORDER BY rowid
                """
        )
        return try rows.map { row in
            let parentLotID: String? = row["parent_lot_id"]
            let settlementID: String? = row["settlement_id"]
            return try FundLot(
                id: row["id"],
                poolID: row["pool_id"],
                originalAmount: Money(cents: row["original_amount_cents"]),
                originOperationID: row["origin_operation_id"],
                parentLotID: parentLotID,
                settlementID: settlementID,
                issuedOn: try decodeLocalDate(row["issued_on"], column: "fund_lots.issued_on")
            )
        }
    }

    static func fetchMovements(_ db: Database) throws -> [LotMovement] {
        let rows = try Row.fetchAll(
            db,
            sql: """
                SELECT id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date,
                       posting_id, source_movement_id, reverses_movement_id,
                       consumed_expense_id, deficit_id
                FROM lot_movements
                ORDER BY rowid
                """
        )
        return try rows.map { row in
            let kindText: String = row["kind"]
            guard let kind = LotMovementKind(rawValue: kindText) else {
                throw InfrastructureError.ledgerDataCorrupt("unknown lot movement kind \(kindText)")
            }
            let lotID: String? = row["lot_id"]
            let postingID: String? = row["posting_id"]
            let sourceMovementID: String? = row["source_movement_id"]
            let reversesMovementID: String? = row["reverses_movement_id"]
            let consumedExpenseID: String? = row["consumed_expense_id"]
            let deficitID: String? = row["deficit_id"]
            return try LotMovement(
                id: row["id"],
                lotID: lotID,
                poolID: row["pool_id"],
                operationID: row["operation_id"],
                kind: kind,
                amount: Money(cents: row["amount_cents"]),
                effectiveDate: try decodeLocalDate(row["effective_date"], column: "lot_movements.effective_date"),
                postingID: postingID,
                sourceMovementID: sourceMovementID,
                reversesMovementID: reversesMovementID,
                consumedExpenseID: consumedExpenseID,
                deficitID: deficitID
            )
        }
    }

    static func fetchSettlements(_ db: Database) throws -> [BudgetSettlement] {
        // The P4 provenance backfill reads a snapshot before the P5 migration has
        // added these columns, so a v2/v3 file must simply report no settlements
        // rather than fail. P5+ files always have both columns.
        let columns = try String.fetchAll(
            db,
            sql: "SELECT name FROM pragma_table_info('budget_settlements')"
        )
        guard columns.contains("carried_amount_cents"), columns.contains("effective_date") else {
            return []
        }
        let rows = try Row.fetchAll(
            db,
            sql: """
                SELECT id, budget_id, lifecycle_generation, target_amount_cents,
                       carried_amount_cents, source_settlement_id, reverses_settlement_id,
                       operation_id, effective_date
                FROM budget_settlements
                ORDER BY rowid
                """
        )
        return try rows.map { row in
            let sourceID: String? = row["source_settlement_id"]
            let reversesID: String? = row["reverses_settlement_id"]
            return try BudgetSettlement(
                id: row["id"],
                budgetID: row["budget_id"],
                lifecycleGeneration: row["lifecycle_generation"],
                targetAmount: Money(cents: row["target_amount_cents"]),
                carriedAmount: Money(cents: try Int64.fetchOne(db, sql: """
                    SELECT -COALESCE(SUM(p.delta_cents), 0) FROM postings p
                    JOIN budgets b ON b.id = ?
                    WHERE p.pool_id = b.pool_id AND p.settlement_id = ?
                    """, arguments: [row["budget_id"] as String, row["id"] as String]) ?? 0),
                sourceSettlementID: sourceID,
                reversesSettlementID: reversesID,
                operationID: row["operation_id"],
                effectiveDate: try decodeLocalDate(
                    row["effective_date"],
                    column: "budget_settlements.effective_date"
                )
            )
        }
    }
}

// MARK: - Write transaction

/// The synchronous SQL surface for one authorized transaction.
final class GRDBLedgerTransaction: LedgerWriteTransaction {
    private let db: Database

    init(db: Database) {
        self.db = db
    }

    func currentRevision() throws -> LedgerRevision {
        try GRDBLedgerStore.currentRevision(in: db)
    }

    func snapshot() throws -> LedgerSnapshot {
        try GRDBLedgerStore.snapshot(in: db)
    }

    func setRevision(_ revision: LedgerRevision) throws {
        try db.execute(
            sql: "UPDATE ledger_meta SET revision = ?, schema_version = ? WHERE id = 1",
            arguments: [revision.value, LedgerSchema.currentVersion]
        )
        guard db.changesCount == 1 else {
            throw InfrastructureError.ledgerDataCorrupt("ledger_meta single row could not be updated")
        }
    }

    // MARK: Idempotency / audit

    func matchesFingerprint(_ stored: String, proposed: String) -> Bool {
        if stored == proposed { return true }
        let digest = SHA256.hash(data: Data(proposed.utf8)).map { String(format: "%02x", $0) }.joined()
        return stored == "purged-sha256:" + digest
    }

    func operation(idempotencyKey: String) throws -> OperationRecord? {
        let row = try Row.fetchOne(
            db,
            sql: """
                SELECT id, command_fingerprint, idempotency_key, command_kind,
                       recorded_at, result_revision, result_summary
                FROM operations
                WHERE idempotency_key = ?
                """,
            arguments: [idempotencyKey]
        )
        guard let row else { return nil }
        let kindText: String = row["command_kind"]
        guard let kind = LedgerCommandKind(rawValue: kindText) else {
            throw InfrastructureError.ledgerDataCorrupt("unknown command kind \(kindText)")
        }
        return OperationRecord(
            id: row["id"],
            idempotencyKey: row["idempotency_key"],
            commandFingerprint: row["command_fingerprint"],
            commandKind: kind,
            recordedAt: Date(timeIntervalSince1970: row["recorded_at"]),
            resultRevision: LedgerRevision(row["result_revision"]),
            resultSummary: row["result_summary"]
        )
    }

    func insertOperation(_ operation: OperationRecord) throws {
        try db.execute(
            sql: """
                INSERT INTO operations (
                    id, command_fingerprint, idempotency_key, command_kind,
                    audit_summary, before_summary, after_summary,
                    recorded_at, result_revision, result_summary
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                """,
            arguments: [
                operation.id,
                operation.commandFingerprint,
                operation.idempotencyKey,
                operation.commandKind.rawValue,
                operation.auditSummary,
                "{}",
                "{}",
                operation.recordedAt.timeIntervalSince1970,
                operation.resultRevision.value,
                operation.resultSummary,
            ]
        )
    }

    func updateOperationResult(operationID: String, revision: LedgerRevision, summary: String) throws {
        try db.execute(
            sql: "UPDATE operations SET result_revision = ?, result_summary = ? WHERE id = ?",
            arguments: [revision.value, summary, operationID]
        )
        guard db.changesCount == 1 else {
            throw InfrastructureError.ledgerDataCorrupt("operation \(operationID) disappeared mid-transaction")
        }
    }

    // MARK: Facts

    func insertTransaction(_ transaction: Transaction) throws {
        try db.execute(
            sql: """
                INSERT INTO transactions (
                    id, type, amount_cents, occurred_at, accounting_date, recorded_at,
                    category_id, category_name_snapshot, original_expense_id, note,
                    revision, deleted_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                """,
            arguments: [
                transaction.id,
                transaction.type.rawValue,
                transaction.amount.cents,
                transaction.occurredAt.timeIntervalSince1970,
                transaction.accountingDate.iso8601,
                transaction.recordedAt.timeIntervalSince1970,
                transaction.category.categoryID,
                transaction.category.name,
                transaction.originalExpenseID,
                transaction.note,
                transaction.revision,
                transaction.deletedAt?.timeIntervalSince1970,
            ]
        )
    }

    func updateTransactionStates(_ states: [PlannedTransactionState]) throws {
        for state in states {
            try db.execute(sql: "UPDATE transactions SET deleted_at = ?, revision = revision + 1 WHERE id = ?",
                arguments: [state.deletedAt?.timeIntervalSince1970, state.id])
            guard db.changesCount == 1 else {
                throw InfrastructureError.ledgerDataCorrupt("transaction \(state.id) disappeared mid-transaction")
            }
        }
    }

    func updateTransactions(_ transactions: [Transaction]) throws {
        for transaction in transactions {
            try db.execute(sql: """
                UPDATE transactions SET amount_cents = ?, occurred_at = ?, accounting_date = ?,
                    category_id = ?, category_name_snapshot = ?, note = ?, revision = ?
                WHERE id = ? AND deleted_at IS NULL
                """, arguments: [transaction.amount.cents, transaction.occurredAt.timeIntervalSince1970,
                    transaction.accountingDate.iso8601, transaction.category.categoryID,
                    transaction.category.name, transaction.note, transaction.revision, transaction.id])
            guard db.changesCount == 1 else {
                throw InfrastructureError.ledgerDataCorrupt("live transaction \(transaction.id) disappeared mid-transaction")
            }
        }
    }

    func replaceExpenseBudgetLinks(_ replacements: [PlannedExpenseLinksReplacement], operationID: String) throws {
        for replacement in replacements {
            try db.execute(sql: "DELETE FROM expense_budget_links WHERE expense_id = ?", arguments: [replacement.expenseID])
            try insertExpenseBudgetLinks(replacement.links, operationID: operationID)
        }
    }

    func insertExpenseBudgetLinks(_ links: [ExpenseBudgetLink], operationID: String) throws {
        for link in links {
            try db.execute(
                sql: """
                    INSERT INTO expense_budget_links (
                        expense_id, budget_id, deducted_amount_cents, operation_id
                    ) VALUES (?, ?, ?, ?)
                    """,
                arguments: [link.expenseID, link.budgetID, link.deductedAmount.cents, operationID]
            )
        }
    }

    func replaceIncomeAllocations(_ replacements: [PlannedIncomeAllocationsReplacement]) throws {
        for replacement in replacements {
            try db.execute(sql: "DELETE FROM income_allocations WHERE income_id = ?", arguments: [replacement.incomeID])
            try insertIncomeAllocations(replacement.allocations)
        }
    }

    func insertIncomeAllocations(_ allocations: [IncomeAllocation]) throws {
        for allocation in allocations {
            try db.execute(
                sql: """
                    INSERT INTO income_allocations (income_id, target_pool, amount_cents)
                    VALUES (?, ?, ?)
                    """,
                arguments: [allocation.incomeID, allocation.poolID, allocation.amount.cents]
            )
        }
    }

    func insertPostings(_ postings: [PlannedPosting], operationID: String, recordedAt: Date) throws {
        for planned in postings {
            try db.execute(
                sql: """
                    INSERT INTO postings (
                        id, operation_id, pool_id, delta_cents, effective_date,
                        reverses_posting_id, settlement_id, created_at
                    ) VALUES (?, ?, ?, ?, ?, NULL, ?, ?)
                    """,
                arguments: [
                    "posting-\(UUID().uuidString)",
                    operationID,
                    planned.poolID,
                    planned.delta.cents,
                    planned.effectiveDate.iso8601,
                    planned.settlementID,
                    recordedAt.timeIntervalSince1970,
                ]
            )
        }
    }

    // MARK: Provenance (P4)

    func insertProvenance(
        lots: [PlannedLot],
        movements: [PlannedMovement],
        operationID: String,
        recordedAt: Date
    ) throws {
        // A plan's deficit placeholders (`expense-gap-0`, …) are deterministic and
        // therefore collide across operations of the same kind. Stamp the committed
        // operation id onto every *new* gap so each gap is globally unique and later
        // fills reference the right one. Existing gap ids are left untouched.
        var newGapIDs: [String: String] = [:]
        for planned in movements where planned.kind == .deficit && planned.amount.isPositive {
            guard let placeholder = planned.deficitID else {
                throw InfrastructureError.ledgerDataCorrupt("planned deficit has no deficitID")
            }
            if newGapIDs[placeholder] == nil {
                newGapIDs[placeholder] = "deficit-\(operationID)-\(newGapIDs.count)"
            }
        }
        func mappedDeficitID(_ id: String?) -> String? {
            guard let id else { return nil }
            return newGapIDs[id] ?? id
        }

        // Lots first: a child lot may reference an earlier planned lot, and the
        // `parent_lot_id` foreign key is immediate, so parents must be inserted
        // before their children (the planner guarantees that order).
        var lotIDByIndex: [String] = []
        lotIDByIndex.reserveCapacity(lots.count)
        for planned in lots {
            let lotID = "lot-\(UUID().uuidString)"
            let parentID: String?
            switch planned.parentLot {
            case .none:
                parentID = nil
            case .existing(let id):
                parentID = id
            case .planned(let index):
                guard index >= 0, index < lotIDByIndex.count else {
                    throw InfrastructureError.ledgerDataCorrupt(
                        "planned lot parent index \(index) is not inserted yet"
                    )
                }
                parentID = lotIDByIndex[index]
            }
            let originOperationID = planned.inheritOriginOperationID ?? operationID
            try db.execute(
                sql: """
                    INSERT INTO fund_lots (
                        id, pool_id, original_amount_cents, origin_operation_id,
                        parent_lot_id, settlement_id, issued_on
                    ) VALUES (?, ?, ?, ?, ?, ?, ?)
                    """,
                arguments: [
                    lotID,
                    planned.poolID,
                    planned.originalAmount.cents,
                    originOperationID,
                    parentID,
                    planned.settlementID,
                    planned.issuedOn.iso8601,
                ]
            )
            lotIDByIndex.append(lotID)
        }

        var movementIDByIndex: [String] = []
        movementIDByIndex.reserveCapacity(movements.count)

        func resolveMovement(_ reference: MovementRef?) throws -> String? {
            switch reference {
            case .none:
                return nil
            case .existing(let id):
                return id
            case .planned(let index):
                guard index >= 0, index < movementIDByIndex.count else {
                    throw InfrastructureError.ledgerDataCorrupt(
                        "planned movement reference \(index) is not inserted yet"
                    )
                }
                return movementIDByIndex[index]
            }
        }

        for planned in movements {
            let movementID = "movement-\(UUID().uuidString)"
            let lotID: String?
            switch planned.lot {
            case .none:
                lotID = nil
            case .existing(let id):
                lotID = id
            case .planned(let index):
                guard index >= 0, index < lotIDByIndex.count else {
                    throw InfrastructureError.ledgerDataCorrupt(
                        "planned movement lot index \(index) is out of range"
                    )
                }
                lotID = lotIDByIndex[index]
            }
            let sourceID = try resolveMovement(planned.sourceMovement)
            let reversesID = try resolveMovement(planned.reversesMovement)
            try db.execute(
                sql: """
                    INSERT INTO lot_movements (
                        id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date,
                        posting_id, source_movement_id, reverses_movement_id,
                        consumed_expense_id, deficit_id
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, ?, ?)
                    """,
                arguments: [
                    movementID,
                    lotID,
                    planned.poolID,
                    operationID,
                    planned.kind.rawValue,
                    planned.amount.cents,
                    planned.effectiveDate.iso8601,
                    sourceID,
                    reversesID,
                    planned.consumedExpenseID,
                    mappedDeficitID(planned.deficitID),
                ]
            )
            movementIDByIndex.append(movementID)
        }
    }

    // MARK: Budgets

    func createBudget(_ creation: PlannedBudgetCreation, operationID: String, recordedAt: Date) throws {
        // The budget <-> pool foreign keys are DEFERRABLE INITIALLY DEFERRED, so the
        // cycical pair can be inserted in either order inside this one transaction.
        try db.execute(
            sql: "INSERT INTO pools (id, kind, budget_id) VALUES (?, 'budget', ?)",
            arguments: [creation.pool.id, creation.pool.budgetID]
        )
        try db.execute(
            sql: """
                INSERT INTO budgets (
                    id, name, pool_id, start_date, end_date, status,
                    lifecycle_generation, deleted_at, created_at, updated_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, NULL, ?, ?)
                """,
            arguments: [
                creation.budget.id,
                creation.budget.name,
                creation.budget.poolID,
                creation.budget.startDate.iso8601,
                creation.budget.endDate.iso8601,
                creation.budget.status.rawValue,
                creation.budget.lifecycleGeneration,
                recordedAt.timeIntervalSince1970,
                recordedAt.timeIntervalSince1970,
            ]
        )
        try insertBudgetChange(
            budgetID: creation.budget.id,
            before: nil,
            after: BudgetChangePayload(
                name: creation.budget.name,
                endDate: creation.budget.endDate.iso8601,
                amountDelta: creation.initialAmount.cents
            ),
            note: "create",
            changedAt: recordedAt,
            operationID: operationID
        )
    }

    func adjustBudget(_ adjustment: PlannedBudgetAdjustment, operationID: String, recordedAt: Date) throws {
        try db.execute(
            sql: "UPDATE budgets SET name = ?, end_date = ?, updated_at = ? WHERE id = ?",
            arguments: [
                adjustment.newName,
                adjustment.newEndDate.iso8601,
                recordedAt.timeIntervalSince1970,
                adjustment.budgetID,
            ]
        )
        guard db.changesCount == 1 else {
            throw InfrastructureError.ledgerDataCorrupt("budget \(adjustment.budgetID) disappeared mid-transaction")
        }
        try insertBudgetChange(
            budgetID: adjustment.budgetID,
            before: BudgetChangePayload(
                name: adjustment.previousName,
                endDate: adjustment.previousEndDate.iso8601,
                amountDelta: 0
            ),
            after: BudgetChangePayload(
                name: adjustment.newName,
                endDate: adjustment.newEndDate.iso8601,
                amountDelta: adjustment.amountDelta.cents
            ),
            note: adjustment.note,
            changedAt: recordedAt,
            operationID: operationID
        )
    }

    private func insertBudgetChange(
        budgetID: String,
        before: BudgetChangePayload?,
        after: BudgetChangePayload,
        note: String?,
        changedAt: Date,
        operationID: String
    ) throws {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let beforeText = try before.map { String(decoding: try encoder.encode($0), as: UTF8.self) }
        let afterText = String(decoding: try encoder.encode(after), as: UTF8.self)
        try db.execute(
            sql: """
                INSERT INTO budget_changes (
                    id, budget_id, before_value, after_value, note, changed_at, operation_id
                ) VALUES (?, ?, ?, ?, ?, ?, ?)
                """,
            arguments: [
                "budget-change-\(UUID().uuidString)",
                budgetID,
                beforeText,
                afterText,
                note,
                changedAt.timeIntervalSince1970,
                operationID,
            ]
        )
    }

    // MARK: Budget lifecycle & settlements (P5)

    func updateBudgetLifecycle(
        _ lifecycle: PlannedBudgetLifecycle,
        operationID: String,
        recordedAt: Date
    ) throws {
        try db.execute(
            sql: """
                UPDATE budgets
                SET name = ?, end_date = ?, status = ?, lifecycle_generation = ?, deleted_at = ?, updated_at = ?
                WHERE id = ?
                """,
            arguments: [
                lifecycle.newName,
                lifecycle.newEndDate.iso8601,
                lifecycle.status.rawValue,
                lifecycle.lifecycleGeneration,
                lifecycle.status == .deleted ? recordedAt.timeIntervalSince1970 : nil,
                recordedAt.timeIntervalSince1970,
                lifecycle.budgetID,
            ]
        )
        guard db.changesCount == 1 else {
            throw InfrastructureError.ledgerDataCorrupt(
                "budget \(lifecycle.budgetID) disappeared mid-transaction"
            )
        }
        try insertBudgetChange(
            budgetID: lifecycle.budgetID,
            before: BudgetChangePayload(
                name: lifecycle.previousName,
                endDate: lifecycle.previousEndDate.iso8601,
                amountDelta: 0
            ),
            after: BudgetChangePayload(
                name: lifecycle.newName,
                endDate: lifecycle.newEndDate.iso8601,
                amountDelta: 0
            ),
            note: lifecycle.note ?? "lifecycle:\(lifecycle.status.rawValue):g\(lifecycle.lifecycleGeneration)",
            changedAt: recordedAt,
            operationID: operationID
        )
    }

    func insertSettlements(
        _ creations: [PlannedSettlementCreation],
        operationID: String,
        recordedAt: Date
    ) throws {
        for creation in creations {
            try db.execute(
                sql: """
                    INSERT INTO budget_settlements (
                        id, budget_id, lifecycle_generation, target_amount_cents,
                        carried_amount_cents, source_settlement_id, reverses_settlement_id,
                        operation_id, created_at, effective_date
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                arguments: [
                    creation.id,
                    creation.budgetID,
                    creation.lifecycleGeneration,
                    creation.targetAmount.cents,
                    creation.carriedAmount.cents,
                    creation.sourceSettlementID,
                    creation.reversesSettlementID,
                    operationID,
                    recordedAt.timeIntervalSince1970,
                    creation.effectiveDate.iso8601,
                ]
            )
        }
    }

    func updateSettlements(_ updates: [PlannedSettlementUpdate]) throws {
        for update in updates {
            try db.execute(
                sql: """
                    UPDATE budget_settlements
                    SET target_amount_cents = ?, carried_amount_cents = ?
                    WHERE id = ?
                    """,
                arguments: [update.targetAmount.cents, update.carriedAmount.cents, update.id]
            )
            guard db.changesCount == 1 else {
                throw InfrastructureError.ledgerDataCorrupt(
                    "settlement \(update.id) disappeared mid-transaction"
                )
            }
        }
    }

    // MARK: Categories

    func insertCategory(_ category: CategoryDefinition, recordedAt: Date) throws {
        try db.execute(
            sql: """
                INSERT INTO categories (id, name, icon, deleted_at, created_at, updated_at)
                VALUES (?, ?, ?, ?, ?, ?)
                """,
            arguments: [
                category.id,
                category.name,
                category.icon,
                category.deletedAt?.timeIntervalSince1970,
                recordedAt.timeIntervalSince1970,
                recordedAt.timeIntervalSince1970,
            ]
        )
    }

    func updateCategory(_ category: CategoryDefinition, recordedAt: Date) throws {
        try db.execute(
            sql: "UPDATE categories SET name = ?, icon = ?, deleted_at = ?, updated_at = ? WHERE id = ?",
            arguments: [
                category.name,
                category.icon,
                category.deletedAt?.timeIntervalSince1970,
                recordedAt.timeIntervalSince1970,
                category.id,
            ]
        )
        guard db.changesCount == 1 else {
            throw InfrastructureError.ledgerDataCorrupt("category \(category.id) disappeared mid-transaction")
        }
    }

    func insertTrashGroups(_ groups: [TrashGroup]) throws {
        for group in groups {
            let json = String(decoding: try JSONEncoder().encode(group.members), as: UTF8.self)
            try db.execute(sql: "INSERT INTO trash_groups (group_id, member_refs, deleted_at, purge_after) VALUES (?, ?, ?, ?)",
                arguments: [group.id, json, group.deletedAt.timeIntervalSince1970,
                            group.purgeAfter.timeIntervalSince1970])
        }
    }

    /// Permanent deletion leaves the numeric/reference stubs needed by the lot
    /// DAG. It never appends postings or movements and cannot move funds again.
    func purgeMembers(_ members: [TrashMember]) throws {
        guard !members.isEmpty else { return }
        for member in members {
            switch member.kind {
            case .transaction:
                try db.execute(sql: "UPDATE transactions SET note = NULL, category_id = NULL, category_name_snapshot = NULL WHERE id = ? AND deleted_at IS NOT NULL", arguments: [member.id])
            case .budget:
                try db.execute(sql: "UPDATE budgets SET name = '已永久删除预算' WHERE id = ? AND status = 'deleted'", arguments: [member.id])
                guard db.changesCount == 1 else {
                    throw InfrastructureError.ledgerDataCorrupt("purge target is no longer deleted: \(member.id)")
                }
                for row in try Row.fetchAll(db, sql: "SELECT id, before_value, after_value FROM budget_changes WHERE budget_id = ?", arguments: [member.id]) {
                    let id: String = row["id"]
                    let before: String? = row["before_value"], after: String? = row["after_value"]
                    try db.execute(sql: "UPDATE budget_changes SET before_value = ?, after_value = ?, note = NULL WHERE id = ?",
                        arguments: [try scrubPersonalFields(before), try scrubPersonalFields(after), id])
                }
            case .category:
                try db.execute(sql: "UPDATE categories SET name = '已永久删除分类', icon = NULL WHERE id = ? AND deleted_at IS NOT NULL", arguments: [member.id])
            }
            guard db.changesCount == 1 || member.kind == .budget else {
                throw InfrastructureError.ledgerDataCorrupt("purge target is no longer deleted: \(member.id)")
            }
        }
        let ids = Set(members.map(\.id))
        for row in try Row.fetchAll(db, sql: "SELECT id, command_fingerprint, audit_summary, before_summary, after_summary FROM operations") {
            let id: String = row["id"], fingerprint: String = row["command_fingerprint"]
            let audit: String? = row["audit_summary"], before: String? = row["before_summary"], after: String? = row["after_summary"]
            let refers = ids.contains { target in
                fingerprint.contains("\(target.utf8.count):\(target)") || (audit?.contains("\"\(target)\"") ?? false)
            }
            guard refers else { continue }
            let hashed = fingerprint.hasPrefix("purged-sha256:") ? fingerprint : "purged-sha256:" + SHA256.hash(data: Data(fingerprint.utf8)).map { String(format: "%02x", $0) }.joined()
            try db.execute(sql: "UPDATE operations SET command_fingerprint = ?, audit_summary = ?, before_summary = ?, after_summary = ? WHERE id = ?",
                arguments: [hashed, try scrubPersonalFields(audit), try scrubPersonalFields(before), try scrubPersonalFields(after), id])
        }
    }

    private func scrubPersonalFields(_ json: String?) throws -> String? {
        guard let json else { return nil }
        func scrub(_ value: Any) -> Any {
            if let array = value as? [Any] { return array.map(scrub) }
            if let object = value as? [String: Any] {
                var output: [String: Any] = [:]
                for (key, item) in object where !["note", "name", "categoryNameSnapshot", "category_name_snapshot", "icon"].contains(key) {
                    output[key] = scrub(item)
                }
                return output
            }
            return value
        }
        let object = try JSONSerialization.jsonObject(with: Data(json.utf8))
        return String(decoding: try JSONSerialization.data(withJSONObject: scrub(object), options: [.sortedKeys]), as: UTF8.self)
    }

    func deleteTrashGroups(_ ids: [String]) throws {
        for id in ids {
            try db.execute(sql: "DELETE FROM trash_groups WHERE group_id = ?", arguments: [id])
            guard db.changesCount == 1 else {
                throw InfrastructureError.ledgerDataCorrupt("trash group \(id) disappeared mid-transaction")
            }
        }
    }
}

/// Minimal JSON audit payload stored on `budget_changes`.
struct BudgetChangePayload: Codable, Sendable {
    let name: String
    let endDate: String
    let amountDelta: Int64
}
