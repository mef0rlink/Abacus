import Foundation

// P5 budget-lifecycle value types: the persisted archival settlement, the
// generation bookkeeping, and the explicit source-binding the user must echo to
// move carried-over money back into a budget (architecture §7/§9, requirements
// §7.5/§7.7/§7.8/§8.3).
//
// Economic facts stay append-only: a settlement row is bookkeeping metadata; the
// real money movement is a posting plus lot movements. `carriedAmount` is derived
// from tagged postings when reading the store and planning; its persisted column
// is only a non-authoritative cache. Balances remain `SUM(postings.delta)` and lot
// availability remains derived from `lot_movements`.

/// One budget-generation archival carryover.
///
/// `targetAmount` is `T = max(R, 0)` for the generation's pre-archive corrected
/// balance `R`; `carriedAmount` is the net amount that has actually been moved to
/// savings (`S`). At equilibrium `targetAmount == carriedAmount`; a later refund,
/// backdated expense or amount adjustment moves them together.
public struct BudgetSettlement: Sendable, Hashable, Codable, Identifiable {
    public let id: String
    public let budgetID: String
    public let lifecycleGeneration: Int
    /// Current corrected carryover target `T = max(R, 0)`.
    public let targetAmount: Money
    /// Current net amount carried to savings, `>= 0` and `<= targetAmount`.
    public let carriedAmount: Money
    /// Settlement this one drew its origin from, when it was re-issued.
    public let sourceSettlementID: String?
    /// Settlement this row reverses, when it is a return/recovery tombstone.
    public let reversesSettlementID: String?
    public let operationID: String
    public let effectiveDate: LocalDate

    public init(
        id: String,
        budgetID: String,
        lifecycleGeneration: Int,
        targetAmount: Money,
        carriedAmount: Money,
        sourceSettlementID: String? = nil,
        reversesSettlementID: String? = nil,
        operationID: String,
        effectiveDate: LocalDate
    ) throws {
        guard !id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "settlement.id") }
        guard !budgetID.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "settlement.budgetID") }
        guard lifecycleGeneration >= 1 else {
            throw LedgerInvariantViolation.settlementGenerationNotPositive(lifecycleGeneration)
        }
        guard !targetAmount.isNegative else {
            throw LedgerInvariantViolation.settlementTargetNegative(targetAmount)
        }
        guard !carriedAmount.isNegative else {
            throw LedgerInvariantViolation.settlementCarriedNegative(carriedAmount)
        }
        guard carriedAmount <= targetAmount else {
            throw LedgerInvariantViolation.settlementCarriedExceedsTarget(
                carried: carriedAmount,
                target: targetAmount
            )
        }
        self.id = id
        self.budgetID = budgetID
        self.lifecycleGeneration = lifecycleGeneration
        self.targetAmount = targetAmount
        self.carriedAmount = carriedAmount
        self.sourceSettlementID = sourceSettlementID
        self.reversesSettlementID = reversesSettlementID
        self.operationID = operationID
        self.effectiveDate = effectiveDate
    }
}

/// One user-selected source fragment for returning a settlement's carried-over
/// money. It binds the exact settlement, the invalid-source root, the pool and the
/// concrete positive lot, so an unrelated deposit can never be silently used.
public struct SettlementRecoverySelection: Sendable, Equatable, Hashable, Codable {
    public let settlementID: String
    public let rootLotID: String
    public let poolID: String
    public let lotID: String
    public let amount: Money
    public let isAlternative: Bool

    public init(
        settlementID: String,
        rootLotID: String,
        poolID: String,
        lotID: String,
        amount: Money,
        isAlternative: Bool = false
    ) {
        self.settlementID = settlementID
        self.rootLotID = rootLotID
        self.poolID = poolID
        self.lotID = lotID
        self.amount = amount
        self.isAlternative = isAlternative
    }
}

/// A resolver-derived option the UI can present. `isAlternative == false` is a
/// same-source fragment that may be used automatically; `true` is an explicit
/// replacement the user must choose.
public struct SettlementSourceCandidate: Sendable, Equatable, Hashable {
    public let settlementID: String
    public let rootLotID: String
    public let poolID: String
    public let lotID: String
    public let available: Money
    public let isAlternative: Bool

    public init(
        settlementID: String,
        rootLotID: String,
        poolID: String,
        lotID: String,
        available: Money,
        isAlternative: Bool
    ) {
        self.settlementID = settlementID
        self.rootLotID = rootLotID
        self.poolID = poolID
        self.lotID = lotID
        self.available = available
        self.isAlternative = isAlternative
    }
}

/// Archive one budget generation: carry `T - S` to savings, keep a negative
/// balance, and record the generation's settlement.
public struct ArchiveBudgetCommand: Sendable, Equatable {
    public let id: String
    public let budgetID: String
    public let occurredAt: Date
    public let recordedAt: Date
    public let note: String?

    public init(
        id: String,
        budgetID: String,
        occurredAt: Date,
        recordedAt: Date,
        note: String? = nil
    ) {
        self.id = id
        self.budgetID = budgetID
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
        self.note = note
    }
}

/// Extend / re-extend a budget. A re-extension of an archived generation must
/// first return its whole net carryover, which may require explicit user-selected
/// sources when the money already flowed into other budgets.
public struct ExtendBudgetCommand: Sendable, Equatable {
    public let id: String
    public let budgetID: String
    public let newEndDate: LocalDate
    public let occurredAt: Date
    public let recordedAt: Date
    public let note: String?
    public let recoverySelections: [SettlementRecoverySelection]

    public init(
        id: String,
        budgetID: String,
        newEndDate: LocalDate,
        occurredAt: Date,
        recordedAt: Date,
        note: String? = nil,
        recoverySelections: [SettlementRecoverySelection] = []
    ) {
        self.id = id
        self.budgetID = budgetID
        self.newEndDate = newEndDate
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
        self.note = note
        self.recoverySelections = recoverySelections
    }
}

/// Link one already-recorded expense to a budget (the "forgotten period" backfill
/// flow, requirements §7.6). The whole operation — the link, the net deduction and
/// any settlement return — is one atomic command.
public struct LinkExpenseBudgetCommand: Sendable, Equatable {
    public let id: String
    public let expenseID: String
    public let budgetID: String
    public let occurredAt: Date
    public let recordedAt: Date
    public let note: String?
    public let recoverySelections: [SettlementRecoverySelection]

    public init(
        id: String,
        expenseID: String,
        budgetID: String,
        occurredAt: Date,
        recordedAt: Date,
        note: String? = nil,
        recoverySelections: [SettlementRecoverySelection] = []
    ) {
        self.id = id
        self.expenseID = expenseID
        self.budgetID = budgetID
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
        self.note = note
        self.recoverySelections = recoverySelections
    }
}

/// One unlinked expense inside a budget's forgotten period, offered for explicit
/// per-entry confirmation. It is never auto-linked (requirements §7.6).
public struct MissingPeriodExpenseCandidate: Sendable, Equatable, Identifiable {
    public let expenseID: String
    public let amount: Money
    public let accountingDate: LocalDate
    public let categoryName: String
    public let note: String?
    public let alreadyLinkedBudgetIDs: [String]

    public var id: String { expenseID }

    public init(
        expenseID: String,
        amount: Money,
        accountingDate: LocalDate,
        categoryName: String,
        note: String?,
        alreadyLinkedBudgetIDs: [String]
    ) {
        self.expenseID = expenseID
        self.amount = amount
        self.accountingDate = accountingDate
        self.categoryName = categoryName
        self.note = note
        self.alreadyLinkedBudgetIDs = alreadyLinkedBudgetIDs
    }
}

/// Complete immutable source binding persisted with a settlement correction.
public struct SettlementRecoveryAudit: Sendable, Equatable, Codable {
    public let settlementID: String
    public let budgetID: String
    public let lifecycleGeneration: Int
    public let invalidSourceLotIDs: [String]
    public let sourcePoolID: String
    public let sourceLotID: String
    public let amount: Money
    public let isAlternative: Bool
    public let originPoolID: String
    public let originLotID: String
    public let hops: [RecoveryAllocation.TransferHop]
}
