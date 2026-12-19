package com.abacus.core.domain

import java.time.Instant
import java.time.ZonedDateTime

internal object P1 {
    fun date(year: Int, month: Int, day: Int): LedgerDate = LedgerDate(year, month, day)

    fun instant(on: LedgerDate, hour: Int = 12, minute: Int = 0): Instant =
        ZonedDateTime.of(on.year, on.month, on.day, hour, minute, 0, 0, LedgerTimeZone.ID).toInstant()

    fun range(start: LedgerDate, end: LedgerDate): LedgerDateRange = LedgerDateRange(start = start, end = end)

    fun dayRange(on: LedgerDate): LedgerDateRange = LedgerDateRange(start = on, end = on)

    fun budgetPool(id: String, budgetId: String): Pool = Pool(id = id, kind = PoolKind.BUDGET, budgetId = budgetId)

    fun savingsPool(id: String = "pool-savings"): Pool = Pool(id = id, kind = PoolKind.SAVINGS)

    fun unallocatedPool(id: String = "pool-unallocated"): Pool = Pool(id = id, kind = PoolKind.UNALLOCATED)

    fun budget(
        id: String,
        name: String,
        poolId: String,
        start: LedgerDate,
        end: LedgerDate,
        status: BudgetStatus = BudgetStatus.ACTIVE,
        lifecycleGeneration: Int = 1,
    ): Budget = Budget(
        id = id,
        name = name,
        poolId = poolId,
        startDate = start,
        endDate = end,
        status = status,
        lifecycleGeneration = lifecycleGeneration,
    )

    fun posting(
        id: String,
        poolId: String,
        delta: Money,
        date: LedgerDate,
        operationId: String = "op-seed",
    ): Posting = Posting(
        id = id,
        operationId = operationId,
        poolId = poolId,
        delta = delta,
        effectiveDate = date,
    )

    fun expense(
        id: String,
        amount: Money,
        on: LedgerDate,
        category: CategorySnapshot = CategorySnapshot.UNCATEGORIZED,
        deletedAt: Instant? = null,
    ): Transaction {
        val at = instant(on)
        return Transaction.create(
            id = id,
            type = TransactionType.EXPENSE,
            amount = amount,
            occurredAt = at,
            recordedAt = at,
            category = category,
            deletedAt = deletedAt,
        )
    }

    fun income(
        id: String,
        amount: Money,
        on: LedgerDate,
        category: CategorySnapshot = CategorySnapshot.UNCATEGORIZED,
        deletedAt: Instant? = null,
    ): Transaction {
        val at = instant(on)
        return Transaction.create(
            id = id,
            type = TransactionType.INCOME,
            amount = amount,
            occurredAt = at,
            recordedAt = at,
            category = category,
            deletedAt = deletedAt,
        )
    }

    fun refund(
        id: String,
        amount: Money,
        on: LedgerDate,
        original: Transaction,
        deletedAt: Instant? = null,
    ): Transaction {
        val at = instant(on)
        return Transaction.create(
            id = id,
            type = TransactionType.REFUND,
            amount = amount,
            occurredAt = at,
            recordedAt = at,
            category = original.category,
            originalExpenseId = original.id,
            deletedAt = deletedAt,
        )
    }

    /**
     * Test-only fixture helper deriving opening root lots or deficits for hand-built
     * P1/P2 snapshots that have postings without provenance rows yet.
     */
    fun provenanced(snapshot: LedgerSnapshot): LedgerSnapshot {
        val lots = snapshot.lots.toMutableList()
        val movements = snapshot.movements.toMutableList()
        val alreadyProvenanced = snapshot.lots.map { it.poolId }.toSet()

        val poolOrder = ArrayList<String>()
        for (posting in snapshot.postings) {
            if (posting.poolId !in poolOrder) {
                poolOrder.add(posting.poolId)
            }
        }

        for (poolId in poolOrder) {
            if (poolId in alreadyProvenanced) continue
            val balance = LedgerCalculator.poolBalance(poolId = poolId, postings = snapshot.postings)
            val first = snapshot.postings.firstOrNull { it.poolId == poolId } ?: continue
            val operationId = "seed-op-$poolId"
            if (balance.isPositive) {
                val lotId = "seed-lot-$poolId"
                lots.add(
                    FundLot(
                        id = lotId,
                        poolId = poolId,
                        originalAmount = balance,
                        originOperationId = operationId,
                        issuedOn = first.effectiveDate,
                    ),
                )
                movements.add(
                    LotMovement(
                        id = "seed-mv-$poolId",
                        lotId = lotId,
                        poolId = poolId,
                        operationId = operationId,
                        kind = LotMovementKind.ISSUE,
                        amount = balance,
                        effectiveDate = first.effectiveDate,
                    ),
                )
            } else if (balance.isNegative) {
                val deficit = balance.negatedExact()
                movements.add(
                    LotMovement(
                        id = "seed-gap-$poolId",
                        lotId = null,
                        poolId = poolId,
                        operationId = operationId,
                        kind = LotMovementKind.DEFICIT,
                        amount = deficit,
                        effectiveDate = first.effectiveDate,
                        deficitId = "seed-gap-$poolId",
                    ),
                )
            }
        }

        return snapshot.copy(
            lots = lots,
            movements = movements,
        )
    }

    data class IssuedAndConsumedProvenance(
        val postings: List<Posting>,
        val lots: List<FundLot>,
        val movements: List<LotMovement>,
    )

    fun issuedAndConsumedProvenance(
        poolId: String,
        expenseId: String,
        amount: Money,
        issuedOn: LedgerDate,
        consumedOn: LedgerDate,
    ): IssuedAndConsumedProvenance {
        val lotId = "seed-lot-$poolId"
        val lot = FundLot(
            id = lotId,
            poolId = poolId,
            originalAmount = amount,
            originOperationId = "op-seed-$poolId",
            issuedOn = issuedOn,
        )
        val issue = LotMovement(
            id = "seed-mv-$poolId",
            lotId = lotId,
            poolId = poolId,
            operationId = "op-seed-$poolId",
            kind = LotMovementKind.ISSUE,
            amount = amount,
            effectiveDate = issuedOn,
        )
        val consume = LotMovement(
            id = "consume-$expenseId",
            lotId = lotId,
            poolId = poolId,
            operationId = "op-$expenseId",
            kind = LotMovementKind.CONSUME,
            amount = amount.negatedExact(),
            effectiveDate = consumedOn,
            consumedExpenseId = expenseId,
        )
        val postings = listOf(
            posting(id = "seed-$poolId", poolId = poolId, delta = amount, date = issuedOn),
            posting(id = "spend-$expenseId", poolId = poolId, delta = amount.negatedExact(), date = consumedOn),
        )
        return IssuedAndConsumedProvenance(
            postings = postings,
            lots = listOf(lot),
            movements = listOf(issue, consume),
        )
    }
}
