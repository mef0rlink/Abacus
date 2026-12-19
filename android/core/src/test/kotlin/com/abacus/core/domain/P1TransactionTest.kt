package com.abacus.core.domain

import java.time.LocalDate
import java.time.ZoneOffset
import java.util.TimeZone
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P1TransactionTest {
    @Test
    fun categorySnapshotFreezesNameAndExcludesIcon() {
        val definition = CategoryDefinition(id = "cat-food", name = "餐饮", icon = "fork_knife")
        val snapshot = definition.snapshot()
        assertEquals("cat-food", snapshot.categoryId)
        assertEquals("餐饮", snapshot.name)
        assertEquals("餐饮", snapshot.displayName)
        assertEquals("未分类", CategorySnapshot.UNCATEGORIZED.displayName)
        assertNull(CategorySnapshot.UNCATEGORIZED.categoryId)
    }

    @Test
    fun renamingCategoryDoesNotRewriteExistingSnapshot() {
        val definition = CategoryDefinition(id = "cat-food", name = "餐饮")
        val frozen = definition.snapshot()
        val renamed = definition.copy(name = "外出就餐")
        assertEquals("餐饮", frozen.name)
        assertEquals("外出就餐", renamed.snapshot().name)
    }

    @Test
    fun categoryDefinitionRejectsEmptyIdAndBlankName() {
        val idEx = assertThrows(LedgerInputViolation.EmptyIdentifier::class.java) {
            CategoryDefinition(id = "", name = "餐饮")
        }
        assertEquals("category.id", idEx.field)

        val nameEx = assertThrows(LedgerInputViolation.EmptyName::class.java) {
            CategoryDefinition(id = "cat-food", name = "   ")
        }
        assertEquals("category.name", nameEx.field)
    }

    @Test
    fun transactionRejectsNonPositiveAmountAndEmptyId() {
        val at = P1.instant(P1.date(2026, 9, 22))
        val amountEx = assertThrows(LedgerInputViolation.AmountNotPositive::class.java) {
            Transaction.create(
                id = "t1",
                type = TransactionType.EXPENSE,
                amount = Money.ZERO,
                occurredAt = at,
                recordedAt = at,
            )
        }
        assertEquals(LedgerInputViolation.AmountNotPositive("transaction.amount", Money.ZERO), amountEx)

        val idEx = assertThrows(LedgerInputViolation.EmptyIdentifier::class.java) {
            Transaction.create(
                id = "",
                type = TransactionType.EXPENSE,
                amount = Money(1L),
                occurredAt = at,
                recordedAt = at,
            )
        }
        assertEquals("transaction.id", idEx.field)
    }

    @Test
    fun refundAndNonRefundOriginalExpenseRules() {
        val at = P1.instant(P1.date(2026, 9, 22))
        assertThrows(LedgerInputViolation.RefundRequiresOriginalExpense::class.java) {
            Transaction.create(
                id = "r1",
                type = TransactionType.REFUND,
                amount = Money(100L),
                occurredAt = at,
                recordedAt = at,
            )
        }
        val nonRefundEx = assertThrows(LedgerInputViolation.NonRefundHasOriginalExpense::class.java) {
            Transaction.create(
                id = "e1",
                type = TransactionType.EXPENSE,
                amount = Money(100L),
                occurredAt = at,
                recordedAt = at,
                originalExpenseId = "e0",
            )
        }
        assertEquals(TransactionType.EXPENSE, nonRefundEx.type)

        val refund = Transaction.create(
            id = "r1",
            type = TransactionType.REFUND,
            amount = Money(100L),
            occurredAt = at,
            recordedAt = at,
            originalExpenseId = "e1",
        )
        assertEquals("e1", refund.originalExpenseId)
        assertTrue(refund.isLive)
    }

    @Test
    fun deletedTransactionIsNotLive() {
        val at = P1.instant(P1.date(2026, 9, 22))
        val deleted = Transaction.create(
            id = "e1",
            type = TransactionType.EXPENSE,
            amount = Money(100L),
            occurredAt = at,
            recordedAt = at,
            deletedAt = at,
        )
        assertFalse(deleted.isLive)
        assertEquals(
            listOf(TransactionType.EXPENSE, TransactionType.INCOME, TransactionType.REFUND),
            TransactionType.entries,
        )
    }

    @Test
    fun accountingDateFixedToAsiaShanghaiAndOutOfRangeThrows() {
        val original = TimeZone.getDefault()
        try {
            TimeZone.setDefault(TimeZone.getTimeZone("America/New_York"))
            // 2026-08-31 16:30 UTC is 2026-09-01 00:30 in Asia/Shanghai.
            val occurred = LocalDate.of(2026, 8, 31).atTime(16, 30).toInstant(ZoneOffset.UTC)
            val transaction = Transaction.create(
                id = "t1",
                type = TransactionType.EXPENSE,
                amount = Money(100L),
                occurredAt = occurred,
                recordedAt = occurred,
            )
            assertEquals(P1.date(2026, 9, 1), transaction.accountingDate)
        } finally {
            TimeZone.setDefault(original)
        }

        val beyond = LocalDate.of(10_000, 1, 1).atStartOfDay(ZoneOffset.UTC).toInstant()
        val ex = assertThrows(LocalDateException.OutOfSupportedRange::class.java) {
            Transaction.create(
                id = "t2",
                type = TransactionType.EXPENSE,
                amount = Money(100L),
                occurredAt = beyond,
                recordedAt = beyond,
            )
        }
        assertEquals(LocalDateException.OutOfSupportedRange(10_000, 1, 1), ex)
    }
}
