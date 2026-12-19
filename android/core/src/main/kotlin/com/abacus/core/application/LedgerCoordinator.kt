package com.abacus.core.application

import com.abacus.core.domain.Budget
import com.abacus.core.domain.BudgetStatus
import com.abacus.core.domain.CategoryDefinition
import com.abacus.core.domain.ChangePlan
import com.abacus.core.domain.ExpenseBudgetLink
import com.abacus.core.domain.ImpactPlanner
import com.abacus.core.domain.IncomeRecoveryAudit
import com.abacus.core.domain.LedgerCalculator
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerDateRange
import com.abacus.core.domain.LedgerRevision
import com.abacus.core.domain.LedgerSnapshot
import com.abacus.core.domain.LedgerStatistics
import com.abacus.core.domain.Money
import com.abacus.core.domain.PlannedSettlementCreation
import com.abacus.core.domain.PlannedSettlementUpdate
import com.abacus.core.domain.RecoveryAllocation
import com.abacus.core.domain.SettlementRecoveryAudit
import com.abacus.core.domain.Transaction
import com.abacus.core.domain.TransactionType
import java.util.UUID
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

enum class UserConfirmation {
    NOT_CONFIRMED,
    CONFIRMED,
}

data class PreparedChange(
    val plan: ChangePlan,
    val session: LedgerSessionId,
    val idempotencyKey: String,
)

data class CommitResult(
    val operationId: String,
    val revision: LedgerRevision,
    val commandFingerprint: String,
    val createdTransactionIds: List<String>,
    val idempotentReplay: Boolean,
)

data class BudgetBalance(
    val budgetId: String,
    val name: String,
    val poolId: String,
    val remaining: Money,
)

/**
 * Single serialized entry point for ledger reads and `prepare -> commit` writes.
 */
class LedgerCoordinator(
    private val store: LedgerStorePort,
    private val access: LedgerAccessGate,
    private val clock: LedgerClock = SystemLedgerClock,
    private val idGenerator: () -> String = { UUID.randomUUID().toString() },
) : LedgerReading, LedgerWriting {
    private val writeMutex = Mutex()

    override suspend fun prepare(
        command: LedgerCommand,
        idempotencyKey: String?,
    ): PreparedChange {
        val session = access.authorizePrepare()
        if (!command.kind.isWritable) {
            throw LedgerCoordinatorError.UnsupportedCommand(command.kind)
        }
        val snapshot = store.readSnapshot()
        access.validateSession(session)
        val plan = ImpactPlanner.prepare(command, snapshot)
        return PreparedChange(
            plan = plan,
            session = session,
            idempotencyKey = idempotencyKey ?: command.commandId,
        )
    }

    override suspend fun commit(
        prepared: PreparedChange,
        confirmation: UserConfirmation,
    ): CommitResult {
        access.authorizeWrite()
        if (!prepared.plan.command.kind.isWritable) {
            throw LedgerCoordinatorError.UnsupportedCommand(prepared.plan.command.kind)
        }

        return writeMutex.withLock {
            val permit = access.beginExclusiveWrite()
            try {
                val session = permit.session
                store.performWrite(LedgerWriteAuthorization()) { tx ->
                    if (session != prepared.session) {
                        throw LedgerCoordinatorError.SessionExpired(
                            expected = prepared.session,
                            actual = session,
                        )
                    }

                    val existing = tx.operation(prepared.idempotencyKey)
                    if (existing != null) {
                        if (!tx.matchesFingerprint(existing.commandFingerprint, prepared.plan.commandFingerprint)) {
                            throw LedgerCoordinatorError.IdempotencyConflict(prepared.idempotencyKey)
                        }
                        return@performWrite replayResult(existing)
                    }

                    val actualRevision = tx.currentRevision()
                    if (actualRevision != prepared.plan.expectedRevision) {
                        throw LedgerCoordinatorError.StalePlan(
                            expected = prepared.plan.expectedRevision,
                            actual = actualRevision,
                        )
                    }

                    if (prepared.plan.requiresUserConfirmation && confirmation != UserConfirmation.CONFIRMED) {
                        val overdraftTotal = Money.sum(prepared.plan.overdraftWarnings.map { it.overdraft })
                        throw LedgerCoordinatorError.ConfirmationRequired(overdraftTotal = overdraftTotal)
                    }

                    val snapshot = tx.snapshot()
                    val rederived = ImpactPlanner.prepare(prepared.plan.command, snapshot)
                    if (rederived != prepared.plan) {
                        throw LedgerCoordinatorError.PlanImpactChanged
                    }

                    val newRevision = actualRevision.next()
                    val operationId = "op-${idGenerator()}"
                    val createdTransactionIds = prepared.plan.transactions.map { it.id }
                    val summaryJson = json.encodeToString(
                        CommitResultSummary(createdTransactionIDs = createdTransactionIds),
                    )
                    val auditJson = encodeAudit(plan = prepared.plan, snapshot = snapshot)
                    val operation = OperationRecord(
                        id = operationId,
                        idempotencyKey = prepared.idempotencyKey,
                        commandFingerprint = prepared.plan.commandFingerprint,
                        commandKind = prepared.plan.command.kind,
                        recordedAt = prepared.plan.command.recordedAt,
                        resultRevision = newRevision,
                        resultSummary = summaryJson,
                        auditSummary = auditJson,
                    )
                    tx.insertOperation(operation)

                    val recordedAt = prepared.plan.command.recordedAt
                    for (category in prepared.plan.categoryCreations) {
                        tx.insertCategory(category, recordedAt = recordedAt)
                    }
                    for (category in prepared.plan.categoryUpdates) {
                        tx.updateCategory(category, recordedAt = recordedAt)
                    }
                    if (prepared.plan.trashGroupCreations.isNotEmpty()) {
                        tx.insertTrashGroups(prepared.plan.trashGroupCreations)
                    }
                    if (prepared.plan.purgedMembers.isNotEmpty()) {
                        tx.purgeMembers(prepared.plan.purgedMembers)
                    }
                    if (prepared.plan.trashGroupDeletions.isNotEmpty()) {
                        tx.deleteTrashGroups(prepared.plan.trashGroupDeletions)
                    }
                    for (creation in prepared.plan.budgetCreations) {
                        tx.createBudget(creation, operationId = operationId, recordedAt = recordedAt)
                    }
                    for (adjustment in prepared.plan.budgetAdjustments) {
                        tx.adjustBudget(adjustment, operationId = operationId, recordedAt = recordedAt)
                    }
                    for (lifecycle in prepared.plan.budgetLifecycles) {
                        tx.updateBudgetLifecycle(lifecycle, operationId = operationId, recordedAt = recordedAt)
                    }
                    if (prepared.plan.settlementCreations.isNotEmpty()) {
                        tx.insertSettlements(
                            creations = prepared.plan.settlementCreations,
                            operationId = operationId,
                            recordedAt = recordedAt,
                        )
                    }
                    if (prepared.plan.settlementUpdates.isNotEmpty()) {
                        tx.updateSettlements(prepared.plan.settlementUpdates)
                    }
                    for (transaction in prepared.plan.transactions) {
                        tx.insertTransaction(transaction)
                    }
                    if (prepared.plan.transactionStates.isNotEmpty()) {
                        tx.updateTransactionStates(prepared.plan.transactionStates)
                    }
                    if (prepared.plan.transactionEdits.isNotEmpty()) {
                        tx.updateTransactions(prepared.plan.transactionEdits)
                    }
                    if (prepared.plan.expenseLinksReplacements.isNotEmpty()) {
                        tx.replaceExpenseBudgetLinks(
                            replacements = prepared.plan.expenseLinksReplacements,
                            operationId = operationId,
                        )
                    }
                    if (prepared.plan.expenseBudgetLinks.isNotEmpty()) {
                        tx.insertExpenseBudgetLinks(
                            prepared.plan.expenseBudgetLinks,
                            operationId = operationId,
                        )
                    }
                    if (prepared.plan.incomeAllocationReplacements.isNotEmpty()) {
                        tx.replaceIncomeAllocations(prepared.plan.incomeAllocationReplacements)
                    }
                    if (prepared.plan.incomeAllocations.isNotEmpty()) {
                        tx.insertIncomeAllocations(prepared.plan.incomeAllocations)
                    }
                    if (prepared.plan.postings.isNotEmpty()) {
                        tx.insertPostings(
                            prepared.plan.postings,
                            operationId = operationId,
                            recordedAt = recordedAt,
                        )
                    }
                    if (prepared.plan.lotCreations.isNotEmpty() || prepared.plan.movements.isNotEmpty()) {
                        tx.insertProvenance(
                            lots = prepared.plan.lotCreations,
                            movements = prepared.plan.movements,
                            operationId = operationId,
                            recordedAt = recordedAt,
                        )
                    }
                    tx.setRevision(newRevision)
                    tx.updateOperationResult(
                        operationId = operationId,
                        revision = newRevision,
                        summary = summaryJson,
                    )

                    CommitResult(
                        operationId = operationId,
                        revision = newRevision,
                        commandFingerprint = prepared.plan.commandFingerprint,
                        createdTransactionIds = createdTransactionIds,
                        idempotentReplay = false,
                    )
                }
            } finally {
                permit.release()
            }
        }
    }

    suspend fun currentRevision(): LedgerRevision {
        val session = access.authorizeRead()
        val result = store.currentRevision()
        access.validateSession(session)
        return result
    }

    override suspend fun ledgerSnapshot(): LedgerSnapshot {
        val session = access.authorizeRead()
        val result = store.readSnapshot()
        access.validateSession(session)
        return result
    }

    suspend fun categories(includeDeleted: Boolean = false): List<CategoryDefinition> {
        val session = access.authorizeRead()
        val result = store.readCategories(includeDeleted = includeDeleted)
        access.validateSession(session)
        return result
    }

    suspend fun budgets(includeDeleted: Boolean = false): List<Budget> {
        val session = access.authorizeRead()
        val result = store.readBudgets(includeDeleted = includeDeleted)
        access.validateSession(session)
        return result
    }

    suspend fun transactions(): List<Transaction> {
        val session = access.authorizeRead()
        val result = store.readTransactions()
        access.validateSession(session)
        return result
    }

    suspend fun poolBalances(): List<PoolBalance> {
        val session = access.authorizeRead()
        val result = store.poolBalances()
        access.validateSession(session)
        return result
    }

    suspend fun budgetBalances(includeDeleted: Boolean = false): List<BudgetBalance> {
        val session = access.authorizeRead()
        val snapshot = store.readSnapshot()
        access.validateSession(session)
        return snapshot.budgets
            .filter { includeDeleted || it.status != BudgetStatus.DELETED }
            .map { budget ->
                BudgetBalance(
                    budgetId = budget.id,
                    name = budget.name,
                    poolId = budget.poolId,
                    remaining = LedgerCalculator.poolBalance(
                        poolId = budget.poolId,
                        postings = snapshot.postings,
                    ),
                )
            }
    }

    suspend fun statistics(range: LedgerDateRange): LedgerStatistics {
        val session = access.authorizeRead()
        val snapshot = store.readSnapshot()
        access.validateSession(session)
        return LedgerCalculator.statistics(range = range, transactions = snapshot.transactions)
    }

    @Serializable
    private data class CommitResultSummary(
        val createdTransactionIDs: List<String> = emptyList(),
    )

    @Serializable
    private data class SettlementAuditEntry(
        val settlementId: String,
        val budgetId: String,
        val lifecycleGeneration: Int,
        val targetAmountCents: Long,
        val carriedAmountCents: Long,
        val isCreation: Boolean,
    )

    @Serializable
    private data class TransactionAuditEntry(
        val id: String,
        val type: String,
        val amountCents: Long,
        val occurredAtEpochSeconds: Long,
        val categoryId: String? = null,
        val categoryNameSnapshot: String? = null,
        val originalExpenseId: String? = null,
        val note: String? = null,
        val revision: Long,
    )

    @Serializable
    private data class TransactionStateAudit(
        val transactionId: String,
        val deletedAtEpochSeconds: Long? = null,
    )

    @Serializable
    private data class ExpenseLinkAuditEntry(
        val expenseId: String,
        val budgetId: String,
        val deductedAmountCents: Long,
    )

    @Serializable
    private data class CommitAudit(
        val incomeRecoveries: List<IncomeRecoveryAudit> = emptyList(),
        val recoveryAllocations: List<RecoveryAllocation> = emptyList(),
        val settlements: List<SettlementAuditEntry> = emptyList(),
        val settlementRecoveries: List<SettlementRecoveryAudit> = emptyList(),
        val transactionBefore: List<TransactionAuditEntry> = emptyList(),
        val transactionAfter: List<TransactionAuditEntry> = emptyList(),
        val transactionStates: List<TransactionStateAudit> = emptyList(),
        val fundingTransactionIDs: List<String> = emptyList(),
        val expenseLinksBefore: List<ExpenseLinkAuditEntry> = emptyList(),
        val expenseLinksAfter: List<ExpenseLinkAuditEntry> = emptyList(),
    )

    private fun encodeAudit(plan: ChangePlan, snapshot: LedgerSnapshot): String {
        val hasContent = plan.incomeRecoveries.isNotEmpty() ||
            plan.recoveryAllocations.isNotEmpty() ||
            plan.settlementCreations.isNotEmpty() ||
            plan.settlementUpdates.isNotEmpty() ||
            plan.settlementRecoveries.isNotEmpty() ||
            plan.transactionEdits.isNotEmpty() ||
            plan.transactionStates.isNotEmpty()
        if (!hasContent) return "{}"

        val entries = ArrayList<SettlementAuditEntry>(
            plan.settlementCreations.size + plan.settlementUpdates.size,
        )
        for (creation in plan.settlementCreations) {
            entries.add(
                SettlementAuditEntry(
                    settlementId = creation.id,
                    budgetId = creation.budgetId,
                    lifecycleGeneration = creation.lifecycleGeneration,
                    targetAmountCents = creation.targetAmount.cents,
                    carriedAmountCents = creation.carriedAmount.cents,
                    isCreation = true,
                ),
            )
        }
        for (update in plan.settlementUpdates) {
            val existing = snapshot.settlements.firstOrNull { it.id == update.id }
            entries.add(
                SettlementAuditEntry(
                    settlementId = update.id,
                    budgetId = existing?.budgetId.orEmpty(),
                    lifecycleGeneration = existing?.lifecycleGeneration ?: 0,
                    targetAmountCents = update.targetAmount.cents,
                    carriedAmountCents = update.carriedAmount.cents,
                    isCreation = false,
                ),
            )
        }

        val editedIds = plan.transactionEdits.mapTo(HashSet()) { it.id }
        val replacedIds = plan.expenseLinksReplacements.mapTo(HashSet()) { it.expenseId }
        val hasIncomeIssuance = plan.lotCreations.any { it.parentLot == null }
        val fundingIds = ArrayList<String>()
        if (hasIncomeIssuance) {
            for (tx in plan.transactionEdits) {
                if (tx.type == TransactionType.INCOME) fundingIds.add(tx.id)
            }
        }
        val cmd = plan.command
        if (cmd is LedgerCommand.RestoreTransaction) {
            val txId = cmd.command.transactionId
            if (snapshot.transactions.any { it.id == txId && it.type == TransactionType.INCOME }) {
                fundingIds.add(txId)
            }
        }

        fun Transaction.toAuditEntry(): TransactionAuditEntry = TransactionAuditEntry(
            id = id,
            type = type.wireName,
            amountCents = amount.cents,
            occurredAtEpochSeconds = occurredAt.epochSecond,
            categoryId = category.categoryId,
            categoryNameSnapshot = category.name,
            originalExpenseId = originalExpenseId,
            note = note,
            revision = revision,
        )

        fun ExpenseBudgetLink.toAuditEntry(): ExpenseLinkAuditEntry = ExpenseLinkAuditEntry(
            expenseId = expenseId,
            budgetId = budgetId,
            deductedAmountCents = deductedAmount.cents,
        )

        val audit = CommitAudit(
            incomeRecoveries = plan.incomeRecoveries,
            recoveryAllocations = plan.recoveryAllocations,
            settlements = entries,
            settlementRecoveries = plan.settlementRecoveries,
            transactionBefore = snapshot.transactions.filter { it.id in editedIds }.map { it.toAuditEntry() },
            transactionAfter = plan.transactionEdits.map { it.toAuditEntry() },
            transactionStates = plan.transactionStates.map {
                TransactionStateAudit(
                    transactionId = it.id,
                    deletedAtEpochSeconds = it.deletedAt?.epochSecond,
                )
            },
            fundingTransactionIDs = fundingIds,
            expenseLinksBefore = snapshot.expenseBudgetLinks
                .filter { it.expenseId in replacedIds }
                .map { it.toAuditEntry() },
            expenseLinksAfter = plan.expenseLinksReplacements.flatMap { it.links }.map { it.toAuditEntry() },
        )
        return json.encodeToString(audit)
    }

    private fun replayResult(operation: OperationRecord): CommitResult {
        val summary = try {
            json.decodeFromString<CommitResultSummary>(operation.resultSummary)
        } catch (_: Throwable) {
            throw LedgerCoordinatorError.OperationCorrupted(operation.id)
        }
        return CommitResult(
            operationId = operation.id,
            revision = operation.resultRevision,
            commandFingerprint = operation.commandFingerprint,
            createdTransactionIds = summary.createdTransactionIDs,
            idempotentReplay = true,
        )
    }

    private companion object {
        val json = Json {
            ignoreUnknownKeys = true
            encodeDefaults = true
        }
    }
}
