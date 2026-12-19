import Foundation

// Layering note (architecture §2): the architecture target tree lists `ChangePlan`
// under Application, but `ImpactPlanner` (Domain, a pure calculator) returns a
// `ChangePlan`. Keeping the plan in Application would force Domain → Application
// and reverse the fixed `UI → Application → Domain` direction, so P1 keeps both the
// pure planner and its pure plan value type in Domain. The Application-layer
// prepare/commit orchestration (P2) still depends on Domain, never the reverse.

// MARK: - Commands

/// A user intent that the `ImpactPlanner` compiles into a ``ChangePlan``.
///
/// P1 modelled the commands needed by scenarios A–C, F and G. P2 adds the basic
/// budget/category management commands it must write through the one engine.
/// Editing, deletion, archiving and the rest of the history lifecycle arrive in
/// later phases; P4 opens transfer and explicit alternative-source recovery, while
/// budget archiving/settlement stays closed until P5.
public enum LedgerCommand: Sendable, Equatable {
    case recordExpense(ExpenseCommand)
    case recordIncome(IncomeCommand)
    case recordRefund(RefundCommand)
    case transfer(TransferCommand)
    case recover(RecoveryCommand)
    case createBudget(CreateBudgetCommand)
    case adjustBudget(AdjustBudgetCommand)
    case archiveBudget(ArchiveBudgetCommand)
    case extendBudget(ExtendBudgetCommand)
    case linkExpenseBudget(LinkExpenseBudgetCommand)
    case createCategory(CreateCategoryCommand)
    case renameCategory(RenameCategoryCommand)
    case deleteCategory(DeleteCategoryCommand)
    case restoreCategory(RestoreCategoryCommand)
    case purgeTrash(PurgeTrashCommand)
    case deleteExpense(DeleteExpenseCommand)
    case restoreExpense(RestoreExpenseCommand)
    case deleteTransaction(DeleteTransactionCommand)
    case restoreTransaction(RestoreTransactionCommand)
    case editTransaction(EditTransactionCommand)
    case editExpense(EditExpenseCommand)
    case deleteBudget(DeleteBudgetCommand)
    case restoreBudget(RestoreBudgetCommand)
}

/// The command discriminator, used for phase gating and audit summaries.
public enum LedgerCommandKind: String, Sendable, Hashable, Codable, CaseIterable {
    case recordExpense
    case recordIncome
    case recordRefund
    case transfer
    case recover
    case createBudget
    case adjustBudget
    case archiveBudget
    case extendBudget
    case linkExpenseBudget
    case createCategory
    case renameCategory
    case deleteCategory
    case restoreCategory
    case purgeTrash
    case deleteExpense
    case restoreExpense
    case deleteTransaction
    case restoreTransaction
    case editTransaction
    case editExpense
    case deleteBudget
    case restoreBudget

    /// Every command whose provenance/write semantics are implemented is a valid
    /// write path. P5 opens archive/extend/backfill settlement flows.
    public var isWritable: Bool {
        true
    }
}

extension LedgerCommand {
    public var kind: LedgerCommandKind {
        switch self {
        case .recordExpense: return .recordExpense
        case .recordIncome: return .recordIncome
        case .recordRefund: return .recordRefund
        case .transfer: return .transfer
        case .recover: return .recover
        case .createBudget: return .createBudget
        case .adjustBudget: return .adjustBudget
        case .archiveBudget: return .archiveBudget
        case .extendBudget: return .extendBudget
        case .linkExpenseBudget: return .linkExpenseBudget
        case .createCategory: return .createCategory
        case .renameCategory: return .renameCategory
        case .deleteCategory: return .deleteCategory
        case .restoreCategory: return .restoreCategory
        case .purgeTrash: return .purgeTrash
        case .deleteExpense: return .deleteExpense
        case .restoreExpense: return .restoreExpense
        case .deleteTransaction: return .deleteTransaction
        case .restoreTransaction: return .restoreTransaction
        case .editTransaction: return .editTransaction
        case .editExpense: return .editExpense
        case .deleteBudget: return .deleteBudget
        case .restoreBudget: return .restoreBudget
        }
    }

    /// The command's own identifier. It doubles as the default idempotency key.
    public var commandID: String {
        switch self {
        case .recordExpense(let c): return c.id
        case .recordIncome(let c): return c.id
        case .recordRefund(let c): return c.id
        case .transfer(let c): return c.id
        case .recover(let c): return c.id
        case .createBudget(let c): return c.id
        case .adjustBudget(let c): return c.id
        case .archiveBudget(let c): return c.id
        case .extendBudget(let c): return c.id
        case .linkExpenseBudget(let c): return c.id
        case .createCategory(let c): return c.id
        case .renameCategory(let c): return c.id
        case .deleteCategory(let c): return c.id
        case .restoreCategory(let c): return c.id
        case .purgeTrash(let c): return c.id
        case .deleteExpense(let c): return c.id
        case .restoreExpense(let c): return c.id
        case .deleteTransaction(let c): return c.id
        case .restoreTransaction(let c): return c.id
        case .editTransaction(let c): return c.id
        case .editExpense(let c): return c.id
        case .deleteBudget(let c): return c.id
        case .restoreBudget(let c): return c.id
        }
    }

    /// The write instant the command reports, stored on the operation row.
    public var recordedAt: Date {
        switch self {
        case .recordExpense(let c): return c.recordedAt
        case .recordIncome(let c): return c.recordedAt
        case .recordRefund(let c): return c.recordedAt
        case .transfer(let c): return c.recordedAt
        case .recover(let c): return c.recordedAt
        case .createBudget(let c): return c.recordedAt
        case .adjustBudget(let c): return c.recordedAt
        case .archiveBudget(let c): return c.recordedAt
        case .extendBudget(let c): return c.recordedAt
        case .linkExpenseBudget(let c): return c.recordedAt
        case .createCategory(let c): return c.recordedAt
        case .renameCategory(let c): return c.recordedAt
        case .deleteCategory(let c): return c.recordedAt
        case .restoreCategory(let c): return c.recordedAt
        case .purgeTrash(let c): return c.recordedAt
        case .deleteExpense(let c): return c.recordedAt
        case .restoreExpense(let c): return c.recordedAt
        case .deleteTransaction(let c): return c.recordedAt
        case .restoreTransaction(let c): return c.recordedAt
        case .editTransaction(let c): return c.recordedAt
        case .editExpense(let c): return c.recordedAt
        case .deleteBudget(let c): return c.recordedAt
        case .restoreBudget(let c): return c.recordedAt
        }
    }
}

/// Record one expense, optionally linked to zero, one or many budgets.
///
/// Linking N budgets deducts the full amount from each; it never splits
/// (requirements §5.2, scenario A).
public struct ExpenseCommand: Sendable, Equatable {
    public let id: String
    public let amount: Money
    public let occurredAt: Date
    public let recordedAt: Date
    public let category: CategorySnapshot
    public let budgetIDs: [String]
    public let note: String?
    /// P5: when a linked budget is already archived, the backdated expense may need
    /// to return the settlement's carried money. These are the user's explicit
    /// source choices; the engine may still auto-use same-source savings fragments.
    public let settlementRecoverySelections: [SettlementRecoverySelection]

    public init(
        id: String,
        amount: Money,
        occurredAt: Date,
        recordedAt: Date,
        category: CategorySnapshot = .uncategorized,
        budgetIDs: [String] = [],
        note: String? = nil,
        settlementRecoverySelections: [SettlementRecoverySelection] = []
    ) {
        self.id = id
        self.amount = amount
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
        self.category = category
        self.budgetIDs = budgetIDs
        self.note = note
        self.settlementRecoverySelections = settlementRecoverySelections
    }
}

/// One target of an income split.
public struct IncomeAllocationTarget: Sendable, Equatable {
    public let poolID: String
    public let amount: Money

    public init(poolID: String, amount: Money) {
        self.poolID = poolID
        self.amount = amount
    }
}

/// Record one income split across pools. The slices must sum exactly to
/// ``amount`` before the plan is built (requirements §5.3, scenario F).
public struct IncomeCommand: Sendable, Equatable {
    public let id: String
    public let amount: Money
    public let occurredAt: Date
    public let recordedAt: Date
    public let category: CategorySnapshot
    public let allocations: [IncomeAllocationTarget]
    public let note: String?

    public init(
        id: String,
        amount: Money,
        occurredAt: Date,
        recordedAt: Date,
        category: CategorySnapshot = .uncategorized,
        allocations: [IncomeAllocationTarget],
        note: String? = nil
    ) {
        self.id = id
        self.amount = amount
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
        self.category = category
        self.allocations = allocations
        self.note = note
    }
}

/// Record a (partial) refund that must reference a live original expense
/// (requirements §6, scenario G).
///
/// The refund's category snapshot is inherited from the original expense, not
/// from ``category``: architecture §6 requires refund statistics to follow the
/// original expense's attributes. ``category`` therefore only participates in the
/// command fingerprint and is otherwise unused by the planner.
public struct RefundCommand: Sendable, Equatable {
    public let id: String
    public let amount: Money
    public let occurredAt: Date
    public let recordedAt: Date
    public let originalExpenseID: String
    public let category: CategorySnapshot
    public let note: String?

    public init(
        id: String,
        amount: Money,
        occurredAt: Date,
        recordedAt: Date,
        originalExpenseID: String,
        category: CategorySnapshot = .uncategorized,
        note: String? = nil
    ) {
        self.id = id
        self.amount = amount
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
        self.originalExpenseID = originalExpenseID
        self.category = category
        self.note = note
    }
}

/// Transfer between pools. It is equal-and-opposite inside one operation and is
/// **not** income or expense, so it never enters statistics (requirements §3.5,
/// scenario F step 6).
public struct TransferCommand: Sendable, Equatable {
    public let id: String
    public let amount: Money
    public let occurredAt: Date
    public let recordedAt: Date
    public let sourcePoolID: String
    public let destinationPoolID: String
    public let note: String?

    public init(
        id: String,
        amount: Money,
        occurredAt: Date,
        recordedAt: Date,
        sourcePoolID: String,
        destinationPoolID: String,
        note: String? = nil
    ) {
        self.id = id
        self.amount = amount
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
        self.sourcePoolID = sourcePoolID
        self.destinationPoolID = destinationPoolID
        self.note = note
    }
}

/// One user-selected alternative funding fragment for an explicit recovery.
///
/// `isAlternative` distinguishes a same-source unconsumed fragment (`false`) from
/// a user-picked replacement from a related receiving budget / savings /
/// unallocated (`true`). The planner verifies the flag against the resolver, so a
/// caller can neither disguise an alternative as same-source nor the reverse.
public struct RecoverySelection: Sendable, Equatable, Hashable {
    public let poolID: String
    /// The specific positive fragment the user chose; never auto-appropriated.
    public let lotID: String
    public let amount: Money
    public let isAlternative: Bool

    public init(poolID: String, lotID: String, amount: Money, isAlternative: Bool = false) {
        self.poolID = poolID
        self.lotID = lotID
        self.amount = amount
        self.isAlternative = isAlternative
    }
}

/// Explicit alternative-source repayment for one concrete unresolved deficit.
///
/// The user chooses concrete positive fragments; the engine can never move an
/// unrelated balance on its own. The original invalid source (its root/lot ids),
/// the target pool and the specific `deficitID`, plus each alternative lot and its
/// repayment, are all bound to the one operation that commits this command
/// (architecture §7). Because all of them are part of the command fingerprint, a
/// stale or fabricated selection re-derives to a different plan and is rejected at
/// commit.
public struct RecoveryCommand: Sendable, Equatable {
    public let id: String
    /// The original expense whose unresolved provenance gap is being repaired.
    public let originalExpenseID: String
    /// The pool that carries the specific outstanding gap being repaired.
    public let targetPoolID: String
    /// The exact deficit group inside `targetPoolID` this recovery resolves.
    public let deficitID: String
    /// The resolver-derived invalid source roots (lots). The caller must echo the
    /// exact set so the decision is bound to the same consumed source chain.
    public let invalidSourceLotIDs: [String]
    public let selections: [RecoverySelection]
    public let occurredAt: Date
    public let recordedAt: Date
    public let note: String?

    public init(
        id: String,
        originalExpenseID: String,
        targetPoolID: String,
        deficitID: String,
        invalidSourceLotIDs: [String],
        selections: [RecoverySelection],
        occurredAt: Date,
        recordedAt: Date,
        note: String? = nil
    ) {
        self.id = id
        self.originalExpenseID = originalExpenseID
        self.targetPoolID = targetPoolID
        self.deficitID = deficitID
        self.invalidSourceLotIDs = invalidSourceLotIDs
        self.selections = selections
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
        self.note = note
    }
}

/// Create one budget and issue its initial virtual amount.
///
/// Issuing a budget is **not** income: it produces a positive budget-pool posting
/// and no statistical transaction (architecture §4).
public struct CreateBudgetCommand: Sendable, Equatable {
    public let id: String
    public let name: String
    /// Strictly positive virtual issuance.
    public let amount: Money
    public let startDate: LocalDate
    public let endDate: LocalDate
    /// Real instant used to resolve the lifecycle status and the effective date.
    public let occurredAt: Date
    public let recordedAt: Date

    public init(
        id: String,
        name: String,
        amount: Money,
        startDate: LocalDate,
        endDate: LocalDate,
        occurredAt: Date,
        recordedAt: Date
    ) {
        self.id = id
        self.name = name
        self.amount = amount
        self.startDate = startDate
        self.endDate = endDate
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
    }
}

/// Adjust an existing budget: rename, extend the inclusive end date and/or change
/// the issued amount by `amountDelta`.
///
/// The amount is never stored as a writable balance; a positive delta issues more
/// virtual funds and a negative delta takes funds back, both as append-only
/// postings (architecture §4/§5).
public struct AdjustBudgetCommand: Sendable, Equatable {
    public let id: String
    public let budgetID: String
    /// `nil` keeps the current name.
    public let newName: String?
    /// `nil` keeps the current end date.
    public let newEndDate: LocalDate?
    /// Zero means "no amount change"; may be negative.
    public let amountDelta: Money
    public let occurredAt: Date
    public let recordedAt: Date
    public let note: String?
    /// P5: an amount reduction of an archived budget may need an explicit source
    /// choice when the settlement's money already flowed into other budgets.
    public let settlementRecoverySelections: [SettlementRecoverySelection]

    public init(
        id: String,
        budgetID: String,
        newName: String? = nil,
        newEndDate: LocalDate? = nil,
        amountDelta: Money = .zero,
        occurredAt: Date,
        recordedAt: Date,
        note: String? = nil,
        settlementRecoverySelections: [SettlementRecoverySelection] = []
    ) {
        self.id = id
        self.budgetID = budgetID
        self.newName = newName
        self.newEndDate = newEndDate
        self.amountDelta = amountDelta
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
        self.note = note
        self.settlementRecoverySelections = settlementRecoverySelections
    }
}

/// Create a category definition. The name is frozen onto transactions at write
/// time, never copied back from `categories` history (architecture §6).
public struct CreateCategoryCommand: Sendable, Equatable {
    public let id: String
    public let name: String
    public let icon: String?
    public let occurredAt: Date
    public let recordedAt: Date

    public init(
        id: String,
        name: String,
        icon: String? = nil,
        occurredAt: Date,
        recordedAt: Date
    ) {
        self.id = id
        self.name = name
        self.icon = icon
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
    }
}

/// Rename a category. Existing transactions keep their frozen snapshot.
public struct RenameCategoryCommand: Sendable, Equatable {
    public let id: String
    public let categoryID: String
    public let newName: String
    public let occurredAt: Date
    public let recordedAt: Date

    public init(id: String, categoryID: String, newName: String, occurredAt: Date, recordedAt: Date) {
        self.id = id
        self.categoryID = categoryID
        self.newName = newName
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
    }
}

/// Soft-delete a category. Historical transactions keep their snapshot.
public struct DeleteCategoryCommand: Sendable, Equatable {
    public let id: String
    public let categoryID: String
    public let occurredAt: Date
    public let recordedAt: Date

    public init(id: String, categoryID: String, occurredAt: Date, recordedAt: Date) {
        self.id = id
        self.categoryID = categoryID
        self.occurredAt = occurredAt
        self.recordedAt = recordedAt
    }
}

// MARK: - Plan value types

/// A planned budget creation: the budget row, its dedicated pool and the initial
/// virtual issuance (already present in ``ChangePlan/postings``).
public struct PlannedBudgetCreation: Sendable, Equatable {
    public let budget: Budget
    public let pool: Pool
    public let initialAmount: Money
    public let effectiveDate: LocalDate

    public init(budget: Budget, pool: Pool, initialAmount: Money, effectiveDate: LocalDate) {
        self.budget = budget
        self.pool = pool
        self.initialAmount = initialAmount
        self.effectiveDate = effectiveDate
    }
}

/// A planned budget adjustment. `amountDelta` may be zero; any non-zero change is
/// also appended to ``ChangePlan/postings``.
public struct PlannedBudgetAdjustment: Sendable, Equatable {
    public let budgetID: String
    public let poolID: String
    public let previousName: String
    public let newName: String
    public let previousEndDate: LocalDate
    public let newEndDate: LocalDate
    public let amountDelta: Money
    public let effectiveDate: LocalDate
    public let note: String?

    public init(
        budgetID: String,
        poolID: String,
        previousName: String,
        newName: String,
        previousEndDate: LocalDate,
        newEndDate: LocalDate,
        amountDelta: Money,
        effectiveDate: LocalDate,
        note: String?
    ) {
        self.budgetID = budgetID
        self.poolID = poolID
        self.previousName = previousName
        self.newName = newName
        self.previousEndDate = previousEndDate
        self.newEndDate = newEndDate
        self.amountDelta = amountDelta
        self.effectiveDate = effectiveDate
        self.note = note
    }
}

/// A budget-generation settlement the commit phase will insert. The id is chosen
/// by the planner because the same operation's postings and lots reference it.
public struct PlannedSettlementCreation: Sendable, Equatable {
    public let id: String
    public let budgetID: String
    public let lifecycleGeneration: Int
    public let targetAmount: Money
    public let carriedAmount: Money
    public let sourceSettlementID: String?
    public let reversesSettlementID: String?
    public let effectiveDate: LocalDate

    public init(
        id: String,
        budgetID: String,
        lifecycleGeneration: Int,
        targetAmount: Money,
        carriedAmount: Money,
        sourceSettlementID: String? = nil,
        reversesSettlementID: String? = nil,
        effectiveDate: LocalDate
    ) {
        self.id = id
        self.budgetID = budgetID
        self.lifecycleGeneration = lifecycleGeneration
        self.targetAmount = targetAmount
        self.carriedAmount = carriedAmount
        self.sourceSettlementID = sourceSettlementID
        self.reversesSettlementID = reversesSettlementID
        self.effectiveDate = effectiveDate
    }
}

/// An in-place update of a settlement's current target/carried score. The economic
/// history stays in the append-only postings/movements; this is the audited
/// lifecycle metadata that a correction or re-extension moves down.
public struct PlannedSettlementUpdate: Sendable, Equatable {
    public let id: String
    public let targetAmount: Money
    public let carriedAmount: Money

    public init(id: String, targetAmount: Money, carriedAmount: Money) {
        self.id = id
        self.targetAmount = targetAmount
        self.carriedAmount = carriedAmount
    }
}

/// A budget lifecycle state change (archive / extend). `name` and `endDate`
/// carry their previous values so the store can write one `budget_changes` row.
public struct PlannedBudgetLifecycle: Sendable, Equatable {
    public let budgetID: String
    public let previousName: String
    public let newName: String
    public let previousEndDate: LocalDate
    public let newEndDate: LocalDate
    public let status: BudgetStatus
    public let lifecycleGeneration: Int
    public let note: String?

    public init(
        budgetID: String,
        previousName: String,
        newName: String,
        previousEndDate: LocalDate,
        newEndDate: LocalDate,
        status: BudgetStatus,
        lifecycleGeneration: Int,
        note: String? = nil
    ) {
        self.budgetID = budgetID
        self.previousName = previousName
        self.newName = newName
        self.previousEndDate = previousEndDate
        self.newEndDate = newEndDate
        self.status = status
        self.lifecycleGeneration = lifecycleGeneration
        self.note = note
    }
}

/// A balance fact the commit phase will append. It carries no identity because
/// the store mints posting IDs inside the transaction.
public struct PlannedPosting: Sendable, Equatable {
    public let poolID: String
    /// May be zero or negative; only transaction amounts must be positive.
    public let delta: Money
    public let effectiveDate: LocalDate
    /// Set when this posting is part of a budget-generation settlement, so the
    /// carryover/return is auditable and can be excluded when re-deriving `R`.
    public let settlementID: String?

    public init(poolID: String, delta: Money, effectiveDate: LocalDate, settlementID: String? = nil) {
        self.poolID = poolID
        self.delta = delta
        self.effectiveDate = effectiveDate
        self.settlementID = settlementID
    }
}

/// A confirmable overdraft produced when an expense drives a linked budget
/// balance below zero (requirements §7.4, scenario C).
public struct OverdraftWarning: Sendable, Equatable {
    public let budgetID: String
    public let budgetName: String
    public let remainingBefore: Money
    /// The (negative) balance after the planned full deduction.
    public let remainingAfter: Money
    /// The positive overdraft amount, `= -remainingAfter`.
    public let overdraft: Money

    public init(
        budgetID: String,
        budgetName: String,
        remainingBefore: Money,
        remainingAfter: Money,
        overdraft: Money
    ) {
        self.budgetID = budgetID
        self.budgetName = budgetName
        self.remainingBefore = remainingBefore
        self.remainingAfter = remainingAfter
        self.overdraft = overdraft
    }
}

/// Placeholder for a provenance recovery candidate. P1 only carries the shape;
/// FIFO/`ProvenanceResolver` fills it in P4 (architecture §3/§7).
public struct RecoverableCandidate: Sendable, Equatable {
    public let poolID: String
    public let lotID: String
    public let recoverable: Money

    public init(poolID: String, lotID: String, recoverable: Money) {
        self.poolID = poolID
        self.lotID = lotID
        self.recoverable = recoverable
    }
}

/// Placeholder for an explicit alternative funding source. P1 does not select
/// any; the user must choose one explicitly from P4 onward.
///
/// P4 binds each alternative to the concrete positive lot, not to a pool total, so
/// a later unrelated deposit in the same pool can never be auto-appropriated.
public struct AlternativeSource: Sendable, Equatable {
    public let poolID: String
    public let lotID: String
    public let available: Money

    public init(poolID: String, lotID: String, available: Money) {
        self.poolID = poolID
        self.lotID = lotID
        self.available = available
    }
}

/// The persistent, same-operation binding of one explicit recovery: the original
/// invalid source roots, the concrete unresolved deficit, and every real
/// replacement lot with the amount it repaid (architecture §7).
///
/// It is stored as structured `operations.audit_summary` JSON, so the recovery is
/// auditable and a replayed idempotent key returns the same allocation. The
/// already-consumed source fact is never released: same-source recovery restores
/// the real bearer along the complete single-parent transfer chain (compensating
/// each exact `transferIn`/`transferOut` pair) and an explicit alternative simply
/// draws down the selected replacement lot without pretending its unrelated history
/// was the invalid source.
public struct RecoveryAllocation: Sendable, Equatable, Codable {
    /// One reversed transfer hop along the single-parent lot DAG that actually
    /// carried the invalid source to the final holder. `transferInMovementID` is
    /// the exact transfer-in written on the child fragment; `transferOutMovementID`
    /// is the movement its `sourceMovementID` points at on the parent. Recovery
    /// compensates this pair for `amount` and continues from `parentLotID`. The
    /// references are the real committed movement ids, never guessed by "last
    /// transfer of the lot".
    public struct TransferHop: Sendable, Equatable, Codable {
        public let childPoolID: String
        public let childLotID: String
        public let parentPoolID: String
        public let parentLotID: String
        public let transferInMovementID: String
        public let transferOutMovementID: String
        public let amount: Money

        public init(
            childPoolID: String,
            childLotID: String,
            parentPoolID: String,
            parentLotID: String,
            transferInMovementID: String,
            transferOutMovementID: String,
            amount: Money
        ) {
            self.childPoolID = childPoolID
            self.childLotID = childLotID
            self.parentPoolID = parentPoolID
            self.parentLotID = parentLotID
            self.transferInMovementID = transferInMovementID
            self.transferOutMovementID = transferOutMovementID
            self.amount = amount
        }
    }

    public struct Leg: Sendable, Equatable, Codable {
        /// The fragment the user actually selected (the final holder for a
        /// same-source recovery, or the explicit replacement lot).
        public let sourcePoolID: String
        public let sourceLotID: String
        public let amount: Money
        public let isAlternative: Bool
        /// The real bearer the forwarded amount is drawn from after unwinding: the
        /// bound invalid source root in the gap's own pool for a same-source
        /// recovery, or the selected alternative lot itself. For an alternative the
        /// original invalid source is never presented as reversed.
        public let originPoolID: String
        public let originLotID: String
        /// The complete ordered final-holder → origin compensation path. Empty for
        /// an explicit alternative (whose own unrelated history is never claimed to
        /// be the invalid source) or a directly drawn same-pool fragment.
        public let hops: [TransferHop]

        public init(
            sourcePoolID: String,
            sourceLotID: String,
            amount: Money,
            isAlternative: Bool,
            originPoolID: String,
            originLotID: String,
            hops: [TransferHop]
        ) {
            self.sourcePoolID = sourcePoolID
            self.sourceLotID = sourceLotID
            self.amount = amount
            self.isAlternative = isAlternative
            self.originPoolID = originPoolID
            self.originLotID = originLotID
            self.hops = hops
        }
    }

    public let originalExpenseID: String
    public let targetPoolID: String
    public let deficitID: String
    public let invalidSourceLotIDs: [String]
    public let legs: [Leg]

    public init(
        originalExpenseID: String,
        targetPoolID: String,
        deficitID: String,
        invalidSourceLotIDs: [String],
        legs: [Leg]
    ) {
        self.originalExpenseID = originalExpenseID
        self.targetPoolID = targetPoolID
        self.deficitID = deficitID
        self.invalidSourceLotIDs = invalidSourceLotIDs
        self.legs = legs
    }
}

/// The read-only snapshot a plan is prepared against.
///
/// The planner never writes: it derives everything from these committed facts
/// (architecture §8).
public struct LedgerSnapshot: Sendable, Equatable {
    public let revision: LedgerRevision
    public let pools: [Pool]
    public let budgets: [Budget]
    public let categories: [CategoryDefinition]
    public let transactions: [Transaction]
    public let expenseBudgetLinks: [ExpenseBudgetLink]
    public let postings: [Posting]
    // Carried for later phases (P4). P1 does not read them, but keeping them in
    // the snapshot freezes the shape the source-tracking planner will need.
    public let lots: [FundLot]
    public let movements: [LotMovement]
    /// P5 archival settlements, ordered by write order. Read-only inputs to the
    /// settlement closure; never a balance source.
    public let settlements: [BudgetSettlement]
    public let trashGroups: [TrashGroup]
    public let incomeAllocations: [IncomeAllocation]
    public let operationKinds: [String: LedgerCommandKind]
    public let incomeOperationIDs: [String: [String]]
    public let incomeRetractions: [String: Money]
    public let transactionOperationIDs: [String: String]

    public init(
        revision: LedgerRevision,
        pools: [Pool] = [],
        budgets: [Budget] = [],
        categories: [CategoryDefinition] = [],
        transactions: [Transaction] = [],
        expenseBudgetLinks: [ExpenseBudgetLink] = [],
        postings: [Posting] = [],
        lots: [FundLot] = [],
        movements: [LotMovement] = [],
        settlements: [BudgetSettlement] = [],
        trashGroups: [TrashGroup] = [],
        incomeAllocations: [IncomeAllocation] = [],
        operationKinds: [String: LedgerCommandKind] = [:],
        incomeOperationIDs: [String: [String]] = [:],
        incomeRetractions: [String: Money] = [:],
        transactionOperationIDs: [String: String] = [:]
    ) {
        self.revision = revision
        self.pools = pools
        self.budgets = budgets
        self.categories = categories
        self.transactions = transactions
        self.expenseBudgetLinks = expenseBudgetLinks
        self.postings = postings
        self.lots = lots
        self.movements = movements
        self.settlements = settlements
        self.trashGroups = trashGroups
        self.incomeAllocations = incomeAllocations
        self.operationKinds = operationKinds
        self.incomeOperationIDs = incomeOperationIDs
        self.incomeRetractions = incomeRetractions
        self.transactionOperationIDs = transactionOperationIDs
    }
}

/// The compiled, side-effect-free result of ``ImpactPlanner/prepare(command:snapshot:)``.
///
/// It carries the facts a commit would write (transactions, budget links,
/// postings), the affected statistics range, overdraft warnings that must be
/// confirmed, and the provenance placeholders reserved for P4.
public struct ChangePlan: Sendable, Equatable {
    public let planID: String
    public let command: LedgerCommand
    public let commandFingerprint: String
    public let expectedRevision: LedgerRevision
    public let transactions: [Transaction]
    public let transactionStates: [PlannedTransactionState]
    public let transactionEdits: [Transaction]
    public let incomeAllocationReplacements: [PlannedIncomeAllocationsReplacement]
    public let expenseLinksReplacements: [PlannedExpenseLinksReplacement]
    public let expenseBudgetLinks: [ExpenseBudgetLink]
    /// Income split rows for ``TransactionType/income`` commands; empty otherwise.
    public let incomeAllocations: [IncomeAllocation]
    public let postings: [PlannedPosting]
    /// Budgets to create, with their dedicated pool and initial issuance.
    public let budgetCreations: [PlannedBudgetCreation]
    /// Existing budgets to adjust (rename / end date / amount delta).
    public let budgetAdjustments: [PlannedBudgetAdjustment]
    /// Budget lifecycles to move (archive / extend).
    public let budgetLifecycles: [PlannedBudgetLifecycle]
    /// Budget-generation settlements to insert.
    public let settlementCreations: [PlannedSettlementCreation]
    /// Existing settlements whose current target/carried score moved.
    public let settlementUpdates: [PlannedSettlementUpdate]
    /// Immutable source fragments this plan appends (P4).
    public let lotCreations: [PlannedLot]
    /// Lot movements this plan appends: issue / transfer / consume / release /
    /// compensate / deficit (P4).
    public let movements: [PlannedMovement]
    /// Category rows to insert.
    public let categoryCreations: [CategoryDefinition]
    /// Category rows to update in place (rename or soft-delete).
    public let categoryUpdates: [CategoryDefinition]
    public let trashGroupCreations: [TrashGroup]
    public let purgedMembers: [TrashMember]
    public let trashGroupDeletions: [String]
    /// `nil` when the command has no statistics effect (a pure transfer).
    public let affectedStatisticsRange: LedgerDateRange?
    public let affectedBudgetIDs: [String]
    public let overdraftWarnings: [OverdraftWarning]
    /// `true` when the user must explicitly confirm a risk (currently overdraft).
    public let requiresUserConfirmation: Bool
    /// Reserved for P4; always empty in P1/P2.
    public let recoverableCandidates: [RecoverableCandidate]
    /// Reserved for P4; always empty in P1/P2.
    public let alternativeSources: [AlternativeSource]
    /// Explicit recovery bindings persisted with the operation (P4 audit).
    public let recoveryAllocations: [RecoveryAllocation]
    public let incomeRecoveries: [IncomeRecoveryAudit]
    public let settlementRecoveries: [SettlementRecoveryAudit]

    public init(
        planID: String,
        command: LedgerCommand,
        commandFingerprint: String,
        expectedRevision: LedgerRevision,
        transactions: [Transaction],
        transactionStates: [PlannedTransactionState] = [],
        transactionEdits: [Transaction] = [],
        incomeAllocationReplacements: [PlannedIncomeAllocationsReplacement] = [],
        expenseLinksReplacements: [PlannedExpenseLinksReplacement] = [],
        expenseBudgetLinks: [ExpenseBudgetLink],
        incomeAllocations: [IncomeAllocation] = [],
        postings: [PlannedPosting],
        budgetCreations: [PlannedBudgetCreation] = [],
        budgetAdjustments: [PlannedBudgetAdjustment] = [],
        budgetLifecycles: [PlannedBudgetLifecycle] = [],
        settlementCreations: [PlannedSettlementCreation] = [],
        settlementUpdates: [PlannedSettlementUpdate] = [],
        lotCreations: [PlannedLot] = [],
        movements: [PlannedMovement] = [],
        categoryCreations: [CategoryDefinition] = [],
        categoryUpdates: [CategoryDefinition] = [],
        trashGroupCreations: [TrashGroup] = [],
        purgedMembers: [TrashMember] = [],
        trashGroupDeletions: [String] = [],
        affectedStatisticsRange: LedgerDateRange?,
        affectedBudgetIDs: [String],
        overdraftWarnings: [OverdraftWarning],
        requiresUserConfirmation: Bool,
        recoverableCandidates: [RecoverableCandidate] = [],
        alternativeSources: [AlternativeSource] = [],
        recoveryAllocations: [RecoveryAllocation] = [],
        incomeRecoveries: [IncomeRecoveryAudit] = [],
        settlementRecoveries: [SettlementRecoveryAudit] = []
    ) {
        self.planID = planID
        self.command = command
        self.commandFingerprint = commandFingerprint
        self.expectedRevision = expectedRevision
        self.transactions = transactions
        self.transactionStates = transactionStates
        self.transactionEdits = transactionEdits
        self.incomeAllocationReplacements = incomeAllocationReplacements
        self.expenseLinksReplacements = expenseLinksReplacements
        self.expenseBudgetLinks = expenseBudgetLinks
        self.incomeAllocations = incomeAllocations
        self.postings = postings
        self.budgetCreations = budgetCreations
        self.budgetAdjustments = budgetAdjustments
        self.budgetLifecycles = budgetLifecycles
        self.settlementCreations = settlementCreations
        self.settlementUpdates = settlementUpdates
        self.lotCreations = lotCreations
        self.movements = movements
        self.categoryCreations = categoryCreations
        self.categoryUpdates = categoryUpdates
        self.trashGroupCreations = trashGroupCreations
        self.purgedMembers = purgedMembers
        self.trashGroupDeletions = trashGroupDeletions
        self.affectedStatisticsRange = affectedStatisticsRange
        self.affectedBudgetIDs = affectedBudgetIDs
        self.overdraftWarnings = overdraftWarnings
        self.requiresUserConfirmation = requiresUserConfirmation
        self.recoverableCandidates = recoverableCandidates
        self.alternativeSources = alternativeSources
        self.recoveryAllocations = recoveryAllocations
        self.incomeRecoveries = incomeRecoveries
        self.settlementRecoveries = settlementRecoveries
    }
}
