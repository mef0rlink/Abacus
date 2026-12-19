import Foundation

/// Stable error codes shared by the Application layer and adapters.
///
/// These mirror architecture §15. P0 only freezes the enum of codes; the concrete
/// throwing sites arrive with the ports in P1/P2/P6.
public enum LedgerErrorCode: String, Error, Equatable, Sendable, Codable, CaseIterable {
    case stalePlan = "STALE_PLAN"
    case databaseLocked = "DATABASE_LOCKED"
    case writeBarrierActive = "WRITE_BARRIER_ACTIVE"
    case sessionExpired = "SESSION_EXPIRED"
    case refundExceedsExpense = "REFUND_EXCEEDS_EXPENSE"
    case insufficientRecoverableFunds = "INSUFFICIENT_RECOVERABLE_FUNDS"
    case backupIncompatible = "BACKUP_INCOMPATIBLE"
    case idempotencyConflict = "IDEMPOTENCY_CONFLICT"
    /// The user must explicitly confirm an overdraft before it is written.
    case overdraftNotConfirmed = "OVERDRAFT_NOT_CONFIRMED"
    /// The command's write path is not implemented yet (e.g. P4 transfer/archive).
    case commandNotSupported = "COMMAND_NOT_SUPPORTED"
    /// The in-transaction re-derivation disagreed with the prepared plan.
    case planImpactChanged = "PLAN_IMPACT_CHANGED"
    /// A budget end-date shrink would orphan already-linked expenses and needs the
    /// user's explicit resolution; P2 refuses until that flow exists.
    case budgetShorteningUnresolved = "BUDGET_SHORTENING_UNRESOLVED"
}
