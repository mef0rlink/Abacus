import AbacusCore
import Foundation
import GRDB

/// P4 backfill migration: rebuild `fund_lots` and `lot_movements` for a P0–P3
/// encrypted ledger that only has postings.
///
/// It is atomic (runs inside the GRDB migration transaction), re-entrant (it
/// verifies and skips when provenance already exists) and never merges every
/// balance into one fake root: it replays each operation through the same pure
/// engine the live planner uses, so original per-operation provenance and deficits
/// are reconstructed. A ledger whose operations cannot be reliably mapped — or a
/// file whose existing provenance is partial or inconsistent — is rejected.
enum ProvenanceMigration {
    static func run(_ db: Database) throws {
        let existingLots = try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM fund_lots") ?? 0
        let existingMovements = try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM lot_movements") ?? 0

        if existingLots > 0 || existingMovements > 0 {
            // Provenance already exists. Never skip just because *some* lot rows
            // are present: a partial or illegal provenance must be rejected, not
            // silently trusted. The validator rejects duplicate ids, dangling
            // references, cycles, invalid signs, over-releases and negative derived
            // values, and the pool-consistency check rejects a balance mismatch.
            let snapshot = try GRDBLedgerStore.snapshot(in: db)
            try ProvenanceBackfill.validateExisting(snapshot)
            return
        }

        let postingCount = try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM postings") ?? 0
        guard postingCount > 0 else {
            // Brand-new ledger: nothing to backfill.
            return
        }

        let ledger = try loadLegacy(db)
        let rebuilt = try ProvenanceBackfill.rebuild(ledger)
        try insert(lots: rebuilt.lots, movements: rebuilt.movements, db: db)

        // The inserted provenance must conserve every pool exactly before the
        // migration is allowed to commit its identifier and schema version.
        let snapshot = try GRDBLedgerStore.snapshot(in: db)
        try ProvenanceBackfill.validateExisting(snapshot)
    }

    // MARK: - Legacy read

    private struct SummaryPayload: Codable {
        let createdTransactionIDs: [String]?
    }

    private static func loadLegacy(_ db: Database) throws -> LegacyLedger {
        // Explicit persisted write order: `result_revision` first (the revision the
        // operation produced), then `rowid`. Never `recorded_at`/`accounting_date`,
        // so a backdated entry cannot be replayed before earlier writes.
        let operationRows = try Row.fetchAll(
            db,
            sql: """
                SELECT rowid, id, command_kind, recorded_at, result_revision, result_summary
                FROM operations
                ORDER BY result_revision, rowid
                """
        )
        let operations = try operationRows.map { row -> LegacyOperation in
            let summaryText: String = row["result_summary"]
            var created: [String] = []
            if let data = summaryText.data(using: .utf8),
               let payload = try? JSONDecoder().decode(SummaryPayload.self, from: data) {
                created = payload.createdTransactionIDs ?? []
            }
            return LegacyOperation(
                id: row["id"],
                kindRaw: row["command_kind"],
                recordedAt: Date(timeIntervalSince1970: row["recorded_at"]),
                resultRevision: row["result_revision"],
                createdTransactionIDs: created
            )
        }

        return LegacyLedger(
            operations: operations,
            transactions: try GRDBLedgerStore.fetchTransactions(db),
            links: try GRDBLedgerStore.fetchLinks(db),
            postings: try GRDBLedgerStore.fetchPostings(db),
            budgets: try GRDBLedgerStore.fetchBudgets(db, includeDeleted: true),
            pools: try GRDBLedgerStore.fetchPools(db)
        )
    }

    // MARK: - Insert

    private static func insert(lots: [FundLot], movements: [LotMovement], db: Database) throws {
        for lot in lots {
            try db.execute(
                sql: """
                    INSERT INTO fund_lots (
                        id, pool_id, original_amount_cents, origin_operation_id,
                        parent_lot_id, settlement_id, issued_on
                    ) VALUES (?, ?, ?, ?, ?, ?, ?)
                    """,
                arguments: [
                    lot.id,
                    lot.poolID,
                    lot.originalAmount.cents,
                    lot.originOperationID,
                    lot.parentLotID,
                    lot.settlementID,
                    lot.issuedOn.iso8601,
                ]
            )
        }
        for movement in movements {
            try db.execute(
                sql: """
                    INSERT INTO lot_movements (
                        id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date,
                        posting_id, source_movement_id, reverses_movement_id,
                        consumed_expense_id, deficit_id
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                arguments: [
                    movement.id,
                    movement.lotID,
                    movement.poolID,
                    movement.operationID,
                    movement.kind.rawValue,
                    movement.amount.cents,
                    movement.effectiveDate.iso8601,
                    movement.postingID,
                    movement.sourceMovementID,
                    movement.reversesMovementID,
                    movement.consumedExpenseID,
                    movement.deficitID,
                ]
            )
        }
    }
}
