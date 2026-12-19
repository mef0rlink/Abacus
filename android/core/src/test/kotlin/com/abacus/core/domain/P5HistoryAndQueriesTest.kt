package com.abacus.core.domain

import com.abacus.core.application.LedgerPoolIds
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P5HistoryAndQueriesTest {
    private val sep1 = P1.date(2026, 9, 1)
    private val sep5 = P1.date(2026, 9, 5)
    private val sep10 = P1.date(2026, 9, 10)
    private val oct2 = P1.date(2026, 10, 2)

    private fun baseSnapshot(): LedgerSnapshot = LedgerSnapshot(
        revision = LedgerRevision.INITIAL,
        pools = listOf(
            P1.savingsPool(LedgerPoolIds.SAVINGS),
            P1.unallocatedPool(LedgerPoolIds.UNALLOCATED),
        ),
    )

    @Test
    fun editExpenseUpdatesAmountDateCategoryAndBudgetLinksCleanly() {
        var s = baseSnapshot()
        fun exec(cmd: LedgerCommand): ChangePlan {
            val plan = ImpactPlanner.prepare(cmd, s)
            s = applyPlanForTest(s, plan)
            return plan
        }
        exec(LedgerCommand.CreateCategory(CreateCategoryCommand("cat-food", "餐饮", null, P1.instant(sep1), P1.instant(sep1))))
        exec(LedgerCommand.CreateBudget(CreateBudgetCommand("b1", "日常", Money(10_000L), sep1, P1.date(2026, 9, 30), P1.instant(sep1), P1.instant(sep1))))
        exec(LedgerCommand.CreateBudget(CreateBudgetCommand("b2", "娱乐", Money(8_000L), sep1, P1.date(2026, 9, 30), P1.instant(sep1), P1.instant(sep1))))
        exec(
            LedgerCommand.RecordExpense(
                ExpenseCommand(
                    id = "e1",
                    amount = Money(3_000L),
                    occurredAt = P1.instant(sep5),
                    recordedAt = P1.instant(sep5),
                    category = CategorySnapshot("cat-food", "餐饮"),
                    budgetIds = listOf("b1"),
                    note = "午餐",
                ),
            ),
        )
        assertEquals(Money(7_000L), LedgerCalculator.poolBalance("pool-budget-b1", s.postings))

        exec(
            LedgerCommand.EditExpense(
                EditExpenseCommand(
                    id = "edit-e1",
                    expenseId = "e1",
                    amount = Money(4_500L),
                    occurredAt = P1.instant(sep10),
                    recordedAt = P1.instant(sep10),
                    category = CategorySnapshot.UNCATEGORIZED,
                    budgetIds = listOf("b1", "b2"),
                    note = "聚餐更新",
                ),
            ),
        )
        val edited = s.transactions.single { it.id == "e1" }
        assertEquals(Money(4_500L), edited.amount)
        assertEquals(sep10, edited.accountingDate)
        assertEquals("聚餐更新", edited.note)
        assertEquals(Money(5_500L), LedgerCalculator.poolBalance("pool-budget-b1", s.postings))
        assertEquals(Money(3_500L), LedgerCalculator.poolBalance("pool-budget-b2", s.postings))
    }

    @Test
    fun deleteRestoreAndPurgeRespectTrashGroupAtomicityAndThirtyDayWindow() {
        var s = baseSnapshot()
        fun exec(cmd: LedgerCommand): ChangePlan {
            val plan = ImpactPlanner.prepare(cmd, s)
            s = applyPlanForTest(s, plan)
            return plan
        }
        exec(LedgerCommand.CreateBudget(CreateBudgetCommand("b1", "旅行", Money(10_000L), sep1, P1.date(2026, 9, 30), P1.instant(sep1), P1.instant(sep1))))
        exec(
            LedgerCommand.RecordExpense(
                ExpenseCommand("e1", Money(6_000L), P1.instant(sep5), P1.instant(sep5), budgetIds = listOf("b1"), note = "机票"),
            ),
        )
        exec(
            LedgerCommand.RecordRefund(
                RefundCommand("r1", Money(2_000L), P1.instant(sep10), P1.instant(sep10), originalExpenseId = "e1", note = "部分退票"),
            ),
        )
        assertEquals(Money(6_000L), LedgerCalculator.poolBalance("pool-budget-b1", s.postings))

        // Delete expense atomically creates one TrashGroup containing both e1 and its live refund r1
        exec(LedgerCommand.DeleteExpense(DeleteExpenseCommand("del-1", "e1", P1.instant(sep10))))
        assertEquals(Money(10_000L), LedgerCalculator.poolBalance("pool-budget-b1", s.postings))
        val group = s.trashGroups.single()
        assertEquals(setOf("e1", "r1"), group.members.map { it.id }.toSet())

        // Cannot restore after 30 days expiry
        val after30Days = group.purgeAfter.plusSeconds(1)
        assertThrows(LedgerInputViolation.TrashExpired::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.RestoreExpense(RestoreExpenseCommand("res-late", "e1", after30Days)),
                s,
            )
        }

        // Restore before deadline brings both e1 and r1 back cleanly
        exec(LedgerCommand.RestoreExpense(RestoreExpenseCommand("res-ok", "e1", P1.instant(sep10, 15, 0))))
        assertTrue(s.trashGroups.isEmpty())
        assertTrue(s.transactions.all { it.isLive })
        assertEquals(Money(6_000L), LedgerCalculator.poolBalance("pool-budget-b1", s.postings))

        // Delete again, purge -> TrashGroup gone and cannot be restored
        exec(LedgerCommand.DeleteExpense(DeleteExpenseCommand("del-2", "e1", P1.instant(sep10, 16, 0))))
        val g2 = s.trashGroups.single()
        exec(LedgerCommand.PurgeTrash(PurgeTrashCommand("purge-2", listOf(g2.id), P1.instant(sep10, 17, 0))))
        assertTrue(s.trashGroups.isEmpty())
        assertThrows(LedgerInputViolation::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.RestoreExpense(RestoreExpenseCommand("res-after-purge", "e1", P1.instant(sep10, 18, 0))),
                s,
            )
        }
    }

    @Test
    fun filteredQueriesAndDetailedStatisticsAttributeRefundsAndIncludeUncategorized() {
        var s = baseSnapshot()
        fun exec(cmd: LedgerCommand) {
            s = applyPlanForTest(s, ImpactPlanner.prepare(cmd, s))
        }
        exec(LedgerCommand.CreateBudget(CreateBudgetCommand("b1", "生活", Money(10_000L), sep1, P1.date(2026, 9, 30), P1.instant(sep1), P1.instant(sep1))))
        exec(LedgerCommand.CreateCategory(CreateCategoryCommand("cat-food", "餐饮", null, P1.instant(sep1), P1.instant(sep1))))
        exec(
            LedgerCommand.RecordIncome(
                IncomeCommand(
                    id = "inc-1",
                    amount = Money(20_000L),
                    occurredAt = P1.instant(sep1),
                    recordedAt = P1.instant(sep1),
                    allocations = listOf(IncomeAllocationTarget(LedgerPoolIds.SAVINGS, Money(20_000L))),
                    note = "工资",
                ),
            ),
        )
        exec(
            LedgerCommand.Transfer(
                TransferCommand("tr-1", Money(5_000L), P1.instant(sep5), P1.instant(sep5), LedgerPoolIds.SAVINGS, LedgerPoolIds.UNALLOCATED),
            ),
        )
        exec(
            LedgerCommand.RecordExpense(
                ExpenseCommand(
                    id = "e-food",
                    amount = Money(4_000L),
                    occurredAt = P1.instant(sep5),
                    recordedAt = P1.instant(sep5),
                    category = CategorySnapshot("cat-food", "餐饮"),
                    budgetIds = listOf("b1"),
                    note = "晚餐",
                ),
            ),
        )
        exec(
            LedgerCommand.RecordExpense(
                ExpenseCommand(
                    id = "e-uncat",
                    amount = Money(1_500L),
                    occurredAt = P1.instant(sep10),
                    recordedAt = P1.instant(sep10),
                    category = CategorySnapshot.UNCATEGORIZED,
                    note = "零星杂费",
                ),
            ),
        )
        // Cross-month refund on Oct 2 against Sep 5 e-food (40.00 - 10.00 = 30.00)
        exec(
            LedgerCommand.RecordRefund(
                RefundCommand(
                    id = "r-food",
                    amount = Money(1_000L),
                    occurredAt = P1.instant(oct2),
                    recordedAt = P1.instant(oct2),
                    originalExpenseId = "e-food",
                    note = "满减返现",
                ),
            ),
        )

        // Filter by budget + category inherits refund r-food
        val filtered = HistoryQueries.filtered(
            snapshot = s,
            filter = LedgerEntryFilter(
                category = LedgerEntryFilter.Category.ById("cat-food"),
                budgetId = "b1",
            ),
        )
        assertEquals(setOf("e-food", "r-food"), filtered.transactionIds.toSet())
        assertEquals(Money(3_000L), filtered.statistics.expense)
        assertEquals(Money(1_000L), filtered.statistics.refundReceived)

        // Filter uncategorized expenses finds e-uncat only
        val uncatFilter = HistoryQueries.filtered(
            snapshot = s,
            filter = LedgerEntryFilter(
                type = TransactionType.EXPENSE,
                category = LedgerEntryFilter.Category.Uncategorized,
            ),
        )
        assertEquals(listOf("e-uncat"), uncatFilter.transactionIds)

        // September stats: net expense of food=30.00, uncat=15.00 -> total 45.00; refundReceived=0 in Sep
        val sepStats = HistoryQueries.statistics(s, StatisticsPeriod.Month(sep1))
        assertEquals(Money(20_000L), sepStats.totals.income)
        assertEquals(Money(4_500L), sepStats.totals.expense)
        assertEquals(Money.ZERO, sepStats.totals.refundReceived)
        assertEquals(Money(15_500L), sepStats.totals.net)
        assertTrue(sepStats.categoryExpense.any { it.categoryId == null && it.name == "未分类" && it.amount == Money(1_500L) })
        assertTrue(sepStats.categoryExpense.any { it.categoryId == "cat-food" && it.amount == Money(3_000L) })
        assertFalse(sepStats.monthlySavings.isEmpty())
        assertEquals(Money(15_000L), sepStats.monthlySavings.single().endingBalance)

        // October stats: 0 income, 0 net expense, refundReceived = 10.00
        val octStats = HistoryQueries.statistics(s, StatisticsPeriod.Month(oct2))
        assertEquals(Money.ZERO, octStats.totals.income)
        assertEquals(Money.ZERO, octStats.totals.expense)
        assertEquals(Money(1_000L), octStats.totals.refundReceived)
    }
}
