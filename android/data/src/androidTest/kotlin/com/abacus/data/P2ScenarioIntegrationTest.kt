package com.abacus.data

import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.core.application.LedgerErrorCode
import com.abacus.core.application.LedgerPoolIds
import com.abacus.core.application.UserConfirmation
import com.abacus.core.application.errorCode
import com.abacus.core.domain.CategorySnapshot
import com.abacus.core.domain.LedgerInputViolation
import com.abacus.core.domain.LedgerInvariantViolation
import com.abacus.core.domain.Money
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P2ScenarioIntegrationTest {
    @Test
    fun scenarioAAndBOverlappingBudgetsDeductFullPerLinkedBudget() {
        P2Harness.withHarness("scenario-a-b") { harness ->
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.createCategory("cat-food", "餐饮", on = P2.date(2026, 9, 1))),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.createBudget(
                        id = "b-long",
                        name = "长期日常预算",
                        cents = 800_000L,
                        start = P2.date(2026, 8, 27),
                        end = P2.date(2027, 1, 8),
                        on = P2.date(2026, 8, 27),
                    ),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.createBudget(
                        id = "b-food",
                        name = "餐饮预算",
                        cents = 300_000L,
                        start = P2.date(2026, 9, 1),
                        end = P2.date(2026, 9, 30),
                        on = P2.date(2026, 9, 1),
                    ),
                ),
            )

            val budgets = harness.coordinator.budgets()
            assertTrue(budgets.first { it.id == "b-long" }.overlaps(budgets.first { it.id == "b-food" }))

            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.expense(
                        id = "e1",
                        cents = 3_800L,
                        on = P2.date(2026, 9, 15),
                        budgetIds = listOf("b-long", "b-food"),
                        category = CategorySnapshot("cat-food", "餐饮"),
                    ),
                ),
            )

            val counts = harness.store.businessTableCounts()
            assertEquals(1, counts["transactions"])
            assertEquals(2, counts["expense_budget_links"])
            assertEquals(4, counts["postings"])

            val balances = harness.coordinator.budgetBalances()
            assertEquals(Money(796_200L), balances.first { it.budgetId == "b-long" }.remaining)
            assertEquals(Money(296_200L), balances.first { it.budgetId == "b-food" }.remaining)

            val dayStats = harness.coordinator.statistics(P2.dayRange(P2.date(2026, 9, 15)))
            assertEquals(Money(3_800L), dayStats.grossExpense)
            assertEquals(Money(3_800L), dayStats.expense)

            // Outside b-food range -> rejected before any write.
            val beforeReject = harness.store.businessTableCounts()
            val outsideErr = runCatching {
                harness.coordinator.prepare(
                    P2.expense(id = "e-outside", cents = 1_000L, on = P2.date(2026, 10, 5), budgetIds = listOf("b-food")),
                )
            }.exceptionOrNull()
            assertTrue(outsideErr is LedgerInvariantViolation.ExpenseOutsideBudgetRange)
            assertEquals(beforeReject, harness.store.businessTableCounts())

            // Inside b-long only -> succeeds.
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.expense(id = "e-late", cents = 5_000L, on = P2.date(2026, 10, 5), budgetIds = listOf("b-long")),
                ),
            )
            val afterBalances = harness.coordinator.budgetBalances()
            assertEquals(Money(791_200L), afterBalances.first { it.budgetId == "b-long" }.remaining)
            assertEquals(Money(296_200L), afterBalances.first { it.budgetId == "b-food" }.remaining)
        }
    }

    @Test
    fun scenarioCOverdraftWarningAllowsNegativeBalanceWhenConfirmed() {
        P2Harness.withHarness("scenario-c") { harness ->
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.createBudget(
                        id = "b-small",
                        name = "小额预算",
                        cents = 2_000L,
                        start = P2.date(2026, 9, 1),
                        end = P2.date(2026, 9, 30),
                        on = P2.date(2026, 9, 1),
                    ),
                ),
            )
            val plan = harness.coordinator.prepare(
                P2.expense(id = "e-c", cents = 5_000L, on = P2.date(2026, 9, 20), budgetIds = listOf("b-small")),
            )
            assertTrue(plan.plan.requiresUserConfirmation)
            val warning = plan.plan.overdraftWarnings.single()
            assertEquals(Money(2_000L), warning.remainingBefore)
            assertEquals(Money(-3_000L), warning.remainingAfter)
            assertEquals(Money(3_000L), warning.overdraft)

            harness.coordinator.commit(plan, confirmation = UserConfirmation.CONFIRMED)
            assertEquals(
                Money(-3_000L),
                harness.coordinator.budgetBalances().first { it.budgetId == "b-small" }.remaining,
            )
        }
    }

    @Test
    fun scenarioFSplitIncomeAllocatesPoolsAndCountsIncomeOnce() {
        P2Harness.withHarness("scenario-f") { harness ->
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.createBudget(
                        id = "b-daily",
                        name = "日常预算",
                        cents = 100_000L,
                        start = P2.date(2026, 9, 1),
                        end = P2.date(2026, 9, 30),
                        on = P2.date(2026, 9, 1),
                    ),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.income(
                        id = "i1",
                        cents = 1_000_000L,
                        on = P2.date(2026, 9, 5),
                        allocations = listOf(
                            LedgerPoolIds.budgetPool("b-daily") to 300_000L,
                            LedgerPoolIds.SAVINGS to 200_000L,
                            LedgerPoolIds.UNALLOCATED to 500_000L,
                        ),
                    ),
                ),
            )

            val counts = harness.store.businessTableCounts()
            assertEquals(1, counts["transactions"])
            assertEquals(3, counts["income_allocations"])

            val balances = harness.coordinator.poolBalances()
            assertEquals(Money(400_000L), balances.first { it.poolId == LedgerPoolIds.budgetPool("b-daily") }.balance)
            assertEquals(Money(200_000L), balances.first { it.poolId == LedgerPoolIds.SAVINGS }.balance)
            assertEquals(Money(500_000L), balances.first { it.poolId == LedgerPoolIds.UNALLOCATED }.balance)

            val sepStats = harness.coordinator.statistics(P2.range(P2.date(2026, 9, 1), P2.date(2026, 9, 30)))
            assertEquals(Money(1_000_000L), sepStats.income)
            assertEquals(Money.ZERO, sepStats.expense)
        }
    }

    @Test
    fun scenarioGCrossMonthRefundRestoresBudgetAndRevisesOriginalMonthStats() {
        P2Harness.withHarness("scenario-g") { harness ->
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.createCategory("cat-cloth", "服装", on = P2.date(2026, 8, 1))),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.createBudget(
                        id = "b-cloth",
                        name = "服装预算",
                        cents = 30_000L,
                        start = P2.date(2026, 8, 1),
                        end = P2.date(2026, 8, 31),
                        on = P2.date(2026, 8, 1),
                    ),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.expense(
                        id = "e-aug",
                        cents = 30_000L,
                        on = P2.date(2026, 8, 20),
                        budgetIds = listOf("b-cloth"),
                        category = CategorySnapshot("cat-cloth", "服装"),
                    ),
                ),
            )
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.refund(
                        id = "r-sep",
                        cents = 10_000L,
                        on = P2.date(2026, 9, 10),
                        originalExpenseId = "e-aug",
                        category = CategorySnapshot("cat-other", "忽略分类"),
                    ),
                ),
            )

            assertEquals(
                Money(10_000L),
                harness.coordinator.budgetBalances().first { it.budgetId == "b-cloth" }.remaining,
            )

            val august = harness.coordinator.statistics(P2.range(P2.date(2026, 8, 1), P2.date(2026, 8, 31)))
            assertEquals(Money(30_000L), august.grossExpense)
            assertEquals(Money(20_000L), august.expense)

            val september = harness.coordinator.statistics(P2.range(P2.date(2026, 9, 1), P2.date(2026, 9, 30)))
            assertEquals(Money.ZERO, september.expense)
            assertEquals(Money.ZERO, september.income)
            assertEquals(Money(10_000L), september.refundReceived)

            // Refund inherits original expense category snapshot, ignoring caller's category.
            val refundTx = harness.coordinator.transactions().first { it.id == "r-sep" }
            assertEquals(CategorySnapshot("cat-cloth", "服装"), refundTx.category)

            // Excessive second refund is rejected with REFUND_EXCEEDS_EXPENSE and zero writes.
            val countsBefore = harness.store.businessTableCounts()
            val revisionBefore = harness.coordinator.currentRevision()
            try {
                harness.coordinator.prepare(
                    P2.refund(id = "r-too-much", cents = 25_000L, on = P2.date(2026, 9, 11), originalExpenseId = "e-aug"),
                )
                fail("Expected RefundExceedsOriginal")
            } catch (expected: LedgerInvariantViolation.RefundExceedsOriginal) {
                assertEquals(Money(35_000L), expected.refunded)
                assertEquals(Money(30_000L), expected.original)
                assertEquals(LedgerErrorCode.REFUND_EXCEEDS_EXPENSE, expected.errorCode)
            }
            assertEquals(countsBefore, harness.store.businessTableCounts())
            assertEquals(revisionBefore, harness.coordinator.currentRevision())
        }
    }

    @Test
    fun categoryManagementPreservesFrozenSnapshotsAndRejectsUnknownOrDeleted() {
        P2Harness.withHarness("category-snapshots") { harness ->
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.createCategory("cat-food", "餐饮", icon = "fork.knife", on = P2.date(2026, 9, 1)),
                ),
            )
            // Caller stale name is overridden by committed definition name ("餐饮").
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.expense(
                        id = "e-old",
                        cents = 3_800L,
                        on = P2.date(2026, 9, 2),
                        category = CategorySnapshot("cat-food", "过时名"),
                    ),
                ),
            )
            assertEquals("餐饮", harness.coordinator.transactions().first { it.id == "e-old" }.category.name)

            harness.coordinator.commit(
                harness.coordinator.prepare(P2.renameCategory("ren-1", "cat-food", "美食", P2.date(2026, 9, 3))),
            )
            assertEquals("美食", harness.coordinator.categories().first { it.id == "cat-food" }.name)

            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.expense(
                        id = "e-new",
                        cents = 1_000L,
                        on = P2.date(2026, 9, 4),
                        category = CategorySnapshot("cat-food", "餐饮"),
                    ),
                ),
            )
            val txs = harness.coordinator.transactions()
            assertEquals("餐饮", txs.first { it.id == "e-old" }.category.name)
            assertEquals("美食", txs.first { it.id == "e-new" }.category.name)

            val countsBeforeUnknown = harness.store.businessTableCounts()
            val unknownErr = runCatching {
                harness.coordinator.prepare(
                    P2.expense(
                        id = "e-unknown",
                        cents = 100L,
                        on = P2.date(2026, 9, 5),
                        category = CategorySnapshot("missing", "x"),
                    ),
                )
            }.exceptionOrNull()
            assertEquals(LedgerInputViolation.UnknownCategory("missing"), unknownErr)
            assertEquals(countsBeforeUnknown, harness.store.businessTableCounts())

            // Soft delete hides category from active list while preserving historical snapshot.
            harness.coordinator.commit(
                harness.coordinator.prepare(P2.deleteCategory("del-1", "cat-food", P2.date(2026, 9, 6))),
            )
            assertTrue(harness.coordinator.categories().isEmpty())
            assertTrue(harness.coordinator.categories(includeDeleted = true).first { it.id == "cat-food" }.isDeleted)
            assertEquals("餐饮", harness.coordinator.transactions().first { it.id == "e-old" }.category.name)

            val countsBeforeDeleted = harness.store.businessTableCounts()
            val deletedErr = runCatching {
                harness.coordinator.prepare(
                    P2.expense(
                        id = "e-deleted-cat",
                        cents = 100L,
                        on = P2.date(2026, 9, 7),
                        category = CategorySnapshot("cat-food", "美食"),
                    ),
                )
            }.exceptionOrNull()
            assertEquals(LedgerInputViolation.DeletedCategory("cat-food"), deletedErr)
            assertEquals(countsBeforeDeleted, harness.store.businessTableCounts())
        }
    }

    @Test
    fun budgetCreateAdjustShrinkConflictAndNegativeOverdraftConfirmation() {
        P2Harness.withHarness("budget-lifecycle") { harness ->
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.createBudget(
                        id = "b1",
                        name = "预算",
                        cents = 10_000L,
                        start = P2.date(2026, 9, 1),
                        end = P2.date(2026, 9, 30),
                        on = P2.date(2026, 9, 1),
                    ),
                ),
            )
            assertEquals(Money(10_000L), harness.coordinator.budgetBalances().single().remaining)

            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.adjustBudget("a1", "b1", P2.date(2026, 9, 2), amountDelta = 5_000L),
                ),
            )
            assertEquals(Money(15_000L), harness.coordinator.budgetBalances().single().remaining)

            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.adjustBudget("a2", "b1", P2.date(2026, 9, 3), amountDelta = -2_000L),
                ),
            )
            assertEquals(Money(13_000L), harness.coordinator.budgetBalances().single().remaining)

            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.adjustBudget(
                        id = "a3",
                        budgetId = "b1",
                        on = P2.date(2026, 9, 4),
                        newName = "新预算名",
                        newEndDate = P2.date(2026, 10, 31),
                    ),
                ),
            )
            val updated = harness.coordinator.budgets().first { it.id == "b1" }
            assertEquals("新预算名", updated.name)
            assertEquals(P2.date(2026, 10, 31), updated.endDate)

            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.expense("e1", 1_000L, P2.date(2026, 9, 20), budgetIds = listOf("b1")),
                ),
            )
            assertEquals(Money(12_000L), harness.coordinator.budgetBalances().single().remaining)
            assertEquals(4, harness.store.businessTableCounts()["budget_changes"])

            // Shrinking past e1 (Sep 20) fails with BUDGET_SHORTENING_UNRESOLVED and leaves links intact.
            val countsBeforeShrink = harness.store.businessTableCounts()
            val revBeforeShrink = harness.coordinator.currentRevision()
            try {
                harness.coordinator.prepare(
                    P2.adjustBudget("a-shrink-bad", "b1", P2.date(2026, 9, 21), newEndDate = P2.date(2026, 9, 10)),
                )
                fail("Expected BudgetShorteningConflictsWithLinkedExpenses")
            } catch (expected: LedgerInvariantViolation.BudgetShorteningConflictsWithLinkedExpenses) {
                assertEquals(LedgerErrorCode.BUDGET_SHORTENING_UNRESOLVED, expected.errorCode)
                assertEquals(listOf("e1"), expected.linkedExpenseIds)
            }
            assertEquals(countsBeforeShrink, harness.store.businessTableCounts())
            assertEquals(revBeforeShrink, harness.coordinator.currentRevision())
            assertEquals(1, harness.scalarInt("SELECT COUNT(*) FROM expense_budget_links WHERE budget_id = 'b1'"))

            // Shrinking to Sep 25 keeps e1 inside range and succeeds.
            harness.coordinator.commit(
                harness.coordinator.prepare(
                    P2.adjustBudget("a-shrink-ok", "b1", P2.date(2026, 9, 21), newEndDate = P2.date(2026, 9, 25)),
                ),
            )
            assertEquals(P2.date(2026, 9, 25), harness.coordinator.budgets().first { it.id == "b1" }.endDate)

            // Large negative adjustment requires overdraft confirmation, then saves negative balance.
            val negPlan = harness.coordinator.prepare(
                P2.adjustBudget("a-neg", "b1", P2.date(2026, 9, 22), amountDelta = -30_000L),
            )
            assertTrue(negPlan.plan.requiresUserConfirmation)
            val countsBeforeNeg = harness.store.businessTableCounts()
            assertTrue(
                runCatching {
                    harness.coordinator.commit(negPlan, UserConfirmation.NOT_CONFIRMED)
                }.exceptionOrNull() != null,
            )
            assertEquals(countsBeforeNeg, harness.store.businessTableCounts())

            harness.coordinator.commit(negPlan, UserConfirmation.CONFIRMED)
            assertEquals(Money(-18_000L), harness.coordinator.budgetBalances().single().remaining)
        }
    }
}
