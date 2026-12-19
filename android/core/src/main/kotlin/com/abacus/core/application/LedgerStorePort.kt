package com.abacus.core.application

import com.abacus.core.domain.Budget
import com.abacus.core.domain.CategoryDefinition
import com.abacus.core.domain.ExpenseBudgetLink
import com.abacus.core.domain.IncomeAllocation
import com.abacus.core.domain.LedgerCommandKind
import com.abacus.core.domain.LedgerRevision
import com.abacus.core.domain.LedgerSnapshot
import com.abacus.core.domain.Money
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
import com.abacus.core.domain.PoolKind
import com.abacus.core.domain.Transaction
import com.abacus.core.domain.TrashGroup
import com.abacus.core.domain.TrashMember
import java.time.Instant

/**
 * One committed operation record carrying idempotency, fingerprint, and audit summaries.
 */
data class OperationRecord(
    val id: String,
    val idempotencyKey: String,
    val commandFingerprint: String,
    val commandKind: LedgerCommandKind,
    val recordedAt: Instant,
    val resultRevision: LedgerRevision,
    val resultSummary: String,
    val auditSummary: String = "{}",
)

/**
 * Derived pool balance (`SUM(postings.delta)`). Never stored as a writable column.
 */
data class PoolBalance(
    val poolId: String,
    val kind: PoolKind,
    val balance: Money,
)

/**
 * Compile-time capability minted exclusively by [LedgerCoordinator] inside `:core`
 * so no adapter or UI caller can invoke [LedgerStorePort.performWrite] directly.
 */
class LedgerWriteAuthorization internal constructor()

/**
 * Synchronous database write surface executed inside one `BEGIN IMMEDIATE` transaction.
 * Methods must never suspend or prompt for user input.
 */
interface LedgerWriteTransaction {
    fun currentRevision(): LedgerRevision
    fun snapshot(): LedgerSnapshot

    fun matchesFingerprint(stored: String, proposed: String): Boolean
    fun operation(idempotencyKey: String): OperationRecord?
    fun insertOperation(operation: OperationRecord)
    fun updateOperationResult(operationId: String, revision: LedgerRevision, summary: String)
    fun setRevision(revision: LedgerRevision)

    fun insertTransaction(transaction: Transaction)
    fun updateTransactionStates(states: List<PlannedTransactionState>)
    fun updateTransactions(transactions: List<Transaction>)
    fun replaceExpenseBudgetLinks(replacements: List<PlannedExpenseLinksReplacement>, operationId: String)
    fun insertExpenseBudgetLinks(links: List<ExpenseBudgetLink>, operationId: String)
    fun replaceIncomeAllocations(replacements: List<PlannedIncomeAllocationsReplacement>)
    fun insertIncomeAllocations(allocations: List<IncomeAllocation>)
    fun insertPostings(postings: List<PlannedPosting>, operationId: String, recordedAt: Instant)
    fun insertProvenance(
        lots: List<PlannedLot>,
        movements: List<PlannedMovement>,
        operationId: String,
        recordedAt: Instant,
    )

    fun createBudget(creation: PlannedBudgetCreation, operationId: String, recordedAt: Instant)
    fun adjustBudget(adjustment: PlannedBudgetAdjustment, operationId: String, recordedAt: Instant)
    fun updateBudgetLifecycle(lifecycle: PlannedBudgetLifecycle, operationId: String, recordedAt: Instant)
    fun insertSettlements(creations: List<PlannedSettlementCreation>, operationId: String, recordedAt: Instant)
    fun updateSettlements(updates: List<PlannedSettlementUpdate>)

    fun insertCategory(category: CategoryDefinition, recordedAt: Instant)
    fun updateCategory(category: CategoryDefinition, recordedAt: Instant)

    fun insertTrashGroups(groups: List<TrashGroup>)
    fun purgeMembers(members: List<TrashMember>)
    fun deleteTrashGroups(groupIds: List<String>)
}

/**
 * Application-layer storage port implemented by `:data`'s SQLCipher adapter.
 */
interface LedgerStorePort {
    suspend fun currentRevision(): LedgerRevision
    suspend fun readSnapshot(): LedgerSnapshot

    suspend fun readCategories(includeDeleted: Boolean = false): List<CategoryDefinition>
    suspend fun readBudgets(includeDeleted: Boolean = false): List<Budget>
    suspend fun readTransactions(): List<Transaction>
    suspend fun poolBalances(): List<PoolBalance>

    suspend fun <T> performWrite(
        authorizedBy: LedgerWriteAuthorization,
        body: (LedgerWriteTransaction) -> T,
    ): T

    suspend fun businessTableCounts(): Map<String, Int>
    suspend fun postingDeltaSum(): Money
}
