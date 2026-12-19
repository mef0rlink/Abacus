import Foundation

/// The unified domain error thrown by AbacusCore value types, validators and the
/// pure `ImpactPlanner` skeleton (architecture §15).
///
/// The two payloads keep the distinction the architecture insists on:
/// * ``input(_:)`` — a field is missing, malformed, or refers to an entity that
///   does not exist (``LedgerInputViolation``);
/// * ``invariant(_:)`` — two facts contradict each other
///   (``LedgerInvariantViolation``), e.g. cumulative refunds exceeding the
///   original expense or a derived negative balance.
///
/// Stable transport/UI error codes (`REFUND_EXCEEDS_EXPENSE`, `STALE_PLAN`, …) are
/// mapped from this type in the Application layer so that Domain stays free of
/// adapter concerns.
public enum LedgerError: Error, Equatable, Sendable {
    /// A field is missing, malformed, or refers to a missing entity.
    case input(LedgerInputViolation)
    /// Two reconstructed facts contradict each other.
    case invariant(LedgerInvariantViolation)
}

extension LedgerError: CustomStringConvertible {
    public var description: String {
        switch self {
        case .input(let violation):
            return violation.description
        case .invariant(let violation):
            return violation.description
        }
    }
}
