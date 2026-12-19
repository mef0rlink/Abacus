import Foundation

/// One day of the trailing expense trend.
public struct DailyExpense: Sendable, Equatable, Identifiable {
    public let date: LocalDate
    /// Net expense attributed to that day (gross minus refunds applied back).
    public let amount: Money

    public var id: String { date.iso8601 }

    public init(date: LocalDate, amount: Money) {
        self.date = date
        self.amount = amount
    }
}


/// A filter applied to immutable transaction facts. A budget criterion means an
/// expense was linked to that budget; refunds inherit their original link.
public struct LedgerEntryFilter: Sendable, Equatable {
    public enum Category: Sendable, Equatable {
        case all
        case uncategorized
        case id(String)
    }

    public let range: LedgerDateRange?
    public let type: TransactionType?
    public let category: Category
    public let budgetID: String?
    public let noteKeyword: String

    public init(
        range: LedgerDateRange? = nil,
        type: TransactionType? = nil,
        category: Category = .all,
        budgetID: String? = nil,
        noteKeyword: String = ""
    ) {
        self.range = range
        self.type = type
        self.category = category
        self.budgetID = budgetID
        self.noteKeyword = noteKeyword.trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

public struct LedgerFilteredSummary: Sendable, Equatable {
    public let transactionIDs: [String]
    public let statistics: LedgerStatistics

    public init(transactionIDs: [String], statistics: LedgerStatistics) {
        self.transactionIDs = transactionIDs
        self.statistics = statistics
    }
}

public enum StatisticsPeriod: Sendable, Equatable {
    case day(LocalDate)
    case week(LocalDate)
    case month(LocalDate)
    case year(Int)
    case custom(LedgerDateRange)

    public var range: LedgerDateRange {
        get throws {
            switch self {
            case .day(let day):
                return try LedgerDateRange(start: day, end: day)
            case .week(let day):
                let start = try day.startOfWeek
                return try LedgerDateRange(start: start, end: start.adding(days: 6))
            case .month(let day):
                return try LedgerDateRange(start: day.startOfMonth, end: day.endOfMonth)
            case .year(let year):
                guard let start = LocalDate(year: year, month: 1, day: 1),
                      let end = LocalDate(year: year, month: 12, day: 31) else {
                    throw LocalDateError.outOfSupportedRange(year: year, month: 1, day: 1)
                }
                return try LedgerDateRange(start: start, end: end)
            case .custom(let range):
                return range
            }
        }
    }
}

public struct CategoryExpenseTotal: Sendable, Equatable, Identifiable {
    public let categoryID: String?
    public let name: String
    public let amount: Money
    public var id: String { categoryID ?? "uncategorized" }

    public init(categoryID: String?, name: String, amount: Money) {
        self.categoryID = categoryID
        self.name = name
        self.amount = amount
    }
}

public struct MonthlySavingsPoint: Sendable, Equatable, Identifiable {
    public let month: LocalDate
    public let change: Money
    public let endingBalance: Money
    public var id: String { month.iso8601 }

    public init(month: LocalDate, change: Money, endingBalance: Money) {
        self.month = month
        self.change = change
        self.endingBalance = endingBalance
    }
}

public struct DetailedStatistics: Sendable, Equatable {
    public let range: LedgerDateRange
    public let totals: LedgerStatistics
    public let dailyExpense: [DailyExpense]
    public let categoryExpense: [CategoryExpenseTotal]
    public let monthlySavings: [MonthlySavingsPoint]

    public init(
        range: LedgerDateRange,
        totals: LedgerStatistics,
        dailyExpense: [DailyExpense],
        categoryExpense: [CategoryExpenseTotal],
        monthlySavings: [MonthlySavingsPoint]
    ) {
        self.range = range
        self.totals = totals
        self.dailyExpense = dailyExpense
        self.categoryExpense = categoryExpense
        self.monthlySavings = monthlySavings
    }
}

/// Pure, full-recompute queries. This intentionally reads postings for savings
/// and transaction snapshots for statistics; transfers never become income.
public enum HistoryQueries {
    public static func filtered(
        snapshot: LedgerSnapshot,
        filter: LedgerEntryFilter
    ) throws -> LedgerFilteredSummary {
        let live = snapshot.transactions.filter(\.isLive)
        let byID = Dictionary(uniqueKeysWithValues: live.map { ($0.id, $0) })
        var linked = Set(snapshot.expenseBudgetLinks.filter { $0.budgetID == filter.budgetID }.map(\.expenseID))
        if let budget = snapshot.budgets.first(where: { $0.id == filter.budgetID }) {
            linked.formUnion(snapshot.incomeAllocations.filter { $0.poolID == budget.poolID }.map(\.incomeID))
        }
        let selected = live.filter { transaction in
            if let range = filter.range, !range.contains(transaction.accountingDate) { return false }
            if let type = filter.type, transaction.type != type { return false }
            let original = transaction.type == .refund
                ? byID[transaction.originalExpenseID ?? ""] ?? transaction
                : transaction
            switch filter.category {
            case .all: break
            case .uncategorized where original.category.categoryID != nil: return false
            case .id(let id) where original.category.categoryID != id: return false
            default: break
            }
            if filter.budgetID != nil && !linked.contains(original.id) { return false }
            if !filter.noteKeyword.isEmpty && !(transaction.note ?? "").localizedStandardContains(filter.noteKeyword) {
                return false
            }
            return true
        }
        let incomes = try Money.sum(selected.filter { $0.type == .income }.map(\.amount))
        let expenses = selected.filter { $0.type == .expense }
        let gross = try Money.sum(expenses.map(\.amount))
        let refundAmounts = LedgerCalculator.groupedLiveRefundAmounts(live)
        let applied = try Money.sum(expenses.map { expense in
            let refunded = try Money.sum(refundAmounts[expense.id] ?? [])
            try LedgerInvariants.validateCumulativeRefund(refunded: refunded, original: expense.amount)
            return refunded
        })
        let netExpense = try gross.subtracting(applied)
        let refundReceived = try Money.sum(selected.filter { $0.type == .refund }.map(\.amount))
        return LedgerFilteredSummary(
            transactionIDs: selected.sorted { ($0.occurredAt, $0.id) > ($1.occurredAt, $1.id) }.map(\.id),
            statistics: LedgerStatistics(
                income: incomes, grossExpense: gross, refundApplied: applied,
                expense: netExpense, refundReceived: refundReceived,
                net: try incomes.subtracting(netExpense)
            )
        )
    }

    public static func statistics(snapshot: LedgerSnapshot, period: StatisticsPeriod) throws -> DetailedStatistics {
        let range = try period.range
        let totals = try LedgerCalculator.statistics(in: range, transactions: snapshot.transactions)
        let live = snapshot.transactions.filter(\.isLive)
        let expenses = live.filter { $0.type == .expense && range.contains($0.accountingDate) }
        let refundAmounts = LedgerCalculator.groupedLiveRefundAmounts(live)
        var byDay: [LocalDate: Money] = [:]
        var byCategory: [String: Money] = [:]
        var categoryNames: [String: String] = [:]
        for expense in expenses {
            let refunded = try Money.sum(refundAmounts[expense.id] ?? [])
            try LedgerInvariants.validateCumulativeRefund(refunded: refunded, original: expense.amount)
            let net = try expense.amount.subtracting(refunded)
            byDay[expense.accountingDate] = try (byDay[expense.accountingDate] ?? .zero).adding(net)
            let key = expense.category.categoryID ?? ""
            byCategory[key] = try (byCategory[key] ?? .zero).adding(net)
            categoryNames[key] = expense.category.displayName
        }
        // Keep the uncategorized slice visible even when empty.
        if byCategory[""] == nil { byCategory[""] = .zero }
        categoryNames[""] = CategorySnapshot.uncategorized.displayName
        let categories = byCategory.keys.sorted().map { key in
            CategoryExpenseTotal(categoryID: key.isEmpty ? nil : key,
                                 name: categoryNames[key] ?? key,
                                 amount: byCategory[key] ?? .zero)
        }
        let days = byDay.keys.sorted().map { DailyExpense(date: $0, amount: byDay[$0] ?? .zero) }

        let savingsIDs = Set(snapshot.pools.filter { $0.kind == .savings }.map(\.id))
        var balance = try Money.sum(snapshot.postings.filter {
            savingsIDs.contains($0.poolID) && $0.effectiveDate < range.start
        }.map(\.delta))
        var changes: [LocalDate: Money] = [:]
        for posting in snapshot.postings where savingsIDs.contains(posting.poolID)
            && range.contains(posting.effectiveDate) {
            let month = posting.effectiveDate.startOfMonth
            changes[month] = try (changes[month] ?? .zero).adding(posting.delta)
        }
        var savings: [MonthlySavingsPoint] = []
        var month = range.start.startOfMonth
        while month <= range.end {
            let change = changes[month] ?? .zero
            balance = try balance.adding(change)
            savings.append(MonthlySavingsPoint(month: month, change: change, endingBalance: balance))
            if month.year == range.end.year && month.month == range.end.month { break }
            month = try month.startOfNextMonth
        }
        return DetailedStatistics(range: range, totals: totals, dailyExpense: days,
                                  categoryExpense: categories, monthlySavings: savings)
    }
}
