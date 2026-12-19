package com.abacus.core.domain

import java.time.Instant
import kotlinx.serialization.Serializable

/**
 * One budget-generation archival carryover.
 *
 * `targetAmount` is `T = max(R, 0)` for the generation's pre-archive corrected balance `R`;
 * `carriedAmount` is the net amount actually moved to savings (`S`).
 * `carriedAmount` is strictly derived from tagged postings when reading and planning.
 */
data class BudgetSettlement(
    val id: String,
    val budgetId: String,
    val lifecycleGeneration: Int,
    val targetAmount: Money,
    val carriedAmount: Money,
    val sourceSettlementId: String? = null,
    val reversesSettlementId: String? = null,
    val operationId: String,
    val effectiveDate: LedgerDate,
) {
    init {
        if (id.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("settlement.id")
        }
        if (budgetId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("settlement.budgetId")
        }
        if (operationId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("settlement.operationId")
        }
        if (lifecycleGeneration < 1) {
            throw LedgerInvariantViolation.SettlementGenerationNotPositive(lifecycleGeneration)
        }
        if (targetAmount.isNegative) {
            throw LedgerInvariantViolation.SettlementTargetNegative(targetAmount)
        }
        if (carriedAmount.isNegative) {
            throw LedgerInvariantViolation.SettlementCarriedNegative(carriedAmount)
        }
        if (carriedAmount > targetAmount) {
            throw LedgerInvariantViolation.SettlementCarriedExceedsTarget(
                carried = carriedAmount,
                target = targetAmount,
            )
        }
    }
}

/**
 * User-selected source fragment for returning a settlement's carried-over money.
 */
@Serializable
data class SettlementRecoverySelection(
    val settlementId: String,
    val rootLotId: String,
    val poolId: String,
    val lotId: String,
    val amount: Money,
    val isAlternative: Boolean = false,
)

/**
 * Resolver-derived option for returning a settlement's carried-over money.
 * `isAlternative == false` is a same-source fragment; `true` is an explicit replacement.
 */
data class SettlementSourceCandidate(
    val settlementId: String,
    val rootLotId: String,
    val poolId: String,
    val lotId: String,
    val available: Money,
    val isAlternative: Boolean,
)

data class ArchiveBudgetCommand(
    val id: String,
    val budgetId: String,
    val occurredAt: Instant,
    val recordedAt: Instant,
    val note: String? = null,
)

data class ExtendBudgetCommand(
    val id: String,
    val budgetId: String,
    val newEndDate: LedgerDate,
    val occurredAt: Instant,
    val recordedAt: Instant,
    val note: String? = null,
    val recoverySelections: List<SettlementRecoverySelection> = emptyList(),
)

data class LinkExpenseBudgetCommand(
    val id: String,
    val expenseId: String,
    val budgetId: String,
    val occurredAt: Instant,
    val recordedAt: Instant,
    val note: String? = null,
    val recoverySelections: List<SettlementRecoverySelection> = emptyList(),
)

data class MissingPeriodExpenseCandidate(
    val expenseId: String,
    val amount: Money,
    val accountingDate: LedgerDate,
    val categoryName: String,
    val note: String?,
    val alreadyLinkedBudgetIds: List<String>,
)

@Serializable
data class SettlementRecoveryAudit(
    val settlementId: String,
    val budgetId: String,
    val lifecycleGeneration: Int,
    val invalidSourceLotIds: List<String>,
    val sourcePoolId: String,
    val sourceLotId: String,
    val amount: Money,
    val isAlternative: Boolean,
    val originPoolId: String,
    val originLotId: String,
    val hops: List<RecoveryAllocation.TransferHop>,
)
