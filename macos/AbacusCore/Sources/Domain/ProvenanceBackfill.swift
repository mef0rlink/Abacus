import Foundation

/// One committed operation as seen by the legacy backfill. `createdTransactionIDs`
/// comes from the operation's `result_summary`, so an operation can be mapped to
/// the transactions it created without guessing by timestamp. `resultRevision` is
/// the persisted post-operation revision, which is the authoritative write order.
public struct LegacyOperation: Sendable, Equatable {
    public let id: String
    public let kindRaw: String
    public let recordedAt: Date
    public let resultRevision: Int64
    public let createdTransactionIDs: [String]

    public init(
        id: String,
        kindRaw: String,
        recordedAt: Date,
        resultRevision: Int64 = 0,
        createdTransactionIDs: [String]
    ) {
        self.id = id
        self.kindRaw = kindRaw
        self.recordedAt = recordedAt
        self.resultRevision = resultRevision
        self.createdTransactionIDs = createdTransactionIDs
    }
}

/// A P0–P3 ledger read for backfill: it has postings but no lots/movements.
public struct LegacyLedger: Sendable {
    public let operations: [LegacyOperation]
    public let transactions: [Transaction]
    public let links: [ExpenseBudgetLink]
    public let postings: [Posting]
    public let budgets: [Budget]
    public let pools: [Pool]

    public init(
        operations: [LegacyOperation],
        transactions: [Transaction],
        links: [ExpenseBudgetLink],
        postings: [Posting],
        budgets: [Budget],
        pools: [Pool]
    ) {
        self.operations = operations
        self.transactions = transactions
        self.links = links
        self.postings = postings
        self.budgets = budgets
        self.pools = pools
    }
}

/// Errors that make a legacy ledger unreplayable. They are deliberately explicit:
/// the migration refuses instead of silently synthesising a fake root.
public enum ProvenanceBackfillError: Error, Equatable, Sendable {
    case unknownCommandKind(operationID: String, kind: String)
    case unreplayableOperation(operationID: String, reason: String)
    case duplicateIdentifier(table: String, id: String)
    case inconsistentRebuild(poolID: String)
}

extension ProvenanceBackfillError: CustomStringConvertible {
    public var description: String {
        switch self {
        case .unknownCommandKind(let operationID, let kind):
            return "operation \(operationID) has unknown command kind \(kind)"
        case .unreplayableOperation(let operationID, let reason):
            return "operation \(operationID) cannot be replayed: \(reason)"
        case .duplicateIdentifier(let table, let id):
            return "legacy \(table) defines id \(id) more than once"
        case .inconsistentRebuild(let poolID):
            return "rebuilt provenance does not conserve pool \(poolID)"
        }
    }
}

/// Rebuilds fund lots and lot movements for a P0–P3 ledger by replaying its
/// operations in real write order through the same pure engine the live planner
/// uses. Every existing posting/operation/balance fact is preserved; only the
/// missing provenance is derived. A ledger whose facts cannot be reliably mapped
/// back to operations is rejected instead of guessed.
public enum ProvenanceBackfill {
    /// Rejects a snapshot whose provenance is missing, partial, duplicated,
    /// dangling, cyclic, over-released or balance-inconsistent. Used by the P4
    /// migration before it trusts existing rows and after it inserts a rebuild.
    public static func validateExisting(_ snapshot: LedgerSnapshot) throws {
        _ = try ProvenanceBuilder(
            snapshot: snapshot,
            idPrefix: "verify-",
            currentOperationID: "verify",
            planning: false
        )
        try LedgerInvariants.validatePoolLotConsistency(
            pools: snapshot.pools,
            postings: snapshot.postings,
            lots: snapshot.lots,
            movements: snapshot.movements
        )
    }

    public static func rebuild(_ ledger: LegacyLedger) throws -> (lots: [FundLot], movements: [LotMovement]) {
        // Index transactions by id, rejecting duplicates instead of crashing.
        var transactionsByID: [String: Transaction] = [:]
        for transaction in ledger.transactions {
            guard transactionsByID[transaction.id] == nil else {
                throw ProvenanceBackfillError.duplicateIdentifier(table: "transactions", id: transaction.id)
            }
            transactionsByID[transaction.id] = transaction
        }

        // Replay in persisted write order: `resultRevision` first, falling back to
        // the caller-provided order for rows that predate the column. `recordedAt`
        // and `accountingDate` are never used to order the replay (a backdated
        // entry must not be replayed before the entries written before it).
        let ordered = ledger.operations.enumerated().sorted { lhs, rhs in
            if lhs.element.resultRevision != rhs.element.resultRevision {
                return lhs.element.resultRevision < rhs.element.resultRevision
            }
            return lhs.offset < rhs.offset
        }.map(\.element)

        var seenOperations = Set<String>()
        var builder = try ProvenanceBuilder(
            snapshot: LedgerSnapshot(
                revision: .initial,
                pools: ledger.pools,
                budgets: ledger.budgets
            ),
            idPrefix: "backfill-",
            currentOperationID: "backfill-seed",
            planning: false
        )

        for operation in ordered {
            guard seenOperations.insert(operation.id).inserted else {
                throw ProvenanceBackfillError.duplicateIdentifier(table: "operations", id: operation.id)
            }
            let postings = ledger.postings
                .filter { $0.operationID == operation.id }
                .sorted { $0.id < $1.id }
            guard let kind = LedgerCommandKind(rawValue: operation.kindRaw) else {
                throw ProvenanceBackfillError.unknownCommandKind(
                    operationID: operation.id,
                    kind: operation.kindRaw
                )
            }
            var created: [Transaction] = []
            for transactionID in operation.createdTransactionIDs {
                guard let transaction = transactionsByID[transactionID] else {
                    throw ProvenanceBackfillError.unreplayableOperation(
                        operationID: operation.id,
                        reason: "result_summary references unknown transaction \(transactionID)"
                    )
                }
                created.append(transaction)
            }
            builder.beginOperation(operation.id)
            try apply(
                kind: kind,
                operation: operation,
                postings: postings,
                created: created,
                builder: &builder
            )
        }

        let (lots, movements) = try builder.toFinal()
        // The rebuild must conserve every pool exactly; otherwise the legacy facts
        // were not faithfully replayable and the migration must abort.
        do {
            try LedgerInvariants.validatePoolLotConsistency(
                pools: ledger.pools,
                postings: ledger.postings,
                lots: lots,
                movements: movements
            )
        } catch {
            for pool in ledger.pools {
                let postingBalance = try LedgerCalculator.poolBalance(poolID: pool.id, postings: ledger.postings)
                let lotBalance = try LedgerCalculator.lotBalance(
                    poolID: pool.id,
                    lots: lots,
                    movements: movements
                )
                let deficit = try LedgerCalculator.outstandingDeficit(poolID: pool.id, movements: movements)
                if try lotBalance.subtracting(deficit) != postingBalance {
                    throw ProvenanceBackfillError.inconsistentRebuild(poolID: pool.id)
                }
            }
            throw error
        }
        return (lots, movements)
    }

    private static func apply(
        kind: LedgerCommandKind,
        operation: LegacyOperation,
        postings: [Posting],
        created: [Transaction],
        builder: inout ProvenanceBuilder
    ) throws {
        switch kind {
        case .createBudget, .adjustBudget:
            for posting in postings {
                if posting.delta.isPositive {
                    try builder.credit(
                        poolID: posting.poolID,
                        amount: posting.delta,
                        effectiveDate: posting.effectiveDate
                    )
                } else if posting.delta.isNegative {
                    try builder.debit(
                        poolID: posting.poolID,
                        amount: try posting.delta.negated(),
                        effectiveDate: posting.effectiveDate,
                        consumedExpenseID: nil
                    )
                }
            }

        case .recordExpense:
            guard let expense = created.first(where: { $0.type == .expense }) else {
                guard postings.isEmpty else {
                    throw ProvenanceBackfillError.unreplayableOperation(
                        operationID: operation.id,
                        reason: "expense operation has no created expense transaction"
                    )
                }
                return
            }
            var debited = Money.zero
            let negativePostings = postings.filter { $0.delta.isNegative }
            for posting in negativePostings {
                let amount = try posting.delta.negated()
                debited = try debited.adding(amount)
                try builder.debit(
                    poolID: posting.poolID,
                    amount: amount,
                    effectiveDate: expense.accountingDate,
                    consumedExpenseID: expense.id
                )
            }
            // Each linked budget deducts the full expense amount. If the postings
            // do not add up to exactly N × the expense, the legacy facts are not a
            // faithful replay of this operation.
            let expected = try expense.amount.multiplied(by: negativePostings.count)
            guard debited == expected else {
                throw ProvenanceBackfillError.unreplayableOperation(
                    operationID: operation.id,
                    reason: "expense postings \(debited.decimalString) do not match deduction \(expected.decimalString)"
                )
            }

        case .recordIncome:
            guard created.contains(where: { $0.type == .income }) else {
                guard postings.isEmpty else {
                    throw ProvenanceBackfillError.unreplayableOperation(
                        operationID: operation.id,
                        reason: "income operation has no created income transaction"
                    )
                }
                return
            }
            for posting in postings where posting.delta.isPositive {
                try builder.credit(
                    poolID: posting.poolID,
                    amount: posting.delta,
                    effectiveDate: posting.effectiveDate
                )
            }

        case .recordRefund:
            guard let refund = created.first(where: { $0.type == .refund }),
                  let originalExpenseID = refund.originalExpenseID else {
                guard postings.isEmpty else {
                    throw ProvenanceBackfillError.unreplayableOperation(
                        operationID: operation.id,
                        reason: "refund operation has no created refund transaction"
                    )
                }
                return
            }
            for posting in postings where posting.delta.isPositive {
                try builder.refundRelease(
                    poolID: posting.poolID,
                    expenseID: originalExpenseID,
                    amount: posting.delta,
                    effectiveDate: posting.effectiveDate
                )
            }

        case .transfer:
            let negatives = postings.filter { $0.delta.isNegative }
            let positives = postings.filter { $0.delta.isPositive }
            guard negatives.count == 1, positives.count == 1,
                  let source = negatives.first, let destination = positives.first else {
                guard postings.isEmpty else {
                    throw ProvenanceBackfillError.unreplayableOperation(
                        operationID: operation.id,
                        reason: "transfer operation is not a single equal-and-opposite pair"
                    )
                }
                return
            }
            let sourceAmount = try source.delta.negated()
            guard sourceAmount == destination.delta else {
                throw ProvenanceBackfillError.unreplayableOperation(
                    operationID: operation.id,
                    reason: "transfer legs are not equal and opposite"
                )
            }
            try builder.transfer(
                sourcePoolID: source.poolID,
                destinationPoolID: destination.poolID,
                amount: destination.delta,
                effectiveDate: destination.effectiveDate
            )

        case .createCategory, .renameCategory, .deleteCategory, .restoreCategory, .purgeTrash:
            return

        case .recover:
            throw ProvenanceBackfillError.unreplayableOperation(
                operationID: operation.id,
                reason: "recovery operations only exist after P4 provenance is present"
            )

        case .archiveBudget, .extendBudget, .linkExpenseBudget:
            throw ProvenanceBackfillError.unreplayableOperation(
                operationID: operation.id,
                reason: "budget settlement operations only exist after P5 provenance is present"
            )
        case .deleteExpense, .restoreExpense, .editExpense, .deleteBudget, .restoreBudget, .deleteTransaction, .restoreTransaction, .editTransaction:
            throw ProvenanceBackfillError.unreplayableOperation(
                operationID: operation.id,
                reason: "history operations only exist after P5 provenance is present"
            )
        }
    }
}
