import Foundation

/// Domain input/validation failures. These are distinct from *invariant*
/// violations: an input error means a field is missing, malformed or refers to an
/// entity that does not exist, while an invariant violation means two facts
/// contradict each other (architecture §4).
public enum LedgerInputViolation: Error, Equatable, Sendable {
    case emptyIdentifier(field: String)
    case emptyName(field: String)
    case amountNotPositive(field: String, value: Money)
    case refundRequiresOriginalExpense
    case nonRefundHasOriginalExpense(type: TransactionType)
    case budgetPoolRequiresBudgetID(poolID: String)
    case nonBudgetPoolHasBudgetID(poolID: String, budgetID: String)
    case unknownPool(poolID: String)
    case unknownBudget(budgetID: String)
    case deletedBudget(budgetID: String)
    case duplicateBudget(budgetID: String)
    case unknownExpense(expenseID: String)
    case deletedExpense(expenseID: String)
    case originalExpenseNotExpense(found: TransactionType)
    case emptyAllocations(incomeID: String)
    case unknownCategory(categoryID: String)
    case deletedCategory(categoryID: String)
    case duplicateCategory(categoryID: String)
    /// A transfer/consumption would drive a pool below the balance its kind allows.
    case insufficientPoolBalance(poolID: String, balance: Money, requested: Money)

    // P4 provenance input errors.
    case unknownLot(lotID: String)
    case unknownMovement(movementID: String)
    /// A recovery/transfer requested more than the pool's usable fragment offers.
    case insufficientRecoverableFunds(requested: Money, available: Money)

    // P5 settlement input errors.
    case unknownSettlement(settlementID: String)
    /// An expense is already linked to the budget, so the backfill link is a no-op.
    case expenseAlreadyLinked(expenseID: String, budgetID: String)
    /// An archived budget must be re-activated through `extendBudget`, which returns
    /// its carryover atomically; a plain adjustment must not silently revive it.
    case archivedBudgetRequiresExtension(budgetID: String)
    case unknownTrashGroup(groupID: String)
    case trashExpired(groupID: String)
    case categoryNotDeleted(categoryID: String)
    case expenseNotDeleted(expenseID: String)
    case unusedSettlementRecoverySelection(settlementID: String)
    case budgetNotDeleted(budgetID: String)
}

/// Money and ledger invariant violations.
///
/// The point of the type is to lock down the *direction* of the invariants:
/// * transaction amounts must be strictly positive (`> 0`);
/// * balances and posting deltas are explicitly allowed to be `0` or negative;
/// * income allocations must sum exactly to the income amount;
/// * cumulative refunds may not exceed the original expense, and each linked
///   budget may only restore up to its own original deduction;
/// * derived lot remaining, outstanding deficit and savings/unallocated balances
///   may not go negative.
public enum LedgerInvariantViolation: Error, Equatable, Sendable {
    // P0 money-level invariants.
    case transactionAmountNotPositive(Money)
    /// A budget issuance amount must be strictly positive (it is a virtual credit).
    case budgetIssuanceNotPositive(Money)
    /// Kept with the original P0 payload shape so the P0 rule tests keep matching.
    case allocationAmountNotPositive(Money)
    case incomeWithoutAllocations(income: Money)
    case allocationTotalMismatch(income: Money, allocated: Money)
    case refundExceedsOriginal(refunded: Money, original: Money)

    // P1 date / budget invariants.
    case invalidDateRange(start: LocalDate, end: LocalDate)
    case expenseOutsideBudgetRange(expenseID: String, budgetID: String, date: LocalDate, start: LocalDate, end: LocalDate)
    case duplicateBudgetLink(expenseID: String, budgetID: String)
    case budgetLinkAmountMismatch(expenseID: String, budgetID: String, expected: Money, actual: Money)
    case linkAmountNotPositive(expenseID: String, budgetID: String, amount: Money)

    // P1 pool / posting / lot invariants.
    case duplicatePool(poolID: String)
    case duplicateSingletonPool(kind: PoolKind)
    case lotOriginalAmountNotPositive(lotID: String, amount: Money)
    case lotMovementWithoutLot(movementID: String, kind: LotMovementKind)
    case deficitMovementHasLot(movementID: String, lotID: String)
    case zeroAmountMovement(movementID: String, kind: LotMovementKind)
    case lotRemainingNegative(lotID: String, remaining: Money)
    case outstandingDeficitNegative(poolID: String, deficit: Money)
    case savingsPoolNegative(poolID: String, balance: Money)
    case unallocatedPoolNegative(poolID: String, balance: Money)
    case poolLotMismatch(poolID: String, postingBalance: Money, lotBalance: Money, deficit: Money)
    case refundRestorationExceedsDeduction(budgetID: String, restored: Money, deducted: Money)

    // P2 budget lifecycle.
    /// Shortening a budget's inclusive end date is only allowed once every
    /// already-linked expense still falls inside the new range. P2 has no
    /// explicit conflict-resolution flow, so the planner refuses instead of
    /// silently unbinding the links (architecture §6).
    case budgetShorteningConflictsWithLinkedExpenses(
        budgetID: String,
        newEndDate: LocalDate,
        linkedExpenseIDs: [String]
    )

    // P4 provenance invariants.
    /// A movement/plan references a lot or movement that does not resolve.
    case missingProvenanceReference(id: String)
    /// Two provenance rows share an id, so references are ambiguous.
    case duplicateProvenanceID(id: String)
    /// A movement's amount has the wrong sign for its kind.
    case invalidMovementSign(movementID: String, kind: LotMovementKind, amount: Money)
    /// Cumulative compensation of one original movement exceeded the original.
    case duplicateCompensation(movementID: String, compensated: Money, original: Money)
    /// A compensation pointed in the same direction as the movement it reverses.
    case compensationSameDirection(movementID: String, original: Money, compensation: Money)
    /// A release asked for more than the consume fragment it reverses ever held.
    case releaseExceedsConsume(movementID: String, released: Money, consumed: Money)
    /// A refund has no deficit or real consume fragment left to release.
    case releaseSourceUnavailable(poolID: String, expenseID: String, requested: Money)
    /// An explicit recovery selection asked for more than the chosen lot holds.
    case recoverySelectionExceedsAvailable(lotID: String, requested: Money, available: Money)
    /// A recovery selection total exceeded the still-unresolved gap or never met it.
    case recoveryGapMismatch(expenseID: String, unresolved: Money, selected: Money)
    /// The original source is already fully resolved, so there is nothing to recover.
    case recoveryGapAlreadyResolved(expenseID: String)
    /// The target pool does not carry the requested outstanding deficit for the expense.
    case recoveryTargetNotGap(targetPoolID: String, expenseID: String, deficitID: String)
    /// The caller-bound invalid source does not match the resolver's derived source.
    case recoveryInvalidSourceMismatch(expenseID: String, expected: [String], provided: [String])
    /// A recovery selected a fragment that is neither same-source nor a related alternative.
    case recoverySourceNotAllowed(lotID: String, poolID: String)
    /// The same lot was selected twice in one recovery.
    case duplicateRecoveryLot(lotID: String)
    /// A same-source recovery could not find the one exact transfer-in that carried
    /// the fragment, so it refuses instead of guessing "the last transfer of the lot".
    case recoveryTransferLinkMissing(lotID: String)
    /// A transfer-in movement did not reference the transfer-out it came from.
    case transferInMissingSource(movementID: String)
    /// A movement's lot belongs to a different pool than the movement row claims.
    case movementPoolMismatch(movementID: String, poolID: String, lotPoolID: String)
    /// One deficit id is spread over several pools, so its identity is ambiguous.
    case deficitPoolMismatch(deficitID: String, expectedPoolID: String, movementPoolID: String)
    /// `sourceMovementID`/`reversesMovementID` pointed forward in write order (a cycle).
    case movementReferenceNotEarlier(movementID: String, referenceID: String)
    /// A release did not point at a real consume movement.
    case releaseSourceNotConsume(movementID: String, sourceID: String)
    /// A release's lot/pool/expense scope did not match the consume it reverses.
    case releaseScopeMismatch(movementID: String, sourceID: String)
    /// A transfer-in did not point at the matching transfer-out.
    case transferPairMismatch(movementID: String, sourceID: String)
    /// A child fragment did not inherit its parent's root origin.
    case parentOriginMismatch(lotID: String, parentID: String)
    /// A child fragment claimed a larger share than its parent ever held.
    case childShareExceedsParent(lotID: String, parentID: String, share: Money, parentShare: Money)
    /// A lot's derived remaining exceeded its own original amount.
    case lotRemainingExceedsOriginal(lotID: String, remaining: Money, original: Money)

    // P5 budget settlement invariants.
    case settlementGenerationNotPositive(Int)
    case settlementTargetNegative(Money)
    case settlementCarriedNegative(Money)
    case settlementCarriedExceedsTarget(carried: Money, target: Money)
    /// A budget can only be archived once its inclusive period has ended.
    case budgetNotArchivable(budgetID: String, status: BudgetStatus)
    /// A re-extension could not return the whole net carryover because the money is
    /// no longer reachable from the settlement and no explicit source was chosen.
    case settlementRecoveryInsufficient(budgetID: String, requested: Money, available: Money)
    /// The chosen fragment is neither a same-source descendant nor a related
    /// alternative, or its settlement/root binding does not match the resolver.
    case settlementSelectionNotAllowed(settlementID: String, lotID: String, poolID: String)
    /// A selected settlement fragment cannot cover the requested amount.
    case settlementSelectionExceedsAvailable(lotID: String, requested: Money, available: Money)
    /// The same fragment was selected twice in one settlement recovery.
    case duplicateSettlementSelection(lotID: String)
    /// The settlement's carried amount was not fully returned before a lifecycle
    /// change, so the budget would silently keep savings money.
    case settlementNotFullyReturned(budgetID: String, carried: Money, returned: Money)
}

extension LedgerInputViolation: CustomStringConvertible {
    public var description: String {
        switch self {
        case .emptyIdentifier(let field): return "\(field) must not be empty"
        case .emptyName(let field): return "\(field) must not be blank"
        case .amountNotPositive(let field, let value): return "\(field) must be > 0, got \(value.decimalString)"
        case .refundRequiresOriginalExpense: return "a refund must reference an original expense"
        case .nonRefundHasOriginalExpense(let type): return "\(type.rawValue) must not reference an original expense"
        case .budgetPoolRequiresBudgetID(let poolID): return "budget pool \(poolID) requires a budgetID"
        case .nonBudgetPoolHasBudgetID(let poolID, let budgetID): return "non-budget pool \(poolID) must not reference budget \(budgetID)"
        case .unknownPool(let poolID): return "unknown pool \(poolID)"
        case .unknownBudget(let budgetID): return "unknown budget \(budgetID)"
        case .deletedBudget(let budgetID): return "budget \(budgetID) is deleted"
        case .duplicateBudget(let budgetID): return "budget \(budgetID) already exists"
        case .unknownExpense(let expenseID): return "unknown expense \(expenseID)"
        case .deletedExpense(let expenseID): return "expense \(expenseID) is deleted"
        case .originalExpenseNotExpense(let found): return "refund original must be an expense, found \(found.rawValue)"
        case .emptyAllocations(let incomeID): return "income \(incomeID) has no allocation slices"
        case .unknownCategory(let categoryID): return "unknown category \(categoryID)"
        case .deletedCategory(let categoryID): return "category \(categoryID) is deleted"
        case .duplicateCategory(let categoryID): return "category \(categoryID) already exists"
        case .insufficientPoolBalance(let poolID, let balance, let requested):
            return "pool \(poolID) balance \(balance.decimalString) cannot cover \(requested.decimalString)"
        case .unknownLot(let lotID): return "unknown fund lot \(lotID)"
        case .unknownMovement(let movementID): return "unknown lot movement \(movementID)"
        case .insufficientRecoverableFunds(let requested, let available):
            return "requested \(requested.decimalString) exceeds recoverable \(available.decimalString)"
        case .unknownSettlement(let settlementID):
            return "unknown budget settlement \(settlementID)"
        case .expenseAlreadyLinked(let expenseID, let budgetID):
            return "expense \(expenseID) is already linked to budget \(budgetID)"
        case .archivedBudgetRequiresExtension(let budgetID):
            return "archived budget \(budgetID) must be re-activated through an explicit extension"
        case .unknownTrashGroup(let groupID): return "unknown trash group \(groupID)"
        case .trashExpired(let groupID): return "trash group \(groupID) expired"
        case .categoryNotDeleted(let categoryID): return "category \(categoryID) is not deleted"
        case .expenseNotDeleted(let expenseID): return "expense \(expenseID) is not deleted"
        case .unusedSettlementRecoverySelection(let settlementID): return "settlement \(settlementID) has no return that needs a source selection"
        case .budgetNotDeleted(let budgetID): return "budget \(budgetID) is not deleted"
        }
    }
}

extension LedgerInvariantViolation: CustomStringConvertible {
    public var description: String {
        switch self {
        case .transactionAmountNotPositive(let value):
            return "transaction amount \(value.decimalString) must be > 0"
        case .budgetIssuanceNotPositive(let value):
            return "budget issuance \(value.decimalString) must be > 0"
        case .allocationAmountNotPositive(let amount):
            return "income allocation has non-positive amount \(amount.decimalString)"
        case .incomeWithoutAllocations(let income):
            return "income \(income.decimalString) has no allocations"
        case .allocationTotalMismatch(let income, let allocated):
            return "allocations total \(allocated.decimalString) != income \(income.decimalString)"
        case .refundExceedsOriginal(let refunded, let original):
            return "cumulative refunds \(refunded.decimalString) exceed original \(original.decimalString)"
        case .invalidDateRange(let start, let end):
            return "invalid date range \(start.iso8601)…\(end.iso8601): start must be <= end"
        case .expenseOutsideBudgetRange(let expenseID, let budgetID, let date, let start, let end):
            return "expense \(expenseID) on \(date.iso8601) is outside budget \(budgetID) [\(start.iso8601), \(end.iso8601)]"
        case .duplicateBudgetLink(let expenseID, let budgetID):
            return "expense \(expenseID) links budget \(budgetID) more than once"
        case .budgetLinkAmountMismatch(let expenseID, let budgetID, let expected, let actual):
            return "expense \(expenseID) → budget \(budgetID) deducted \(actual.decimalString), expected full \(expected.decimalString)"
        case .linkAmountNotPositive(let expenseID, let budgetID, let amount):
            return "expense \(expenseID) → budget \(budgetID) link amount \(amount.decimalString) must be > 0"
        case .duplicatePool(let poolID):
            return "duplicate pool id \(poolID)"
        case .duplicateSingletonPool(let kind):
            return "more than one \(kind.rawValue) pool exists"
        case .lotOriginalAmountNotPositive(let lotID, let amount):
            return "lot \(lotID) originalAmount \(amount.decimalString) must be > 0"
        case .lotMovementWithoutLot(let movementID, let kind):
            return "lot movement \(movementID) of kind \(kind.rawValue) requires a lotID"
        case .deficitMovementHasLot(let movementID, let lotID):
            return "deficit movement \(movementID) must not reference lot \(lotID)"
        case .zeroAmountMovement(let movementID, let kind):
            return "lot movement \(movementID) of kind \(kind.rawValue) has zero amount"
        case .lotRemainingNegative(let lotID, let remaining):
            return "lot \(lotID) derived remaining \(remaining.decimalString) is negative"
        case .outstandingDeficitNegative(let poolID, let deficit):
            return "pool \(poolID) outstanding deficit \(deficit.decimalString) is negative"
        case .savingsPoolNegative(let poolID, let balance):
            return "savings pool \(poolID) balance \(balance.decimalString) is negative"
        case .unallocatedPoolNegative(let poolID, let balance):
            return "unallocated pool \(poolID) balance \(balance.decimalString) is negative"
        case .poolLotMismatch(let poolID, let postingBalance, let lotBalance, let deficit):
            return "pool \(poolID) posting balance \(postingBalance.decimalString) != lots \(lotBalance.decimalString) − deficit \(deficit.decimalString)"
        case .refundRestorationExceedsDeduction(let budgetID, let restored, let deducted):
            return "refund restoration \(restored.decimalString) for budget \(budgetID) exceeds original deduction \(deducted.decimalString)"
        case .budgetShorteningConflictsWithLinkedExpenses(let budgetID, let newEndDate, let linkedExpenseIDs):
            let ids = linkedExpenseIDs.joined(separator: ", ")
            return "budget \(budgetID) cannot end on \(newEndDate.iso8601) while linked expenses [\(ids)] fall after it; resolve the links first"
        case .missingProvenanceReference(let id):
            return "provenance reference \(id) does not resolve"
        case .duplicateProvenanceID(let id):
            return "provenance id \(id) is defined more than once"
        case .invalidMovementSign(let movementID, let kind, let amount):
            return "movement \(movementID) of kind \(kind.rawValue) has invalid amount \(amount.decimalString)"
        case .duplicateCompensation(let movementID, let compensated, let original):
            return "compensation of movement \(movementID) reached \(compensated.decimalString), above original \(original.decimalString)"
        case .compensationSameDirection(let movementID, let original, let compensation):
            return "compensation \(compensation.decimalString) of movement \(movementID) points the same way as original \(original.decimalString)"
        case .releaseExceedsConsume(let movementID, let released, let consumed):
            return "release \(movementID) released \(released.decimalString) above consumed \(consumed.decimalString)"
        case .releaseSourceUnavailable(let poolID, let expenseID, let requested):
            return "refund of \(expenseID) in pool \(poolID) has no source fragment to release \(requested.decimalString)"
        case .recoverySelectionExceedsAvailable(let lotID, let requested, let available):
            return "recovery lot \(lotID) can cover \(available.decimalString), not \(requested.decimalString)"
        case .recoveryGapMismatch(let expenseID, let unresolved, let selected):
            return "recovery of \(expenseID) selected \(selected.decimalString) of unresolved \(unresolved.decimalString)"
        case .recoveryGapAlreadyResolved(let expenseID):
            return "expense \(expenseID) has no unresolved gap left to recover"
        case .recoveryTargetNotGap(let targetPoolID, let expenseID, let deficitID):
            return "expense \(expenseID) has no outstanding deficit \(deficitID) in pool \(targetPoolID)"
        case .recoveryInvalidSourceMismatch(let expenseID, let expected, let provided):
            return "recovery of \(expenseID) bound invalid source [\(provided.joined(separator: ","))], expected [\(expected.joined(separator: ","))]"
        case .recoverySourceNotAllowed(let lotID, let poolID):
            return "recovery fragment \(lotID) in pool \(poolID) is neither same-source nor a related alternative"
        case .duplicateRecoveryLot(let lotID):
            return "recovery lot \(lotID) is selected more than once"
        case .recoveryTransferLinkMissing(let lotID):
            return "recovery fragment \(lotID) has no exact transfer-in to unwind; the source chain is broken"
        case .transferInMissingSource(let movementID):
            return "transfer-in \(movementID) does not reference the transfer-out it came from"
        case .movementPoolMismatch(let movementID, let poolID, let lotPoolID):
            return "movement \(movementID) claims pool \(poolID) but its lot lives in \(lotPoolID)"
        case .deficitPoolMismatch(let deficitID, let expectedPoolID, let movementPoolID):
            return "deficit \(deficitID) is used in pool \(movementPoolID) but was created in \(expectedPoolID)"
        case .movementReferenceNotEarlier(let movementID, let referenceID):
            return "movement \(movementID) references \(referenceID), which is not earlier in write order"
        case .releaseSourceNotConsume(let movementID, let sourceID):
            return "release \(movementID) must reverse a consume, but \(sourceID) is not a consume"
        case .releaseScopeMismatch(let movementID, let sourceID):
            return "release \(movementID) lot/pool/expense scope does not match consume \(sourceID)"
        case .transferPairMismatch(let movementID, let sourceID):
            return "transfer-in \(movementID) does not match transfer-out \(sourceID)"
        case .parentOriginMismatch(let lotID, let parentID):
            return "child lot \(lotID) did not inherit the origin of parent \(parentID)"
        case .childShareExceedsParent(let lotID, let parentID, let share, let parentShare):
            return "child lot \(lotID) share \(share.decimalString) exceeds parent \(parentID) share \(parentShare.decimalString)"
        case .lotRemainingExceedsOriginal(let lotID, let remaining, let original):
            return "lot \(lotID) remaining \(remaining.decimalString) exceeds original \(original.decimalString)"
        case .settlementGenerationNotPositive(let generation):
            return "budget settlement generation \(generation) must be >= 1"
        case .settlementTargetNegative(let target):
            return "budget settlement target \(target.decimalString) must not be negative"
        case .settlementCarriedNegative(let carried):
            return "budget settlement carried \(carried.decimalString) must not be negative"
        case .settlementCarriedExceedsTarget(let carried, let target):
            return "budget settlement carried \(carried.decimalString) exceeds target \(target.decimalString)"
        case .budgetNotArchivable(let budgetID, let status):
            return "budget \(budgetID) in status \(status.rawValue) cannot be archived yet"
        case .settlementRecoveryInsufficient(let budgetID, let requested, let available):
            return "budget \(budgetID) needs \(requested.decimalString) returned, only \(available.decimalString) is reachable"
        case .settlementSelectionNotAllowed(let settlementID, let lotID, let poolID):
            return "settlement \(settlementID) cannot draw fragment \(lotID) in pool \(poolID)"
        case .settlementSelectionExceedsAvailable(let lotID, let requested, let available):
            return "settlement fragment \(lotID) can cover \(available.decimalString), not \(requested.decimalString)"
        case .duplicateSettlementSelection(let lotID):
            return "settlement fragment \(lotID) is selected more than once"
        case .settlementNotFullyReturned(let budgetID, let carried, let returned):
            return "budget \(budgetID) carried \(carried.decimalString) but only \(returned.decimalString) was returned"
        }
    }
}

/// Pure validators. Every failure throws a typed error instead of silently
/// clamping, so constructed bad data is detected rather than hidden.
public enum LedgerInvariants {
    // MARK: - P0 money-level validators (kept unchanged)

    /// Transaction amounts (expense/income/refund) must be strictly positive.
    public static func validateTransactionAmount(_ amount: Money) throws {
        guard amount.isPositive else {
            throw LedgerInvariantViolation.transactionAmountNotPositive(amount)
        }
    }

    /// Each income allocation slice must be strictly positive and the slices must
    /// sum exactly to the income amount.
    public static func validateIncomeAllocations(income: Money, allocations: [Money]) throws {
        guard !allocations.isEmpty else {
            throw LedgerInvariantViolation.incomeWithoutAllocations(income: income)
        }
        for allocation in allocations {
            guard allocation.isPositive else {
                throw LedgerInvariantViolation.allocationAmountNotPositive(allocation)
            }
        }
        let total = try Money.sum(allocations)
        guard total == income else {
            throw LedgerInvariantViolation.allocationTotalMismatch(income: income, allocated: total)
        }
    }

    /// Cumulative refunds may never exceed the original expense amount.
    public static func validateCumulativeRefund(refunded: Money, original: Money) throws {
        guard refunded <= original else {
            throw LedgerInvariantViolation.refundExceedsOriginal(refunded: refunded, original: original)
        }
    }

    /// Balances and posting deltas are intentionally allowed to be zero or negative
    /// (overdraft, offset and compensation produce negative deltas).
    public static func allowsZeroOrNegativeBalance(_ balance: Money) -> Bool {
        balance <= .zero
    }

    // MARK: - P1 budget validators

    /// An expense may only link a budget whose inclusive date range contains the
    /// expense accounting date (architecture §6).
    public static func validateBudgetContains(
        _ budget: Budget,
        date: LocalDate,
        expenseID: String
    ) throws {
        guard budget.contains(date) else {
            throw LedgerInvariantViolation.expenseOutsideBudgetRange(
                expenseID: expenseID,
                budgetID: budget.id,
                date: date,
                start: budget.startDate,
                end: budget.endDate
            )
        }
    }

    /// Each linked budget deducts the full expense amount exactly once
    /// (requirements §5.2).
    public static func validateBudgetLinks(
        expense: Transaction,
        links: [ExpenseBudgetLink]
    ) throws {
        guard expense.type == .expense else {
            throw LedgerInputViolation.originalExpenseNotExpense(found: expense.type)
        }
        var seen = Set<String>()
        for link in links {
            guard link.expenseID == expense.id else {
                throw LedgerInvariantViolation.budgetLinkAmountMismatch(
                    expenseID: link.expenseID,
                    budgetID: link.budgetID,
                    expected: expense.amount,
                    actual: link.deductedAmount
                )
            }
            guard seen.insert(link.budgetID).inserted else {
                throw LedgerInvariantViolation.duplicateBudgetLink(expenseID: expense.id, budgetID: link.budgetID)
            }
            guard link.deductedAmount == expense.amount else {
                throw LedgerInvariantViolation.budgetLinkAmountMismatch(
                    expenseID: expense.id,
                    budgetID: link.budgetID,
                    expected: expense.amount,
                    actual: link.deductedAmount
                )
            }
        }
    }

    /// A refund restores at most the original deduction of that budget.
    public static func validateRefundRestoration(
        budgetID: String,
        restored: Money,
        deducted: Money
    ) throws {
        guard restored <= deducted else {
            throw LedgerInvariantViolation.refundRestorationExceedsDeduction(
                budgetID: budgetID,
                restored: restored,
                deducted: deducted
            )
        }
    }

    // MARK: - P1 pool / lot validators

    /// Pool ids are unique and savings/unallocated each exist at most once.
    public static func validatePools(_ pools: [Pool]) throws {
        var seen = Set<String>()
        var savingsCount = 0
        var unallocatedCount = 0
        for pool in pools {
            guard seen.insert(pool.id).inserted else {
                throw LedgerInvariantViolation.duplicatePool(poolID: pool.id)
            }
            switch pool.kind {
            case .savings: savingsCount += 1
            case .unallocated: unallocatedCount += 1
            case .budget: break
            }
        }
        if savingsCount > 1 { throw LedgerInvariantViolation.duplicateSingletonPool(kind: .savings) }
        if unallocatedCount > 1 { throw LedgerInvariantViolation.duplicateSingletonPool(kind: .unallocated) }
    }

    /// Checks every derived value that must never be negative:
    /// lot remaining, outstanding deficit, and savings/unallocated balances.
    ///
    /// Budget balances are deliberately exempt: a confirmed overdraft is allowed to
    /// be negative (requirements §7.4).
    public static func validateDerivedBalances(
        pools: [Pool],
        postings: [Posting],
        lots: [FundLot],
        movements: [LotMovement]
    ) throws {
        for lot in lots {
            let remaining = try LedgerCalculator.lotRemaining(lotID: lot.id, movements: movements)
            guard !remaining.isNegative else {
                throw LedgerInvariantViolation.lotRemainingNegative(lotID: lot.id, remaining: remaining)
            }
        }
        for pool in pools {
            let deficit = try LedgerCalculator.outstandingDeficit(poolID: pool.id, movements: movements)
            guard !deficit.isNegative else {
                throw LedgerInvariantViolation.outstandingDeficitNegative(poolID: pool.id, deficit: deficit)
            }
            guard pool.kind.requiresNonNegativeBalance else { continue }
            let balance = try LedgerCalculator.poolBalance(poolID: pool.id, postings: postings)
            guard !balance.isNegative else {
                switch pool.kind {
                case .savings: throw LedgerInvariantViolation.savingsPoolNegative(poolID: pool.id, balance: balance)
                case .unallocated: throw LedgerInvariantViolation.unallocatedPoolNegative(poolID: pool.id, balance: balance)
                case .budget: break
                }
                continue
            }
        }
    }

    /// The full provenance invariant: `pool balance = live lot amount − outstanding deficit`.
    ///
    /// P1 builds this check but does not yet run it against planner output, because
    /// FIFO lot consumption and deficits are explicitly deferred to P2/P4. It is
    /// exercised with constructed consistent/inconsistent data.
    public static func validatePoolLotConsistency(
        pools: [Pool],
        postings: [Posting],
        lots: [FundLot],
        movements: [LotMovement]
    ) throws {
        for pool in pools {
            let postingBalance = try LedgerCalculator.poolBalance(poolID: pool.id, postings: postings)
            let lotBalance = try LedgerCalculator.lotBalance(poolID: pool.id, lots: lots, movements: movements)
            let deficit = try LedgerCalculator.outstandingDeficit(poolID: pool.id, movements: movements)
            let expected = try lotBalance.subtracting(deficit)
            guard postingBalance == expected else {
                throw LedgerInvariantViolation.poolLotMismatch(
                    poolID: pool.id,
                    postingBalance: postingBalance,
                    lotBalance: lotBalance,
                    deficit: deficit
                )
            }
        }
    }

    // MARK: - P1 transaction / allocation validators

    /// Every allocation slice must exist, target a known pool, be strictly
    /// positive, and the slices must sum exactly to the income amount
    /// (requirements §5.3 / scenario F).
    public static func validateAllocations(
        income: Money,
        allocations: [IncomeAllocation],
        pools: [Pool]
    ) throws {
        guard !allocations.isEmpty else {
            throw LedgerInvariantViolation.incomeWithoutAllocations(income: income)
        }
        var knownPoolIDs = Set<String>()
        for pool in pools { knownPoolIDs.insert(pool.id) }
        for allocation in allocations {
            guard allocation.amount.isPositive else {
                throw LedgerInvariantViolation.allocationAmountNotPositive(allocation.amount)
            }
            guard knownPoolIDs.contains(allocation.poolID) else {
                throw LedgerInputViolation.unknownPool(poolID: allocation.poolID)
            }
        }
        let total = try Money.sum(allocations.map(\.amount))
        guard total == income else {
            throw LedgerInvariantViolation.allocationTotalMismatch(income: income, allocated: total)
        }
    }

    /// Validates a new (partial) refund against the original expense and every
    /// refund already recorded for it (requirements §6.1, scenario G):
    /// * the original must be a live expense;
    /// * the new amount must be strictly positive;
    /// * cumulative refunds may not exceed the original amount.
    ///
    /// Returns the new cumulative refund so callers can feed budget restoration
    /// checks without recomputing.
    @discardableResult
    public static func validateRefund(
        original: Transaction,
        existingRefunds: [Transaction],
        refundAmount: Money
    ) throws -> Money {
        guard original.type == .expense else {
            throw LedgerInputViolation.originalExpenseNotExpense(found: original.type)
        }
        guard original.isLive else {
            throw LedgerInputViolation.deletedExpense(expenseID: original.id)
        }
        guard refundAmount.isPositive else {
            throw LedgerInvariantViolation.transactionAmountNotPositive(refundAmount)
        }
        let already = try Money.sum(
            existingRefunds
                .lazy
                .filter { $0.isLive && $0.type == .refund && $0.originalExpenseID == original.id }
                .map(\.amount)
        )
        let cumulative = try already.adding(refundAmount)
        try validateCumulativeRefund(refunded: cumulative, original: original.amount)
        return cumulative
    }

    /// Each budget linked to the original expense restores the full refund amount,
    /// but cumulative restoration may not exceed that budget's own deduction
    /// (architecture §6, requirements §6.1).
    public static func validateRefundRestorations(
        original: Transaction,
        links: [ExpenseBudgetLink],
        cumulativeRefund: Money
    ) throws {
        for link in links where link.expenseID == original.id {
            try validateRefundRestoration(
                budgetID: link.budgetID,
                restored: cumulativeRefund,
                deducted: link.deductedAmount
            )
        }
    }

    /// Resolves every referenced pool or throws a typed input error.
    public static func validatePoolsExist(poolIDs: [String], pools: [Pool]) throws {
        let known = Set(pools.map(\.id))
        for poolID in poolIDs where !known.contains(poolID) {
            throw LedgerInputViolation.unknownPool(poolID: poolID)
        }
    }

    /// A transfer must not drive its source pool into a balance its kind forbids:
    /// savings/unallocated may never go negative and transfers are not an
    /// overdraft mechanism for any pool (architecture §4).
    public static func validateTransferSource(
        source: Pool,
        currentBalance: Money,
        amount: Money
    ) throws {
        let after = try currentBalance.subtracting(amount)
        guard !after.isNegative else {
            throw LedgerInputViolation.insufficientPoolBalance(
                poolID: source.id,
                balance: currentBalance,
                requested: amount
            )
        }
    }
}
