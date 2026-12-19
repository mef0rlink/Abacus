package com.abacus.core.domain

import com.abacus.core.application.LedgerErrorCode
import com.abacus.core.application.errorCode
import java.time.LocalDate
import java.time.ZoneOffset
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P1ImpactPlannerTest {
    private fun snapshot(revision: Long = 5L): LedgerSnapshot {
        val budget = P1.budget(
            id = "b1",
            name = "预算",
            poolId = "pool-b",
            start = P1.date(2026, 9, 1),
            end = P1.date(2026, 9, 30),
        )
        val deletedBudget = P1.budget(
            id = "b-del",
            name = "已删",
            poolId = "pool-del",
            start = P1.date(2026, 9, 1),
            end = P1.date(2026, 9, 30),
            status = BudgetStatus.DELETED,
        )
        val pools = listOf(
            P1.budgetPool(id = "pool-b", budgetId = "b1"),
            P1.budgetPool(id = "pool-del", budgetId = "b-del"),
            P1.savingsPool(),
            P1.unallocatedPool(),
        )
        val postings = listOf(
            P1.posting(id = "seed", poolId = "pool-b", delta = Money(50_000L), date = P1.date(2026, 9, 1)),
            P1.posting(id = "seed-s", poolId = "pool-savings", delta = Money(20_000L), date = P1.date(2026, 9, 1)),
        )
        return P1.provenanced(
            LedgerSnapshot(
                revision = LedgerRevision(revision),
                pools = pools,
                budgets = listOf(budget, deletedBudget),
                categories = listOf(
                    CategoryDefinition(id = "c", name = "x"),
                    CategoryDefinition(id = "c-del", name = "已删分类", deletedAt = P1.instant(P1.date(2026, 9, 1))),
                ),
                postings = postings,
            ),
        )
    }

    @Test
    fun fingerprintsAreStableAndSensitiveToChanges() {
        val day = P1.date(2026, 9, 22)
        val a = ExpenseCommand(id = "e1", amount = Money(3_800L), occurredAt = P1.instant(day), recordedAt = P1.instant(day))
        val b = ExpenseCommand(id = "e1", amount = Money(3_800L), occurredAt = P1.instant(day), recordedAt = P1.instant(day))
        val c = ExpenseCommand(id = "e1", amount = Money(3_801L), occurredAt = P1.instant(day), recordedAt = P1.instant(day))
        val d = ExpenseCommand(id = "e1", amount = Money(3_800L), occurredAt = P1.instant(P1.date(2026, 9, 23)), recordedAt = P1.instant(day))

        assertEquals(
            ImpactPlanner.commandFingerprint(LedgerCommand.RecordExpense(a)),
            ImpactPlanner.commandFingerprint(LedgerCommand.RecordExpense(b)),
        )
        assertNotEquals(
            ImpactPlanner.commandFingerprint(LedgerCommand.RecordExpense(a)),
            ImpactPlanner.commandFingerprint(LedgerCommand.RecordExpense(c)),
        )
        assertNotEquals(
            ImpactPlanner.commandFingerprint(LedgerCommand.RecordExpense(a)),
            ImpactPlanner.commandFingerprint(LedgerCommand.RecordExpense(d)),
        )
    }

    @Test
    fun fingerprintResistsSeparatorCollisions() {
        val day = P1.date(2026, 9, 22)
        val pipedName = ExpenseCommand(
            id = "e1",
            amount = Money(3_800L),
            occurredAt = P1.instant(day),
            recordedAt = P1.instant(day),
            category = CategorySnapshot(categoryId = "c", name = "x"),
            note = "y|z",
        )
        val pipedCategory = ExpenseCommand(
            id = "e1",
            amount = Money(3_800L),
            occurredAt = P1.instant(day),
            recordedAt = P1.instant(day),
            category = CategorySnapshot(categoryId = "c", name = "x|y"),
            note = "z",
        )
        assertNotEquals(
            ImpactPlanner.commandFingerprint(LedgerCommand.RecordExpense(pipedName)),
            ImpactPlanner.commandFingerprint(LedgerCommand.RecordExpense(pipedCategory)),
        )

        val oneBudget = ExpenseCommand(
            id = "e1",
            amount = Money(3_800L),
            occurredAt = P1.instant(day),
            recordedAt = P1.instant(day),
            budgetIds = listOf("a,b"),
        )
        val twoBudgets = ExpenseCommand(
            id = "e1",
            amount = Money(3_800L),
            occurredAt = P1.instant(day),
            recordedAt = P1.instant(day),
            budgetIds = listOf("a", "b"),
        )
        assertNotEquals(
            ImpactPlanner.commandFingerprint(LedgerCommand.RecordExpense(oneBudget)),
            ImpactPlanner.commandFingerprint(LedgerCommand.RecordExpense(twoBudgets)),
        )
    }

    @Test
    fun planIdKeepsFullFingerprintAndExpectedRevision() {
        val day = P1.date(2026, 9, 22)
        val a = ExpenseCommand(
            id = "e1",
            amount = Money(3_800L),
            occurredAt = P1.instant(day),
            recordedAt = P1.instant(day),
            category = CategorySnapshot(categoryId = "c", name = "x"),
            budgetIds = listOf("b1"),
            note = "y|z",
        )
        val b = ExpenseCommand(
            id = "e1",
            amount = Money(3_800L),
            occurredAt = P1.instant(day),
            recordedAt = P1.instant(day),
            category = CategorySnapshot(categoryId = "c", name = "x|y"),
            budgetIds = listOf("b1"),
            note = "z",
        )
        val planA = ImpactPlanner.prepare(LedgerCommand.RecordExpense(a), snapshot(revision = 9L))
        val planB = ImpactPlanner.prepare(LedgerCommand.RecordExpense(b), snapshot(revision = 9L))
        assertNotEquals(planA.planId, planB.planId)
        assertTrue(planA.planId.startsWith("plan-9-"))
        assertTrue(planA.planId.endsWith(planA.commandFingerprint))
        assertTrue(planB.planId.endsWith(planB.commandFingerprint))
        assertEquals(LedgerRevision(9L), planA.expectedRevision)
        // Category snapshot uses committed CategoryDefinition ("x"), not caller's "x|y".
        assertEquals("x", planB.transactions[0].category.name)
    }

    @Test
    fun refundAffectedRangeCoversBothDates() {
        val budget = P1.budget(
            id = "b1",
            name = "预算",
            poolId = "pool-b",
            start = P1.date(2026, 8, 1),
            end = P1.date(2026, 9, 30),
        )
        val pool = P1.budgetPool(id = "pool-b", budgetId = "b1")
        val original = P1.expense(id = "e-aug", amount = Money(30_000L), on = P1.date(2026, 8, 20))
        val link = ExpenseBudgetLink(expenseId = "e-aug", budgetId = "b1", deductedAmount = Money(30_000L))
        val provenance = P1.issuedAndConsumedProvenance(
            poolId = "pool-b",
            expenseId = "e-aug",
            amount = Money(30_000L),
            issuedOn = P1.date(2026, 8, 1),
            consumedOn = P1.date(2026, 8, 20),
        )
        val snapshot = LedgerSnapshot(
            revision = LedgerRevision(1L),
            pools = listOf(pool),
            budgets = listOf(budget),
            transactions = listOf(original),
            expenseBudgetLinks = listOf(link),
            postings = provenance.postings,
            lots = provenance.lots,
            movements = provenance.movements,
        )

        val crossMonth = RefundCommand(
            id = "r-sep",
            amount = Money(10_000L),
            occurredAt = P1.instant(P1.date(2026, 9, 10)),
            recordedAt = P1.instant(P1.date(2026, 9, 10)),
            originalExpenseId = "e-aug",
        )
        val crossPlan = ImpactPlanner.prepare(LedgerCommand.RecordRefund(crossMonth), snapshot)
        assertEquals(P1.range(P1.date(2026, 8, 20), P1.date(2026, 9, 10)), crossPlan.affectedStatisticsRange)
        assertTrue(P1.date(2026, 8, 20) in crossPlan.affectedStatisticsRange!!)
        assertTrue(P1.date(2026, 9, 10) in crossPlan.affectedStatisticsRange!!)

        val sameMonth = RefundCommand(
            id = "r-aug",
            amount = Money(5_000L),
            occurredAt = P1.instant(P1.date(2026, 8, 25)),
            recordedAt = P1.instant(P1.date(2026, 8, 25)),
            originalExpenseId = "e-aug",
        )
        val sameMonthPlan = ImpactPlanner.prepare(LedgerCommand.RecordRefund(sameMonth), snapshot)
        assertEquals(P1.range(P1.date(2026, 8, 20), P1.date(2026, 8, 25)), sameMonthPlan.affectedStatisticsRange)

        val sameDay = RefundCommand(
            id = "r-same",
            amount = Money(5_000L),
            occurredAt = P1.instant(P1.date(2026, 8, 20)),
            recordedAt = P1.instant(P1.date(2026, 8, 20)),
            originalExpenseId = "e-aug",
        )
        val sameDayPlan = ImpactPlanner.prepare(LedgerCommand.RecordRefund(sameDay), snapshot)
        assertEquals(P1.dayRange(P1.date(2026, 8, 20)), sameDayPlan.affectedStatisticsRange)
    }

    @Test
    fun plannerRejectsBadInputsAndLinks() {
        val day = P1.date(2026, 9, 22)
        val snap = snapshot()

        assertThrows(LedgerInvariantViolation.DuplicateBudgetLink::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.RecordExpense(
                    ExpenseCommand("e1", Money(3_800L), P1.instant(day), P1.instant(day), budgetIds = listOf("b1", "b1")),
                ),
                snap,
            )
        }
        assertThrows(LedgerInputViolation.UnknownBudget::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.RecordExpense(
                    ExpenseCommand("e1", Money(3_800L), P1.instant(day), P1.instant(day), budgetIds = listOf("nope")),
                ),
                snap,
            )
        }
        assertThrows(LedgerInputViolation.DeletedBudget::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.RecordExpense(
                    ExpenseCommand("e1", Money(3_800L), P1.instant(day), P1.instant(day), budgetIds = listOf("b-del")),
                ),
                snap,
            )
        }
        assertThrows(LedgerInvariantViolation.ExpenseOutsideBudgetRange::class.java) {
            val outDay = P1.date(2026, 10, 5)
            ImpactPlanner.prepare(
                LedgerCommand.RecordExpense(
                    ExpenseCommand("e1", Money(3_800L), P1.instant(outDay), P1.instant(outDay), budgetIds = listOf("b1")),
                ),
                snap,
            )
        }
        assertThrows(LedgerInputViolation.UnknownCategory::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.RecordExpense(
                    ExpenseCommand("e1", Money(3_800L), P1.instant(day), P1.instant(day), category = CategorySnapshot("c-missing", "X")),
                ),
                snap,
            )
        }
        assertThrows(LedgerInputViolation.DeletedCategory::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.RecordExpense(
                    ExpenseCommand("e1", Money(3_800L), P1.instant(day), P1.instant(day), category = CategorySnapshot("c-del", "已删分类")),
                ),
                snap,
            )
        }
        assertThrows(LedgerInputViolation.UnknownExpense::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.RecordRefund(
                    RefundCommand("r1", Money(100L), P1.instant(day), P1.instant(day), originalExpenseId = "missing"),
                ),
                snap,
            )
        }
        assertThrows(LedgerInvariantViolation.AllocationTotalMismatch::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.RecordIncome(
                    IncomeCommand(
                        "i1",
                        Money(10_000L),
                        P1.instant(day),
                        P1.instant(day),
                        allocations = listOf(IncomeAllocationTarget("pool-savings", Money(9_000L))),
                    ),
                ),
                snap,
            )
        }
        assertThrows(LedgerInputViolation.InsufficientPoolBalance::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.Transfer(
                    TransferCommand("t1", Money(999_999L), P1.instant(day), P1.instant(day), "pool-savings", "pool-b"),
                ),
                snap,
            )
        }
        assertThrows(LedgerInputViolation.InsufficientPoolBalance::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.Transfer(
                    TransferCommand("t2", Money(1_000L), P1.instant(day), P1.instant(day), "pool-savings", "pool-savings"),
                ),
                snap,
            )
        }
        assertThrows(LedgerInvariantViolation.IncomeWithoutAllocations::class.java) {
            ImpactPlanner.prepare(
                LedgerCommand.RecordIncome(
                    IncomeCommand("i-empty", Money(1_000L), P1.instant(day), P1.instant(day), allocations = emptyList()),
                ),
                snap,
            )
        }
    }

    @Test
    fun unlinkedExpenseProducesTransactionWithoutPostings() {
        val day = P1.date(2026, 9, 22)
        val plan = ImpactPlanner.prepare(
            LedgerCommand.RecordExpense(
                ExpenseCommand("e-unlinked", Money(2_500L), P1.instant(day), P1.instant(day), budgetIds = emptyList()),
            ),
            snapshot(),
        )
        assertEquals(1, plan.transactions.size)
        assertEquals(CategorySnapshot.UNCATEGORIZED, plan.transactions[0].category)
        assertTrue(plan.expenseBudgetLinks.isEmpty())
        assertTrue(plan.postings.isEmpty())
        assertTrue(plan.affectedBudgetIds.isEmpty())
        assertTrue(plan.overdraftWarnings.isEmpty())
        assertEquals(P1.dayRange(day), plan.affectedStatisticsRange)
    }

    @Test
    fun plannerRejectsOutOfRangeTransferDate() {
        val beyond = LocalDate.of(10_000, 1, 1).atStartOfDay(ZoneOffset.UTC).toInstant()
        val command = TransferCommand(
            id = "t1",
            amount = Money(1_000L),
            occurredAt = beyond,
            recordedAt = P1.instant(P1.date(2026, 9, 22)),
            sourcePoolId = "pool-savings",
            destinationPoolId = "pool-b",
        )
        val ex = assertThrows(LocalDateException.OutOfSupportedRange::class.java) {
            ImpactPlanner.prepare(LedgerCommand.Transfer(command), snapshot())
        }
        assertEquals(LocalDateException.OutOfSupportedRange(10_000, 1, 1), ex)
    }

    @Test
    fun plannerRejectsEmptyTransferId() {
        val day = P1.date(2026, 9, 22)
        val command = TransferCommand(
            id = "",
            amount = Money(1_000L),
            occurredAt = P1.instant(day),
            recordedAt = P1.instant(day),
            sourcePoolId = "pool-savings",
            destinationPoolId = "pool-b",
        )
        val ex = assertThrows(LedgerInputViolation.EmptyIdentifier::class.java) {
            ImpactPlanner.prepare(LedgerCommand.Transfer(command), snapshot())
        }
        assertEquals("transfer.id", ex.field)
    }

    @Test
    fun ledgerErrorMapsToStableErrorCode() {
        val violation = LedgerInvariantViolation.RefundExceedsOriginal(Money(101L), Money(100L))
        val error = LedgerError.Invariant(violation)
        assertEquals(LedgerErrorCode.REFUND_EXCEEDS_EXPENSE, violation.errorCode)
        assertEquals(LedgerErrorCode.REFUND_EXCEEDS_EXPENSE, error.errorCode)
        assertNull(LedgerError.Input(LedgerInputViolation.UnknownPool("x")).errorCode)
        assertTrue(error.message!!.isNotEmpty())
    }
}
