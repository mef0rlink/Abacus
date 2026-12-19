package com.abacus.core.domain

/**
 * Budget lifecycle status. `DELETED` always wins; otherwise derived from inclusive period vs today.
 */
enum class BudgetStatus(val wireName: String) {
    FUTURE("future"),
    ACTIVE("active"),
    ARCHIVED("archived"),
    DELETED("deleted"),
    ;

    companion object {
        fun resolve(today: LedgerDate, start: LedgerDate, end: LedgerDate): BudgetStatus =
            when {
                today < start -> FUTURE
                today > end -> ARCHIVED
                else -> ACTIVE
            }
    }
}

/**
 * Budget entity spanning an inclusive `[startDate, endDate]` period.
 * Arbitrary durations and overlapping budgets are permitted without auto-linking.
 */
data class Budget(
    val id: String,
    val name: String,
    val poolId: String,
    val startDate: LedgerDate,
    val endDate: LedgerDate,
    val status: BudgetStatus = BudgetStatus.FUTURE,
    val lifecycleGeneration: Int = 1,
) {
    init {
        if (id.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("budget.id")
        }
        if (name.isBlank()) {
            throw LedgerInputViolation.EmptyName("budget.name")
        }
        if (poolId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("budget.poolId")
        }
        if (startDate > endDate) {
            throw LedgerError.Invariant(LedgerInvariantViolation.InvalidDateRange(start = startDate, end = endDate))
        }
    }

    val dateRange: LedgerDateRange
        get() = LedgerDateRange(start = startDate, end = endDate)

    fun contains(date: LedgerDate): Boolean = dateRange.contains(date)

    fun overlaps(other: Budget): Boolean = dateRange.overlaps(other.dateRange)
}

/**
 * Expense-to-budget link recording the full expense deduction applied to that budget.
 * Linked expenses deduct the full expense amount from every linked budget rather than splitting.
 */
data class ExpenseBudgetLink(
    val expenseId: String,
    val budgetId: String,
    val deductedAmount: Money,
) {
    init {
        if (expenseId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("link.expenseId")
        }
        if (budgetId.isEmpty()) {
            throw LedgerInputViolation.EmptyIdentifier("link.budgetId")
        }
        if (!deductedAmount.isPositive) {
            throw LedgerError.Invariant(
                LedgerInvariantViolation.LinkAmountNotPositive(
                    expenseId = expenseId,
                    budgetId = budgetId,
                    amount = deductedAmount,
                ),
            )
        }
    }
}
