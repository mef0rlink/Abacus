import Foundation

/// Monotonic revision of the whole ledger (architecture §8).
///
/// Every domain write increments `ledger_meta.revision` inside the same
/// transaction. P0 defines the value object; P2 adds the GRDB-backed store and the
/// `prepare -> commit` flow that guarantees monotonicity.
public struct LedgerRevision: Sendable, Hashable, Comparable, Codable {
    public let value: Int64

    public init(_ value: Int64) {
        self.value = value
    }

    public static let initial = LedgerRevision(0)

    public static func < (lhs: LedgerRevision, rhs: LedgerRevision) -> Bool {
        lhs.value < rhs.value
    }

    /// The next revision. Traps only at `Int64.max`, which is unreachable in a
    /// single-user local ledger.
    public func next() -> LedgerRevision {
        LedgerRevision(value + 1)
    }
}

/// One committed operation: the atomic unit that carries the idempotency key, the
/// command fingerprint and the audit/result summaries (architecture §5/§8).
public struct OperationRecord: Sendable, Equatable {
    public let id: String
    public let idempotencyKey: String
    public let commandFingerprint: String
    public let commandKind: LedgerCommandKind
    public let recordedAt: Date
    /// The ledger revision produced by this operation.
    public let resultRevision: LedgerRevision
    /// JSON-encoded `CommitResultSummary` used to replay an idempotent commit.
    public let resultSummary: String
    /// JSON-encoded structured audit payload. P4 stores explicit recovery
    /// allocations here so the invalid source, deficit and replacement legs are
    /// bound to the same operation (architecture §7).
    public let auditSummary: String

    public init(
        id: String,
        idempotencyKey: String,
        commandFingerprint: String,
        commandKind: LedgerCommandKind,
        recordedAt: Date,
        resultRevision: LedgerRevision,
        resultSummary: String,
        auditSummary: String = "{}"
    ) {
        self.id = id
        self.idempotencyKey = idempotencyKey
        self.commandFingerprint = commandFingerprint
        self.commandKind = commandKind
        self.recordedAt = recordedAt
        self.resultRevision = resultRevision
        self.resultSummary = resultSummary
        self.auditSummary = auditSummary
    }
}

/// A derived pool balance. Never stored: it is `SUM(postings.delta)`.
public struct PoolBalance: Sendable, Equatable {
    public let poolID: String
    public let kind: PoolKind
    public let balance: Money

    public init(poolID: String, kind: PoolKind, balance: Money) {
        self.poolID = poolID
        self.kind = kind
        self.balance = balance
    }
}

/// The synchronous surface available **inside** one authorized write transaction.
///
/// The `LedgerCoordinator` owns the ordering of the checks; the adapter owns the
/// SQL. All methods are synchronous and must not `await`, so a transaction can
/// never be suspended halfway (architecture §8).
public protocol LedgerWriteTransaction: AnyObject {
    func currentRevision() throws -> LedgerRevision
    /// The full committed snapshot re-read inside the transaction.
    func snapshot() throws -> LedgerSnapshot

    func matchesFingerprint(_ stored: String, proposed: String) -> Bool
    func operation(idempotencyKey: String) throws -> OperationRecord?
    func insertOperation(_ operation: OperationRecord) throws
    func updateOperationResult(operationID: String, revision: LedgerRevision, summary: String) throws
    func setRevision(_ revision: LedgerRevision) throws

    func insertTransaction(_ transaction: Transaction) throws
    func updateTransactionStates(_ states: [PlannedTransactionState]) throws
    func updateTransactions(_ transactions: [Transaction]) throws
    func replaceExpenseBudgetLinks(_ replacements: [PlannedExpenseLinksReplacement], operationID: String) throws
    func insertExpenseBudgetLinks(_ links: [ExpenseBudgetLink], operationID: String) throws
    func replaceIncomeAllocations(_ replacements: [PlannedIncomeAllocationsReplacement]) throws
    func insertIncomeAllocations(_ allocations: [IncomeAllocation]) throws
    func insertPostings(_ postings: [PlannedPosting], operationID: String, recordedAt: Date) throws
    /// Appends the plan's immutable lots and movements, resolving index references
    /// and stamping every row with the current operation id (P4).
    func insertProvenance(
        lots: [PlannedLot],
        movements: [PlannedMovement],
        operationID: String,
        recordedAt: Date
    ) throws

    func createBudget(_ creation: PlannedBudgetCreation, operationID: String, recordedAt: Date) throws
    func adjustBudget(_ adjustment: PlannedBudgetAdjustment, operationID: String, recordedAt: Date) throws
    /// Moves a budget's lifecycle state (archive / extend) and records one audit row.
    func updateBudgetLifecycle(_ lifecycle: PlannedBudgetLifecycle, operationID: String, recordedAt: Date) throws
    /// Inserts the plan's new budget-generation settlements (P5).
    func insertSettlements(
        _ creations: [PlannedSettlementCreation],
        operationID: String,
        recordedAt: Date
    ) throws
    /// Moves existing settlements' current target/carried score in place (P5).
    func updateSettlements(_ updates: [PlannedSettlementUpdate]) throws

    func insertCategory(_ category: CategoryDefinition, recordedAt: Date) throws
    func updateCategory(_ category: CategoryDefinition, recordedAt: Date) throws
    func insertTrashGroups(_ groups: [TrashGroup]) throws
    func purgeMembers(_ members: [TrashMember]) throws
    func deleteTrashGroups(_ ids: [String]) throws
}

/// Proof that a write transaction was opened through the single business write
/// entry (``LedgerCoordinator``).
///
/// The type is `public` because it crosses the Application → Infrastructure port
/// boundary, but its initializer is **internal to AbacusCore**: only the
/// coordinator can mint one. A UI/composition caller that happens to hold the
/// concrete store therefore cannot call ``LedgerStorePort/performWrite(authorizedBy:_:)``
/// directly and bypass `prepare`/`commit` (architecture §8).
public struct LedgerWriteAuthorization: Sendable {
    internal init() {}
}

/// Application-layer port for reading and writing the encrypted ledger.
///
/// Dependency direction is fixed: `Infrastructure -> Application` (adapters
/// implement this port) and `Application -> Domain`. The concrete GRDB + SQLCipher
/// adapter lives in the app target, so `AbacusCore` never imports SQL.
///
/// The write half is deliberately gated: ``performWrite(authorizedBy:_:)`` requires
/// a ``LedgerWriteAuthorization`` that only ``LedgerCoordinator`` can create, so
/// the coordinator remains the one business write entry.
public protocol LedgerStorePort: Sendable {
    /// Current committed revision, or `LedgerRevision.initial` when the ledger is empty.
    func currentRevision() async throws -> LedgerRevision

    /// The complete committed snapshot used by `ImpactPlanner.prepare`.
    func readSnapshot() async throws -> LedgerSnapshot

    func readCategories(includeDeleted: Bool) async throws -> [CategoryDefinition]
    func readBudgets(includeDeleted: Bool) async throws -> [Budget]
    func readTransactions() async throws -> [Transaction]
    func poolBalances() async throws -> [PoolBalance]

    /// Runs `body` inside one authorized database transaction. A throw from `body`
    /// rolls the whole transaction back, so no partial business fact survives.
    ///
    /// - Parameter authorization: capability minted only by ``LedgerCoordinator``.
    func performWrite<T: Sendable>(
        authorizedBy authorization: LedgerWriteAuthorization,
        _ body: @Sendable (any LedgerWriteTransaction) throws -> T
    ) async throws -> T

    /// Row counts of every business table, for "failure leaves zero writes" evidence.
    func businessTableCounts() async throws -> [String: Int]
    /// `SUM(postings.delta_cents)`, the checksum that must not move on a failure.
    func postingDeltaSum() async throws -> Money
}
