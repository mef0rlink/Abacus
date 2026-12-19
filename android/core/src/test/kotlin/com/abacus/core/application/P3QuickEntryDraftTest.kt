package com.abacus.core.application

import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.Money
import java.time.Instant
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class P3QuickEntryDraftTest {
    private val now = Instant.parse("2026-09-22T04:00:00Z")

    @Test
    fun expenseDraftCompilesToExpenseCommandAndClearsOnLock() {
        val draft = QuickEntryDraft(
            kind = QuickEntryKind.EXPENSE,
            amountText = "38.00",
            occurredAt = now,
            categoryId = "cat-preset-food",
            categoryName = "餐饮",
            budgetIds = listOf("budget-1", "budget-2"),
            note = "  工作日午餐 ",
        )
        assertTrue(draft.isSavable)
        val cmd = draft.buildCommand(id = "txn-1", recordedAt = now) as LedgerCommand.RecordExpense
        assertEquals(Money(3800), cmd.command.amount)
        assertEquals("cat-preset-food", cmd.command.category.categoryId)
        assertEquals("餐饮", cmd.command.category.name)
        assertEquals(listOf("budget-1", "budget-2"), cmd.command.budgetIds)
        assertEquals("工作日午餐", cmd.command.note)

        val cleared = draft.cleared(now)
        assertEquals("", cleared.amountText)
        assertTrue(cleared.budgetIds.isEmpty())
        assertNull(cleared.categoryId)
        assertEquals("", cleared.note)
    }

    @Test
    fun incomeDraftValidatesSplitsAndCompiles() {
        val mismatched = QuickEntryDraft(
            kind = QuickEntryKind.INCOME,
            amountText = "10000.00",
            occurredAt = now,
            incomeSplits = listOf(
                IncomeSplitDraft(kind = IncomeSplitKind.BUDGET, budgetId = "b1", amountText = "3000.00"),
                IncomeSplitDraft(kind = IncomeSplitKind.SAVINGS, amountText = "2000.00"),
            ),
        )
        assertFalse(mismatched.isSavable)
        assertEquals(Money(500000), mismatched.parsedSplitTotal)
        val mismatchError = runCatching { mismatched.buildCommand("inc-1", now) }.exceptionOrNull()
        assertTrue(mismatchError is DraftValidationError.IncomeSplitSumMismatch)

        val missingBudget = QuickEntryDraft(
            kind = QuickEntryKind.INCOME,
            amountText = "100.00",
            occurredAt = now,
            incomeSplits = listOf(IncomeSplitDraft(kind = IncomeSplitKind.BUDGET, budgetId = null, amountText = "100.00")),
        )
        assertFalse(missingBudget.isSavable)
        val missingBudgetErr = runCatching { missingBudget.buildCommand("inc-2", now) }.exceptionOrNull()
        assertEquals(DraftValidationError.IncomeSplitMissingBudget, missingBudgetErr)

        val valid = mismatched.copy(
            incomeSplits = mismatched.incomeSplits + IncomeSplitDraft(
                kind = IncomeSplitKind.UNALLOCATED,
                amountText = "5000.00",
            ),
        )
        assertTrue(valid.isSavable)
        val cmd = valid.buildCommand("inc-3", now) as LedgerCommand.RecordIncome
        assertEquals(3, cmd.command.allocations.size)
        assertEquals(LedgerPoolIds.budgetPool("b1"), cmd.command.allocations[0].poolId)
        assertEquals(LedgerPoolIds.SAVINGS, cmd.command.allocations[1].poolId)
        assertEquals(LedgerPoolIds.UNALLOCATED, cmd.command.allocations[2].poolId)
    }

    @Test
    fun refundDraftRequiresOriginalExpenseAndRejectsBadAmounts() {
        val noOriginal = QuickEntryDraft(
            kind = QuickEntryKind.REFUND,
            amountText = "10.00",
            occurredAt = now,
            originalExpenseId = "  ",
        )
        assertFalse(noOriginal.isSavable)
        assertEquals(
            DraftValidationError.MissingOriginalExpense,
            runCatching { noOriginal.buildCommand("ref-1", now) }.exceptionOrNull(),
        )

        val zeroAmount = noOriginal.copy(amountText = "0.00", originalExpenseId = "exp-1")
        assertFalse(zeroAmount.isSavable)
        assertEquals(
            DraftValidationError.AmountNotPositive,
            runCatching { zeroAmount.buildCommand("ref-2", now) }.exceptionOrNull(),
        )

        val badFraction = noOriginal.copy(amountText = "10.123", originalExpenseId = "exp-1")
        assertFalse(badFraction.isSavable)
        assertTrue(
            runCatching { badFraction.buildCommand("ref-3", now) }.exceptionOrNull() is DraftValidationError.InvalidAmount,
        )

        val valid = noOriginal.copy(originalExpenseId = "exp-1", note = "部分退货")
        assertTrue(valid.isSavable)
        val cmd = valid.buildCommand("ref-4", now) as LedgerCommand.RecordRefund
        assertEquals("exp-1", cmd.command.originalExpenseId)
        assertEquals(Money(1000), cmd.command.amount)
    }
}
