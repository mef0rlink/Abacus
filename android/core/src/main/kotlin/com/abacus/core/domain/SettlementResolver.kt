package com.abacus.core.domain

/**
 * Pure read-only settlement queries: archived generation carryover, real fragments that can
 * return it, explicit related alternatives, and forgotten-period expense candidates.
 */
object SettlementResolver {
    fun settlement(
        snapshot: LedgerSnapshot,
        budgetId: String,
        generation: Int,
    ): BudgetSettlement? =
        snapshot.settlements.firstOrNull {
            it.budgetId == budgetId && it.lifecycleGeneration == generation
        }

    fun settlements(
        snapshot: LedgerSnapshot,
        budgetId: String,
    ): List<BudgetSettlement> =
        snapshot.settlements
            .filter { it.budgetId == budgetId }
            .sortedBy { it.lifecycleGeneration }

    fun carriedLotIds(
        snapshot: LedgerSnapshot,
        settlementId: String,
    ): List<String> =
        snapshot.lots.filter { it.settlementId == settlementId }.map { it.id }

    /**
     * `S` is derived only from immutable carryover and return postings in this settlement's
     * originating budget pool. Stored `carriedAmount` scores never authorize money.
     */
    fun netCarriedAmount(
        snapshot: LedgerSnapshot,
        settlement: BudgetSettlement,
        additionalPostings: List<PlannedPosting> = emptyList(),
    ): Money {
        val budget = snapshot.budgets.firstOrNull { it.id == settlement.budgetId }
            ?: throw LedgerInputViolation.UnknownBudget(settlement.budgetId)
        val existingDelta = Money.sum(
            snapshot.postings
                .asSequence()
                .filter { it.poolId == budget.poolId && it.settlementId == settlement.id }
                .map { it.delta }
                .asIterable(),
        )
        val extraDelta = Money.sum(
            additionalPostings
                .asSequence()
                .filter { it.poolId == budget.poolId && it.settlementId == settlement.id }
                .map { it.delta }
                .asIterable(),
        )
        val amount = existingDelta.plusExact(extraDelta).negatedExact()
        if (amount.isNegative) {
            throw LedgerInvariantViolation.SettlementCarriedNegative(amount)
        }
        return amount
    }

    fun sameSourceCandidates(
        snapshot: LedgerSnapshot,
        settlement: BudgetSettlement,
    ): List<SettlementSourceCandidate> {
        val carried = carriedLotIds(snapshot = snapshot, settlementId = settlement.id)
        if (carried.isEmpty()) return emptyList()
        val carriedSet = carried.toSet()

        val lotById = snapshot.lots.associateBy { it.id }
        val descendants = ProvenanceResolver.descendantLotIds(snapshot = snapshot, fromRoots = carried)

        val result = ArrayList<SettlementSourceCandidate>()
        for (lotId in descendants) {
            val lot = lotById[lotId] ?: continue
            val remaining = LedgerCalculator.lotRemaining(lotId = lotId, movements = snapshot.movements)
            if (!remaining.isPositive) continue
            val poolBalance = LedgerCalculator.poolBalance(poolId = lot.poolId, postings = snapshot.postings)
            val positive = if (poolBalance.isNegative) Money.ZERO else poolBalance
            val available = minOf(remaining, positive)
            if (!available.isPositive) continue
            val rootLotId = rootLotId(forLotId = lotId, carriedLotIds = carriedSet, lotById = lotById)
                ?: continue
            result.add(
                SettlementSourceCandidate(
                    settlementId = settlement.id,
                    rootLotId = rootLotId,
                    poolId = lot.poolId,
                    lotId = lot.id,
                    available = available,
                    isAlternative = false,
                ),
            )
        }
        result.sortWith(compareBy<SettlementSourceCandidate> { it.poolId }.thenBy { it.lotId })
        return result
    }

    /**
     * Same-source fragments still directly in savings as a child of the originating budget's own
     * pool, eligible for automatic return without user selection.
     * Fragments that reached savings through another budget require explicit selection.
     */
    fun autoSameSourceCandidates(
        snapshot: LedgerSnapshot,
        settlement: BudgetSettlement,
    ): List<SettlementSourceCandidate> {
        val savingsPoolIds = snapshot.pools
            .asSequence()
            .filter { it.kind == PoolKind.SAVINGS }
            .map { it.id }
            .toSet()
        val budgetPoolId = snapshot.budgets.firstOrNull { it.id == settlement.budgetId }?.poolId
            ?: return emptyList()
        val lotById = snapshot.lots.associateBy { it.id }
        return sameSourceCandidates(snapshot = snapshot, settlement = settlement)
            .filter { candidate ->
                if (candidate.poolId !in savingsPoolIds) return@filter false
                val lot = lotById[candidate.lotId] ?: return@filter false
                val parentId = lot.parentLotId ?: return@filter false
                val parent = lotById[parentId] ?: return@filter false
                parent.poolId == budgetPoolId
            }
    }

    fun relatedAlternativeSources(
        snapshot: LedgerSnapshot,
        settlement: BudgetSettlement,
        excludingLotIds: List<String> = emptyList(),
    ): List<SettlementSourceCandidate> {
        val excluded = excludingLotIds.toSet()
        val carried = carriedLotIds(snapshot = snapshot, settlementId = settlement.id)
        val descendants = ProvenanceResolver.descendantLotIds(snapshot = snapshot, fromRoots = carried).toSet()
        val relevantPools = snapshot.lots
            .asSequence()
            .filter { it.id in descendants }
            .map { it.poolId }
            .toMutableSet()
        for (pool in snapshot.pools) {
            if (pool.kind == PoolKind.SAVINGS || pool.kind == PoolKind.UNALLOCATED) {
                relevantPools.add(pool.id)
            }
        }
        snapshot.budgets.firstOrNull { it.id == settlement.budgetId }?.let {
            relevantPools.remove(it.poolId)
        }

        val result = ArrayList<SettlementSourceCandidate>()
        for (poolId in relevantPools.sorted()) {
            val poolBalance = LedgerCalculator.poolBalance(poolId = poolId, postings = snapshot.postings)
            val positive = if (poolBalance.isNegative) Money.ZERO else poolBalance
            if (!positive.isPositive) continue
            for (lot in snapshot.lots) {
                if (lot.poolId != poolId || lot.id in excluded) continue
                val remaining = LedgerCalculator.lotRemaining(lotId = lot.id, movements = snapshot.movements)
                if (!remaining.isPositive) continue
                val available = minOf(remaining, positive)
                if (!available.isPositive) continue
                result.add(
                    SettlementSourceCandidate(
                        settlementId = settlement.id,
                        rootLotId = lot.id,
                        poolId = poolId,
                        lotId = lot.id,
                        available = available,
                        isAlternative = true,
                    ),
                )
            }
        }
        result.sortWith(compareBy<SettlementSourceCandidate> { it.poolId }.thenBy { it.lotId })
        return result
    }

    fun missingPeriodExpenseCandidates(
        snapshot: LedgerSnapshot,
        budgetId: String,
        period: LedgerDateRange,
    ): List<MissingPeriodExpenseCandidate> {
        val linksByExpense = HashMap<String, MutableList<String>>()
        for (link in snapshot.expenseBudgetLinks) {
            linksByExpense.getOrPut(link.expenseId) { mutableListOf() }.add(link.budgetId)
        }
        return snapshot.transactions
            .asSequence()
            .filter { transaction ->
                transaction.isLive &&
                    transaction.type == TransactionType.EXPENSE &&
                    period.contains(transaction.accountingDate) &&
                    budgetId !in linksByExpense[transaction.id].orEmpty()
            }
            .sortedWith(compareBy<Transaction> { it.accountingDate }.thenBy { it.id })
            .map { transaction ->
                MissingPeriodExpenseCandidate(
                    expenseId = transaction.id,
                    amount = transaction.amount,
                    accountingDate = transaction.accountingDate,
                    categoryName = transaction.category.displayName,
                    note = transaction.note,
                    alreadyLinkedBudgetIds = linksByExpense[transaction.id].orEmpty().sorted(),
                )
            }
            .toList()
    }

    private fun rootLotId(
        forLotId: String,
        carriedLotIds: Set<String>,
        lotById: Map<String, FundLot>,
    ): String? {
        var current = forLotId
        var steps = 0
        while (current !in carriedLotIds) {
            val lot = lotById[current] ?: return null
            val parent = lot.parentLotId ?: return null
            current = parent
            steps += 1
            if (steps > lotById.size) return null
        }
        return lotById[current]?.parentLotId
    }
}
