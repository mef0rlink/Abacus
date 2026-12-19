package com.abacus.core.domain

/**
 * One day of the trailing or detailed expense trend.
 */
data class DailyExpense(
    val date: LedgerDate,
    val amount: Money,
)

/**
 * Multi-criteria filter applied to immutable live transaction facts.
 * Refunds inherit their original expense's category and budget linkage.
 */
data class LedgerEntryFilter(
    val range: LedgerDateRange? = null,
    val type: TransactionType? = null,
    val category: Category = Category.All,
    val budgetId: String? = null,
    val noteKeyword: String = "",
) {
    val trimmedKeyword: String
        get() = noteKeyword.trim()

    sealed interface Category {
        data object All : Category
        data object Uncategorized : Category
        data class ById(val id: String) : Category
    }
}

data class LedgerFilteredSummary(
    val transactionIds: List<String>,
    val statistics: LedgerStatistics,
)

sealed interface StatisticsPeriod {
    data class Day(val date: LedgerDate) : StatisticsPeriod
    data class Week(val date: LedgerDate) : StatisticsPeriod
    data class Month(val date: LedgerDate) : StatisticsPeriod
    data class Year(val year: Int) : StatisticsPeriod
    data class Custom(val range: LedgerDateRange) : StatisticsPeriod

    fun toDateRange(): LedgerDateRange =
        when (this) {
            is Day -> LedgerDateRange(start = date, end = date)
            is Week -> {
                val start = date.startOfWeek()
                LedgerDateRange(start = start, end = start.plusDays(6L))
            }
            is Month -> LedgerDateRange(start = date.startOfMonth(), end = date.endOfMonth())
            is Year -> {
                val start = LedgerDate.ofOrNull(year, 1, 1)
                    ?: throw LocalDateException.OutOfSupportedRange(year, 1, 1)
                val end = LedgerDate.ofOrNull(year, 12, 31)
                    ?: throw LocalDateException.OutOfSupportedRange(year, 12, 31)
                LedgerDateRange(start = start, end = end)
            }
            is Custom -> range
        }
}

data class CategoryExpenseTotal(
    val categoryId: String?,
    val name: String,
    val amount: Money,
) {
    val id: String
        get() = categoryId ?: "uncategorized"
}

data class MonthlySavingsPoint(
    val month: LedgerDate,
    val change: Money,
    val endingBalance: Money,
) {
    val id: String
        get() = month.iso8601
}

data class DetailedStatistics(
    val range: LedgerDateRange,
    val totals: LedgerStatistics,
    val dailyExpense: List<DailyExpense>,
    val categoryExpense: List<CategoryExpenseTotal>,
    val monthlySavings: List<MonthlySavingsPoint>,
)

/**
 * Pure full-recompute queries over committed [LedgerSnapshot] facts.
 * Reads postings for savings trends and transaction snapshots for statistics;
 * pool transfers never enter income or expense totals.
 */
object HistoryQueries {
    fun filtered(
        snapshot: LedgerSnapshot,
        filter: LedgerEntryFilter,
    ): LedgerFilteredSummary {
        val live = snapshot.transactions.filter { it.isLive }
        val byId = live.associateBy { it.id }

        val linked = HashSet<String>()
        val targetBudgetId = filter.budgetId
        if (targetBudgetId != null) {
            for (link in snapshot.expenseBudgetLinks) {
                if (link.budgetId == targetBudgetId) {
                    linked.add(link.expenseId)
                }
            }
            val budget = snapshot.budgets.firstOrNull { it.id == targetBudgetId }
            if (budget != null) {
                for (allocation in snapshot.incomeAllocations) {
                    if (allocation.poolId == budget.poolId) {
                        linked.add(allocation.incomeId)
                    }
                }
            }
        }

        val keyword = filter.trimmedKeyword
        val selected = live.filter { transaction ->
            if (filter.range != null && transaction.accountingDate !in filter.range) {
                return@filter false
            }
            if (filter.type != null && transaction.type != filter.type) {
                return@filter false
            }
            val original = if (transaction.type == TransactionType.REFUND) {
                byId[transaction.originalExpenseId.orEmpty()] ?: transaction
            } else {
                transaction
            }
            when (val categoryFilter = filter.category) {
                LedgerEntryFilter.Category.All -> Unit
                LedgerEntryFilter.Category.Uncategorized -> {
                    if (original.category.categoryId != null) return@filter false
                }
                is LedgerEntryFilter.Category.ById -> {
                    if (original.category.categoryId != categoryFilter.id) return@filter false
                }
            }
            if (targetBudgetId != null && original.id !in linked) {
                return@filter false
            }
            if (keyword.isNotEmpty()) {
                val note = transaction.note.orEmpty()
                if (!note.contains(keyword, ignoreCase = true)) {
                    return@filter false
                }
            }
            true
        }

        val incomes = Money.sum(
            selected.asSequence()
                .filter { it.type == TransactionType.INCOME }
                .map { it.amount }
                .asIterable(),
        )
        val expenses = selected.filter { it.type == TransactionType.EXPENSE }
        val gross = Money.sum(expenses.map { it.amount })
        val refundAmounts = LedgerCalculator.groupedLiveRefundAmounts(live)
        val applied = Money.sum(
            expenses.map { expense ->
                val refunded = Money.sum(refundAmounts[expense.id].orEmpty())
                LedgerInvariants.validateCumulativeRefund(refunded = refunded, original = expense.amount)
                refunded
            },
        )
        val netExpense = gross.minusExact(applied)
        val refundReceived = Money.sum(
            selected.asSequence()
                .filter { it.type == TransactionType.REFUND }
                .map { it.amount }
                .asIterable(),
        )
        val sortedIds = selected
            .sortedWith(compareByDescending<Transaction> { it.occurredAt }.thenByDescending { it.id })
            .map { it.id }

        return LedgerFilteredSummary(
            transactionIds = sortedIds,
            statistics = LedgerStatistics(
                income = incomes,
                grossExpense = gross,
                refundApplied = applied,
                expense = netExpense,
                refundReceived = refundReceived,
                net = incomes.minusExact(netExpense),
            ),
        )
    }

    fun statistics(
        snapshot: LedgerSnapshot,
        period: StatisticsPeriod,
    ): DetailedStatistics {
        val range = period.toDateRange()
        val totals = LedgerCalculator.statistics(range = range, transactions = snapshot.transactions)
        val live = snapshot.transactions.filter { it.isLive }
        val expenses = live.filter { it.type == TransactionType.EXPENSE && it.accountingDate in range }
        val refundAmounts = LedgerCalculator.groupedLiveRefundAmounts(live)

        val byDay = HashMap<LedgerDate, Money>()
        val byCategory = HashMap<String, Money>()
        val categoryNames = HashMap<String, String>()
        for (expense in expenses) {
            val refunded = Money.sum(refundAmounts[expense.id].orEmpty())
            LedgerInvariants.validateCumulativeRefund(refunded = refunded, original = expense.amount)
            val net = expense.amount.minusExact(refunded)
            byDay[expense.accountingDate] = (byDay[expense.accountingDate] ?: Money.ZERO).plusExact(net)
            val key = expense.category.categoryId.orEmpty()
            byCategory[key] = (byCategory[key] ?: Money.ZERO).plusExact(net)
            categoryNames[key] = expense.category.displayName
        }

        // Always keep the uncategorized slice visible even when zero.
        if (!byCategory.containsKey("")) {
            byCategory[""] = Money.ZERO
        }
        categoryNames[""] = CategorySnapshot.UNCATEGORIZED.displayName

        val categories = byCategory.keys.sorted().map { key ->
            CategoryExpenseTotal(
                categoryId = key.ifEmpty { null },
                name = categoryNames[key] ?: key,
                amount = byCategory[key] ?: Money.ZERO,
            )
        }
        val days = byDay.keys.sorted().map { date ->
            DailyExpense(date = date, amount = byDay[date] ?: Money.ZERO)
        }

        val savingsIds = snapshot.pools
            .asSequence()
            .filter { it.kind == PoolKind.SAVINGS }
            .map { it.id }
            .toSet()
        var balance = Money.sum(
            snapshot.postings
                .asSequence()
                .filter { it.poolId in savingsIds && it.effectiveDate < range.start }
                .map { it.delta }
                .asIterable(),
        )
        val changes = HashMap<LedgerDate, Money>()
        for (posting in snapshot.postings) {
            if (posting.poolId in savingsIds && posting.effectiveDate in range) {
                val month = posting.effectiveDate.startOfMonth()
                changes[month] = (changes[month] ?: Money.ZERO).plusExact(posting.delta)
            }
        }
        val savings = ArrayList<MonthlySavingsPoint>()
        var month = range.start.startOfMonth()
        while (month <= range.end) {
            val change = changes[month] ?: Money.ZERO
            balance = balance.plusExact(change)
            savings.add(MonthlySavingsPoint(month = month, change = change, endingBalance = balance))
            if (month.year == range.end.year && month.month == range.end.month) break
            month = month.startOfNextMonth()
        }

        return DetailedStatistics(
            range = range,
            totals = totals,
            dailyExpense = days,
            categoryExpense = categories,
            monthlySavings = savings,
        )
    }
}
