package com.abacus.core.domain

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class P1LedgerCalculatorTest {
    @Test
    fun poolBalanceAndBudgetRemainingSumPostings() {
        val postings = listOf(
            P1.posting(id = "p1", poolId = "pool-b", delta = Money(8_000L), date = P1.date(2026, 9, 1)),
            P1.posting(id = "p2", poolId = "pool-b", delta = Money(-3_800L), date = P1.date(2026, 9, 2)),
            P1.posting(id = "p3", poolId = "pool-other", delta = Money(999L), date = P1.date(2026, 9, 2)),
        )
        assertEquals(Money(4_200L), LedgerCalculator.poolBalance("pool-b", postings))
        assertEquals(Money(4_200L), LedgerCalculator.budgetRemaining("pool-b", postings))
        assertEquals(Money.ZERO, LedgerCalculator.poolBalance("pool-missing", postings))
    }

    @Test
    fun lotDerivedBalancesAndDeficit() {
        val lots = listOf(
            FundLot(
                id = "lot-1",
                poolId = "pool-b",
                originalAmount = Money(10_000L),
                originOperationId = "op-1",
                issuedOn = P1.date(2026, 9, 1),
            ),
            FundLot(
                id = "lot-2",
                poolId = "pool-b",
                originalAmount = Money(2_000L),
                originOperationId = "op-2",
                issuedOn = P1.date(2026, 9, 2),
            ),
        )
        val movements = listOf(
            LotMovement(
                id = "m1",
                lotId = "lot-1",
                poolId = "pool-b",
                operationId = "op-1",
                kind = LotMovementKind.ISSUE,
                amount = Money(10_000L),
                effectiveDate = P1.date(2026, 9, 1),
            ),
            LotMovement(
                id = "m2",
                lotId = "lot-1",
                poolId = "pool-b",
                operationId = "op-3",
                kind = LotMovementKind.CONSUME,
                amount = Money(-4_000L),
                effectiveDate = P1.date(2026, 9, 3),
            ),
            LotMovement(
                id = "m3",
                lotId = "lot-2",
                poolId = "pool-b",
                operationId = "op-2",
                kind = LotMovementKind.ISSUE,
                amount = Money(2_000L),
                effectiveDate = P1.date(2026, 9, 2),
            ),
            LotMovement(
                id = "m4",
                lotId = null,
                poolId = "pool-b",
                operationId = "op-4",
                kind = LotMovementKind.DEFICIT,
                amount = Money(500L),
                effectiveDate = P1.date(2026, 9, 4),
            ),
        )
        assertEquals(Money(6_000L), LedgerCalculator.lotRemaining("lot-1", movements))
        assertEquals(Money(8_000L), LedgerCalculator.lotBalance("pool-b", lots, movements))
        assertEquals(Money(500L), LedgerCalculator.outstandingDeficit("pool-b", movements))
    }

    @Test
    fun statisticsAttributionAcrossMonths() {
        val expense = P1.expense(id = "e1", amount = Money(30_000L), on = P1.date(2026, 8, 20))
        val refund = P1.refund(id = "r1", amount = Money(10_000L), on = P1.date(2026, 9, 10), original = expense)
        val income = P1.income(id = "i1", amount = Money(50_000L), on = P1.date(2026, 9, 5))

        val august = P1.range(P1.date(2026, 8, 1), P1.date(2026, 8, 31))
        val augustStats = LedgerCalculator.statistics(august, listOf(expense, refund, income))
        assertEquals(Money(20_000L), augustStats.expense)
        assertEquals(Money(30_000L), augustStats.grossExpense)
        assertEquals(Money(10_000L), augustStats.refundApplied)
        assertEquals(Money.ZERO, augustStats.refundReceived)
        assertEquals(Money.ZERO, augustStats.income)
        assertEquals(Money(-20_000L), augustStats.net)

        val september = P1.range(P1.date(2026, 9, 1), P1.date(2026, 9, 30))
        val septemberStats = LedgerCalculator.statistics(september, listOf(expense, refund, income))
        assertEquals(Money.ZERO, septemberStats.expense)
        assertEquals(Money(50_000L), septemberStats.income)
        assertEquals(Money(10_000L), septemberStats.refundReceived)
        assertEquals(Money(50_000L), septemberStats.net)
        assertEquals(Money(50_000L), LedgerCalculator.incomeTotal(september, listOf(expense, refund, income)))
        assertEquals(Money(20_000L), LedgerCalculator.expenseTotal(august, listOf(expense, refund, income)))
        assertEquals(Money(10_000L), LedgerCalculator.refundReceivedTotal(september, listOf(expense, refund, income)))
    }

    @Test
    fun deletedFactsAreExcludedFromStatistics() {
        val deletedIncome = P1.income(
            id = "i1",
            amount = Money(50_000L),
            on = P1.date(2026, 9, 5),
            deletedAt = P1.instant(P1.date(2026, 9, 5)),
        )
        val range = P1.range(P1.date(2026, 9, 1), P1.date(2026, 9, 30))
        val stats = LedgerCalculator.statistics(range, listOf(deletedIncome))
        assertEquals(Money.ZERO, stats.income)
        assertEquals(Money.ZERO, stats.net)
    }

    @Test
    fun statisticsRejectsOverRefundedDirtyData() {
        val expense = P1.expense(id = "e1", amount = Money(10_000L), on = P1.date(2026, 8, 20))
        val corruptRefund = Transaction.create(
            id = "r1",
            type = TransactionType.REFUND,
            amount = Money(10_001L),
            occurredAt = P1.instant(P1.date(2026, 9, 10)),
            recordedAt = P1.instant(P1.date(2026, 9, 10)),
            originalExpenseId = expense.id,
        )
        val range = P1.range(P1.date(2026, 8, 1), P1.date(2026, 8, 31))
        val ex = assertThrows(LedgerInvariantViolation.RefundExceedsOriginal::class.java) {
            LedgerCalculator.statistics(range, listOf(expense, corruptRefund))
        }
        assertEquals(
            LedgerInvariantViolation.RefundExceedsOriginal(Money(10_001L), Money(10_000L)),
            ex,
        )
    }
}
