import Foundation

/// Budget lifecycle states (architecture §10).
///
/// `deleted` wins; otherwise the state is derived from today's ledger-local date:
/// `today < start` is `future`, `start <= today <= end` is `active`, and
/// `today > end` is `archived` (`start <= end` always holds).
public enum BudgetStatus: String, Sendable, Hashable, Codable, CaseIterable {
    case future
    case active
    case archived
    case deleted

    /// Derives the non-deleted status for `today`.
    public static func resolve(today: LocalDate, start: LocalDate, end: LocalDate) -> BudgetStatus {
        if today < start { return .future }
        if today > end { return .archived }
        return .active
    }
}

/// A budget with an inclusive `[startDate, endDate]` period.
///
/// The budget "amount" is a virtual issuance: creating or increasing a budget is
/// **not** ordinary income (architecture §4).
public struct Budget: Sendable, Hashable, Codable, Identifiable {
    public let id: String
    public let name: String
    /// The budget pool that holds this budget's balance.
    public let poolID: String
    public let startDate: LocalDate
    /// Inclusive end date; the budget expires at `endDate + 1` 00:00.
    public let endDate: LocalDate
    public let status: BudgetStatus
    /// Bumped when a budget is archived and later extended (architecture §9).
    public let lifecycleGeneration: Int

    public init(
        id: String,
        name: String,
        poolID: String,
        startDate: LocalDate,
        endDate: LocalDate,
        status: BudgetStatus = .future,
        lifecycleGeneration: Int = 1
    ) throws {
        guard !id.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "budget.id") }
        guard !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw LedgerInputViolation.emptyName(field: "budget.name")
        }
        guard !poolID.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "budget.poolID") }
        guard startDate <= endDate else {
            throw LedgerError.invariant(.invalidDateRange(start: startDate, end: endDate))
        }
        self.id = id
        self.name = name
        self.poolID = poolID
        self.startDate = startDate
        self.endDate = endDate
        self.status = status
        self.lifecycleGeneration = lifecycleGeneration
    }

    /// Inclusive date range of this budget.
    public var dateRange: LedgerDateRange {
        // Already validated by `init`, so this cannot throw in practice.
        try! LedgerDateRange(start: startDate, end: endDate)
    }

    public func contains(_ date: LocalDate) -> Bool { dateRange.contains(date) }

    /// Overlapping budgets are allowed and never auto-linked (requirements §7.1).
    public func overlaps(_ other: Budget) -> Bool { dateRange.overlaps(other.dateRange) }
}

/// One expense↔budget link recording the *full* deduction taken from that budget
/// (architecture §5, requirements §5.2).
///
/// If an expense links N budgets, each link deducts the whole expense amount;
/// the deduction is never split across budgets.
public struct ExpenseBudgetLink: Sendable, Hashable, Codable {
    public let expenseID: String
    public let budgetID: String
    /// Positive cents equal to the original expense amount.
    public let deductedAmount: Money

    public init(expenseID: String, budgetID: String, deductedAmount: Money) throws {
        guard !expenseID.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "link.expenseID") }
        guard !budgetID.isEmpty else { throw LedgerInputViolation.emptyIdentifier(field: "link.budgetID") }
        guard deductedAmount.isPositive else {
            throw LedgerError.invariant(.linkAmountNotPositive(expenseID: expenseID, budgetID: budgetID, amount: deductedAmount))
        }
        self.expenseID = expenseID
        self.budgetID = budgetID
        self.deductedAmount = deductedAmount
    }
}
