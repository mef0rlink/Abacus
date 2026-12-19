package com.abacus.core.application

import com.abacus.core.domain.LedgerCommandKind
import com.abacus.core.domain.LedgerRevision
import com.abacus.core.domain.Money

/**
 * Failures raised by the unified [LedgerCoordinator] write/read pipeline.
 */
sealed class LedgerCoordinatorError(message: String) : RuntimeException(message) {
    abstract val errorCode: LedgerErrorCode

    data object DatabaseLocked : LedgerCoordinatorError("the ledger is locked") {
        override val errorCode: LedgerErrorCode get() = LedgerErrorCode.DATABASE_LOCKED
    }

    data object WriteBarrierActive : LedgerCoordinatorError("the write barrier is active") {
        override val errorCode: LedgerErrorCode get() = LedgerErrorCode.WRITE_BARRIER_ACTIVE
    }

    data class SessionExpired(
        val expected: LedgerSessionId,
        val actual: LedgerSessionId?,
    ) : LedgerCoordinatorError("plan session ${expected.value} is stale (current ${actual?.value ?: "locked"})") {
        override val errorCode: LedgerErrorCode get() = LedgerErrorCode.SESSION_EXPIRED
    }

    data class UnsupportedCommand(
        val kind: LedgerCommandKind,
    ) : LedgerCoordinatorError("command ${kind.wireName} is not a supported P2 write path") {
        override val errorCode: LedgerErrorCode get() = LedgerErrorCode.COMMAND_NOT_SUPPORTED
    }

    data class IdempotencyConflict(
        val idempotencyKey: String,
    ) : LedgerCoordinatorError("idempotency key $idempotencyKey was already used for a different command") {
        override val errorCode: LedgerErrorCode get() = LedgerErrorCode.IDEMPOTENCY_CONFLICT
    }

    data class StalePlan(
        val expected: LedgerRevision,
        val actual: LedgerRevision,
    ) : LedgerCoordinatorError("STALE_PLAN: expected revision ${expected.value}, actual ${actual.value}") {
        override val errorCode: LedgerErrorCode get() = LedgerErrorCode.STALE_PLAN
    }

    data class ConfirmationRequired(
        val overdraftTotal: Money,
    ) : LedgerCoordinatorError("overdraft of ${overdraftTotal.decimalString} requires explicit confirmation") {
        override val errorCode: LedgerErrorCode get() = LedgerErrorCode.OVERDRAFT_NOT_CONFIRMED
    }

    data object PlanImpactChanged : LedgerCoordinatorError("the plan impact changed since it was prepared") {
        override val errorCode: LedgerErrorCode get() = LedgerErrorCode.PLAN_IMPACT_CHANGED
    }

    data class OperationCorrupted(
        val operationId: String,
    ) : LedgerCoordinatorError("operation $operationId has an unreadable result summary") {
        override val errorCode: LedgerErrorCode get() = LedgerErrorCode.PLAN_IMPACT_CHANGED
    }
}
