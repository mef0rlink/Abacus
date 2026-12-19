import Foundation

/// Bridges the pure-domain ``LedgerError`` to the stable codes frozen in P0
/// (``LedgerErrorCode``, architecture §15).
///
/// Domain stays unaware of transport codes; the Application layer owns the
/// mapping. P1 only has a throwing site for the refund cap, so only that code is
/// produced; later phases extend this switch as their planner/commit sites land.
extension LedgerError {
    /// The stable error code for this failure, or `nil` when the failure has no
    /// dedicated code yet (it is still surfaced as a typed domain error).
    public var errorCode: LedgerErrorCode? {
        switch self {
        case .invariant(let violation):
            return violation.errorCode
        case .input:
            return nil
        }
    }
}

extension LedgerInvariantViolation {
    /// The stable error code for this invariant, when one exists.
    public var errorCode: LedgerErrorCode? {
        switch self {
        case .refundExceedsOriginal:
            return .refundExceedsExpense
        case .budgetShorteningConflictsWithLinkedExpenses:
            return .budgetShorteningUnresolved
        case .settlementRecoveryInsufficient:
            return .insufficientRecoverableFunds
        default:
            return nil
        }
    }
}
