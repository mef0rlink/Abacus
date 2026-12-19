package com.abacus.core.domain

import com.abacus.core.application.LedgerErrorCode
import com.abacus.core.application.errorCode
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Pure Core rule-layer verification corresponding to scenarios A, B, C, F, and G.
 */
class P1ScenarioTest {
    @Test
    fun scenarioAQuickExpenseLinkedToTwoBudgetsDeductsFullFromEach() {
        val pools = listOf(
            P1.budgetPool(id = "pool-long", budgetId = "b-long"),
            P1.budgetPool(id = "pool-food", budgetId = "b-food"),
        )
        val budgets = listOf(
            P1.budget("b-long", "日常预算", "pool-long", P1.date(2026, 8, 27), P1.date(2027, 1, 8)),
            P1.budget("b-food", "餐饮预算", "pool-food", P1.date(2026, 9, 1), P1.date(2026, 9, 30)),
        )
        val postings = listOf(
            P1.posting("seed-long", "pool-long", Money(800_000L), P1.date(2026, 8, 27)),
            P1.posting("seed-food", "pool-food", Money(300_000L), P1.date(2026, 9, 1)),
        )
        val snapshot = P1.provenanced(
            LedgerSnapshot(
                revision = LedgerRevision(12L),
                pools = pools,
                budgets = budgets,
                categories = listOf(CategoryDefinition(id = "cat-food", name = "餐饮")),
                postings = postings,
            ),
        )
        val today = P1.date(2026, 9, 22)
        val command = ExpenseCommand(
            id = "e1",
            amount = Money(3_800L),
            occurredAt = P1.instant(today),
            recordedAt = P1.instant(today),
            category = CategorySnapshot(categoryId = "cat-food", name = "餐饮"),
            budgetIds = listOf("b-long", "b-food"),
        )
        val plan = ImpactPlanner.prepare(LedgerCommand.RecordExpense(command), snapshot)

        assertEquals(LedgerRevision(12L), plan.expectedRevision)
        assertEquals(2, plan.expenseBudgetLinks.size)
        assertTrue(plan.expenseBudgetLinks.all { it.deductedAmount == Money(3_800L) })
        assertEquals(2, plan.postings.size)
        assertTrue(plan.postings.all { it.delta == Money(-3_800L) })
        assertTrue(plan.overdraftWarnings.isEmpty())
        assertFalse(plan.requiresUserConfirmation)
        assertEquals(listOf("b-long", "b-food"), plan.affectedBudgetIds)
        assertEquals(P1.dayRange(today), plan.affectedStatisticsRange)

        val stats = LedgerCalculator.statistics(P1.dayRange(today), plan.transactions)
        assertEquals(Money(3_800L), stats.expense)
        assertEquals(Money(-3_800L), stats.net)

        assertEquals(
            Money(796_200L),
            LedgerCalculator.remainingAfterDeduction(Money(800_000L), Money(3_800L)),
        )
        assertEquals(
            Money(296_200L),
            LedgerCalculator.remainingAfterDeduction(Money(300_000L), Money(3_800L)),
        )
        assertEquals(Money(3_800L), plan.transactions.single().amount)
    }

    @Test
    fun scenarioBOverlappingBudgetsMaintainIndependentRemainingBalances() {
        val longBudget = P1.budget("b-long", "长期日常预算", "pool-long", P1.date(2026, 8, 27), P1.date(2027, 1, 8))
        val foodBudget = P1.budget("b-food", "餐饮预算", "pool-food", P1.date(2026, 9, 1), P1.date(2026, 9, 30))
        assertTrue(longBudget.overlaps(foodBudget))

        val pools = listOf(
            P1.budgetPool("pool-long", "b-long"),
            P1.budgetPool("pool-food", "b-food"),
        )
        val postings = listOf(
            P1.posting("seed-long", "pool-long", Money(800_000L), P1.date(2026, 8, 27)),
            P1.posting("seed-food", "pool-food", Money(300_000L), P1.date(2026, 9, 1)),
        )
        val snapshot = P1.provenanced(
            LedgerSnapshot(
                revision = LedgerRevision(4L),
                pools = pools,
                budgets = listOf(longBudget, foodBudget),
                postings = postings,
            ),
        )
        val day = P1.date(2026, 9, 15)
        val command = ExpenseCommand(
            id = "e2",
            amount = Money(10_000L),
            occurredAt = P1.instant(day),
            recordedAt = P1.instant(day),
            budgetIds = listOf("b-long", "b-food"),
        )
        val plan = ImpactPlanner.prepare(LedgerCommand.RecordExpense(command), snapshot)
        assertTrue(plan.postings.all { it.delta == Money(-10_000L) })

        val updatedPostings = postings + plan.postings.mapIndexed { idx, p ->
            P1.posting("planned-$idx", p.poolId, p.delta, p.effectiveDate)
        }
        val longRemaining = LedgerCalculator.poolBalance("pool-long", updatedPostings)
        val foodRemaining = LedgerCalculator.poolBalance("pool-food", updatedPostings)
        assertEquals(Money(790_000L), longRemaining)
        assertEquals(Money(290_000L), foodRemaining)
    }

    @Test
    fun scenarioCOverdraftWarningAndNegativeBalanceAllowed() {
        val budget = P1.budget("b-small", "小额预算", "pool-small", P1.date(2026, 9, 1), P1.date(2026, 9, 30))
        val pools = listOf(P1.budgetPool("pool-small", "b-small"))
        val postings = listOf(P1.posting("seed", "pool-small", Money(2_000L), P1.date(2026, 9, 1)))
        val snapshot = P1.provenanced(
            LedgerSnapshot(
                revision = LedgerRevision(1L),
                pools = pools,
                budgets = listOf(budget),
                postings = postings,
            ),
        )
        val day = P1.date(2026, 9, 20)
        val command = ExpenseCommand(
            id = "e3",
            amount = Money(5_000L),
            occurredAt = P1.instant(day),
            recordedAt = P1.instant(day),
            budgetIds = listOf("b-small"),
        )
        val plan = ImpactPlanner.prepare(LedgerCommand.RecordExpense(command), snapshot)

        assertTrue(plan.requiresUserConfirmation)
        assertEquals(1, plan.overdraftWarnings.size)
        val warning = plan.overdraftWarnings[0]
        assertEquals("b-small", warning.budgetId)
        assertEquals(Money(2_000L), warning.remainingBefore)
        assertEquals(Money(-3_000L), warning.remainingAfter)
        assertEquals(Money(3_000L), warning.overdraft)
        assertEquals(Money(-5_000L), plan.postings.single().delta)
    }

    @Test
    fun scenarioFSplitIncomeAndTransferDoesNotDoubleCountIncome() {
        val pools = listOf(
            P1.budgetPool("pool-daily", "b-daily"),
            P1.savingsPool(),
            P1.unallocatedPool(),
        )
        val snapshot = LedgerSnapshot(revision = LedgerRevision(20L), pools = pools)
        val day = P1.date(2026, 9, 1)
        val incomeCmd = IncomeCommand(
            id = "i1",
            amount = Money(1_000_000L),
            occurredAt = P1.instant(day),
            recordedAt = P1.instant(day),
            allocations = listOf(
                IncomeAllocationTarget("pool-daily", Money(300_000L)),
                IncomeAllocationTarget("pool-savings", Money(200_000L)),
                IncomeAllocationTarget("pool-unallocated", Money(500_000L)),
            ),
        )
        val incomePlan = ImpactPlanner.prepare(LedgerCommand.RecordIncome(incomeCmd), snapshot)
        assertEquals(
            listOf(Money(300_000L), Money(200_000L), Money(500_000L)),
            incomePlan.postings.map { it.delta },
        )
        assertEquals(Money(1_000_000L), Money.sum(incomePlan.postings.map { it.delta }))
        assertEquals(1, incomePlan.transactions.size)
        assertEquals(TransactionType.INCOME, incomePlan.transactions[0].type)

        val range = P1.range(P1.date(2026, 9, 1), P1.date(2026, 9, 30))
        assertEquals(Money(1_000_000L), LedgerCalculator.statistics(range, incomePlan.transactions).income)

        val committedPostings = incomePlan.postings.mapIndexed { idx, p ->
            P1.posting("p-$idx", p.poolId, p.delta, p.effectiveDate)
        }
        val afterIncome = P1.provenanced(
            LedgerSnapshot(
                revision = LedgerRevision(21L),
                pools = pools,
                postings = committedPostings,
            ),
        )
        val transferCmd = TransferCommand(
            id = "t1",
            amount = Money(100_000L),
            occurredAt = P1.instant(P1.date(2026, 9, 20)),
            recordedAt = P1.instant(P1.date(2026, 9, 20)),
            sourcePoolId = "pool-savings",
            destinationPoolId = "pool-unallocated",
        )
        val transferPlan = ImpactPlanner.prepare(LedgerCommand.Transfer(transferCmd), afterIncome)
        assertTrue(transferPlan.transactions.isEmpty())
        assertNull(transferPlan.affectedStatisticsRange)
        assertEquals(listOf(Money(-100_000L), Money(100_000L)), transferPlan.postings.map { it.delta })

        val combined = incomePlan.transactions + transferPlan.transactions
        assertEquals(Money(1_000_000L), LedgerCalculator.statistics(range, combined).income)
    }

    @Test
    fun scenarioGCrossMonthRefundRevisesOriginalExpenseMonthAndRestoresBudget() {
        val budget = P1.budget("b-cloth", "服装预算", "pool-cloth", P1.date(2026, 8, 1), P1.date(2026, 8, 31))
        val original = P1.expense(
            id = "e-aug",
            amount = Money(30_000L),
            on = P1.date(2026, 8, 20),
            category = CategorySnapshot(categoryId = "cat-cloth", name = "服装"),
        )
        val link = ExpenseBudgetLink(expenseId = "e-aug", budgetId = "b-cloth", deductedAmount = Money(30_000L))
        val pools = listOf(P1.budgetPool("pool-cloth", "b-cloth"))
        val postings = listOf(
            P1.posting("seed", "pool-cloth", Money(30_000L), P1.date(2026, 8, 1)),
            P1.posting("spend", "pool-cloth", Money(-30_000L), P1.date(2026, 8, 20)),
        )
        val provenance = P1.issuedAndConsumedProvenance(
            poolId = "pool-cloth",
            expenseId = "e-aug",
            amount = Money(30_000L),
            issuedOn = P1.date(2026, 8, 1),
            consumedOn = P1.date(2026, 8, 20),
        )
        val snapshot = LedgerSnapshot(
            revision = LedgerRevision(30L),
            pools = pools,
            budgets = listOf(budget),
            transactions = listOf(original),
            expenseBudgetLinks = listOf(link),
            postings = provenance.postings,
            lots = provenance.lots,
            movements = provenance.movements,
        )
        val refundCmd = RefundCommand(
            id = "r-sep",
            amount = Money(10_000L),
            occurredAt = P1.instant(P1.date(2026, 9, 10)),
            recordedAt = P1.instant(P1.date(2026, 9, 10)),
            originalExpenseId = original.id,
        )
        val plan = ImpactPlanner.prepare(LedgerCommand.RecordRefund(refundCmd), snapshot)
        assertEquals(1, plan.transactions.size)
        val refundTxn = plan.transactions[0]
        assertEquals(TransactionType.REFUND, refundTxn.type)
        assertEquals("e-aug", refundTxn.originalExpenseId)
        assertEquals(original.category, refundTxn.category)
        assertEquals(P1.range(P1.date(2026, 8, 20), P1.date(2026, 9, 10)), plan.affectedStatisticsRange)
        assertEquals(listOf("b-cloth"), plan.affectedBudgetIds)
        assertEquals(
            listOf(PlannedPosting(poolId = "pool-cloth", delta = Money(10_000L), effectiveDate = P1.date(2026, 8, 20))),
            plan.postings,
        )

        val restored = LedgerCalculator.restoredForBudget(
            budgetId = "b-cloth",
            expenseId = "e-aug",
            links = listOf(link),
            transactions = listOf(original, refundTxn),
        )
        assertEquals(Money(10_000L), restored)

        val liveFacts = listOf(original, refundTxn)
        val august = LedgerCalculator.statistics(P1.range(P1.date(2026, 8, 1), P1.date(2026, 8, 31)), liveFacts)
        assertEquals(Money(20_000L), august.expense)
        val september = LedgerCalculator.statistics(P1.range(P1.date(2026, 9, 1), P1.date(2026, 9, 30)), liveFacts)
        assertEquals(Money.ZERO, september.expense)
        assertEquals(Money.ZERO, september.income)
        assertEquals(Money(10_000L), september.refundReceived)

        val secondRefund = RefundCommand(
            id = "r2",
            amount = Money(25_000L),
            occurredAt = P1.instant(P1.date(2026, 9, 11)),
            recordedAt = P1.instant(P1.date(2026, 9, 11)),
            originalExpenseId = original.id,
        )
        val afterFirst = LedgerSnapshot(
            revision = LedgerRevision(31L),
            pools = pools,
            budgets = listOf(budget),
            transactions = liveFacts,
            expenseBudgetLinks = listOf(link),
            postings = postings,
        )
        val ex = assertThrows(LedgerInvariantViolation.RefundExceedsOriginal::class.java) {
            ImpactPlanner.prepare(LedgerCommand.RecordRefund(secondRefund), afterFirst)
        }
        assertEquals(
            LedgerInvariantViolation.RefundExceedsOriginal(Money(35_000L), Money(30_000L)),
            ex,
        )
        assertEquals(LedgerErrorCode.REFUND_EXCEEDS_EXPENSE, ex.errorCode)
    }
}
