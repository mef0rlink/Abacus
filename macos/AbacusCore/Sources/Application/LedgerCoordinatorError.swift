import Foundation

/// Errors raised by the unified write pipeline before or inside the transaction.
///
/// They map onto the stable transport codes in ``LedgerErrorCode`` so the UI never
/// has to inspect domain types (architecture §15).
public enum LedgerCoordinatorError: Error, Equatable, Sendable {
    /// The ledger is locked: even the idempotency table must not be read.
    case databaseLocked
    /// A lock-screen/foreground write barrier is engaged.
    case writeBarrierActive
    /// The plan was prepared under an older unlock session.
    case sessionExpired(expected: LedgerSessionID, actual: LedgerSessionID?)
    /// The command's write path is deliberately not open yet (P4 transfer/archive).
    case unsupportedCommand(LedgerCommandKind)
    /// The same idempotency key was already used for a different command.
    case idempotencyConflict(idempotencyKey: String)
    /// `expectedRevision` no longer matches `ledger_meta.revision`.
    case stalePlan(expected: LedgerRevision, actual: LedgerRevision)
    /// The plan needs explicit user confirmation (overdraft) that was not given.
    case confirmationRequired(overdraftTotal: Money)
    /// The in-transaction re-derivation disagreed with the prepared plan.
    case planImpactChanged
    /// A stored operation could not be decoded for idempotent replay.
    case operationCorrupted(operationID: String)
}

extension LedgerCoordinatorError {
    /// The stable error code for this failure.
    public var errorCode: LedgerErrorCode {
        switch self {
        case .databaseLocked: return .databaseLocked
        case .writeBarrierActive: return .writeBarrierActive
        case .sessionExpired: return .sessionExpired
        case .unsupportedCommand: return .commandNotSupported
        case .idempotencyConflict: return .idempotencyConflict
        case .stalePlan: return .stalePlan
        case .confirmationRequired: return .overdraftNotConfirmed
        case .planImpactChanged: return .planImpactChanged
        case .operationCorrupted: return .planImpactChanged
        }
    }
}

extension LedgerCoordinatorError: CustomStringConvertible {
    public var description: String {
        switch self {
        case .databaseLocked:
            return "the ledger is locked"
        case .writeBarrierActive:
            return "the write barrier is active"
        case .sessionExpired(let expected, let actual):
            return "plan session \(expected.value) is stale (current \(actual?.value ?? "locked"))"
        case .unsupportedCommand(let kind):
            return "command \(kind.rawValue) is not a supported P2 write path"
        case .idempotencyConflict(let key):
            return "idempotency key \(key) was already used for a different command"
        case .stalePlan(let expected, let actual):
            return "STALE_PLAN: expected revision \(expected.value), actual \(actual.value)"
        case .confirmationRequired(let overdraftTotal):
            return "overdraft of \(overdraftTotal.decimalString) requires explicit confirmation"
        case .planImpactChanged:
            return "the plan impact changed since it was prepared"
        case .operationCorrupted(let operationID):
            return "operation \(operationID) has an unreadable result summary"
        }
    }
}
