package com.abacus.core.domain

/**
 * Three ledger fund pool kinds.
 * Savings and unallocated pools must maintain balance `>= 0`; budget pools may go negative after overdraft confirmation.
 */
enum class PoolKind(val wireName: String) {
    BUDGET("budget"),
    SAVINGS("savings"),
    UNALLOCATED("unallocated"),
    ;

    val requiresNonNegativeBalance: Boolean
        get() = this == SAVINGS || this == UNALLOCATED
}

/**
 * Fund pool identity. Balances are strictly derived from [Posting] records, never stored as mutable fields.
 */
data class Pool(
    val id: String,
    val kind: PoolKind,
    val budgetId: String? = null,
) {
    init {
        if (id.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("pool.id")
        }
        when (kind) {
            PoolKind.BUDGET -> {
                if (budgetId.isNullOrEmpty()) {
                    throw LedgerInputViolation.BudgetPoolRequiresBudgetId(poolId = id)
                }
            }
            PoolKind.SAVINGS, PoolKind.UNALLOCATED -> {
                if (budgetId != null) {
                    throw LedgerInputViolation.NonBudgetPoolHasBudgetId(poolId = id, budgetId = budgetId)
                }
            }
        }
    }
}

/**
 * One slice of an income split targeting a specific pool.
 */
data class IncomeAllocation(
    val incomeId: String,
    val poolId: String,
    val amount: Money,
) {
    init {
        if (incomeId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("allocation.incomeId")
        }
        if (poolId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("allocation.poolId")
        }
        if (!amount.isPositive) {
            throw LedgerError.Invariant(LedgerInvariantViolation.AllocationAmountNotPositive(amount))
        }
    }
}

/**
 * Append-only pool balance delta fact (`pool balance = SUM(postings.delta)`).
 */
data class Posting(
    val id: String,
    val operationId: String,
    val poolId: String,
    val delta: Money,
    val effectiveDate: LedgerDate,
    val reversesPostingId: String? = null,
    val settlementId: String? = null,
) {
    init {
        if (id.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("posting.id")
        }
        if (operationId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("posting.operationId")
        }
        if (poolId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("posting.poolId")
        }
    }
}

/**
 * Immutable provenance slice. Remaining amount is strictly derived from [LotMovement] rows.
 */
data class FundLot(
    val id: String,
    val poolId: String,
    val originalAmount: Money,
    val originOperationId: String,
    val parentLotId: String? = null,
    val settlementId: String? = null,
    val issuedOn: LedgerDate,
) {
    init {
        if (id.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("lot.id")
        }
        if (poolId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("lot.poolId")
        }
        if (originOperationId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("lot.originOperationId")
        }
        if (!originalAmount.isPositive) {
            throw LedgerInvariantViolation.LotOriginalAmountNotPositive(lotId = id, amount = originalAmount)
        }
    }
}

/**
 * Provenance movement kinds against a [FundLot] or pool deficit.
 */
enum class LotMovementKind(val wireName: String) {
    ISSUE("issue"),
    TRANSFER_OUT("transferOut"),
    TRANSFER_IN("transferIn"),
    CONSUME("consume"),
    RELEASE("release"),
    COMPENSATE("compensate"),
    DEFICIT("deficit"),
    ;

    val isDeficit: Boolean
        get() = this == DEFICIT
}

/**
 * Append-only provenance movement fact (`lot remaining = SUM(movements.amount)`).
 */
data class LotMovement(
    val id: String,
    val lotId: String?,
    val poolId: String,
    val operationId: String,
    val kind: LotMovementKind,
    val amount: Money,
    val effectiveDate: LedgerDate,
    val postingId: String? = null,
    val sourceMovementId: String? = null,
    val reversesMovementId: String? = null,
    val consumedExpenseId: String? = null,
    val deficitId: String? = null,
) {
    init {
        if (id.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("movement.id")
        }
        if (poolId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("movement.poolId")
        }
        if (operationId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("movement.operationId")
        }
        if (kind.isDeficit) {
            if (lotId != null) {
                throw LedgerInvariantViolation.DeficitMovementHasLot(movementId = id, lotId = lotId)
            }
            if (amount == Money.ZERO) {
                throw LedgerInvariantViolation.ZeroAmountMovement(movementId = id, kind = kind)
            }
        } else {
            if (lotId == null) {
                throw LedgerInvariantViolation.LotMovementWithoutLot(movementId = id, kind = kind)
            }
            if (lotId.isEmpty()) {
                throw LedgerInputViolation.EmptyIdentifier("movement.lotId")
            }
            if (amount == Money.ZERO) {
                throw LedgerInvariantViolation.ZeroAmountMovement(movementId = id, kind = kind)
            }
        }
    }
}
