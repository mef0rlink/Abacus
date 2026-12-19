package com.abacus.core.application

import com.abacus.core.domain.LedgerError
import com.abacus.core.domain.LedgerInputViolation
import com.abacus.core.domain.LedgerInvariantViolation

/**
 * Stable wire/application error codes shared across adapters and UI.
 */
enum class LedgerErrorCode(val wireCode: String) {
    STALE_PLAN("STALE_PLAN"),
    DATABASE_LOCKED("DATABASE_LOCKED"),
    WRITE_BARRIER_ACTIVE("WRITE_BARRIER_ACTIVE"),
    SESSION_EXPIRED("SESSION_EXPIRED"),
    REFUND_EXCEEDS_EXPENSE("REFUND_EXCEEDS_EXPENSE"),
    INSUFFICIENT_RECOVERABLE_FUNDS("INSUFFICIENT_RECOVERABLE_FUNDS"),
    BACKUP_INCOMPATIBLE("BACKUP_INCOMPATIBLE"),
    IDEMPOTENCY_CONFLICT("IDEMPOTENCY_CONFLICT"),
    OVERDRAFT_NOT_CONFIRMED("OVERDRAFT_NOT_CONFIRMED"),
    COMMAND_NOT_SUPPORTED("COMMAND_NOT_SUPPORTED"),
    PLAN_IMPACT_CHANGED("PLAN_IMPACT_CHANGED"),
    BUDGET_SHORTENING_UNRESOLVED("BUDGET_SHORTENING_UNRESOLVED"),
}

val LedgerError.errorCode: LedgerErrorCode?
    get() = when (this) {
        is LedgerError.Invariant -> violation.errorCode
        is LedgerError.Input -> violation.errorCode
    }

val LedgerInputViolation.errorCode: LedgerErrorCode?
    get() = when (this) {
        is LedgerInputViolation.InsufficientRecoverableFunds -> LedgerErrorCode.INSUFFICIENT_RECOVERABLE_FUNDS
        else -> null
    }

val LedgerInvariantViolation.errorCode: LedgerErrorCode?
    get() = when (this) {
        is LedgerInvariantViolation.RefundExceedsOriginal -> LedgerErrorCode.REFUND_EXCEEDS_EXPENSE
        is LedgerInvariantViolation.BudgetShorteningConflictsWithLinkedExpenses ->
            LedgerErrorCode.BUDGET_SHORTENING_UNRESOLVED
        is LedgerInvariantViolation.RecoveryGapMismatch,
        is LedgerInvariantViolation.RecoverySelectionExceedsAvailable,
        is LedgerInvariantViolation.SettlementRecoveryInsufficient,
        is LedgerInvariantViolation.SettlementSelectionExceedsAvailable ->
            LedgerErrorCode.INSUFFICIENT_RECOVERABLE_FUNDS
        else -> null
    }
