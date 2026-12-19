package com.abacus.core.domain

/**
 * Domain input and reference validation failures (missing/blank fields, unknown or deleted entities,
 * or requests that exceed available non-overdraft balances).
 */
sealed class LedgerInputViolation(message: String) : RuntimeException(message) {
    data class EmptyIdentifier(val field: String) :
        LedgerInputViolation("$field must not be empty")

    data class EmptyName(val field: String) :
        LedgerInputViolation("$field must not be blank")

    data class AmountNotPositive(val field: String, val value: Money) :
        LedgerInputViolation("$field must be > 0, got ${value.decimalString}")

    data object RefundRequiresOriginalExpense :
        LedgerInputViolation("a refund must reference an original expense")

    data class NonRefundHasOriginalExpense(val type: TransactionType) :
        LedgerInputViolation("${type.wireName} must not reference an original expense")

    data class BudgetPoolRequiresBudgetId(val poolId: String) :
        LedgerInputViolation("budget pool $poolId requires a budgetId")

    data class NonBudgetPoolHasBudgetId(val poolId: String, val budgetId: String) :
        LedgerInputViolation("non-budget pool $poolId must not reference budget $budgetId")

    data class UnknownPool(val poolId: String) :
        LedgerInputViolation("unknown pool $poolId")

    data class UnknownBudget(val budgetId: String) :
        LedgerInputViolation("unknown budget $budgetId")

    data class DeletedBudget(val budgetId: String) :
        LedgerInputViolation("budget $budgetId is deleted")

    data class UnknownExpense(val expenseId: String) :
        LedgerInputViolation("unknown expense $expenseId")

    data class DeletedExpense(val expenseId: String) :
        LedgerInputViolation("expense $expenseId is deleted")

    data class OriginalExpenseNotExpense(val found: TransactionType) :
        LedgerInputViolation("refund original must be an expense, found ${found.wireName}")

    data class EmptyAllocations(val incomeId: String) :
        LedgerInputViolation("income $incomeId has no allocation slices")

    data class UnknownCategory(val categoryId: String) :
        LedgerInputViolation("unknown category $categoryId")

    data class DeletedCategory(val categoryId: String) :
        LedgerInputViolation("category $categoryId is deleted")

    data class InsufficientPoolBalance(val poolId: String, val balance: Money, val requested: Money) :
        LedgerInputViolation("pool $poolId balance ${balance.decimalString} cannot cover ${requested.decimalString}")

    data class InsufficientRecoverableFunds(val requested: Money, val available: Money) :
        LedgerInputViolation("recoverable funds ${available.decimalString} cannot cover ${requested.decimalString}")

    data class UnknownLot(val lotId: String) :
        LedgerInputViolation("unknown fund lot $lotId")

    data class UnknownMovement(val movementId: String) :
        LedgerInputViolation("unknown lot movement $movementId")

    data class DuplicateBudget(val budgetId: String) :
        LedgerInputViolation("budget $budgetId already exists")

    data class DuplicateCategory(val categoryId: String) :
        LedgerInputViolation("category $categoryId already exists")

    data class ArchivedBudgetRequiresExtension(val budgetId: String) :
        LedgerInputViolation("archived budget $budgetId requires extension to change endDate")

    data class UnknownSettlement(val settlementId: String) :
        LedgerInputViolation("unknown settlement $settlementId")

    data class UnusedSettlementRecoverySelection(val settlementId: String) :
        LedgerInputViolation("settlement recovery selection for $settlementId was not needed")

    data class ExpenseAlreadyLinked(val expenseId: String, val budgetId: String) :
        LedgerInputViolation("expense $expenseId is already linked to budget $budgetId")

    data class BudgetNotDeleted(val budgetId: String) :
        LedgerInputViolation("budget $budgetId is not deleted")

    data class CategoryNotDeleted(val categoryId: String) :
        LedgerInputViolation("category $categoryId is not deleted")

    data class ExpenseNotDeleted(val expenseId: String) :
        LedgerInputViolation("expense $expenseId is not deleted")

    data class UnknownTrashGroup(val groupId: String) :
        LedgerInputViolation("unknown trash group $groupId")

    data class TrashExpired(val groupId: String) :
        LedgerInputViolation("trash group $groupId has passed the 30-day restore deadline")
}

/**
 * Domain invariant violations raised when two financial or structural facts contradict each other.
 */
sealed class LedgerInvariantViolation(message: String) : RuntimeException(message) {
    data class TransactionAmountNotPositive(val value: Money) :
        LedgerInvariantViolation("transaction amount ${value.decimalString} must be > 0")

    data class BudgetIssuanceNotPositive(val value: Money) :
        LedgerInvariantViolation("budget issuance ${value.decimalString} must be > 0")

    data class AllocationAmountNotPositive(val amount: Money) :
        LedgerInvariantViolation("income allocation has non-positive amount ${amount.decimalString}")

    data class IncomeWithoutAllocations(val income: Money) :
        LedgerInvariantViolation("income ${income.decimalString} has no allocations")

    data class AllocationTotalMismatch(val income: Money, val allocated: Money) :
        LedgerInvariantViolation("allocations total ${allocated.decimalString} != income ${income.decimalString}")

    data class RefundExceedsOriginal(val refunded: Money, val original: Money) :
        LedgerInvariantViolation("cumulative refunds ${refunded.decimalString} exceed original ${original.decimalString}")

    data class InvalidDateRange(val start: LedgerDate, val end: LedgerDate) :
        LedgerInvariantViolation("invalid date range ${start.iso8601}..${end.iso8601}: start must be <= end")

    data class ExpenseOutsideBudgetRange(
        val expenseId: String,
        val budgetId: String,
        val date: LedgerDate,
        val start: LedgerDate,
        val end: LedgerDate,
    ) : LedgerInvariantViolation(
        "expense $expenseId on ${date.iso8601} is outside budget $budgetId [${start.iso8601}, ${end.iso8601}]",
    )

    data class DuplicateBudgetLink(val expenseId: String, val budgetId: String) :
        LedgerInvariantViolation("expense $expenseId links budget $budgetId more than once")

    data class BudgetLinkAmountMismatch(
        val expenseId: String,
        val budgetId: String,
        val expected: Money,
        val actual: Money,
    ) : LedgerInvariantViolation(
        "expense $expenseId -> budget $budgetId deducted ${actual.decimalString}, expected full ${expected.decimalString}",
    )

    data class LinkAmountNotPositive(val expenseId: String, val budgetId: String, val amount: Money) :
        LedgerInvariantViolation("expense $expenseId -> budget $budgetId link amount ${amount.decimalString} must be > 0")

    data class DuplicatePool(val poolId: String) :
        LedgerInvariantViolation("duplicate pool id $poolId")

    data class DuplicateSingletonPool(val kind: PoolKind) :
        LedgerInvariantViolation("more than one ${kind.wireName} pool exists")

    data class LotOriginalAmountNotPositive(val lotId: String, val amount: Money) :
        LedgerInvariantViolation("lot $lotId originalAmount ${amount.decimalString} must be > 0")

    data class LotMovementWithoutLot(val movementId: String, val kind: LotMovementKind) :
        LedgerInvariantViolation("lot movement $movementId of kind ${kind.wireName} requires a lotId")

    data class DeficitMovementHasLot(val movementId: String, val lotId: String) :
        LedgerInvariantViolation("deficit movement $movementId must not reference lot $lotId")

    data class ZeroAmountMovement(val movementId: String, val kind: LotMovementKind) :
        LedgerInvariantViolation("lot movement $movementId of kind ${kind.wireName} has zero amount")

    data class LotRemainingNegative(val lotId: String, val remaining: Money) :
        LedgerInvariantViolation("lot $lotId derived remaining ${remaining.decimalString} is negative")

    data class OutstandingDeficitNegative(val poolId: String, val deficit: Money) :
        LedgerInvariantViolation("pool $poolId outstanding deficit ${deficit.decimalString} is negative")

    data class SavingsPoolNegative(val poolId: String, val balance: Money) :
        LedgerInvariantViolation("savings pool $poolId balance ${balance.decimalString} is negative")

    data class UnallocatedPoolNegative(val poolId: String, val balance: Money) :
        LedgerInvariantViolation("unallocated pool $poolId balance ${balance.decimalString} is negative")

    data class PoolLotMismatch(
        val poolId: String,
        val postingBalance: Money,
        val lotBalance: Money,
        val deficit: Money,
    ) : LedgerInvariantViolation(
        "pool $poolId posting balance ${postingBalance.decimalString} != lots ${lotBalance.decimalString} - deficit ${deficit.decimalString}",
    )

    data class RefundRestorationExceedsDeduction(
        val budgetId: String,
        val restored: Money,
        val deducted: Money,
    ) : LedgerInvariantViolation(
        "refund restoration ${restored.decimalString} for budget $budgetId exceeds original deduction ${deducted.decimalString}",
    )

    data class BudgetShorteningConflictsWithLinkedExpenses(
        val budgetId: String,
        val newEndDate: LedgerDate,
        val linkedExpenseIds: List<String>,
    ) : LedgerInvariantViolation(
        "shortening budget $budgetId to ${newEndDate.iso8601} conflicts with linked expenses: ${linkedExpenseIds.joinToString(",")}",
    )

    data class DuplicateProvenanceId(val id: String) :
        LedgerInvariantViolation("duplicate provenance id $id")

    data class MissingProvenanceReference(val id: String) :
        LedgerInvariantViolation("missing provenance reference $id")

    data class InvalidMovementSign(
        val movementId: String,
        val kind: LotMovementKind,
        val amount: Money,
    ) : LedgerInvariantViolation("movement $movementId of kind ${kind.wireName} has invalid sign ${amount.decimalString}")

    data class MovementPoolMismatch(
        val movementId: String,
        val poolId: String,
        val lotPoolId: String,
    ) : LedgerInvariantViolation("movement $movementId is in pool $poolId, lot is in $lotPoolId")

    data class MovementReferenceNotEarlier(
        val movementId: String,
        val referenceId: String,
    ) : LedgerInvariantViolation("movement $movementId references $referenceId which is not earlier in write order")

    data class TransferInMissingSource(val movementId: String) :
        LedgerInvariantViolation("transferIn movement $movementId is missing its sourceMovementId")

    data class TransferPairMismatch(
        val movementId: String,
        val sourceId: String,
    ) : LedgerInvariantViolation("transferIn movement $movementId does not match transferOut $sourceId")

    data class ReleaseSourceNotConsume(
        val movementId: String,
        val sourceId: String,
    ) : LedgerInvariantViolation("release movement $movementId points to non-consume $sourceId")

    data class ReleaseScopeMismatch(
        val movementId: String,
        val sourceId: String,
    ) : LedgerInvariantViolation("release movement $movementId does not match scope of consume $sourceId")

    data class DeficitPoolMismatch(
        val deficitId: String,
        val expectedPoolId: String,
        val movementPoolId: String,
    ) : LedgerInvariantViolation("deficit $deficitId belongs to pool $expectedPoolId, got $movementPoolId")

    data class ParentOriginMismatch(
        val lotId: String,
        val parentId: String,
    ) : LedgerInvariantViolation("child lot $lotId originOperationId does not match parent $parentId")

    data class ChildShareExceedsParent(
        val lotId: String,
        val parentId: String,
        val share: Money,
        val parentShare: Money,
    ) : LedgerInvariantViolation("child lot $lotId share ${share.decimalString} exceeds parent $parentId ${parentShare.decimalString}")

    data class LotRemainingExceedsOriginal(
        val lotId: String,
        val remaining: Money,
        val original: Money,
    ) : LedgerInvariantViolation("lot $lotId remaining ${remaining.decimalString} exceeds original ${original.decimalString}")

    data class ReleaseExceedsConsume(
        val movementId: String,
        val released: Money,
        val consumed: Money,
    ) : LedgerInvariantViolation("release $movementId total ${released.decimalString} exceeds consumed ${consumed.decimalString}")

    data class ReleaseSourceUnavailable(
        val poolId: String,
        val expenseId: String,
        val requested: Money,
    ) : LedgerInvariantViolation("pool $poolId has no releasable consume fragments for expense $expenseId covering ${requested.decimalString}")

    data class CompensationSameDirection(
        val movementId: String,
        val original: Money,
        val compensation: Money,
    ) : LedgerInvariantViolation("compensation ${compensation.decimalString} for $movementId has same sign as ${original.decimalString}")

    data class DuplicateCompensation(
        val movementId: String,
        val compensated: Money,
        val original: Money,
    ) : LedgerInvariantViolation("cumulative compensation ${compensated.decimalString} for $movementId exceeds ${original.decimalString}")

    data class RecoveryGapAlreadyResolved(val expenseId: String) :
        LedgerInvariantViolation("expense $expenseId has no unresolved provenance gaps")

    data class RecoveryTargetNotGap(
        val targetPoolId: String,
        val expenseId: String,
        val deficitId: String,
    ) : LedgerInvariantViolation("pool $targetPoolId has no unresolved gap $deficitId for expense $expenseId")

    data class RecoveryInvalidSourceMismatch(
        val expenseId: String,
        val expected: List<String>,
        val provided: List<String>,
    ) : LedgerInvariantViolation("recovery for expense $expenseId invalid source mismatch: expected $expected, got $provided")

    data class RecoverySourceNotAllowed(
        val lotId: String,
        val poolId: String,
    ) : LedgerInvariantViolation("lot $lotId in pool $poolId is not an allowed recovery source")

    data class RecoverySelectionExceedsAvailable(
        val lotId: String,
        val requested: Money,
        val available: Money,
    ) : LedgerInvariantViolation("recovery selection on $lotId requests ${requested.decimalString}, available ${available.decimalString}")

    data class RecoveryGapMismatch(
        val expenseId: String,
        val unresolved: Money,
        val selected: Money,
    ) : LedgerInvariantViolation("recovery selected ${selected.decimalString} != unresolved gap ${unresolved.decimalString} for $expenseId")

    data class DuplicateRecoveryLot(val lotId: String) :
        LedgerInvariantViolation("recovery selects lot $lotId more than once")

    data class RecoveryTransferLinkMissing(val lotId: String) :
        LedgerInvariantViolation("child lot $lotId is missing its transfer link")

    data class SettlementGenerationNotPositive(val generation: Int) :
        LedgerInvariantViolation("settlement lifecycleGeneration $generation must be >= 1")

    data class SettlementTargetNegative(val amount: Money) :
        LedgerInvariantViolation("settlement targetAmount ${amount.decimalString} must be >= 0")

    data class SettlementCarriedNegative(val amount: Money) :
        LedgerInvariantViolation("settlement carriedAmount ${amount.decimalString} must be >= 0")

    data class SettlementCarriedExceedsTarget(val carried: Money, val target: Money) :
        LedgerInvariantViolation("settlement carried ${carried.decimalString} exceeds target ${target.decimalString}")

    data class BudgetNotArchivable(val budgetId: String, val status: BudgetStatus) :
        LedgerInvariantViolation("budget $budgetId in status ${status.wireName} cannot be archived yet")

    data class SettlementRecoveryInsufficient(val budgetId: String, val requested: Money, val available: Money) :
        LedgerInvariantViolation("settlement recovery for budget $budgetId needs ${requested.decimalString}, available ${available.decimalString}")

    data class DuplicateSettlementSelection(val lotId: String) :
        LedgerInvariantViolation("settlement recovery selects lot $lotId more than once")

    data class SettlementSelectionNotAllowed(val settlementId: String, val lotId: String, val poolId: String) :
        LedgerInvariantViolation("lot $lotId in pool $poolId is not allowed for settlement $settlementId")

    data class SettlementSelectionExceedsAvailable(val lotId: String, val requested: Money, val available: Money) :
        LedgerInvariantViolation("settlement recovery on $lotId requests ${requested.decimalString}, available ${available.decimalString}")
}

/**
 * Unified domain error distinguishing input/reference violations from invariant contradictions.
 */
sealed class LedgerError(message: String) : RuntimeException(message) {
    data class Input(val violation: LedgerInputViolation) : LedgerError(violation.message.orEmpty())
    data class Invariant(val violation: LedgerInvariantViolation) : LedgerError(violation.message.orEmpty())
}
