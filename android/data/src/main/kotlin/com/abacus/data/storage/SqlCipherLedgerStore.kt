package com.abacus.data.storage

import android.database.Cursor
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerStorePort
import com.abacus.core.application.LedgerWriteAuthorization
import com.abacus.core.application.LedgerWriteTransaction
import com.abacus.core.application.OperationRecord
import com.abacus.core.application.PoolBalance
import com.abacus.core.domain.Budget
import com.abacus.core.domain.BudgetSettlement
import com.abacus.core.domain.BudgetStatus
import com.abacus.core.domain.CategoryDefinition
import com.abacus.core.domain.CategorySnapshot
import com.abacus.core.domain.ExpenseBudgetLink
import com.abacus.core.domain.FundLot
import com.abacus.core.domain.IncomeAllocation
import com.abacus.core.domain.IncomeRecoveryAudit
import com.abacus.core.domain.LedgerCommandKind
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerRevision
import com.abacus.core.domain.LedgerSnapshot
import com.abacus.core.domain.LotMovement
import com.abacus.core.domain.LotMovementKind
import com.abacus.core.domain.LotRef
import com.abacus.core.domain.Money
import com.abacus.core.domain.MovementRef
import com.abacus.core.domain.PlannedBudgetAdjustment
import com.abacus.core.domain.PlannedBudgetCreation
import com.abacus.core.domain.PlannedBudgetLifecycle
import com.abacus.core.domain.PlannedExpenseLinksReplacement
import com.abacus.core.domain.PlannedIncomeAllocationsReplacement
import com.abacus.core.domain.PlannedLot
import com.abacus.core.domain.PlannedMovement
import com.abacus.core.domain.PlannedPosting
import com.abacus.core.domain.PlannedSettlementCreation
import com.abacus.core.domain.PlannedSettlementUpdate
import com.abacus.core.domain.PlannedTransactionState
import com.abacus.core.domain.Pool
import com.abacus.core.domain.PoolKind
import com.abacus.core.domain.Posting
import com.abacus.core.domain.Transaction
import com.abacus.core.domain.TransactionType
import com.abacus.core.domain.TrashGroup
import com.abacus.core.domain.TrashMember
import java.io.Closeable
import java.io.File
import java.security.MessageDigest
import java.time.Instant
import java.util.UUID
import kotlin.math.abs
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject

/**
 * Real SQLCipher-backed implementation of [LedgerStorePort].
 */
class SqlCipherLedgerStore(
    val database: SqlCipherDatabase,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    runMigration: Boolean = true,
) : LedgerStorePort, Closeable {

    init {
        if (runMigration) {
            LedgerSchema.migrate(database)
        }
    }

    private inline fun <T> guardClosed(block: () -> T): T =
        try {
            block()
        } catch (e: IllegalStateException) {
            if (e.message?.contains("closed", ignoreCase = true) == true) {
                throw LedgerCoordinatorError.DatabaseLocked
            }
            throw e
        }

    override suspend fun currentRevision(): LedgerRevision =
        withContext(ioDispatcher) {
            guardClosed { fetchCurrentRevision(database) }
        }

    override suspend fun readSnapshot(): LedgerSnapshot =
        withContext(ioDispatcher) {
            guardClosed {
                database.readConsistent {
                    fetchSnapshot(this)
                }
            }
        }

    override suspend fun readCategories(includeDeleted: Boolean): List<CategoryDefinition> =
        withContext(ioDispatcher) {
            guardClosed { fetchCategories(database, includeDeleted = includeDeleted) }
        }

    override suspend fun readBudgets(includeDeleted: Boolean): List<Budget> =
        withContext(ioDispatcher) {
            guardClosed { fetchBudgets(database, includeDeleted = includeDeleted) }
        }

    override suspend fun readTransactions(): List<Transaction> =
        withContext(ioDispatcher) {
            guardClosed { fetchTransactions(database) }
        }

    override suspend fun poolBalances(): List<PoolBalance> =
        withContext(ioDispatcher) {
            guardClosed {
                database.query(
                    """
                    SELECT p.id, p.kind, COALESCE(SUM(po.delta_cents), 0) AS balance
                    FROM pools p
                    LEFT JOIN postings po ON po.pool_id = p.id
                    GROUP BY p.id, p.kind
                    ORDER BY p.id
                    """.trimIndent(),
                ) { cursor ->
                    val result = mutableListOf<PoolBalance>()
                    while (cursor.moveToNext()) {
                        val poolId = cursor.getString(0)
                        val kindWire = cursor.getString(1)
                        val kind = PoolKind.entries.firstOrNull { it.wireName == kindWire }
                            ?: throw LedgerDataCorruptException("unknown pool kind $kindWire")
                        val balanceCents = cursor.getLong(2)
                        result += PoolBalance(
                            poolId = poolId,
                            kind = kind,
                            balance = Money(balanceCents),
                        )
                    }
                    result
                }
            }
        }

    override suspend fun <T> performWrite(
        authorizedBy: LedgerWriteAuthorization,
        body: (LedgerWriteTransaction) -> T,
    ): T =
        withContext(ioDispatcher) {
            guardClosed {
                // Capability is compile-time proof from LedgerCoordinator.
                database.immediateTransaction {
                    body(SqlCipherLedgerTransaction(this))
                }
            }
        }

    override suspend fun businessTableCounts(): Map<String, Int> =
        withContext(ioDispatcher) {
            guardClosed {
                database.readConsistent {
                    val counts = LinkedHashMap<String, Int>(BUSINESS_TABLES.size)
                    for (table in BUSINESS_TABLES) {
                        counts[table] = query("SELECT COUNT(*) FROM $table") { cursor ->
                            if (cursor.moveToFirst()) cursor.getInt(0) else 0
                        }
                    }
                    counts
                }
            }
        }

    override suspend fun postingDeltaSum(): Money =
        withContext(ioDispatcher) {
            guardClosed {
                database.query("SELECT COALESCE(SUM(delta_cents), 0) FROM postings") { cursor ->
                    val total = if (cursor.moveToFirst()) cursor.getLong(0) else 0L
                    Money(total)
                }
            }
        }

    internal suspend fun fetchOperationAuditSummary(operationId: String): String? =
        withContext(ioDispatcher) {
            database.query(
                "SELECT audit_summary FROM operations WHERE id = ?",
                arrayOf(operationId),
            ) { cursor ->
                if (cursor.moveToFirst()) cursor.getStringOrNull(0) else null
            }
        }

    override fun close() {
        database.close()
    }

    companion object {
        val BUSINESS_TABLES: List<String> = listOf(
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
        )

        private val compactJson = Json {
            encodeDefaults = true
            ignoreUnknownKeys = true
        }

        fun open(
            file: File,
            passphrase: ByteArray,
            create: Boolean = true,
            enableWal: Boolean = true,
            ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
            runMigration: Boolean = true,
        ): SqlCipherLedgerStore {
            val db = SqlCipherDatabase.open(
                file = file,
                passphrase = passphrase,
                create = create,
                enableWal = enableWal,
            )
            return try {
                SqlCipherLedgerStore(db, ioDispatcher = ioDispatcher, runMigration = runMigration)
            } catch (t: Throwable) {
                runCatching { db.close() }
                throw t
            }
        }

        internal fun fetchCurrentRevision(db: SqlCipherDatabase): LedgerRevision =
            db.query("SELECT revision FROM ledger_meta WHERE id = 1") { cursor ->
                if (!cursor.moveToFirst()) {
                    throw LedgerDataCorruptException("ledger_meta single row is missing")
                }
                LedgerRevision(cursor.getLong(0))
            }

        internal fun fetchSnapshot(db: SqlCipherDatabase): LedgerSnapshot {
            val bindings = fetchOperationBindings(db)
            return LedgerSnapshot(
                revision = fetchCurrentRevision(db),
                pools = fetchPools(db),
                budgets = fetchBudgets(db, includeDeleted = true),
                categories = fetchCategories(db, includeDeleted = true),
                transactions = fetchTransactions(db),
                expenseBudgetLinks = fetchLinks(db),
                postings = fetchPostings(db),
                lots = fetchLots(db),
                movements = fetchMovements(db),
                settlements = fetchSettlements(db),
                trashGroups = fetchTrashGroups(db),
                incomeAllocations = fetchIncomeAllocations(db),
                operationKinds = bindings.kinds,
                incomeOperationIds = bindings.incomeOperationIds,
                incomeRetractions = bindings.incomeRetractions,
                transactionOperationIds = bindings.transactionOperationIds,
            )
        }

        internal fun fetchOperationKinds(db: SqlCipherDatabase): Map<String, LedgerCommandKind> =
            fetchOperationBindings(db).kinds

        internal data class OperationBindings(
            val kinds: Map<String, LedgerCommandKind>,
            val transactionOperationIds: Map<String, String>,
            val incomeOperationIds: Map<String, List<String>>,
            val incomeRetractions: Map<String, Money>,
        )

        internal fun fetchOperationBindings(db: SqlCipherDatabase): OperationBindings {
            val kinds = LinkedHashMap<String, LedgerCommandKind>()
            val transactionIds = LinkedHashMap<String, String>()
            val incomeIds = LinkedHashMap<String, MutableList<String>>()
            val retractions = LinkedHashMap<String, Money>()
            db.query("SELECT id, command_kind, result_summary, audit_summary FROM operations ORDER BY rowid") { cursor ->
                while (cursor.moveToNext()) {
                    val id = cursor.getString(0)
                    val kindWire = cursor.getString(1)
                    val kind = LedgerCommandKind.fromWireName(kindWire)
                        ?: throw LedgerDataCorruptException("unknown command kind $kindWire")
                    kinds[id] = kind

                    val resultJson = cursor.getString(2)
                    val summary = compactJson.decodeFromString<OperationResultSummaryPayload>(resultJson)
                    for (txId in summary.createdTransactionIDs) {
                        transactionIds[txId] = id
                        if (kind == LedgerCommandKind.RECORD_INCOME) {
                            incomeIds.getOrPut(txId) { mutableListOf() }.add(id)
                        }
                    }

                    val auditJson = cursor.getStringOrNull(3)?.takeIf { it.isNotBlank() } ?: "{}"
                    val audit = compactJson.decodeFromString<OperationAuditBindingsPayload>(auditJson)
                    for (txId in audit.fundingTransactionIDs) {
                        transactionIds[txId] = id
                        incomeIds.getOrPut(txId) { mutableListOf() }.add(id)
                    }
                    for (recovery in audit.incomeRecoveries) {
                        retractions[recovery.rootLotId] =
                            (retractions[recovery.rootLotId] ?: Money.ZERO).plusExact(recovery.amount)
                    }
                }
            }
            return OperationBindings(
                kinds = kinds,
                transactionOperationIds = transactionIds,
                incomeOperationIds = incomeIds,
                incomeRetractions = retractions,
            )
        }

        internal fun fetchIncomeAllocations(db: SqlCipherDatabase): List<IncomeAllocation> =
            db.query(
                "SELECT income_id, target_pool, amount_cents FROM income_allocations ORDER BY income_id, target_pool",
            ) { cursor ->
                val result = mutableListOf<IncomeAllocation>()
                while (cursor.moveToNext()) {
                    result += IncomeAllocation(
                        incomeId = cursor.getString(0),
                        poolId = cursor.getString(1),
                        amount = Money(cursor.getLong(2)),
                    )
                }
                result
            }

        internal fun fetchTrashGroups(db: SqlCipherDatabase): List<TrashGroup> =
            db.query(
                "SELECT group_id, member_refs, deleted_at, purge_after FROM trash_groups ORDER BY deleted_at, group_id",
            ) { cursor ->
                val result = mutableListOf<TrashGroup>()
                while (cursor.moveToNext()) {
                    val jsonText = cursor.getString(1)
                    val members = compactJson.decodeFromString<List<TrashMember>>(jsonText)
                    val deletedAtSec = cursor.getDouble(2)
                    val purgeAfterSec = cursor.getDouble(3)
                    if (members.isEmpty() || members.toSet().size != members.size || purgeAfterSec < deletedAtSec) {
                        throw LedgerDataCorruptException("invalid trash group payload")
                    }
                    result += TrashGroup(
                        id = cursor.getString(0),
                        members = members,
                        deletedAt = deletedAtSec.toInstantFromEpochSeconds("trash_groups.deleted_at"),
                        purgeAfter = purgeAfterSec.toInstantFromEpochSeconds("trash_groups.purge_after"),
                    )
                }
                result
            }

        internal fun fetchSettlements(db: SqlCipherDatabase): List<BudgetSettlement> {
            val columns = db.query("PRAGMA table_info(budget_settlements)") { cursor ->
                val cols = HashSet<String>()
                val nameIdx = cursor.getColumnIndexOrThrow("name")
                while (cursor.moveToNext()) {
                    cols += cursor.getString(nameIdx)
                }
                cols
            }
            if ("carried_amount_cents" !in columns || "effective_date" !in columns) {
                return emptyList()
            }
            val rows = db.query(
                """
                SELECT id, budget_id, lifecycle_generation, target_amount_cents,
                       source_settlement_id, reverses_settlement_id, operation_id, effective_date
                FROM budget_settlements
                ORDER BY rowid
                """.trimIndent(),
            ) { cursor ->
                val list = mutableListOf<RawSettlementRow>()
                while (cursor.moveToNext()) {
                    list += RawSettlementRow(
                        id = cursor.getString(0),
                        budgetId = cursor.getString(1),
                        lifecycleGeneration = cursor.getInt(2),
                        targetAmountCents = cursor.getLong(3),
                        sourceSettlementId = cursor.getStringOrNull(4),
                        reversesSettlementId = cursor.getStringOrNull(5),
                        operationId = cursor.getString(6),
                        effectiveDate = cursor.getString(7),
                    )
                }
                list
            }
            return rows.map { row ->
                val derivedCarriedCents = db.query(
                    """
                    SELECT -COALESCE(SUM(p.delta_cents), 0)
                    FROM postings p
                    JOIN budgets b ON b.id = ?
                    WHERE p.pool_id = b.pool_id AND p.settlement_id = ?
                    """.trimIndent(),
                    arrayOf(row.budgetId, row.id),
                ) { cursor ->
                    if (cursor.moveToFirst()) cursor.getLong(0) else 0L
                }
                BudgetSettlement(
                    id = row.id,
                    budgetId = row.budgetId,
                    lifecycleGeneration = row.lifecycleGeneration,
                    targetAmount = Money(row.targetAmountCents),
                    carriedAmount = Money(derivedCarriedCents),
                    sourceSettlementId = row.sourceSettlementId,
                    reversesSettlementId = row.reversesSettlementId,
                    operationId = row.operationId,
                    effectiveDate = decodeLedgerDate(row.effectiveDate, "budget_settlements.effective_date"),
                )
            }
        }

        private data class RawSettlementRow(
            val id: String,
            val budgetId: String,
            val lifecycleGeneration: Int,
            val targetAmountCents: Long,
            val sourceSettlementId: String?,
            val reversesSettlementId: String?,
            val operationId: String,
            val effectiveDate: String,
        )

        internal fun fetchPools(db: SqlCipherDatabase): List<Pool> =
            db.query("SELECT id, kind, budget_id FROM pools ORDER BY id") { cursor ->
                val result = mutableListOf<Pool>()
                while (cursor.moveToNext()) {
                    val id = cursor.getString(0)
                    val kindWire = cursor.getString(1)
                    val kind = PoolKind.entries.firstOrNull { it.wireName == kindWire }
                        ?: throw LedgerDataCorruptException("unknown pool kind $kindWire")
                    val budgetId = cursor.getStringOrNull(2)
                    result += Pool(id = id, kind = kind, budgetId = budgetId)
                }
                result
            }

        internal fun fetchBudgets(db: SqlCipherDatabase, includeDeleted: Boolean): List<Budget> {
            val filter = if (includeDeleted) "" else "WHERE status <> 'deleted' AND deleted_at IS NULL"
            return db.query(
                """
                SELECT id, name, pool_id, start_date, end_date, status, lifecycle_generation
                FROM budgets $filter
                ORDER BY id
                """.trimIndent(),
            ) { cursor ->
                val result = mutableListOf<Budget>()
                while (cursor.moveToNext()) {
                    val statusWire = cursor.getString(5)
                    val status = BudgetStatus.entries.firstOrNull { it.wireName == statusWire }
                        ?: throw LedgerDataCorruptException("unknown budget status $statusWire")
                    result += Budget(
                        id = cursor.getString(0),
                        name = cursor.getString(1),
                        poolId = cursor.getString(2),
                        startDate = decodeLedgerDate(cursor.getString(3), "budgets.start_date"),
                        endDate = decodeLedgerDate(cursor.getString(4), "budgets.end_date"),
                        status = status,
                        lifecycleGeneration = cursor.getInt(6),
                    )
                }
                result
            }
        }

        internal fun fetchCategories(db: SqlCipherDatabase, includeDeleted: Boolean): List<CategoryDefinition> {
            val filter = if (includeDeleted) "" else "WHERE deleted_at IS NULL"
            return db.query(
                "SELECT id, name, icon, deleted_at FROM categories $filter ORDER BY id",
            ) { cursor ->
                val result = mutableListOf<CategoryDefinition>()
                while (cursor.moveToNext()) {
                    val deletedAt = cursor.getDoubleOrNull(3)?.toInstantFromEpochSeconds("categories.deleted_at")
                    result += CategoryDefinition(
                        id = cursor.getString(0),
                        name = cursor.getString(1),
                        icon = cursor.getStringOrNull(2),
                        deletedAt = deletedAt,
                    )
                }
                result
            }
        }

        internal fun fetchTransactions(db: SqlCipherDatabase): List<Transaction> =
            db.query(
                """
                SELECT id, type, amount_cents, occurred_at, accounting_date, recorded_at,
                       category_id, category_name_snapshot, original_expense_id, note,
                       revision, deleted_at
                FROM transactions
                ORDER BY recorded_at, id
                """.trimIndent(),
            ) { cursor ->
                val result = mutableListOf<Transaction>()
                while (cursor.moveToNext()) {
                    val typeWire = cursor.getString(1)
                    val type = TransactionType.entries.firstOrNull { it.wireName == typeWire }
                        ?: throw LedgerDataCorruptException("unknown transaction type $typeWire")
                    val occurredAt = cursor.getDouble(3).toInstantFromEpochSeconds("transactions.occurred_at")
                    val storedDate = decodeLedgerDate(cursor.getString(4), "transactions.accounting_date")
                    val expectedDate = LedgerDate.fromInstant(occurredAt)
                    if (storedDate != expectedDate) {
                        throw LedgerDataCorruptException(
                            "transactions.accounting_date ${storedDate.iso8601} disagrees with occurred_at ${expectedDate.iso8601}",
                        )
                    }
                    val recordedAt = cursor.getDouble(5).toInstantFromEpochSeconds("transactions.recorded_at")
                    val deletedAt = cursor.getDoubleOrNull(11)?.toInstantFromEpochSeconds("transactions.deleted_at")
                    result += Transaction(
                        id = cursor.getString(0),
                        type = type,
                        amount = Money(cursor.getLong(2)),
                        occurredAt = occurredAt,
                        accountingDate = storedDate,
                        recordedAt = recordedAt,
                        category = CategorySnapshot(
                            categoryId = cursor.getStringOrNull(6),
                            name = cursor.getStringOrNull(7),
                        ),
                        originalExpenseId = cursor.getStringOrNull(8),
                        note = cursor.getStringOrNull(9),
                        revision = cursor.getLong(10),
                        deletedAt = deletedAt,
                    )
                }
                result
            }

        internal fun fetchLinks(db: SqlCipherDatabase): List<ExpenseBudgetLink> =
            db.query(
                """
                SELECT expense_id, budget_id, deducted_amount_cents
                FROM expense_budget_links
                ORDER BY expense_id, budget_id
                """.trimIndent(),
            ) { cursor ->
                val result = mutableListOf<ExpenseBudgetLink>()
                while (cursor.moveToNext()) {
                    result += ExpenseBudgetLink(
                        expenseId = cursor.getString(0),
                        budgetId = cursor.getString(1),
                        deductedAmount = Money(cursor.getLong(2)),
                    )
                }
                result
            }

        internal fun fetchPostings(db: SqlCipherDatabase): List<Posting> =
            db.query(
                """
                SELECT id, operation_id, pool_id, delta_cents, effective_date,
                       reverses_posting_id, settlement_id
                FROM postings
                ORDER BY rowid
                """.trimIndent(),
            ) { cursor ->
                val result = mutableListOf<Posting>()
                while (cursor.moveToNext()) {
                    result += Posting(
                        id = cursor.getString(0),
                        operationId = cursor.getString(1),
                        poolId = cursor.getString(2),
                        delta = Money(cursor.getLong(3)),
                        effectiveDate = decodeLedgerDate(cursor.getString(4), "postings.effective_date"),
                        reversesPostingId = cursor.getStringOrNull(5),
                        settlementId = cursor.getStringOrNull(6),
                    )
                }
                result
            }

        internal fun fetchLots(db: SqlCipherDatabase): List<FundLot> =
            db.query(
                """
                SELECT id, pool_id, original_amount_cents, origin_operation_id,
                       parent_lot_id, settlement_id, issued_on
                FROM fund_lots
                ORDER BY rowid
                """.trimIndent(),
            ) { cursor ->
                val result = mutableListOf<FundLot>()
                while (cursor.moveToNext()) {
                    result += FundLot(
                        id = cursor.getString(0),
                        poolId = cursor.getString(1),
                        originalAmount = Money(cursor.getLong(2)),
                        originOperationId = cursor.getString(3),
                        parentLotId = cursor.getStringOrNull(4),
                        settlementId = cursor.getStringOrNull(5),
                        issuedOn = decodeLedgerDate(cursor.getString(6), "fund_lots.issued_on"),
                    )
                }
                result
            }

        internal fun fetchMovements(db: SqlCipherDatabase): List<LotMovement> =
            db.query(
                """
                SELECT id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date,
                       posting_id, source_movement_id, reverses_movement_id,
                       consumed_expense_id, deficit_id
                FROM lot_movements
                ORDER BY rowid
                """.trimIndent(),
            ) { cursor ->
                val result = mutableListOf<LotMovement>()
                while (cursor.moveToNext()) {
                    val kindWire = cursor.getString(4)
                    val kind = LotMovementKind.entries.firstOrNull { it.wireName == kindWire }
                        ?: throw LedgerDataCorruptException("unknown lot movement kind $kindWire")
                    result += LotMovement(
                        id = cursor.getString(0),
                        lotId = cursor.getStringOrNull(1),
                        poolId = cursor.getString(2),
                        operationId = cursor.getString(3),
                        kind = kind,
                        amount = Money(cursor.getLong(5)),
                        effectiveDate = decodeLedgerDate(cursor.getString(6), "lot_movements.effective_date"),
                        postingId = cursor.getStringOrNull(7),
                        sourceMovementId = cursor.getStringOrNull(8),
                        reversesMovementId = cursor.getStringOrNull(9),
                        consumedExpenseId = cursor.getStringOrNull(10),
                        deficitId = cursor.getStringOrNull(11),
                    )
                }
                result
            }

        internal fun decodeLedgerDate(text: String, column: String): LedgerDate =
            LedgerDate.parseIsoOrNull(text)
                ?: throw LedgerDataCorruptException("$column has invalid date $text")

        internal fun encodeBudgetChangePayload(
            name: String,
            endDate: String,
            amountDelta: Long,
        ): String = compactJson.encodeToString(
            BudgetChangePayload(
                amountDelta = amountDelta,
                endDate = endDate,
                name = name,
            ),
        )

        internal fun encodeTrashMembers(members: List<TrashMember>): String =
            compactJson.encodeToString(members)

        internal fun scrubPersonalFields(jsonText: String?): String? {
            if (jsonText == null) return null
            val element = compactJson.parseToJsonElement(jsonText)
            val scrubbed = scrubJsonElement(element)
            return compactJson.encodeToString(JsonElement.serializer(), scrubbed)
        }

        private val sensitiveJsonKeys = setOf(
            "note",
            "name",
            "categoryNameSnapshot",
            "category_name_snapshot",
            "icon",
        )

        private fun scrubJsonElement(element: JsonElement): JsonElement =
            when (element) {
                is JsonArray -> JsonArray(element.map(::scrubJsonElement))
                is JsonObject -> {
                    val sortedKeys = element.keys
                        .filter { it !in sensitiveJsonKeys }
                        .sorted()
                    val map = LinkedHashMap<String, JsonElement>(sortedKeys.size)
                    for (key in sortedKeys) {
                        map[key] = scrubJsonElement(element.getValue(key))
                    }
                    JsonObject(map)
                }
                else -> element
            }
    }
}

private class SqlCipherLedgerTransaction(
    private val db: SqlCipherDatabase,
) : LedgerWriteTransaction {

    override fun currentRevision(): LedgerRevision =
        SqlCipherLedgerStore.fetchCurrentRevision(db)

    override fun snapshot(): LedgerSnapshot =
        SqlCipherLedgerStore.fetchSnapshot(db)

    override fun matchesFingerprint(stored: String, proposed: String): Boolean {
        if (stored == proposed) return true
        val digest = MessageDigest.getInstance("SHA-256")
            .digest(proposed.toByteArray(Charsets.UTF_8))
            .joinToString("") { "%02x".format(it) }
        return stored == "purged-sha256:$digest"
    }

    override fun operation(idempotencyKey: String): OperationRecord? =
        db.query(
            """
            SELECT id, command_fingerprint, idempotency_key, command_kind,
                   recorded_at, result_revision, result_summary, audit_summary
            FROM operations
            WHERE idempotency_key = ?
            """.trimIndent(),
            arrayOf(idempotencyKey),
        ) { cursor ->
            if (!cursor.moveToFirst()) return@query null
            val kindWire = cursor.getString(3)
            val kind = LedgerCommandKind.fromWireName(kindWire)
                ?: throw LedgerDataCorruptException("unknown command kind $kindWire")
            OperationRecord(
                id = cursor.getString(0),
                commandFingerprint = cursor.getString(1),
                idempotencyKey = cursor.getString(2),
                commandKind = kind,
                recordedAt = cursor.getDouble(4).toInstantFromEpochSeconds("operations.recorded_at"),
                resultRevision = LedgerRevision(cursor.getLong(5)),
                resultSummary = cursor.getString(6),
                auditSummary = cursor.getStringOrNull(7) ?: "{}",
            )
        }

    override fun insertOperation(operation: OperationRecord) {
        db.execute(
            """
            INSERT INTO operations (
                id, command_fingerprint, idempotency_key, command_kind,
                audit_summary, before_summary, after_summary,
                recorded_at, result_revision, result_summary
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """.trimIndent(),
            sqlArgs(
                operation.id,
                operation.commandFingerprint,
                operation.idempotencyKey,
                operation.commandKind.wireName,
                operation.auditSummary,
                "{}",
                "{}",
                operation.recordedAt.toEpochSecondsDouble(),
                operation.resultRevision.value,
                operation.resultSummary,
            ),
        )
    }

    override fun updateOperationResult(
        operationId: String,
        revision: LedgerRevision,
        summary: String,
    ) {
        val changed = db.executeUpdate(
            "UPDATE operations SET result_revision = ?, result_summary = ? WHERE id = ?",
            sqlArgs(revision.value, summary, operationId),
        )
        if (changed != 1) {
            throw LedgerDataCorruptException("operation $operationId disappeared mid-transaction")
        }
    }

    override fun setRevision(revision: LedgerRevision) {
        val changed = db.executeUpdate(
            "UPDATE ledger_meta SET revision = ?, schema_version = ? WHERE id = 1",
            sqlArgs(revision.value, LedgerSchema.CURRENT_VERSION),
        )
        if (changed != 1) {
            throw LedgerDataCorruptException("ledger_meta single row could not be updated")
        }
    }

    override fun insertTransaction(transaction: Transaction) {
        db.execute(
            """
            INSERT INTO transactions (
                id, type, amount_cents, occurred_at, accounting_date, recorded_at,
                category_id, category_name_snapshot, original_expense_id, note,
                revision, deleted_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """.trimIndent(),
            sqlArgs(
                transaction.id,
                transaction.type.wireName,
                transaction.amount.cents,
                transaction.occurredAt.toEpochSecondsDouble(),
                transaction.accountingDate.iso8601,
                transaction.recordedAt.toEpochSecondsDouble(),
                transaction.category.categoryId,
                transaction.category.name,
                transaction.originalExpenseId,
                transaction.note,
                transaction.revision,
                transaction.deletedAt?.toEpochSecondsDouble(),
            ),
        )
    }

    override fun updateTransactionStates(states: List<PlannedTransactionState>) {
        for (state in states) {
            val changed = db.executeUpdate(
                "UPDATE transactions SET deleted_at = ?, revision = revision + 1 WHERE id = ?",
                sqlArgs(state.deletedAt?.toEpochSecondsDouble(), state.id),
            )
            if (changed != 1) {
                throw LedgerDataCorruptException("transaction ${state.id} disappeared mid-transaction")
            }
        }
    }

    override fun updateTransactions(transactions: List<Transaction>) {
        for (transaction in transactions) {
            val changed = db.executeUpdate(
                """
                UPDATE transactions
                SET amount_cents = ?, occurred_at = ?, accounting_date = ?,
                    category_id = ?, category_name_snapshot = ?, note = ?, revision = ?
                WHERE id = ? AND deleted_at IS NULL
                """.trimIndent(),
                sqlArgs(
                    transaction.amount.cents,
                    transaction.occurredAt.toEpochSecondsDouble(),
                    transaction.accountingDate.iso8601,
                    transaction.category.categoryId,
                    transaction.category.name,
                    transaction.note,
                    transaction.revision,
                    transaction.id,
                ),
            )
            if (changed != 1) {
                throw LedgerDataCorruptException("live transaction ${transaction.id} disappeared mid-transaction")
            }
        }
    }

    override fun replaceExpenseBudgetLinks(
        replacements: List<PlannedExpenseLinksReplacement>,
        operationId: String,
    ) {
        for (replacement in replacements) {
            db.execute("DELETE FROM expense_budget_links WHERE expense_id = ?", sqlArgs(replacement.expenseId))
            insertExpenseBudgetLinks(replacement.links, operationId = operationId)
        }
    }

    override fun insertExpenseBudgetLinks(links: List<ExpenseBudgetLink>, operationId: String) {
        for (link in links) {
            db.execute(
                """
                INSERT INTO expense_budget_links (
                    expense_id, budget_id, deducted_amount_cents, operation_id
                ) VALUES (?, ?, ?, ?)
                """.trimIndent(),
                sqlArgs(link.expenseId, link.budgetId, link.deductedAmount.cents, operationId),
            )
        }
    }

    override fun replaceIncomeAllocations(replacements: List<PlannedIncomeAllocationsReplacement>) {
        for (replacement in replacements) {
            db.execute("DELETE FROM income_allocations WHERE income_id = ?", sqlArgs(replacement.incomeId))
            insertIncomeAllocations(replacement.allocations)
        }
    }

    override fun insertIncomeAllocations(allocations: List<IncomeAllocation>) {
        for (allocation in allocations) {
            db.execute(
                """
                INSERT INTO income_allocations (income_id, target_pool, amount_cents)
                VALUES (?, ?, ?)
                """.trimIndent(),
                sqlArgs(allocation.incomeId, allocation.poolId, allocation.amount.cents),
            )
        }
    }

    override fun insertPostings(
        postings: List<PlannedPosting>,
        operationId: String,
        recordedAt: Instant,
    ) {
        val recordedSeconds = recordedAt.toEpochSecondsDouble()
        for (planned in postings) {
            db.execute(
                """
                INSERT INTO postings (
                    id, operation_id, pool_id, delta_cents, effective_date,
                    reverses_posting_id, settlement_id, created_at
                ) VALUES (?, ?, ?, ?, ?, NULL, ?, ?)
                """.trimIndent(),
                sqlArgs(
                    "posting-${UUID.randomUUID()}",
                    operationId,
                    planned.poolId,
                    planned.delta.cents,
                    planned.effectiveDate.iso8601,
                    planned.settlementId,
                    recordedSeconds,
                ),
            )
        }
    }

    override fun insertProvenance(
        lots: List<PlannedLot>,
        movements: List<PlannedMovement>,
        operationId: String,
        recordedAt: Instant,
    ) {
        val newGapIds = LinkedHashMap<String, String>()
        for (planned in movements) {
            if (planned.kind != LotMovementKind.DEFICIT || !planned.amount.isPositive) continue
            val placeholder = planned.deficitId
                ?: throw LedgerDataCorruptException("planned deficit movement has no deficitId")
            newGapIds.getOrPut(placeholder) { "deficit-$operationId-${newGapIds.size}" }
        }
        fun mappedDeficitId(id: String?): String? = id?.let { newGapIds[it] ?: it }

        val lotIdByIndex = ArrayList<String>(lots.size)
        for (planned in lots) {
            val lotId = "lot-${UUID.randomUUID()}"
            val parentId = when (val parent = planned.parentLot) {
                null -> null
                is LotRef.Existing -> parent.id
                is LotRef.Planned -> {
                    if (parent.index < 0 || parent.index >= lotIdByIndex.size) {
                        throw LedgerDataCorruptException("planned lot parent index ${parent.index} is not inserted yet")
                    }
                    lotIdByIndex[parent.index]
                }
            }
            val originOperationId = planned.inheritOriginOperationId ?: operationId
            db.execute(
                """
                INSERT INTO fund_lots (
                    id, pool_id, original_amount_cents, origin_operation_id,
                    parent_lot_id, settlement_id, issued_on
                ) VALUES (?, ?, ?, ?, ?, ?, ?)
                """.trimIndent(),
                sqlArgs(
                    lotId,
                    planned.poolId,
                    planned.originalAmount.cents,
                    originOperationId,
                    parentId,
                    planned.settlementId,
                    planned.issuedOn.iso8601,
                ),
            )
            lotIdByIndex.add(lotId)
        }

        val movementIdByIndex = ArrayList<String>(movements.size)
        fun resolveMovement(ref: MovementRef?): String? = when (ref) {
            null -> null
            is MovementRef.Existing -> ref.id
            is MovementRef.Planned -> {
                if (ref.index < 0 || ref.index >= movementIdByIndex.size) {
                    throw LedgerDataCorruptException("planned movement reference ${ref.index} is not inserted yet")
                }
                movementIdByIndex[ref.index]
            }
        }

        for (planned in movements) {
            val movementId = "movement-${UUID.randomUUID()}"
            val lotId = when (val lotRef = planned.lot) {
                null -> null
                is LotRef.Existing -> lotRef.id
                is LotRef.Planned -> {
                    if (lotRef.index < 0 || lotRef.index >= lotIdByIndex.size) {
                        throw LedgerDataCorruptException("planned movement lot index ${lotRef.index} is out of range")
                    }
                    lotIdByIndex[lotRef.index]
                }
            }
            val sourceId = resolveMovement(planned.sourceMovement)
            val reversesId = resolveMovement(planned.reversesMovement)
            db.execute(
                """
                INSERT INTO lot_movements (
                    id, lot_id, pool_id, operation_id, kind, amount_cents, effective_date,
                    posting_id, source_movement_id, reverses_movement_id,
                    consumed_expense_id, deficit_id
                ) VALUES (?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, ?, ?)
                """.trimIndent(),
                sqlArgs(
                    movementId,
                    lotId,
                    planned.poolId,
                    operationId,
                    planned.kind.wireName,
                    planned.amount.cents,
                    planned.effectiveDate.iso8601,
                    sourceId,
                    reversesId,
                    planned.consumedExpenseId,
                    mappedDeficitId(planned.deficitId),
                ),
            )
            movementIdByIndex.add(movementId)
        }
    }

    override fun createBudget(
        creation: PlannedBudgetCreation,
        operationId: String,
        recordedAt: Instant,
    ) {
        db.execute(
            "INSERT INTO pools (id, kind, budget_id) VALUES (?, 'budget', ?)",
            sqlArgs(creation.pool.id, creation.pool.budgetId),
        )
        val recordedSeconds = recordedAt.toEpochSecondsDouble()
        db.execute(
            """
            INSERT INTO budgets (
                id, name, pool_id, start_date, end_date, status,
                lifecycle_generation, deleted_at, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, NULL, ?, ?)
            """.trimIndent(),
            sqlArgs(
                creation.budget.id,
                creation.budget.name,
                creation.budget.poolId,
                creation.budget.startDate.iso8601,
                creation.budget.endDate.iso8601,
                creation.budget.status.wireName,
                creation.budget.lifecycleGeneration,
                recordedSeconds,
                recordedSeconds,
            ),
        )
        insertBudgetChange(
            budgetId = creation.budget.id,
            beforeJson = null,
            afterJson = SqlCipherLedgerStore.encodeBudgetChangePayload(
                name = creation.budget.name,
                endDate = creation.budget.endDate.iso8601,
                amountDelta = creation.initialAmount.cents,
            ),
            note = "create",
            changedAt = recordedAt,
            operationId = operationId,
        )
    }

    override fun adjustBudget(
        adjustment: PlannedBudgetAdjustment,
        operationId: String,
        recordedAt: Instant,
    ) {
        val changed = db.executeUpdate(
            "UPDATE budgets SET name = ?, end_date = ?, updated_at = ? WHERE id = ?",
            sqlArgs(
                adjustment.newName,
                adjustment.newEndDate.iso8601,
                recordedAt.toEpochSecondsDouble(),
                adjustment.budgetId,
            ),
        )
        if (changed != 1) {
            throw LedgerDataCorruptException("budget ${adjustment.budgetId} disappeared mid-transaction")
        }
        insertBudgetChange(
            budgetId = adjustment.budgetId,
            beforeJson = SqlCipherLedgerStore.encodeBudgetChangePayload(
                name = adjustment.previousName,
                endDate = adjustment.previousEndDate.iso8601,
                amountDelta = 0L,
            ),
            afterJson = SqlCipherLedgerStore.encodeBudgetChangePayload(
                name = adjustment.newName,
                endDate = adjustment.newEndDate.iso8601,
                amountDelta = adjustment.amountDelta.cents,
            ),
            note = adjustment.note,
            changedAt = recordedAt,
            operationId = operationId,
        )
    }

    override fun insertCategory(category: CategoryDefinition, recordedAt: Instant) {
        val recordedSeconds = recordedAt.toEpochSecondsDouble()
        db.execute(
            """
            INSERT INTO categories (id, name, icon, deleted_at, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?)
            """.trimIndent(),
            sqlArgs(
                category.id,
                category.name,
                category.icon,
                category.deletedAt?.toEpochSecondsDouble(),
                recordedSeconds,
                recordedSeconds,
            ),
        )
    }

    override fun updateCategory(category: CategoryDefinition, recordedAt: Instant) {
        val changed = db.executeUpdate(
            "UPDATE categories SET name = ?, icon = ?, deleted_at = ?, updated_at = ? WHERE id = ?",
            sqlArgs(
                category.name,
                category.icon,
                category.deletedAt?.toEpochSecondsDouble(),
                recordedAt.toEpochSecondsDouble(),
                category.id,
            ),
        )
        if (changed != 1) {
            throw LedgerDataCorruptException("category ${category.id} disappeared mid-transaction")
        }
    }

    override fun updateBudgetLifecycle(
        lifecycle: PlannedBudgetLifecycle,
        operationId: String,
        recordedAt: Instant,
    ) {
        val recordedSeconds = recordedAt.toEpochSecondsDouble()
        val deletedAt = if (lifecycle.status == BudgetStatus.DELETED) recordedSeconds else null
        val changed = db.executeUpdate(
            """
            UPDATE budgets
            SET name = ?, end_date = ?, status = ?, lifecycle_generation = ?, deleted_at = ?, updated_at = ?
            WHERE id = ?
            """.trimIndent(),
            sqlArgs(
                lifecycle.newName,
                lifecycle.newEndDate.iso8601,
                lifecycle.status.wireName,
                lifecycle.lifecycleGeneration,
                deletedAt,
                recordedSeconds,
                lifecycle.budgetId,
            ),
        )
        if (changed != 1) {
            throw LedgerDataCorruptException("budget ${lifecycle.budgetId} disappeared mid-transaction")
        }
        insertBudgetChange(
            budgetId = lifecycle.budgetId,
            beforeJson = SqlCipherLedgerStore.encodeBudgetChangePayload(
                name = lifecycle.previousName,
                endDate = lifecycle.previousEndDate.iso8601,
                amountDelta = 0L,
            ),
            afterJson = SqlCipherLedgerStore.encodeBudgetChangePayload(
                name = lifecycle.newName,
                endDate = lifecycle.newEndDate.iso8601,
                amountDelta = 0L,
            ),
            note = lifecycle.note ?: "lifecycle:${lifecycle.status.wireName}:g${lifecycle.lifecycleGeneration}",
            changedAt = recordedAt,
            operationId = operationId,
        )
    }

    override fun insertSettlements(
        creations: List<PlannedSettlementCreation>,
        operationId: String,
        recordedAt: Instant,
    ) {
        val recordedSeconds = recordedAt.toEpochSecondsDouble()
        for (creation in creations) {
            db.execute(
                """
                INSERT INTO budget_settlements (
                    id, budget_id, lifecycle_generation, target_amount_cents,
                    carried_amount_cents, source_settlement_id, reverses_settlement_id,
                    operation_id, created_at, effective_date
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                """.trimIndent(),
                sqlArgs(
                    creation.id,
                    creation.budgetId,
                    creation.lifecycleGeneration,
                    creation.targetAmount.cents,
                    creation.carriedAmount.cents,
                    creation.sourceSettlementId,
                    creation.reversesSettlementId,
                    operationId,
                    recordedSeconds,
                    creation.effectiveDate.iso8601,
                ),
            )
        }
    }

    override fun updateSettlements(updates: List<PlannedSettlementUpdate>) {
        for (update in updates) {
            val changed = db.executeUpdate(
                """
                UPDATE budget_settlements
                SET target_amount_cents = ?, carried_amount_cents = ?
                WHERE id = ?
                """.trimIndent(),
                sqlArgs(update.targetAmount.cents, update.carriedAmount.cents, update.id),
            )
            if (changed != 1) {
                throw LedgerDataCorruptException("settlement ${update.id} disappeared mid-transaction")
            }
        }
    }

    override fun insertTrashGroups(groups: List<TrashGroup>) {
        for (group in groups) {
            val jsonText = SqlCipherLedgerStore.encodeTrashMembers(group.members)
            db.execute(
                "INSERT INTO trash_groups (group_id, member_refs, deleted_at, purge_after) VALUES (?, ?, ?, ?)",
                sqlArgs(
                    group.id,
                    jsonText,
                    group.deletedAt.toEpochSecondsDouble(),
                    group.purgeAfter.toEpochSecondsDouble(),
                ),
            )
        }
    }

    override fun purgeMembers(members: List<TrashMember>) {
        if (members.isEmpty()) return
        for (member in members) {
            when (member.kind) {
                TrashMember.Kind.TRANSACTION -> {
                    val changed = db.executeUpdate(
                        "UPDATE transactions SET note = NULL, category_id = NULL, category_name_snapshot = NULL WHERE id = ? AND deleted_at IS NOT NULL",
                        sqlArgs(member.id),
                    )
                    if (changed != 1) {
                        throw LedgerDataCorruptException("purge target is no longer deleted: ${member.id}")
                    }
                }
                TrashMember.Kind.BUDGET -> {
                    val changed = db.executeUpdate(
                        "UPDATE budgets SET name = '已永久删除预算' WHERE id = ? AND status = 'deleted'",
                        sqlArgs(member.id),
                    )
                    if (changed != 1) {
                        throw LedgerDataCorruptException("purge target is no longer deleted: ${member.id}")
                    }
                    val changes = db.query(
                        "SELECT id, before_value, after_value FROM budget_changes WHERE budget_id = ?",
                        arrayOf(member.id),
                    ) { cursor ->
                        val rows = mutableListOf<Triple<String, String?, String?>>()
                        while (cursor.moveToNext()) {
                            rows += Triple(
                                cursor.getString(0),
                                cursor.getStringOrNull(1),
                                cursor.getStringOrNull(2),
                            )
                        }
                        rows
                    }
                    for ((changeId, beforeVal, afterVal) in changes) {
                        db.executeUpdate(
                            "UPDATE budget_changes SET before_value = ?, after_value = ?, note = NULL WHERE id = ?",
                            sqlArgs(
                                SqlCipherLedgerStore.scrubPersonalFields(beforeVal),
                                SqlCipherLedgerStore.scrubPersonalFields(afterVal),
                                changeId,
                            ),
                        )
                    }
                }
                TrashMember.Kind.CATEGORY -> {
                    val changed = db.executeUpdate(
                        "UPDATE categories SET name = '已永久删除分类', icon = NULL WHERE id = ? AND deleted_at IS NOT NULL",
                        sqlArgs(member.id),
                    )
                    if (changed != 1) {
                        throw LedgerDataCorruptException("purge target is no longer deleted: ${member.id}")
                    }
                }
            }
        }

        val targetIds = members.map { it.id }.toSet()
        val operations = db.query(
            "SELECT id, command_fingerprint, audit_summary, before_summary, after_summary FROM operations",
        ) { cursor ->
            val list = mutableListOf<OperationScrubRow>()
            while (cursor.moveToNext()) {
                list += OperationScrubRow(
                    id = cursor.getString(0),
                    fingerprint = cursor.getString(1),
                    audit = cursor.getStringOrNull(2),
                    before = cursor.getStringOrNull(3),
                    after = cursor.getStringOrNull(4),
                )
            }
            list
        }
        for (op in operations) {
            val refers = targetIds.any { target ->
                val token = "${target.toByteArray(Charsets.UTF_8).size}:$target"
                op.fingerprint.contains(token) || (op.audit?.contains("\"$target\"") == true)
            }
            if (!refers) continue
            val hashed = if (op.fingerprint.startsWith("purged-sha256:")) {
                op.fingerprint
            } else {
                val digest = MessageDigest.getInstance("SHA-256")
                    .digest(op.fingerprint.toByteArray(Charsets.UTF_8))
                    .joinToString("") { "%02x".format(it) }
                "purged-sha256:$digest"
            }
            db.executeUpdate(
                "UPDATE operations SET command_fingerprint = ?, audit_summary = ?, before_summary = ?, after_summary = ? WHERE id = ?",
                sqlArgs(
                    hashed,
                    SqlCipherLedgerStore.scrubPersonalFields(op.audit),
                    SqlCipherLedgerStore.scrubPersonalFields(op.before),
                    SqlCipherLedgerStore.scrubPersonalFields(op.after),
                    op.id,
                ),
            )
        }
    }

    override fun deleteTrashGroups(groupIds: List<String>) {
        for (id in groupIds) {
            val changed = db.executeUpdate("DELETE FROM trash_groups WHERE group_id = ?", sqlArgs(id))
            if (changed != 1) {
                throw LedgerDataCorruptException("trash group $id disappeared mid-transaction")
            }
        }
    }

    private data class OperationScrubRow(
        val id: String,
        val fingerprint: String,
        val audit: String?,
        val before: String?,
        val after: String?,
    )

    private fun insertBudgetChange(
        budgetId: String,
        beforeJson: String?,
        afterJson: String,
        note: String?,
        changedAt: Instant,
        operationId: String,
    ) {
        db.execute(
            """
            INSERT INTO budget_changes (
                id, budget_id, before_value, after_value, note, changed_at, operation_id
            ) VALUES (?, ?, ?, ?, ?, ?, ?)
            """.trimIndent(),
            sqlArgs(
                "budget-change-${UUID.randomUUID()}",
                budgetId,
                beforeJson,
                afterJson,
                note,
                changedAt.toEpochSecondsDouble(),
                operationId,
            ),
        )
    }

    private fun sqlArgs(vararg values: Any?): Array<out Any?> = values
}

@Serializable
private data class BudgetChangePayload(
    val amountDelta: Long,
    val endDate: String,
    val name: String,
)

@Serializable
private data class OperationResultSummaryPayload(
    val createdTransactionIDs: List<String> = emptyList(),
)

@Serializable
private data class OperationAuditBindingsPayload(
    val fundingTransactionIDs: List<String> = emptyList(),
    val incomeRecoveries: List<IncomeRecoveryAudit> = emptyList(),
)

private const val MAX_EPOCH_SECONDS_ABS = 9.0e12

internal fun Instant.toEpochSecondsDouble(): Double =
    epochSecond.toDouble() + nano.toDouble() / 1_000_000_000.0

internal fun Double.toInstantFromEpochSeconds(column: String): Instant {
    if (!isFinite() || abs(this) > MAX_EPOCH_SECONDS_ABS) {
        throw LedgerDataCorruptException("$column has invalid timestamp")
    }
    return Instant.ofEpochMilli(Math.round(this * 1_000.0))
}

private fun Cursor.getStringOrNull(index: Int): String? =
    if (isNull(index)) null else getString(index)

private fun Cursor.getDoubleOrNull(index: Int): Double? =
    if (isNull(index)) null else getDouble(index)
