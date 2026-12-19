package com.abacus.core.domain

/**
 * Aggregated statistics for one date range.
 * Refunds are attributed back to the original expense's accounting date while arrival totals are
 * reported separately in [refundReceived] (never counted as income).
 */
data class LedgerStatistics(
    val income: Money,
    val grossExpense: Money,
    val refundApplied: Money,
    val expense: Money,
    val refundReceived: Money,
    val net: Money,
)

/**
 * Pure derived-value calculator over append-only ledger facts.
 */
object LedgerCalculator {
    fun poolBalance(poolId: String, postings: List<Posting>): Money =
        Money.sum(postings.asSequence().filter { it.poolId == poolId }.map { it.delta }.asIterable())

    fun lotRemaining(lotId: String, movements: List<LotMovement>): Money =
        Money.sum(movements.asSequence().filter { it.lotId == lotId }.map { it.amount }.asIterable())

    fun lotBalance(
        poolId: String,
        lots: List<FundLot>,
        movements: List<LotMovement>,
    ): Money {
        var total = Money.ZERO
        for (lot in lots) {
            if (lot.poolId == poolId) {
                total = total.plusExact(lotRemaining(lotId = lot.id, movements = movements))
            }
        }
        return total
    }

    fun outstandingDeficit(poolId: String, movements: List<LotMovement>): Money =
        Money.sum(
            movements
                .asSequence()
                .filter { it.poolId == poolId && it.kind.isDeficit }
                .map { it.amount }
                .asIterable(),
        )

    fun budgetRemaining(poolId: String, postings: List<Posting>): Money =
        poolBalance(poolId = poolId, postings = postings)

    fun isOverBudget(balance: Money): Boolean = balance.isNegative

    /**
     * Positive overdraft magnitude of [balance], or [Money.ZERO].
     * Throws [MoneyException.Overflow] when [balance] is [Money.MIN].
     */
    fun overdraftAmount(balance: Money): Money {
        if (!balance.isNegative) return Money.ZERO
        return balance.negatedExact()
    }

    fun remainingAfterDeduction(currentBalance: Money, expenseAmount: Money): Money =
        currentBalance.minusExact(expenseAmount)

    fun cumulativeRefunded(originalExpenseId: String, transactions: List<Transaction>): Money =
        Money.sum(
            transactions
                .asSequence()
                .filter {
                    it.isLive && it.type == TransactionType.REFUND && it.originalExpenseId == originalExpenseId
                }
                .map { it.amount }
                .asIterable(),
        )

    fun restoredForBudget(
        budgetId: String,
        expenseId: String,
        links: List<ExpenseBudgetLink>,
        transactions: List<Transaction>,
    ): Money {
        val matching = links.filter { it.expenseId == expenseId && it.budgetId == budgetId }
        when (matching.size) {
            0 -> return Money.ZERO
            1 -> Unit
            else -> throw LedgerInvariantViolation.DuplicateBudgetLink(expenseId = expenseId, budgetId = budgetId)
        }
        val link = matching[0]
        val refunded = cumulativeRefunded(originalExpenseId = expenseId, transactions = transactions)
        LedgerInvariants.validateRefundRestoration(
            budgetId = budgetId,
            restored = refunded,
            deducted = link.deductedAmount,
        )
        return refunded
    }

    fun incomeTotal(range: LedgerDateRange, transactions: List<Transaction>): Money =
        Money.sum(
            transactions
                .asSequence()
                .filter { it.isLive && it.type == TransactionType.INCOME && it.accountingDate in range }
                .map { it.amount }
                .asIterable(),
        )

    fun expenseTotal(range: LedgerDateRange, transactions: List<Transaction>): Money =
        statistics(range = range, transactions = transactions).expense

    fun refundReceivedTotal(range: LedgerDateRange, transactions: List<Transaction>): Money =
        Money.sum(
            transactions
                .asSequence()
                .filter { it.isLive && it.type == TransactionType.REFUND && it.accountingDate in range }
                .map { it.amount }
                .asIterable(),
        )

    fun statistics(range: LedgerDateRange, transactions: List<Transaction>): LedgerStatistics {
        val live = transactions.filter { it.isLive }

        val income = Money.sum(
            live.asSequence()
                .filter { it.type == TransactionType.INCOME && it.accountingDate in range }
                .map { it.amount }
                .asIterable(),
        )
        val grossExpense = Money.sum(
            live.asSequence()
                .filter { it.type == TransactionType.EXPENSE && it.accountingDate in range }
                .map { it.amount }
                .asIterable(),
        )
        val refundReceived = Money.sum(
            live.asSequence()
                .filter { it.type == TransactionType.REFUND && it.accountingDate in range }
                .map { it.amount }
                .asIterable(),
        )

        val refundAmountsByExpense = groupedLiveRefundAmounts(live)

        var refundApplied = Money.ZERO
        for (expense in live) {
            if (expense.type == TransactionType.EXPENSE && expense.accountingDate in range) {
                val refunded = Money.sum(refundAmountsByExpense[expense.id].orEmpty())
                LedgerInvariants.validateCumulativeRefund(refunded = refunded, original = expense.amount)
                refundApplied = refundApplied.plusExact(refunded)
            }
        }

        val expense = grossExpense.minusExact(refundApplied)
        val net = income.minusExact(expense)

        return LedgerStatistics(
            income = income,
            grossExpense = grossExpense,
            refundApplied = refundApplied,
            expense = expense,
            refundReceived = refundReceived,
            net = net,
        )
    }

    fun groupedLiveRefundAmounts(live: List<Transaction>): Map<String, List<Money>> {
        val refundAmountsByExpense = HashMap<String, MutableList<Money>>()
        for (transaction in live) {
            if (transaction.isLive && transaction.type == TransactionType.REFUND) {
                val originalId = transaction.originalExpenseId ?: continue
                refundAmountsByExpense.getOrPut(originalId) { mutableListOf() }.add(transaction.amount)
            }
        }
        return refundAmountsByExpense
    }
}
