package com.abacus.core.domain

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P1IncomeTest {
    @Test
    fun allocationSliceMustBePositive() {
        val zeroEx = assertThrows(LedgerError.Invariant::class.java) {
            IncomeAllocation(incomeId = "i1", poolId = "pool-s", amount = Money.ZERO)
        }
        assertEquals(LedgerInvariantViolation.AllocationAmountNotPositive(Money.ZERO), zeroEx.violation)

        val negEx = assertThrows(LedgerError.Invariant::class.java) {
            IncomeAllocation(incomeId = "i1", poolId = "pool-s", amount = Money(-1L))
        }
        assertEquals(LedgerInvariantViolation.AllocationAmountNotPositive(Money(-1L)), negEx.violation)
    }

    @Test
    fun slicesMustSumToIncome() {
        val pools = listOf(
            P1.budgetPool(id = "pool-b", budgetId = "b1"),
            P1.savingsPool(),
            P1.unallocatedPool(),
        )
        val valid = listOf(
            IncomeAllocation(incomeId = "i1", poolId = "pool-b", amount = Money(300_000L)),
            IncomeAllocation(incomeId = "i1", poolId = "pool-savings", amount = Money(200_000L)),
            IncomeAllocation(incomeId = "i1", poolId = "pool-unallocated", amount = Money(500_000L)),
        )
        LedgerInvariants.validateAllocations(income = Money(1_000_000L), allocations = valid, pools = pools)

        val short = listOf(
            IncomeAllocation(incomeId = "i1", poolId = "pool-b", amount = Money(300_000L)),
            IncomeAllocation(incomeId = "i1", poolId = "pool-savings", amount = Money(200_000L)),
            IncomeAllocation(incomeId = "i1", poolId = "pool-unallocated", amount = Money(400_000L)),
        )
        val ex = assertThrows(LedgerInvariantViolation.AllocationTotalMismatch::class.java) {
            LedgerInvariants.validateAllocations(income = Money(1_000_000L), allocations = short, pools = pools)
        }
        assertEquals(
            LedgerInvariantViolation.AllocationTotalMismatch(
                income = Money(1_000_000L),
                allocated = Money(900_000L),
            ),
            ex,
        )
    }

    @Test
    fun allocationsRequireSlicesAndKnownPools() {
        val pools = listOf(P1.savingsPool())
        val emptyEx = assertThrows(LedgerInvariantViolation.IncomeWithoutAllocations::class.java) {
            LedgerInvariants.validateAllocations(income = Money(100L), allocations = emptyList(), pools = pools)
        }
        assertEquals(LedgerInvariantViolation.IncomeWithoutAllocations(Money(100L)), emptyEx)

        val unknown = listOf(IncomeAllocation(incomeId = "i1", poolId = "pool-missing", amount = Money(100L)))
        val poolEx = assertThrows(LedgerInputViolation.UnknownPool::class.java) {
            LedgerInvariants.validateAllocations(income = Money(100L), allocations = unknown, pools = pools)
        }
        assertEquals("pool-missing", poolEx.poolId)
    }

    @Test
    fun incomeAllocatesExplicitTargetsOnlyAndRejectsDeletedBudgetPool() {
        val day = P1.date(2026, 9, 1)
        val pools = listOf(
            P1.budgetPool(id = "pool-b", budgetId = "b1"),
            P1.budgetPool(id = "pool-deleted", budgetId = "b-del"),
            P1.unallocatedPool(),
        )
        val deletedBudget = P1.budget(
            id = "b-del",
            name = "已删预算",
            poolId = "pool-deleted",
            start = day,
            end = P1.date(2026, 9, 30),
            status = BudgetStatus.DELETED,
        )
        val snapshot = LedgerSnapshot(
            revision = LedgerRevision(7L),
            pools = pools,
            budgets = listOf(deletedBudget),
        )
        val command = IncomeCommand(
            id = "i1",
            amount = Money(1_000_000L),
            occurredAt = P1.instant(day),
            recordedAt = P1.instant(day),
            allocations = listOf(IncomeAllocationTarget(poolId = "pool-b", amount = Money(1_000_000L))),
        )
        val plan = ImpactPlanner.prepare(LedgerCommand.RecordIncome(command), snapshot)
        assertEquals(LedgerRevision(7L), plan.expectedRevision)
        assertEquals(
            listOf(PlannedPosting(poolId = "pool-b", delta = Money(1_000_000L), effectiveDate = day)),
            plan.postings,
        )
        assertEquals(1, plan.transactions.size)
        assertEquals(TransactionType.INCOME, plan.transactions[0].type)
        assertFalse(plan.requiresUserConfirmation)
        assertTrue(plan.recoverableCandidates.isEmpty())
        assertTrue(plan.alternativeSources.isEmpty())

        val toDeleted = IncomeCommand(
            id = "i2",
            amount = Money(500L),
            occurredAt = P1.instant(day),
            recordedAt = P1.instant(day),
            allocations = listOf(IncomeAllocationTarget(poolId = "pool-deleted", amount = Money(500L))),
        )
        val deletedEx = assertThrows(LedgerInputViolation.DeletedBudget::class.java) {
            ImpactPlanner.prepare(LedgerCommand.RecordIncome(toDeleted), snapshot)
        }
        assertEquals("b-del", deletedEx.budgetId)
    }

    @Test
    fun transferIsNotIncomeAndProducesNoStatistics() {
        val pools = listOf(P1.savingsPool(), P1.unallocatedPool())
        val postings = listOf(
            P1.posting(id = "p1", poolId = "pool-savings", delta = Money(500_000L), date = P1.date(2026, 9, 1)),
        )
        val snapshot = P1.provenanced(
            LedgerSnapshot(revision = LedgerRevision(3L), pools = pools, postings = postings),
        )
        val day = P1.date(2026, 9, 20)
        val command = TransferCommand(
            id = "t1",
            amount = Money(100_000L),
            occurredAt = P1.instant(day),
            recordedAt = P1.instant(day),
            sourcePoolId = "pool-savings",
            destinationPoolId = "pool-unallocated",
        )
        val plan = ImpactPlanner.prepare(LedgerCommand.Transfer(command), snapshot)
        assertTrue(plan.transactions.isEmpty())
        assertNull(plan.affectedStatisticsRange)
        assertTrue(plan.expenseBudgetLinks.isEmpty())
        assertEquals(
            listOf(
                PlannedPosting(poolId = "pool-savings", delta = Money(-100_000L), effectiveDate = day),
                PlannedPosting(poolId = "pool-unallocated", delta = Money(100_000L), effectiveDate = day),
            ),
            plan.postings,
        )
        assertTrue(plan.recoverableCandidates.isEmpty())
        assertTrue(plan.alternativeSources.isEmpty())
        assertFalse(plan.requiresUserConfirmation)

        val stats = LedgerCalculator.statistics(
            range = P1.range(P1.date(2026, 9, 1), P1.date(2026, 9, 30)),
            transactions = plan.transactions,
        )
        assertEquals(Money.ZERO, stats.income)
        assertEquals(Money.ZERO, stats.net)
    }
}
