package com.abacus.core.domain

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class P1RefundTest {
    @Test
    fun cumulativeRefundCapEnforced() {
        val original = P1.expense(id = "e1", amount = Money(30_000L), on = P1.date(2026, 8, 20))
        val first = P1.refund(id = "r1", amount = Money(10_000L), on = P1.date(2026, 9, 10), original = original)

        val cumulative = LedgerInvariants.validateRefund(
            original = original,
            existingRefunds = listOf(original, first),
            refundAmount = Money(5_000L),
        )
        assertEquals(Money(15_000L), cumulative)

        val ex = assertThrows(LedgerInvariantViolation.RefundExceedsOriginal::class.java) {
            LedgerInvariants.validateRefund(
                original = original,
                existingRefunds = listOf(original, first),
                refundAmount = Money(25_000L),
            )
        }
        assertEquals(
            LedgerInvariantViolation.RefundExceedsOriginal(refunded = Money(35_000L), original = Money(30_000L)),
            ex,
        )
    }

    @Test
    fun refundOriginalMustBeLiveExpense() {
        val income = P1.income(id = "i1", amount = Money(30_000L), on = P1.date(2026, 8, 20))
        val typeEx = assertThrows(LedgerInputViolation.OriginalExpenseNotExpense::class.java) {
            LedgerInvariants.validateRefund(
                original = income,
                existingRefunds = emptyList(),
                refundAmount = Money(100L),
            )
        }
        assertEquals(TransactionType.INCOME, typeEx.found)

        val deleted = P1.expense(
            id = "e1",
            amount = Money(30_000L),
            on = P1.date(2026, 8, 20),
            deletedAt = P1.instant(P1.date(2026, 8, 20)),
        )
        val deletedEx = assertThrows(LedgerInputViolation.DeletedExpense::class.java) {
            LedgerInvariants.validateRefund(
                original = deleted,
                existingRefunds = emptyList(),
                refundAmount = Money(100L),
            )
        }
        assertEquals("e1", deletedEx.expenseId)
    }

    @Test
    fun restorationPerBudgetIsCapped() {
        val original = P1.expense(id = "e1", amount = Money(30_000L), on = P1.date(2026, 8, 20))
        val link = ExpenseBudgetLink(expenseId = "e1", budgetId = "b1", deductedAmount = Money(30_000L))
        LedgerInvariants.validateRefundRestorations(
            original = original,
            links = listOf(link),
            cumulativeRefund = Money(30_000L),
        )

        val ex = assertThrows(LedgerInvariantViolation.RefundRestorationExceedsDeduction::class.java) {
            LedgerInvariants.validateRefundRestorations(
                original = original,
                links = listOf(link),
                cumulativeRefund = Money(30_001L),
            )
        }
        assertEquals(
            LedgerInvariantViolation.RefundRestorationExceedsDeduction(
                budgetId = "b1",
                restored = Money(30_001L),
                deducted = Money(30_000L),
            ),
            ex,
        )
    }

    @Test
    fun restoredForBudgetUsesOriginalLink() {
        val original = P1.expense(id = "e1", amount = Money(30_000L), on = P1.date(2026, 8, 20))
        val refund = P1.refund(id = "r1", amount = Money(10_000L), on = P1.date(2026, 9, 10), original = original)
        val linked = ExpenseBudgetLink(expenseId = "e1", budgetId = "b1", deductedAmount = Money(30_000L))
        val facts = listOf(original, refund)

        assertEquals(
            Money(10_000L),
            LedgerCalculator.restoredForBudget(
                budgetId = "b1",
                expenseId = "e1",
                links = listOf(linked),
                transactions = facts,
            ),
        )
        assertEquals(
            Money.ZERO,
            LedgerCalculator.restoredForBudget(
                budgetId = "b-other",
                expenseId = "e1",
                links = listOf(linked),
                transactions = facts,
            ),
        )

        val dupEx = assertThrows(LedgerInvariantViolation.DuplicateBudgetLink::class.java) {
            LedgerCalculator.restoredForBudget(
                budgetId = "b1",
                expenseId = "e1",
                links = listOf(linked, linked),
                transactions = facts,
            )
        }
        assertEquals(LedgerInvariantViolation.DuplicateBudgetLink("e1", "b1"), dupEx)

        val smallLink = ExpenseBudgetLink(expenseId = "e1", budgetId = "b-small", deductedAmount = Money(5_000L))
        val capEx = assertThrows(LedgerInvariantViolation.RefundRestorationExceedsDeduction::class.java) {
            LedgerCalculator.restoredForBudget(
                budgetId = "b-small",
                expenseId = "e1",
                links = listOf(smallLink),
                transactions = facts,
            )
        }
        assertEquals(
            LedgerInvariantViolation.RefundRestorationExceedsDeduction(
                budgetId = "b-small",
                restored = Money(10_000L),
                deducted = Money(5_000L),
            ),
            capEx,
        )
    }
}
