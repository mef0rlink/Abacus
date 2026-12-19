package com.abacus.data.storage

import com.abacus.core.domain.FundLot
import com.abacus.core.domain.LegacyLedger
import com.abacus.core.domain.LegacyOperation
import com.abacus.core.domain.LotMovement
import com.abacus.core.domain.ProvenanceBackfill
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

/**
 * P4 backfill migration: rebuilds `fund_lots` and `lot_movements` for a P0–P3
 * encrypted ledger that only has postings.
 *
 * Atomic (runs inside [LedgerSchema.migrate]'s `immediateTransaction`) and
 * re-entrant (verifies existing provenance before skipping).
 */
internal object ProvenanceMigration {
    private val lenientJson = Json { ignoreUnknownKeys = true }

    @Serializable
    private data class SummaryPayload(
        val createdTransactionIDs: List<String>? = null,
    )

    fun run(db: SqlCipherDatabase) {
        val existingLots = db.query("SELECT COUNT(*) FROM fund_lots") { cursor ->
            if (cursor.moveToFirst()) cursor.getInt(0) else 0
        }
        val existingMovements = db.query("SELECT COUNT(*) FROM lot_movements") { cursor ->
            if (cursor.moveToFirst()) cursor.getInt(0) else 0
        }

        if (existingLots > 0 || existingMovements > 0) {
            val snapshot = SqlCipherLedgerStore.fetchSnapshot(db)
            ProvenanceBackfill.validateExisting(snapshot)
            return
        }

        val postingCount = db.query("SELECT COUNT(*) FROM postings") { cursor ->
            if (cursor.moveToFirst()) cursor.getInt(0) else 0
        }
        if (postingCount <= 0) {
            return
        }

        val ledger = loadLegacy(db)
        val (lots, movements) = ProvenanceBackfill.rebuild(ledger)
        insert(lots = lots, movements = movements, db = db)

        val snapshot = SqlCipherLedgerStore.fetchSnapshot(db)
        ProvenanceBackfill.validateExisting(snapshot)
    }

    private fun loadLegacy(db: SqlCipherDatabase): LegacyLedger {
        val operations = db.query(
            """
            SELECT rowid, id, command_kind, recorded_at, result_revision, result_summary
            FROM operations
            ORDER BY result_revision, rowid
            """.trimIndent(),
        ) { cursor ->
            val list = ArrayList<LegacyOperation>()
            while (cursor.moveToNext()) {
                val id = cursor.getString(1)
                val kind = cursor.getString(2)
                val recordedAt = cursor.getDouble(3).toInstantFromEpochSeconds("operations.recorded_at")
                val resultRevision = cursor.getLong(4)
                val summaryText = cursor.getString(5)
                val created = runCatching {
                    lenientJson.decodeFromString<SummaryPayload>(summaryText).createdTransactionIDs.orEmpty()
                }.getOrDefault(emptyList())
                list.add(
                    LegacyOperation(
                        id = id,
                        kindWireName = kind,
                        recordedAt = recordedAt,
                        resultRevision = resultRevision,
                        createdTransactionIds = created,
                    ),
                )
            }
            list
        }

        return LegacyLedger(
            operations = operations,
            transactions = SqlCipherLedgerStore.fetchTransactions(db),
            links = SqlCipherLedgerStore.fetchLinks(db),
            postings = SqlCipherLedgerStore.fetchPostings(db),
            budgets = SqlCipherLedgerStore.fetchBudgets(db, includeDeleted = true),
            pools = SqlCipherLedgerStore.fetchPools(db),
        )
    }

    private fun insert(
        lots: List<FundLot>,
        movements: List<LotMovement>,
        db: SqlCipherDatabase,
    ) {
        for (lot in lots) {
            db.execute(
                """
                INSERT INTO fund_lots (
                    id, pool_id, original_amount_cents, origin_operation_id,
                    parent_lot_id, settlement_id, issued_on
                ) VALUES (?, ?, ?, ?, ?, ?, ?)
                """.trimIndent(),
                arrayOf<Any?>(
                    lot.id,
                    lot.poolId,
                    lot.originalAmount.cents,
                    lot.originOperationId,
                    lot.parentLotId,
                    lot.settlementId,
                    lot.issuedOn.iso8601,
                ),
            )
        }
        for (movement in movements) {
            db.execute(
                """
                INSERT INTO lot_movements (
                    id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date,
                    posting_id, source_movement_id, reverses_movement_id,
                    consumed_expense_id, deficit_id
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                """.trimIndent(),
                arrayOf<Any?>(
                    movement.id,
                    movement.lotId,
                    movement.poolId,
                    movement.operationId,
                    movement.kind.wireName,
                    movement.amount.cents,
                    movement.effectiveDate.iso8601,
                    movement.postingId,
                    movement.sourceMovementId,
                    movement.reversesMovementId,
                    movement.consumedExpenseId,
                    movement.deficitId,
                ),
            )
        }
    }
}
