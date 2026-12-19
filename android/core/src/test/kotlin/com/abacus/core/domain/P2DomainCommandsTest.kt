package com.abacus.core.domain

import com.abacus.core.application.LedgerErrorCode
import com.abacus.core.application.errorCode
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P2DomainCommandsTest {
    private val sep1 = P1.date(2026, 9, 1)
    private val sep10 = P1.date(2026, 9, 10)
    private val sep15 = P1.date(2026, 9, 15)
    private val sep20 = P1.date(2026, 9, 20)
    private val sep25 = P1.date(2026, 9, 25)
    private val sep30 = P1.date(2026, 9, 30)
    private val oct31 = P1.date(2026, 10, 31)

    @Test
    fun createBudgetResolvesStatusAndEmitsPoolAndPosting() {
        val emptySnapshot = LedgerSnapshot(
            revision = LedgerRevision.INITIAL,
            pools = listOf(P1.savingsPool(), P1.unallocatedPool()),
        )

        val activePlan = ImpactPlanner.prepare(
            LedgerCommand.CreateBudget(
                CreateBudgetCommand(
                    id = "b-sep",
                    name = "九月预算",
                    amount = Money(100_000L),
                    startDate = sep1,
                    endDate = sep30,
                    occurredAt = P1.instant(sep15),
                    recordedAt = P1.instant(sep15),
                ),
            ),
            emptySnapshot,
        )
        assertEquals(1, activePlan.budgetCreations.size)
        val creation = activePlan.budgetCreations.single()
        assertEquals(BudgetStatus.ACTIVE, creation.budget.status)
        assertEquals("pool-budget-b-sep", creation.pool.id)
        assertEquals(PoolKind.BUDGET, creation.pool.kind)
        assertEquals("b-sep", creation.pool.budgetId)
        assertEquals(Money(100_000L), creation.initialAmount)
        assertEquals(sep1, creation.effectiveDate)
        assertEquals(
            listOf(PlannedPosting(poolId = "pool-budget-b-sep", delta = Money(100_000L), effectiveDate = sep1)),
            activePlan.postings,
        )
        assertTrue(activePlan.transactions.isEmpty())
        assertEquals(listOf("b-sep"), activePlan.affectedBudgetIds)

        val futurePlan = ImpactPlanner.prepare(
            LedgerCommand.CreateBudget(
                CreateBudgetCommand(
                    id = "b-oct",
                    name = "十月预算",
                    amount = Money(50_000L),
                    startDate = P1.date(2026, 10, 1),
                    endDate = oct31,
                    occurredAt = P1.instant(sep15),
                    recordedAt = P1.instant(sep15),
                ),
            ),
            emptySnapshot,
        )
        assertEquals(BudgetStatus.FUTURE, futurePlan.budgetCreations.single().budget.status)
    }

    @Test
    fun createBudgetValidatesInputsAndDuplicates() {
        val existingBudget = P1.budget("b1", "现有预算", "pool-budget-b1", sep1, sep30)
        val snapshot = LedgerSnapshot(
            revision = LedgerRevision(1L),
            pools = listOf(P1.budgetPool("pool-budget-b1", "b1"), P1.savingsPool(), P1.unallocatedPool()),
            budgets = listOf(existingBudget),
        )

        assertThrows(LedgerInputViolation.EmptyIdentifier::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.CreateBudget(
                    CreateBudgetCommand("", "名称", Money(100L), sep1, sep30, P1.instant(sep1), P1.instant(sep1)),
                ),
                snapshot,
            )
        }
        assertThrows(LedgerInputViolation.EmptyName::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.CreateBudget(
                    CreateBudgetCommand("b2", "  ", Money(100L), sep1, sep30, P1.instant(sep1), P1.instant(sep1)),
                ),
                snapshot,
            )
        }
        assertThrows(LedgerInvariantViolation.BudgetIssuanceNotPositive::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.CreateBudget(
                    CreateBudgetCommand("b2", "名称", Money.ZERO, sep1, sep30, P1.instant(sep1), P1.instant(sep1)),
                ),
                snapshot,
            )
        }
        assertThrows(LedgerInputViolation.DuplicateBudget::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.CreateBudget(
                    CreateBudgetCommand("b1", "重复", Money(100L), sep1, sep30, P1.instant(sep1), P1.instant(sep1)),
                ),
                snapshot,
            )
        }
        assertThrows(LedgerError.Invariant::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.CreateBudget(
                    CreateBudgetCommand("b2", "倒置", Money(100L), sep30, sep1, P1.instant(sep1), P1.instant(sep1)),
                ),
                snapshot,
            )
        }
    }

    @Test
    fun adjustBudgetHandlesDeltaOverdraftAndShrinkConflicts() {
        val activeBudget = P1.budget("b1", "餐饮", "pool-budget-b1", sep1, sep30, status = BudgetStatus.ACTIVE)
        val archivedBudget = P1.budget("b-arch", "旧预算", "pool-budget-b-arch", P1.date(2026, 8, 1), P1.date(2026, 8, 31), status = BudgetStatus.ARCHIVED)
        val deletedBudget = P1.budget("b-del", "已删", "pool-budget-b-del", sep1, sep30, status = BudgetStatus.DELETED)
        val liveExpense = P1.expense("e-live", Money(2_000L), sep20)
        val deletedExpense = P1.expense("e-deleted", Money(1_000L), sep25, deletedAt = P1.instant(sep25))
        val snapshot = P1.provenanced(
            LedgerSnapshot(
                revision = LedgerRevision(2L),
                pools = listOf(
                    P1.budgetPool("pool-budget-b1", "b1"),
                    P1.budgetPool("pool-budget-b-arch", "b-arch"),
                    P1.budgetPool("pool-budget-b-del", "b-del"),
                    P1.savingsPool(),
                    P1.unallocatedPool(),
                ),
                budgets = listOf(activeBudget, archivedBudget, deletedBudget),
                transactions = listOf(liveExpense, deletedExpense),
                expenseBudgetLinks = listOf(
                    ExpenseBudgetLink("e-live", "b1", Money(2_000L)),
                    ExpenseBudgetLink("e-deleted", "b1", Money(1_000L)),
                ),
                postings = listOf(
                    P1.posting("p1", "pool-budget-b1", Money(10_000L), sep1),
                    P1.posting("p2", "pool-budget-b1", Money(-2_000L), sep20),
                ),
            ),
        )

        // Overdraft on negative delta exceeding balance (80.00 remaining - 150.00 = -70.00).
        val overdraftPlan = ImpactPlanner.prepare(
            LedgerCommand.AdjustBudget(
                AdjustBudgetCommand(
                    id = "adj-over",
                    budgetId = "b1",
                    amountDelta = Money(-15_000L),
                    occurredAt = P1.instant(sep20),
                    recordedAt = P1.instant(sep20),
                    note = "缩减预算",
                ),
            ),
            snapshot,
        )
        assertTrue(overdraftPlan.requiresUserConfirmation)
        assertEquals(1, overdraftPlan.overdraftWarnings.size)
        assertEquals(Money(7_000L), overdraftPlan.overdraftWarnings.single().overdraft)
        assertEquals(Money(-7_000L), overdraftPlan.overdraftWarnings.single().remainingAfter)

        // Shrink endDate past live expense e-live (sep20) -> rejected with BUDGET_SHORTENING_UNRESOLVED.
        val conflict = assertThrows(LedgerInvariantViolation.BudgetShorteningConflictsWithLinkedExpenses::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.AdjustBudget(
                    AdjustBudgetCommand(
                        id = "adj-shrink-bad",
                        budgetId = "b1",
                        newEndDate = sep10,
                        occurredAt = P1.instant(sep20),
                        recordedAt = P1.instant(sep20),
                    ),
                ),
                snapshot,
            )
        }
        assertEquals(LedgerErrorCode.BUDGET_SHORTENING_UNRESOLVED, conflict.errorCode)
        assertEquals(listOf("e-live"), conflict.linkedExpenseIds)

        // Shrink to sep20 keeps e-live inside range and ignores deleted expense e-deleted on sep25.
        val shrinkOk = ImpactPlanner.prepare(
            LedgerCommand.AdjustBudget(
                AdjustBudgetCommand(
                    id = "adj-shrink-ok",
                    budgetId = "b1",
                    newName = "餐饮九月",
                    newEndDate = sep20,
                    occurredAt = P1.instant(sep20),
                    recordedAt = P1.instant(sep20),
                ),
            ),
            snapshot,
        )
        assertFalse(shrinkOk.requiresUserConfirmation)
        assertTrue(shrinkOk.postings.isEmpty())
        assertEquals("餐饮九月", shrinkOk.budgetAdjustments.single().newName)
        assertEquals(sep20, shrinkOk.budgetAdjustments.single().newEndDate)

        // Archived budget rejects endDate change without extension flow.
        assertThrows(LedgerInputViolation.ArchivedBudgetRequiresExtension::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.AdjustBudget(
                    AdjustBudgetCommand(
                        id = "adj-arch",
                        budgetId = "b-arch",
                        newEndDate = sep30,
                        occurredAt = P1.instant(sep20),
                        recordedAt = P1.instant(sep20),
                    ),
                ),
                snapshot,
            )
        }

        // Deleted budget rejected.
        assertThrows(LedgerInputViolation.DeletedBudget::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.AdjustBudget(
                    AdjustBudgetCommand(
                        id = "adj-del",
                        budgetId = "b-del",
                        newName = "复活",
                        occurredAt = P1.instant(sep20),
                        recordedAt = P1.instant(sep20),
                    ),
                ),
                snapshot,
            )
        }
    }

    @Test
    fun categoryCommandsProduceCreationsUpdatesAndRejectInvalidStates() {
        val active = CategoryDefinition(id = "cat-1", name = "餐饮", icon = "fork.knife")
        val deleted = CategoryDefinition(id = "cat-del", name = "旧分类", deletedAt = P1.instant(sep1))
        val snapshot = LedgerSnapshot(
            revision = LedgerRevision(1L),
            categories = listOf(active, deleted),
        )

        val createPlan = ImpactPlanner.prepare(
            LedgerCommand.CreateCategory(
                CreateCategoryCommand("cat-2", "交通", "tram.fill", P1.instant(sep10), P1.instant(sep10)),
            ),
            snapshot,
        )
        assertEquals(listOf(CategoryDefinition("cat-2", "交通", "tram.fill")), createPlan.categoryCreations)

        val renamePlan = ImpactPlanner.prepare(
            LedgerCommand.RenameCategory(
                RenameCategoryCommand("ren-1", "cat-1", "美食", P1.instant(sep10), P1.instant(sep10)),
            ),
            snapshot,
        )
        assertEquals(listOf(CategoryDefinition("cat-1", "美食", "fork.knife")), renamePlan.categoryUpdates)

        val deletePlan = ImpactPlanner.prepare(
            LedgerCommand.DeleteCategory(
                DeleteCategoryCommand("del-1", "cat-1", P1.instant(sep15), P1.instant(sep20)),
            ),
            snapshot,
        )
        assertEquals(P1.instant(sep20), deletePlan.categoryUpdates.single().deletedAt)

        assertThrows(LedgerInputViolation.DuplicateCategory::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.CreateCategory(
                    CreateCategoryCommand("cat-1", "重复", null, P1.instant(sep10), P1.instant(sep10)),
                ),
                snapshot,
            )
        }
        assertThrows(LedgerInputViolation.DeletedCategory::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.RenameCategory(
                    RenameCategoryCommand("ren-2", "cat-del", "新名", P1.instant(sep10), P1.instant(sep10)),
                ),
                snapshot,
            )
        }
        assertThrows(LedgerInputViolation.UnknownCategory::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.DeleteCategory(
                    DeleteCategoryCommand("del-2", "missing", P1.instant(sep10), P1.instant(sep10)),
                ),
                snapshot,
            )
        }
    }

    @Test
    fun commandFingerprintsDistinguishNewP2Commands() {
        val now = P1.instant(sep15)
        val fp1 = ImpactPlanner.commandFingerprint(
            LedgerCommand.CreateBudget(CreateBudgetCommand("b1", "餐饮", Money(1_000L), sep1, sep30, now, now)),
        )
        val fp2 = ImpactPlanner.commandFingerprint(
            LedgerCommand.CreateBudget(CreateBudgetCommand("b1", "餐饮", Money(1_001L), sep1, sep30, now, now)),
        )
        val fp3 = ImpactPlanner.commandFingerprint(
            LedgerCommand.AdjustBudget(AdjustBudgetCommand("a1", "b1", newName = "改名", occurredAt = now, recordedAt = now)),
        )
        val fp4 = ImpactPlanner.commandFingerprint(
            LedgerCommand.CreateCategory(CreateCategoryCommand("c1", "餐饮", null, now, now)),
        )
        val fp5 = ImpactPlanner.commandFingerprint(
            LedgerCommand.RenameCategory(RenameCategoryCommand("r1", "c1", "美食", now, now)),
        )
        val fp6 = ImpactPlanner.commandFingerprint(
            LedgerCommand.DeleteCategory(DeleteCategoryCommand("d1", "c1", now, now)),
        )
        val all = listOf(fp1, fp2, fp3, fp4, fp5, fp6)
        assertEquals(all.size, all.distinct().size)
        assertNotEquals(fp1, fp2)
    }
}
