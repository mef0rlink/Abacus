import Foundation

/// The user's explicit decision about a risky plan (currently an overdraft).
public enum UserConfirmation: Sendable, Equatable {
    case notConfirmed
    case confirmed
}

/// A read-only plan bound to the unlock session and revision it was prepared against.
///
/// `commit` refuses a plan whose session is no longer current, so a stale plan can
/// never be replayed across a re-lock (architecture §8).
public struct PreparedChange: Sendable, Equatable {
    public let plan: ChangePlan
    public let session: LedgerSessionID
    public let idempotencyKey: String

    public init(plan: ChangePlan, session: LedgerSessionID, idempotencyKey: String) {
        self.plan = plan
        self.session = session
        self.idempotencyKey = idempotencyKey
    }
}

/// The outcome of a successful (or replayed) commit.
public struct CommitResult: Sendable, Equatable {
    public let operationID: String
    public let revision: LedgerRevision
    public let commandFingerprint: String
    public let createdTransactionIDs: [String]
    /// `true` when this call replayed an earlier operation instead of writing.
    public let idempotentReplay: Bool

    public init(
        operationID: String,
        revision: LedgerRevision,
        commandFingerprint: String,
        createdTransactionIDs: [String],
        idempotentReplay: Bool
    ) {
        self.operationID = operationID
        self.revision = revision
        self.commandFingerprint = commandFingerprint
        self.createdTransactionIDs = createdTransactionIDs
        self.idempotentReplay = idempotentReplay
    }
}

/// A budget's derived remaining amount (`= SUM(postings.delta)` of its pool).
public struct BudgetBalance: Sendable, Equatable {
    public let budgetID: String
    public let name: String
    public let poolID: String
    public let remaining: Money

    public init(budgetID: String, name: String, poolID: String, remaining: Money) {
        self.budgetID = budgetID
        self.name = name
        self.poolID = poolID
        self.remaining = remaining
    }
}

/// The single business write entry point (architecture §8).
///
/// Every entry — quick expense, income split, refund, category and budget
/// management — shares one engine:
///
/// * ``prepare(command:idempotencyKey:)`` is **read-only** and binds the plan to the
///   current unlock session and revision;
/// * ``commit(_:confirmation:)`` re-checks, inside one transaction and in order,
///   the unlocked session/write barrier, the idempotency key + fingerprint, the
///   revision, the explicit user confirmation and the re-derived plan impact; it
///   only then writes the operation, the facts and the bumped revision together.
///
/// A throw anywhere rolls the transaction back, so a failed commit leaves zero
/// business writes.
public actor LedgerCoordinator {
    /// The store and gate are deliberately **not** public: the coordinator is the
    /// only business write entry (architecture §8), so callers cannot reach the
    /// store to open a write transaction around the prepare/commit pipeline.
    private let store: any LedgerStorePort
    private let access: LedgerAccessGate
    private let clock: any LedgerClock
    private let idGenerator: @Sendable () -> String

    public init(
        store: any LedgerStorePort,
        access: LedgerAccessGate,
        clock: any LedgerClock = FixedLedgerClock(fixedNow: Date()),
        idGenerator: @escaping @Sendable () -> String = { UUID().uuidString }
    ) {
        self.store = store
        self.access = access
        self.clock = clock
        self.idGenerator = idGenerator
    }

    // MARK: - Prepare (read-only)

    /// Compiles a command into a session- and revision-bound ``PreparedChange``.
    ///
    /// It never writes: it only reads the committed snapshot and runs the pure
    /// `ImpactPlanner`. P4-only write paths (transfer) are refused here too.
    /// Like `commit`, it must pass the unlocked session **and** the lock-screen
    /// write barrier (architecture §8).
    public func prepare(command: LedgerCommand, idempotencyKey: String? = nil) async throws -> PreparedChange {
        let session = try access.authorizePrepare()
        guard command.kind.isWritable else {
            throw LedgerCoordinatorError.unsupportedCommand(command.kind)
        }
        let snapshot = try await store.readSnapshot()
        try access.validateSession(session)
        let plan = try ImpactPlanner.prepare(command: command, snapshot: snapshot)
        return PreparedChange(
            plan: plan,
            session: session,
            idempotencyKey: idempotencyKey ?? command.commandID
        )
    }

    // MARK: - Commit (one transaction)

    /// Commits a prepared change through the single unified write path.
    public func commit(
        _ prepared: PreparedChange,
        confirmation: UserConfirmation = .notConfirmed
    ) async throws -> CommitResult {
        // Fail fast before opening a write transaction; the same checks run again
        // when the write permit is minted and inside the transaction below, where
        // they are authoritative.
        _ = try access.authorizeWrite()
        guard prepared.plan.command.kind.isWritable else {
            throw LedgerCoordinatorError.unsupportedCommand(prepared.plan.command.kind)
        }

        // (0) Reserve the write barrier for the **whole** asynchronous store write,
        // from before `performWrite` is entered until it returns. GRDB's
        // `DatabaseWriter.write` executes the synchronous body first and only then
        // runs the SQL COMMIT (rollback on throw), so holding the gate for the body
        // alone would let a `lock()` / `engageWriteBarrier()` slip in during that
        // gap, before the commit is durable. The permit is released on every exit
        // path: success, throw or cancellation.
        let permit = try await access.beginExclusiveWrite()
        defer { permit.release() }

        let session = permit.session
        let idGenerator = self.idGenerator
        return try await store.performWrite(authorizedBy: LedgerWriteAuthorization()) { transaction in
            // (1) The permit pinned the session before the transaction opened, and a
            // lock / unlock / barrier cannot run while it is held, so it is still
            // the current session (architecture §8: plan 的会话仍有效). The body
            // itself never awaits.
            guard session == prepared.session else {
                throw LedgerCoordinatorError.sessionExpired(expected: prepared.session, actual: session)
            }

            // (2) idempotency first: a replay returns the original result, even if
            // the revision has advanced since (幂等性优先于版本冲突).
            if let existing = try transaction.operation(idempotencyKey: prepared.idempotencyKey) {
                guard transaction.matchesFingerprint(existing.commandFingerprint, proposed: prepared.plan.commandFingerprint) else {
                    throw LedgerCoordinatorError.idempotencyConflict(idempotencyKey: prepared.idempotencyKey)
                }
                return try Self.replayResult(from: existing)
            }

            // (3) expectedRevision must still be current.
            let actualRevision = try transaction.currentRevision()
            guard actualRevision == prepared.plan.expectedRevision else {
                throw LedgerCoordinatorError.stalePlan(
                    expected: prepared.plan.expectedRevision,
                    actual: actualRevision
                )
            }

            // (4) explicit confirmation for a risky (overdraft) plan.
            if prepared.plan.requiresUserConfirmation, confirmation != .confirmed {
                let overdraftTotal = try Money.sum(prepared.plan.overdraftWarnings.map(\.overdraft))
                throw LedgerCoordinatorError.confirmationRequired(overdraftTotal: overdraftTotal)
            }

            // (5) re-derive the plan from the same locked snapshot and require an
            // exact match, so no decision is applied against a changed impact.
            let snapshot = try transaction.snapshot()
            let rederived = try ImpactPlanner.prepare(command: prepared.plan.command, snapshot: snapshot)
            guard rederived == prepared.plan else {
                throw LedgerCoordinatorError.planImpactChanged
            }

            // (6) write the operation, every fact and the bumped revision together.
            let newRevision = actualRevision.next()
            let operationID = "op-\(idGenerator())"
            let createdTransactionIDs = prepared.plan.transactions.map(\.id)
            let summary = try Self.encodeSummary(
                CommitResultSummary(createdTransactionIDs: createdTransactionIDs)
            )
            let operation = OperationRecord(
                id: operationID,
                idempotencyKey: prepared.idempotencyKey,
                commandFingerprint: prepared.plan.commandFingerprint,
                commandKind: prepared.plan.command.kind,
                recordedAt: prepared.plan.command.recordedAt,
                resultRevision: newRevision,
                resultSummary: summary,
                auditSummary: try Self.encodeAudit(
                    incomeRecoveries: prepared.plan.incomeRecoveries,
                    recoveryAllocations: prepared.plan.recoveryAllocations,
                    settlements: prepared.plan.settlementCreations,
                    settlementUpdates: prepared.plan.settlementUpdates,
                    settlementRecoveries: prepared.plan.settlementRecoveries,
                    command: prepared.plan.command,
                    hasIncomeIssuance: prepared.plan.lotCreations.contains { $0.parentLot == nil },
                    transactionEdits: prepared.plan.transactionEdits,
                    transactionStates: prepared.plan.transactionStates,
                    expenseLinksReplacements: prepared.plan.expenseLinksReplacements,
                    snapshot: snapshot
                )
            )
            try transaction.insertOperation(operation)

            let recordedAt = prepared.plan.command.recordedAt
            for category in prepared.plan.categoryCreations {
                try transaction.insertCategory(category, recordedAt: recordedAt)
            }
            for category in prepared.plan.categoryUpdates {
                try transaction.updateCategory(category, recordedAt: recordedAt)
            }
            try transaction.insertTrashGroups(prepared.plan.trashGroupCreations)
            try transaction.purgeMembers(prepared.plan.purgedMembers)
            try transaction.deleteTrashGroups(prepared.plan.trashGroupDeletions)
            for creation in prepared.plan.budgetCreations {
                try transaction.createBudget(creation, operationID: operationID, recordedAt: recordedAt)
            }
            for adjustment in prepared.plan.budgetAdjustments {
                try transaction.adjustBudget(adjustment, operationID: operationID, recordedAt: recordedAt)
            }
            for lifecycle in prepared.plan.budgetLifecycles {
                try transaction.updateBudgetLifecycle(lifecycle, operationID: operationID, recordedAt: recordedAt)
            }
            try transaction.insertSettlements(
                prepared.plan.settlementCreations,
                operationID: operationID,
                recordedAt: recordedAt
            )
            try transaction.updateSettlements(prepared.plan.settlementUpdates)
            for fact in prepared.plan.transactions {
                try transaction.insertTransaction(fact)
            }
            try transaction.updateTransactionStates(prepared.plan.transactionStates)
            try transaction.updateTransactions(prepared.plan.transactionEdits)
            try transaction.replaceExpenseBudgetLinks(prepared.plan.expenseLinksReplacements, operationID: operationID)
            try transaction.insertExpenseBudgetLinks(
                prepared.plan.expenseBudgetLinks,
                operationID: operationID
            )
            try transaction.replaceIncomeAllocations(prepared.plan.incomeAllocationReplacements)
            try transaction.insertIncomeAllocations(prepared.plan.incomeAllocations)
            try transaction.insertPostings(
                prepared.plan.postings,
                operationID: operationID,
                recordedAt: recordedAt
            )
            try transaction.insertProvenance(
                lots: prepared.plan.lotCreations,
                movements: prepared.plan.movements,
                operationID: operationID,
                recordedAt: recordedAt
            )
            try transaction.setRevision(newRevision)
            try transaction.updateOperationResult(
                operationID: operationID,
                revision: newRevision,
                summary: summary
            )

            return CommitResult(
                operationID: operationID,
                revision: newRevision,
                commandFingerprint: prepared.plan.commandFingerprint,
                createdTransactionIDs: createdTransactionIDs,
                idempotentReplay: false
            )
        }
    }

    // MARK: - Read-only queries

    public func currentRevision() async throws -> LedgerRevision {
        let session = try access.authorizeRead()
        let result = try await store.currentRevision()
        try access.validateSession(session)
        return result
    }

    /// One committed snapshot for the read-only, pre-aggregating query layer.
    ///
    /// It is gated exactly like every other read, so a locked ledger throws
    /// ``LedgerCoordinatorError/databaseLocked`` instead of returning facts.
    public func ledgerSnapshot() async throws -> LedgerSnapshot {
        let session = try access.authorizeRead()
        let result = try await store.readSnapshot()
        try access.validateSession(session)
        return result
    }

    public func categories(includeDeleted: Bool = false) async throws -> [CategoryDefinition] {
        let session = try access.authorizeRead()
        let result = try await store.readCategories(includeDeleted: includeDeleted)
        try access.validateSession(session)
        return result
    }

    public func budgets() async throws -> [Budget] {
        let session = try access.authorizeRead()
        let result = try await store.readBudgets(includeDeleted: false)
        try access.validateSession(session)
        return result
    }

    public func transactions() async throws -> [Transaction] {
        let session = try access.authorizeRead()
        let result = try await store.readTransactions()
        try access.validateSession(session)
        return result
    }

    public func poolBalances() async throws -> [PoolBalance] {
        let session = try access.authorizeRead()
        let result = try await store.poolBalances()
        try access.validateSession(session)
        return result
    }

    /// `budget remaining = SUM(postings.delta)` of the budget's pool. Never stored.
    public func budgetBalances() async throws -> [BudgetBalance] {
        let session = try access.authorizeRead()
        let snapshot = try await store.readSnapshot()
        try access.validateSession(session)
        return try snapshot.budgets.map { budget in
            BudgetBalance(
                budgetID: budget.id,
                name: budget.name,
                poolID: budget.poolID,
                remaining: try LedgerCalculator.poolBalance(poolID: budget.poolID, postings: snapshot.postings)
            )
        }
    }

    public func statistics(in range: LedgerDateRange) async throws -> LedgerStatistics {
        let session = try access.authorizeRead()
        let snapshot = try await store.readSnapshot()
        try access.validateSession(session)
        return try LedgerCalculator.statistics(in: range, transactions: snapshot.transactions)
    }

    // MARK: - Internals

    /// The JSON payload stored on `operations.result_summary` for replay.
    private struct CommitResultSummary: Codable, Sendable {
        let createdTransactionIDs: [String]
    }

    /// The structured audit payload stored on `operations.audit_summary`. P4 binds
    /// every explicit recovery's invalid source, deficit and replacement legs here;
    /// P5 adds the budget-generation settlements the operation created or moved, so
    /// archive / extend / correction closures are auditable and replayable.
    private struct CommitAudit: Codable, Sendable {
        let incomeRecoveries: [IncomeRecoveryAudit]
        let recoveryAllocations: [RecoveryAllocation]
        let settlements: [SettlementAuditEntry]
        let settlementRecoveries: [SettlementRecoveryAudit]
        let transactionBefore: [Transaction]
        let transactionAfter: [Transaction]
        let transactionStates: [TransactionStateAudit]
        let fundingTransactionIDs: [String]
        let expenseLinksBefore: [ExpenseBudgetLink]
        let expenseLinksAfter: [ExpenseBudgetLink]
    }

    private struct TransactionStateAudit: Codable, Sendable {
        let transactionID: String
        let deletedAt: Date?
    }

    private struct SettlementAuditEntry: Codable, Sendable {
        let settlementID: String
        let budgetID: String
        let lifecycleGeneration: Int
        let targetAmountCents: Int64
        let carriedAmountCents: Int64
        let isCreation: Bool
    }

    private static func encodeAudit(
        incomeRecoveries: [IncomeRecoveryAudit],
        recoveryAllocations: [RecoveryAllocation],
        settlements: [PlannedSettlementCreation],
        settlementUpdates: [PlannedSettlementUpdate],
        settlementRecoveries: [SettlementRecoveryAudit],
        command: LedgerCommand,
        hasIncomeIssuance: Bool,
        transactionEdits: [Transaction],
        transactionStates: [PlannedTransactionState],
        expenseLinksReplacements: [PlannedExpenseLinksReplacement],
        snapshot: LedgerSnapshot
    ) throws -> String {
        guard !recoveryAllocations.isEmpty || !settlements.isEmpty || !settlementUpdates.isEmpty
            || !transactionEdits.isEmpty || !transactionStates.isEmpty else {
            return "{}"
        }
        var entries = settlements.map {
            SettlementAuditEntry(
                settlementID: $0.id,
                budgetID: $0.budgetID,
                lifecycleGeneration: $0.lifecycleGeneration,
                targetAmountCents: $0.targetAmount.cents,
                carriedAmountCents: $0.carriedAmount.cents,
                isCreation: true
            )
        }
        entries.append(contentsOf: settlementUpdates.map { update in
            SettlementAuditEntry(
                settlementID: update.id,
                budgetID: snapshot.settlements.first(where: { s in s.id == update.id })?.budgetID ?? "",
                lifecycleGeneration: snapshot.settlements.first(where: { s in s.id == update.id })?.lifecycleGeneration ?? 0,
                targetAmountCents: update.targetAmount.cents,
                carriedAmountCents: update.carriedAmount.cents,
                isCreation: false
            )
        })
        let editedIDs = Set(transactionEdits.map(\.id))
        let replacedIDs = Set(expenseLinksReplacements.map(\.expenseID))
        var fundingIDs = hasIncomeIssuance ? transactionEdits.filter { $0.type == .income }.map(\.id) : []
        if case .restoreTransaction(let restore) = command,
           snapshot.transactions.contains(where: { $0.id == restore.transactionID && $0.type == .income }) {
            fundingIDs.append(restore.transactionID)
        }
        let audit = CommitAudit(incomeRecoveries: incomeRecoveries, recoveryAllocations: recoveryAllocations, settlements: entries,
            settlementRecoveries: settlementRecoveries,
            transactionBefore: snapshot.transactions.filter { editedIDs.contains($0.id) },
            transactionAfter: transactionEdits,
            transactionStates: transactionStates.map { TransactionStateAudit(transactionID: $0.id, deletedAt: $0.deletedAt) },
            fundingTransactionIDs: fundingIDs,
            expenseLinksBefore: snapshot.expenseBudgetLinks.filter { replacedIDs.contains($0.expenseID) },
            expenseLinksAfter: expenseLinksReplacements.flatMap(\.links))
        let data = try JSONEncoder().encode(audit)
        guard let text = String(data: data, encoding: .utf8) else {
            throw LedgerCoordinatorError.operationCorrupted(operationID: "audit-encoding")
        }
        return text
    }

    private static func encodeSummary(_ summary: CommitResultSummary) throws -> String {
        let data = try JSONEncoder().encode(summary)
        guard let text = String(data: data, encoding: .utf8) else {
            throw LedgerCoordinatorError.operationCorrupted(operationID: "encoding")
        }
        return text
    }

    private static func replayResult(from operation: OperationRecord) throws -> CommitResult {
        guard let data = operation.resultSummary.data(using: .utf8),
              let summary = try? JSONDecoder().decode(CommitResultSummary.self, from: data)
        else {
            throw LedgerCoordinatorError.operationCorrupted(operationID: operation.id)
        }
        return CommitResult(
            operationID: operation.id,
            revision: operation.resultRevision,
            commandFingerprint: operation.commandFingerprint,
            createdTransactionIDs: summary.createdTransactionIDs,
            idempotentReplay: true
        )
    }
}

// The coordinator is the single gated entry point for both reads and the
// prepare → commit write pipeline, so it is the concrete adapter the UI depends
// on through the Application ports (architecture §2/§8).
extension LedgerCoordinator: LedgerReading {}
extension LedgerCoordinator: LedgerWriting {}
