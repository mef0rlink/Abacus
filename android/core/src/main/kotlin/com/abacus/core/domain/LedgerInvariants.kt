package com.abacus.core.domain

/**
 * Pure domain invariant and consistency validators.
 * Every violation throws a typed [LedgerInvariantViolation] or [LedgerInputViolation] instead of
 * silently clamping or hiding corrupted state.
 */
object LedgerInvariants {
    fun validateTransactionAmount(amount: Money) {
        if (!amount.isPositive) {
            throw LedgerInvariantViolation.TransactionAmountNotPositive(amount)
        }
    }

    fun validateIncomeAllocations(income: Money, allocations: List<Money>) {
        if (allocations.isEmpty()) {
            throw LedgerInvariantViolation.IncomeWithoutAllocations(income)
        }
        for (allocation in allocations) {
            if (!allocation.isPositive) {
                throw LedgerInvariantViolation.AllocationAmountNotPositive(allocation)
            }
        }
        val total = Money.sum(allocations)
        if (total != income) {
            throw LedgerInvariantViolation.AllocationTotalMismatch(income = income, allocated = total)
        }
    }

    fun validateAllocations(
        income: Money,
        allocations: List<IncomeAllocation>,
        pools: List<Pool>,
    ) {
        if (allocations.isEmpty()) {
            throw LedgerInvariantViolation.IncomeWithoutAllocations(income)
        }
        val knownPoolIds = pools.mapTo(HashSet()) { it.id }
        for (allocation in allocations) {
            if (!allocation.amount.isPositive) {
                throw LedgerInvariantViolation.AllocationAmountNotPositive(allocation.amount)
            }
            if (allocation.poolId !in knownPoolIds) {
                throw LedgerInputViolation.UnknownPool(allocation.poolId)
            }
        }
        val total = Money.sum(allocations.map { it.amount })
        if (total != income) {
            throw LedgerInvariantViolation.AllocationTotalMismatch(income = income, allocated = total)
        }
    }

    fun validateCumulativeRefund(refunded: Money, original: Money) {
        if (refunded > original) {
            throw LedgerInvariantViolation.RefundExceedsOriginal(refunded = refunded, original = original)
        }
    }

    fun allowsZeroOrNegativeBalance(balance: Money): Boolean = balance <= Money.ZERO

    fun validateBudgetContains(budget: Budget, date: LedgerDate, expenseId: String) {
        if (!budget.contains(date)) {
            throw LedgerInvariantViolation.ExpenseOutsideBudgetRange(
                expenseId = expenseId,
                budgetId = budget.id,
                date = date,
                start = budget.startDate,
                end = budget.endDate,
            )
        }
    }

    fun validateBudgetLinks(expense: Transaction, links: List<ExpenseBudgetLink>) {
        if (expense.type != TransactionType.EXPENSE) {
            throw LedgerInputViolation.OriginalExpenseNotExpense(expense.type)
        }
        val seen = HashSet<String>()
        for (link in links) {
            if (link.expenseId != expense.id) {
                throw LedgerInvariantViolation.BudgetLinkAmountMismatch(
                    expenseId = link.expenseId,
                    budgetId = link.budgetId,
                    expected = expense.amount,
                    actual = link.deductedAmount,
                )
            }
            if (!seen.add(link.budgetId)) {
                throw LedgerInvariantViolation.DuplicateBudgetLink(
                    expenseId = expense.id,
                    budgetId = link.budgetId,
                )
            }
            if (link.deductedAmount != expense.amount) {
                throw LedgerInvariantViolation.BudgetLinkAmountMismatch(
                    expenseId = expense.id,
                    budgetId = link.budgetId,
                    expected = expense.amount,
                    actual = link.deductedAmount,
                )
            }
        }
    }

    fun validateRefund(
        original: Transaction,
        existingRefunds: List<Transaction>,
        refundAmount: Money,
    ): Money {
        if (original.type != TransactionType.EXPENSE) {
            throw LedgerInputViolation.OriginalExpenseNotExpense(original.type)
        }
        if (!original.isLive) {
            throw LedgerInputViolation.DeletedExpense(original.id)
        }
        if (!refundAmount.isPositive) {
            throw LedgerInvariantViolation.TransactionAmountNotPositive(refundAmount)
        }
        val already = Money.sum(
            existingRefunds
                .asSequence()
                .filter { it.isLive && it.type == TransactionType.REFUND && it.originalExpenseId == original.id }
                .map { it.amount }
                .asIterable(),
        )
        val cumulative = already.plusExact(refundAmount)
        validateCumulativeRefund(refunded = cumulative, original = original.amount)
        return cumulative
    }

    fun validateRefundRestoration(budgetId: String, restored: Money, deducted: Money) {
        if (restored > deducted) {
            throw LedgerInvariantViolation.RefundRestorationExceedsDeduction(
                budgetId = budgetId,
                restored = restored,
                deducted = deducted,
            )
        }
    }

    fun validateRefundRestorations(
        original: Transaction,
        links: List<ExpenseBudgetLink>,
        cumulativeRefund: Money,
    ) {
        for (link in links) {
            if (link.expenseId == original.id) {
                validateRefundRestoration(
                    budgetId = link.budgetId,
                    restored = cumulativeRefund,
                    deducted = link.deductedAmount,
                )
            }
        }
    }

    fun validatePools(pools: List<Pool>) {
        val seen = HashSet<String>()
        var savingsCount = 0
        var unallocatedCount = 0
        for (pool in pools) {
            if (!seen.add(pool.id)) {
                throw LedgerInvariantViolation.DuplicatePool(pool.id)
            }
            when (pool.kind) {
                PoolKind.SAVINGS -> savingsCount += 1
                PoolKind.UNALLOCATED -> unallocatedCount += 1
                PoolKind.BUDGET -> Unit
            }
        }
        if (savingsCount > 1) {
            throw LedgerInvariantViolation.DuplicateSingletonPool(PoolKind.SAVINGS)
        }
        if (unallocatedCount > 1) {
            throw LedgerInvariantViolation.DuplicateSingletonPool(PoolKind.UNALLOCATED)
        }
    }

    fun validatePoolsExist(poolIds: List<String>, pools: List<Pool>) {
        val known = pools.mapTo(HashSet()) { it.id }
        for (poolId in poolIds) {
            if (poolId !in known) {
                throw LedgerInputViolation.UnknownPool(poolId)
            }
        }
    }

    fun validateDerivedBalances(
        pools: List<Pool>,
        postings: List<Posting>,
        lots: List<FundLot>,
        movements: List<LotMovement>,
    ) {
        for (lot in lots) {
            val remaining = LedgerCalculator.lotRemaining(lotId = lot.id, movements = movements)
            if (remaining.isNegative) {
                throw LedgerInvariantViolation.LotRemainingNegative(lotId = lot.id, remaining = remaining)
            }
        }
        for (pool in pools) {
            val deficit = LedgerCalculator.outstandingDeficit(poolId = pool.id, movements = movements)
            if (deficit.isNegative) {
                throw LedgerInvariantViolation.OutstandingDeficitNegative(poolId = pool.id, deficit = deficit)
            }
            if (!pool.kind.requiresNonNegativeBalance) continue
            val balance = LedgerCalculator.poolBalance(poolId = pool.id, postings = postings)
            if (balance.isNegative) {
                when (pool.kind) {
                    PoolKind.SAVINGS ->
                        throw LedgerInvariantViolation.SavingsPoolNegative(poolId = pool.id, balance = balance)
                    PoolKind.UNALLOCATED ->
                        throw LedgerInvariantViolation.UnallocatedPoolNegative(poolId = pool.id, balance = balance)
                    PoolKind.BUDGET -> Unit
                }
            }
        }
    }

    fun validatePoolLotConsistency(
        pools: List<Pool>,
        postings: List<Posting>,
        lots: List<FundLot>,
        movements: List<LotMovement>,
    ) {
        for (pool in pools) {
            val postingBalance = LedgerCalculator.poolBalance(poolId = pool.id, postings = postings)
            val lotBalance = LedgerCalculator.lotBalance(poolId = pool.id, lots = lots, movements = movements)
            val deficit = LedgerCalculator.outstandingDeficit(poolId = pool.id, movements = movements)
            val expected = lotBalance.minusExact(deficit)
            if (postingBalance != expected) {
                throw LedgerInvariantViolation.PoolLotMismatch(
                    poolId = pool.id,
                    postingBalance = postingBalance,
                    lotBalance = lotBalance,
                    deficit = deficit,
                )
            }
        }
    }

    fun validateTransferSource(
        source: Pool,
        currentBalance: Money,
        amount: Money,
    ) {
        val after = currentBalance.minusExact(amount)
        if (after.isNegative) {
            throw LedgerInputViolation.InsufficientPoolBalance(
                poolId = source.id,
                balance = currentBalance,
                requested = amount,
            )
        }
    }
}
