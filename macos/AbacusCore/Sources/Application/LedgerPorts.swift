import Foundation

/// The read-only Application port consumed by the UI query layer.
///
/// It is implemented by ``LedgerCoordinator`` (the single gated entry point), so
/// every read still passes the unlocked-session check and a locked ledger throws
/// instead of leaking data (architecture §8/§11).
public protocol LedgerReading: Sendable {
    func currentRevision() async throws -> LedgerRevision
    /// One committed snapshot used by the pre-aggregating query service.
    func ledgerSnapshot() async throws -> LedgerSnapshot
    func categories(includeDeleted: Bool) async throws -> [CategoryDefinition]
    func budgets() async throws -> [Budget]
    func transactions() async throws -> [Transaction]
    func poolBalances() async throws -> [PoolBalance]
    func budgetBalances() async throws -> [BudgetBalance]
    func statistics(in range: LedgerDateRange) async throws -> LedgerStatistics
}

/// The write side of the unified prepare → commit pipeline exposed to the UI.
///
/// The coordinator's concrete `prepare`/`commit` satisfy this protocol; the UI
/// never sees the store, so it cannot open a write around the pipeline.
public protocol LedgerWriting: Sendable {
    func prepare(command: LedgerCommand, idempotencyKey: String?) async throws -> PreparedChange
    func commit(_ prepared: PreparedChange, confirmation: UserConfirmation) async throws -> CommitResult
}
