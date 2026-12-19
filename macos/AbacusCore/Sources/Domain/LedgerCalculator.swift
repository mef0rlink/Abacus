import Foundation

/// Aggregated statistics for one date range (architecture §6, requirements §9.3).
///
/// Refunds are never counted as income and never directly reduce the expense of
/// the period in which the refund arrived. Instead they are attributed **back to
/// the accounting date of the original expense**, which is why ``expense`` is
/// already net of ``refundApplied`` while ``refundReceived`` reports the arrival
/// records of this period for display (scenario G).
public struct LedgerStatistics: Sendable, Equatable {
    /// Live income whose accounting date falls inside the range.
    public let income: Money
    /// Gross live expenses whose accounting date falls inside the range.
    public let grossExpense: Money
    /// Refunds applied back to expenses whose accounting date falls inside the range.
    public let refundApplied: Money
    /// `grossExpense - refundApplied`; never negative for valid data.
    public let expense: Money
    /// Live refunds whose own accounting date (arrival) falls inside the range.
    public let refundReceived: Money
    /// `income - expense`.
    public let net: Money

    public init(
        income: Money,
        grossExpense: Money,
        refundApplied: Money,
        expense: Money,
        refundReceived: Money,
        net: Money
    ) {
        self.income = income
        self.grossExpense = grossExpense
        self.refundApplied = refundApplied
        self.expense = expense
        self.refundReceived = refundReceived
        self.net = net
    }
}

/// Pure derived-value calculator over the append-only facts (architecture §3/§4).
///
/// Nothing here mutates state or touches SQL/SwiftUI: every value is recomputed
/// from transactions, postings, lots and movements so the same inputs always
/// produce the same result. Balances are derived only, never stored.
public enum LedgerCalculator {
    // MARK: - Balance facts

    /// `pool balance = SUM(postings.delta)`. Deltas may be zero or negative.
    public static func poolBalance(poolID: String, postings: [Posting]) throws -> Money {
        try Money.sum(postings.lazy.filter { $0.poolID == poolID }.map(\.delta))
    }

    /// `lot remaining = SUM(movements.amount)` for that lot.
    public static func lotRemaining(lotID: String, movements: [LotMovement]) throws -> Money {
        try Money.sum(movements.lazy.filter { $0.lotID == lotID }.map(\.amount))
    }

    /// Sum of the remaining amounts of every lot that belongs to `poolID`.
    public static func lotBalance(
        poolID: String,
        lots: [FundLot],
        movements: [LotMovement]
    ) throws -> Money {
        var total = Money.zero
        for lot in lots where lot.poolID == poolID {
            total = try total.adding(lotRemaining(lotID: lot.id, movements: movements))
        }
        return total
    }

    /// Outstanding deficit of a pool: new gaps are `+`, fills are `-`, so the sum
    /// is the still-uncovered amount (`>= 0` for valid data).
    public static func outstandingDeficit(poolID: String, movements: [LotMovement]) throws -> Money {
        try Money.sum(
            movements
                .lazy
                .filter { $0.poolID == poolID && $0.kind.isDeficit }
                .map(\.amount)
        )
    }

    // MARK: - Budget remaining / overdraft

    /// Budget remaining equals its pool balance, because every issuance,
    /// allocation, transfer, full per-budget deduction and refund restoration is
    /// an append-only posting (requirements §7.2).
    public static func budgetRemaining(poolID: String, postings: [Posting]) throws -> Money {
        try poolBalance(poolID: poolID, postings: postings)
    }

    public static func isOverBudget(balance: Money) -> Bool { balance.isNegative }

    /// The positive overdraft amount of a negative balance, or `0`.
    ///
    /// Throws ``MoneyError/overflow(_:)`` instead of saturating when the balance is
    /// ``Money/min``: `-Int64.min` is not representable, and silently returning
    /// `Int64.max` would report a wrong overdraft figure.
    public static func overdraftAmount(balance: Money) throws -> Money {
        guard balance.isNegative else { return .zero }
        return try balance.negated()
    }

    /// Remaining after applying a full per-budget deduction.
    ///
    /// If an expense links N budgets, each budget deducts the whole expense
    /// amount; the deduction is never split (requirements §5.2).
    public static func remainingAfterDeduction(
        currentBalance: Money,
        expenseAmount: Money
    ) throws -> Money {
        try currentBalance.subtracting(expenseAmount)
    }

    // MARK: - Transactions / refunds

    /// Sum of live refunds that point at `originalExpenseID`.
    public static func cumulativeRefunded(
        originalExpenseID: String,
        transactions: [Transaction]
    ) throws -> Money {
        try Money.sum(
            transactions
                .lazy
                .filter {
                    $0.isLive && $0.type == .refund && $0.originalExpenseID == originalExpenseID
                }
                .map(\.amount)
        )
    }

    /// Index once for bulk reads. Keep each group's original order and defer
    /// checked summation to the selected expense, preserving overflow/errors.
    static func groupedLiveRefundAmounts(_ transactions: [Transaction]) -> [String: [Money]] {
        var result: [String: [Money]] = [:]
        for transaction in transactions where transaction.isLive && transaction.type == .refund {
            if let original = transaction.originalExpenseID {
                result[original, default: []].append(transaction.amount)
            }
        }
        return result
    }

    /// How much a budget has been restored by refunds of `expenseID`.
    ///
    /// Restoration is keyed on the **original expense link**: a budget that the
    /// original expense never linked is not affected by that expense's refunds and
    /// therefore restores `0`, no matter what refunds reference the expense. A
    /// refund restores its full amount to **every** budget the original expense
    /// linked, so for a linked budget this equals the cumulative refund, capped by
    /// that link's own original deduction (requirements §6.1).
    ///
    /// - Throws: ``LedgerInvariantViolation/duplicateBudgetLink(expenseID:budgetID:)``
    ///   when the same budget is linked to the expense more than once (corrupt data),
    ///   and ``LedgerInvariantViolation/refundRestorationExceedsDeduction(budgetID:restored:deducted:)``
    ///   when the cumulative refund exceeds the link's deduction.
    public static func restoredForBudget(
        budgetID: String,
        expenseID: String,
        links: [ExpenseBudgetLink],
        transactions: [Transaction]
    ) throws -> Money {
        let matching = links.filter { $0.expenseID == expenseID && $0.budgetID == budgetID }
        switch matching.count {
        case 0:
            // Not linked to the original expense: nothing to restore.
            return .zero
        case 1:
            break
        default:
            throw LedgerInvariantViolation.duplicateBudgetLink(expenseID: expenseID, budgetID: budgetID)
        }
        let link = matching[0]
        let refunded = try cumulativeRefunded(originalExpenseID: expenseID, transactions: transactions)
        try LedgerInvariants.validateRefundRestoration(
            budgetID: budgetID,
            restored: refunded,
            deducted: link.deductedAmount
        )
        return refunded
    }

    public static func incomeTotal(in range: LedgerDateRange, transactions: [Transaction]) throws -> Money {
        try Money.sum(
            transactions
                .lazy
                .filter { $0.isLive && $0.type == .income && range.contains($0.accountingDate) }
                .map(\.amount)
        )
    }

    /// Net expense attribution: expenses on their accounting date minus refunds
    /// attributed back to those same expenses.
    public static func expenseTotal(in range: LedgerDateRange, transactions: [Transaction]) throws -> Money {
        try statistics(in: range, transactions: transactions).expense
    }

    public static func refundReceivedTotal(
        in range: LedgerDateRange,
        transactions: [Transaction]
    ) throws -> Money {
        try Money.sum(
            transactions
                .lazy
                .filter { $0.isLive && $0.type == .refund && range.contains($0.accountingDate) }
                .map(\.amount)
        )
    }

    /// Computes every statistic for `range` in one pass (requirements §9.3).
    ///
    /// Bad data (cumulative refunds above the original) throws
    /// ``LedgerInvariantViolation/refundExceedsOriginal(refunded:original:)``
    /// instead of silently producing a negative expense.
    public static func statistics(
        in range: LedgerDateRange,
        transactions: [Transaction]
    ) throws -> LedgerStatistics {
        let live = transactions.filter(\.isLive)

        let income = try Money.sum(
            live.lazy.filter { $0.type == .income && range.contains($0.accountingDate) }.map(\.amount)
        )
        let grossExpense = try Money.sum(
            live.lazy.filter { $0.type == .expense && range.contains($0.accountingDate) }.map(\.amount)
        )
        let refundReceived = try Money.sum(
            live.lazy.filter { $0.type == .refund && range.contains($0.accountingDate) }.map(\.amount)
        )

        let refundAmounts = groupedLiveRefundAmounts(live)
        var refundApplied = Money.zero
        for expense in live where expense.type == .expense && range.contains(expense.accountingDate) {
            let refunded = try Money.sum(refundAmounts[expense.id] ?? [])
            try LedgerInvariants.validateCumulativeRefund(refunded: refunded, original: expense.amount)
            refundApplied = try refundApplied.adding(refunded)
        }

        let expense = try grossExpense.subtracting(refundApplied)
        let net = try income.subtracting(expense)

        return LedgerStatistics(
            income: income,
            grossExpense: grossExpense,
            refundApplied: refundApplied,
            expense: expense,
            refundReceived: refundReceived,
            net: net
        )
    }
}
