package com.abacus.core.domain

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P1BudgetTest {
    @Test
    fun overlappingBudgetsStayIndependent() {
        val long = P1.budget(
            id = "b-long",
            name = "长期日常预算",
            poolId = "pool-long",
            start = P1.date(2026, 8, 27),
            end = P1.date(2027, 1, 8),
        )
        val food = P1.budget(
            id = "b-food",
            name = "餐饮预算",
            poolId = "pool-food",
            start = P1.date(2026, 9, 1),
            end = P1.date(2026, 9, 30),
        )
        assertTrue(long.overlaps(food))
        assertTrue(food.overlaps(long))
        assertTrue(long.contains(P1.date(2026, 8, 27)))
        assertTrue(long.contains(P1.date(2027, 1, 8)))
        assertFalse(long.contains(P1.date(2027, 1, 9)))
        assertFalse(long.contains(P1.date(2026, 8, 26)))
    }

    @Test
    fun budgetStatusResolution() {
        val start = P1.date(2026, 9, 1)
        val end = P1.date(2026, 9, 30)
        assertEquals(BudgetStatus.FUTURE, BudgetStatus.resolve(P1.date(2026, 8, 31), start, end))
        assertEquals(BudgetStatus.ACTIVE, BudgetStatus.resolve(start, start, end))
        assertEquals(BudgetStatus.ACTIVE, BudgetStatus.resolve(end, start, end))
        assertEquals(BudgetStatus.ARCHIVED, BudgetStatus.resolve(P1.date(2026, 10, 1), start, end))
    }

    @Test
    fun budgetRejectsInvalidRange() {
        val ex = assertThrows(LedgerError.Invariant::class.java) {
            P1.budget(
                id = "b1",
                name = "预算",
                poolId = "pool-1",
                start = P1.date(2026, 9, 2),
                end = P1.date(2026, 9, 1),
            )
        }
        assertEquals(
            LedgerInvariantViolation.InvalidDateRange(P1.date(2026, 9, 2), P1.date(2026, 9, 1)),
            ex.violation,
        )
    }

    @Test
    fun fullDeductionPerBudget() {
        val expense = P1.expense(id = "e1", amount = Money(3_800L), on = P1.date(2026, 9, 22))
        val linkA = ExpenseBudgetLink(expenseId = "e1", budgetId = "b-a", deductedAmount = Money(3_800L))
        val linkB = ExpenseBudgetLink(expenseId = "e1", budgetId = "b-b", deductedAmount = Money(3_800L))
        LedgerInvariants.validateBudgetLinks(expense = expense, links = listOf(linkA, linkB))
        assertEquals(Money(7_600L), Money.sum(listOf(linkA.deductedAmount, linkB.deductedAmount)))
    }

    @Test
    fun linkValidationRejectsDuplicatesPartialAndNonPositiveAmounts() {
        val expense = P1.expense(id = "e1", amount = Money(3_800L), on = P1.date(2026, 9, 22))
        val linkA = ExpenseBudgetLink(expenseId = "e1", budgetId = "b-a", deductedAmount = Money(3_800L))
        val dupEx = assertThrows(LedgerInvariantViolation.DuplicateBudgetLink::class.java) {
            LedgerInvariants.validateBudgetLinks(expense = expense, links = listOf(linkA, linkA))
        }
        assertEquals(LedgerInvariantViolation.DuplicateBudgetLink("e1", "b-a"), dupEx)

        val partial = ExpenseBudgetLink(expenseId = "e1", budgetId = "b-a", deductedAmount = Money(1_900L))
        val mismatchEx = assertThrows(LedgerInvariantViolation.BudgetLinkAmountMismatch::class.java) {
            LedgerInvariants.validateBudgetLinks(expense = expense, links = listOf(partial))
        }
        assertEquals(
            LedgerInvariantViolation.BudgetLinkAmountMismatch("e1", "b-a", Money(3_800L), Money(1_900L)),
            mismatchEx,
        )

        val nonPosEx = assertThrows(LedgerError.Invariant::class.java) {
            ExpenseBudgetLink(expenseId = "e1", budgetId = "b-a", deductedAmount = Money.ZERO)
        }
        assertEquals(
            LedgerInvariantViolation.LinkAmountNotPositive("e1", "b-a", Money.ZERO),
            nonPosEx.violation,
        )
    }

    @Test
    fun expenseMustFallInsideBudgetRange() {
        val budget = P1.budget(
            id = "b-food",
            name = "餐饮预算",
            poolId = "pool-food",
            start = P1.date(2026, 9, 1),
            end = P1.date(2026, 9, 30),
        )
        LedgerInvariants.validateBudgetContains(budget, date = P1.date(2026, 9, 30), expenseId = "e1")

        val ex = assertThrows(LedgerInvariantViolation.ExpenseOutsideBudgetRange::class.java) {
            LedgerInvariants.validateBudgetContains(budget, date = P1.date(2026, 10, 1), expenseId = "e1")
        }
        assertEquals(
            LedgerInvariantViolation.ExpenseOutsideBudgetRange(
                expenseId = "e1",
                budgetId = "b-food",
                date = P1.date(2026, 10, 1),
                start = P1.date(2026, 9, 1),
                end = P1.date(2026, 9, 30),
            ),
            ex,
        )
    }

    @Test
    fun overdraftDetectionAndMinBoundaryOverflow() {
        assertFalse(LedgerCalculator.isOverBudget(Money(2_000L)))
        assertFalse(LedgerCalculator.isOverBudget(Money.ZERO))
        assertTrue(LedgerCalculator.isOverBudget(Money(-3_000L)))
        assertEquals(Money(3_000L), LedgerCalculator.overdraftAmount(Money(-3_000L)))
        assertEquals(Money.ZERO, LedgerCalculator.overdraftAmount(Money(2_000L)))

        assertEquals(Money.MAX, LedgerCalculator.overdraftAmount(Money(Long.MIN_VALUE + 1L)))
        val ex = assertThrows(MoneyException.Overflow::class.java) {
            LedgerCalculator.overdraftAmount(Money.MIN)
        }
        assertEquals(MoneyOverflowOperation.NEGATION, ex.operation)
    }
}
