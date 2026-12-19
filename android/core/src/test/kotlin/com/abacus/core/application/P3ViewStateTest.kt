package com.abacus.core.application

import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerError
import com.abacus.core.domain.LedgerInputViolation
import com.abacus.core.domain.LedgerInvariantViolation
import com.abacus.core.domain.LedgerRevision
import com.abacus.core.domain.LocalDateException
import com.abacus.core.domain.Money
import com.abacus.core.domain.MoneyException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class P3ViewStateTest {
    @Test
    fun viewStateBranchesExposeExpectedHelpers() {
        val locked: ViewState<String> = ViewState.Locked
        val loading: ViewState<String> = ViewState.Loading
        val empty: ViewState<String> = ViewState.Empty
        val content: ViewState<String> = ViewState.Content("ok")
        val error: ViewState<String> = ViewState.Error(LedgerUserError(LedgerErrorCode.DATABASE_LOCKED, "locked"))

        assertTrue(locked.isLocked)
        assertFalse(locked.isLoading)
        assertNull(locked.contentOrNull)

        assertTrue(loading.isLoading)
        assertFalse(loading.isEmpty)
        assertNull(loading.errorOrNull)

        assertTrue(empty.isEmpty)
        assertNull(empty.contentOrNull)

        assertEquals("ok", content.contentOrNull)
        assertFalse(content.isLocked)

        assertEquals(LedgerErrorCode.DATABASE_LOCKED, error.errorOrNull?.code)
        assertEquals("locked", error.errorOrNull?.message)
    }

    @Test
    fun errorMappingCoversCoordinatorDomainInputMoneyAndUnknownWithoutLeakingSensitiveData() {
        val locked = LedgerUserError.from(LedgerCoordinatorError.DatabaseLocked)
        assertEquals(LedgerErrorCode.DATABASE_LOCKED, locked.code)
        assertEquals("账本已锁定，请先解锁", locked.message)

        val stale = LedgerUserError.from(
            LedgerCoordinatorError.StalePlan(expected = LedgerRevision(1), actual = LedgerRevision(2)),
        )
        assertEquals(LedgerErrorCode.STALE_PLAN, stale.code)
        assertEquals("账本已在别处更新，请重新预览后再保存", stale.message)

        val refundExceeds = LedgerUserError.from(
            LedgerError.Invariant(
                LedgerInvariantViolation.RefundExceedsOriginal(
                    refunded = Money(5000),
                    original = Money(3000),
                ),
            ),
        )
        assertEquals(LedgerErrorCode.REFUND_EXCEEDS_EXPENSE, refundExceeds.code)
        assertEquals("累计退款不能超过原支出金额", refundExceeds.message)

        val outsideBudget = LedgerUserError.from(
            LedgerInvariantViolation.ExpenseOutsideBudgetRange(
                expenseId = "exp-secret",
                budgetId = "bud-1",
                date = LedgerDate(2026, 10, 1),
                start = LedgerDate(2026, 9, 1),
                end = LedgerDate(2026, 9, 30),
            ),
        )
        assertEquals("支出日期不在所选预算的周期内", outsideBudget.message)

        val allocationMismatch = LedgerUserError.from(
            LedgerInvariantViolation.AllocationTotalMismatch(
                income = Money(10000),
                allocated = Money(9000),
            ),
        )
        assertEquals("收入各分配金额之和必须等于收入总额", allocationMismatch.message)

        val deletedCat = LedgerUserError.from(LedgerInputViolation.DeletedCategory("cat-secret"))
        assertEquals("所选分类已删除", deletedCat.message)
        assertFalse(deletedCat.message.contains("cat-secret"))

        val invalidMoney = LedgerUserError.from(MoneyException.InvalidAmountText("12.345"))
        assertEquals("金额格式不正确，最多两位小数", invalidMoney.message)

        val badDate = LedgerUserError.from(LocalDateException.OutOfSupportedRange(0, 1, 1))
        assertEquals("日期超出支持范围", badDate.message)

        val draftError = LedgerUserError.from(DraftValidationError.MissingOriginalExpense)
        assertEquals("退款必须选择一笔原支出", draftError.message)

        val unknown = LedgerUserError.from(IllegalStateException("secret note 999.00"))
        assertNull(unknown.code)
        assertEquals("操作未完成，请重试", unknown.message)
        assertFalse(unknown.message.contains("secret"))
        assertFalse(unknown.message.contains("999.00"))
    }
}
