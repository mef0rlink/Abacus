package com.abacus.core.domain

import java.time.Instant
import kotlinx.serialization.Serializable

data class EditExpenseCommand(
    val id: String,
    val expenseId: String,
    val amount: Money,
    val occurredAt: Instant,
    val recordedAt: Instant,
    val category: CategorySnapshot = CategorySnapshot.UNCATEGORIZED,
    val budgetIds: List<String> = emptyList(),
    val note: String? = null,
    val settlementRecoverySelections: List<SettlementRecoverySelection> = emptyList(),
)

data class PlannedExpenseLinksReplacement(
    val expenseId: String,
    val links: List<ExpenseBudgetLink>,
)

@Serializable
data class IncomeRecoverySelection(
    val rootLotId: String,
    val poolId: String,
    val lotId: String,
    val amount: Money,
    val isAlternative: Boolean = false,
)

data class DeleteTransactionCommand(
    val id: String,
    val transactionId: String,
    val recordedAt: Instant,
    val incomeRecoverySelections: List<IncomeRecoverySelection> = emptyList(),
    val settlementRecoverySelections: List<SettlementRecoverySelection> = emptyList(),
)

data class RestoreTransactionCommand(
    val id: String,
    val transactionId: String,
    val recordedAt: Instant,
)

data class EditTransactionCommand(
    val id: String,
    val transactionId: String,
    val amount: Money,
    val occurredAt: Instant,
    val recordedAt: Instant,
    val category: CategorySnapshot = CategorySnapshot.UNCATEGORIZED,
    val note: String? = null,
    val incomeAllocations: List<IncomeAllocationTarget> = emptyList(),
    val incomeRecoverySelections: List<IncomeRecoverySelection> = emptyList(),
    val settlementRecoverySelections: List<SettlementRecoverySelection> = emptyList(),
)

data class PlannedIncomeAllocationsReplacement(
    val incomeId: String,
    val allocations: List<IncomeAllocation>,
)

@Serializable
data class IncomeRecoveryAudit(
    val incomeId: String,
    val rootLotId: String,
    val sourcePoolId: String,
    val sourceLotId: String,
    val amount: Money,
    val isAlternative: Boolean,
    val hops: List<RecoveryAllocation.TransferHop>,
)

data class IncomeSourceCandidate(
    val rootLotId: String,
    val poolId: String,
    val lotId: String,
    val available: Money,
    val isAlternative: Boolean,
) {
    val id: String
        get() = "$rootLotId#$lotId#$isAlternative"
}

object IncomeSourceResolver {
    fun roots(
        snapshot: LedgerSnapshot,
        incomeId: String,
    ): List<FundLot> {
        val operation = snapshot.transactionOperationIds[incomeId]
            ?: throw LedgerInputViolation.EmptyIdentifier("income.originOperation")
        val operations = (snapshot.incomeOperationIds[incomeId] ?: listOf(operation)).toSet()
        return snapshot.lots.filter {
            it.originOperationId in operations &&
                it.parentLotId == null &&
                it.originalAmount > (snapshot.incomeRetractions[it.id] ?: Money.ZERO)
        }
    }

    fun candidates(
        snapshot: LedgerSnapshot,
        incomeId: String,
    ): List<IncomeSourceCandidate> {
        val roots = roots(snapshot = snapshot, incomeId = incomeId)
        val index = snapshot.lots.associateBy { it.id }
        val remaining = snapshot.lots.associate { lot ->
            lot.id to LedgerCalculator.lotRemaining(lotId = lot.id, movements = snapshot.movements)
        }
        val systemHolderPoolIds = snapshot.pools
            .asSequence()
            .filter { it.kind == PoolKind.SAVINGS || it.kind == PoolKind.UNALLOCATED }
            .map { it.id }
            .toSet()

        val result = ArrayList<IncomeSourceCandidate>()
        for (root in roots) {
            fun isDescendant(lot: FundLot): Boolean {
                var current: FundLot? = lot
                val seen = HashSet<String>()
                while (current != null && seen.add(current.id)) {
                    if (current.id == root.id) return true
                    current = current.parentLotId?.let { index[it] }
                }
                return false
            }

            val family = snapshot.lots.filter(::isDescendant)
            val holders = HashSet<String>(systemHolderPoolIds)
            for (lot in family) {
                holders.add(lot.poolId)
            }
            for (lot in snapshot.lots) {
                if (lot.poolId !in holders) continue
                val poolBalance = LedgerCalculator.poolBalance(poolId = lot.poolId, postings = snapshot.postings)
                val positive = if (poolBalance.isNegative) Money.ZERO else poolBalance
                val available = minOf(remaining[lot.id] ?: Money.ZERO, positive)
                if (!available.isPositive) continue
                result.add(
                    IncomeSourceCandidate(
                        rootLotId = root.id,
                        poolId = lot.poolId,
                        lotId = lot.id,
                        available = available,
                        isAlternative = !isDescendant(lot),
                    ),
                )
            }
        }
        return result
    }
}
