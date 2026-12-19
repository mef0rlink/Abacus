package com.abacus.core.application

import com.abacus.core.domain.Budget
import com.abacus.core.domain.BudgetStatus
import com.abacus.core.domain.CategoryDefinition
import com.abacus.core.domain.CategorySnapshot
import com.abacus.core.domain.ExpenseBudgetLink
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerInvariantViolation
import com.abacus.core.domain.LedgerRevision
import com.abacus.core.domain.LedgerSnapshot
import com.abacus.core.domain.Money
import com.abacus.core.domain.Pool
import com.abacus.core.domain.PoolKind
import com.abacus.core.domain.Posting
import com.abacus.core.domain.Transaction
import com.abacus.core.domain.TransactionType
import java.time.Instant
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class P3QueryServiceTest {
    private val fixedClock = FixtureContract.fixedClock()

    private class FakeReader(
        private val gate: LedgerAccessGate,
        var snapshot: LedgerSnapshot,
    ) : LedgerReading {
        override suspend fun ledgerSnapshot(): LedgerSnapshot {
            gate.authorizeRead()
            return snapshot
        }
    }

    @Test
    fun emptyLedgerWithPresetsAndBudgetsStillReportsOverviewEmpty() = runBlocking {
        val gate = LedgerAccessGate(locked = false)
        val snapshot = LedgerSnapshot(
            revision = LedgerRevision(1),
            pools = listOf(
                Pool(id = LedgerPoolIds.SAVINGS, kind = PoolKind.SAVINGS),
                Pool(id = LedgerPoolIds.UNALLOCATED, kind = PoolKind.UNALLOCATED),
                Pool(id = LedgerPoolIds.budgetPool("b1"), kind = PoolKind.BUDGET, budgetId = "b1"),
            ),
            budgets = listOf(
                Budget(
                    id = "b1",
                    name = "餐饮预算",
                    poolId = LedgerPoolIds.budgetPool("b1"),
                    startDate = LedgerDate(2026, 9, 1),
                    endDate = LedgerDate(2026, 9, 30),
                    status = BudgetStatus.ACTIVE,
                ),
            ),
            categories = LedgerPresetCategories.all.map {
                CategoryDefinition(id = it.id, name = it.name, icon = it.icon)
            },
            postings = listOf(
                Posting(
                    id = "p-init",
                    operationId = "op-1",
                    poolId = LedgerPoolIds.budgetPool("b1"),
                    delta = Money(300_000),
                    effectiveDate = LedgerDate(2026, 9, 1),
                ),
            ),
        )
        val service = LedgerQueryService(FakeReader(gate, snapshot), fixedClock)

        val overview = service.overview()
        assertTrue(overview.isEmpty)
        assertEquals(7, overview.last7Days.size)
        assertEquals(LedgerDate(2026, 9, 16), overview.last7Days.first().date)
        assertEquals(LedgerDate(2026, 9, 22), overview.last7Days.last().date)
        assertEquals(1, overview.activeBudgets.size)
    }

    @Test
    fun crossMonthRefundRestoresBudgetWithoutInflatingIssuedAndAttributesToOriginalDate() = runBlocking {
        val gate = LedgerAccessGate(locked = false)
        val augExpTime = Instant.parse("2026-08-30T04:00:00Z") // 2026-08-30 Asia/Shanghai
        val sepExpTime = Instant.parse("2026-09-22T02:00:00Z") // 2026-09-22 Asia/Shanghai
        val sepRefundTime = Instant.parse("2026-09-22T03:00:00Z")

        val budgetPool = LedgerPoolIds.budgetPool("b-long")
        val snapshot = LedgerSnapshot(
            revision = LedgerRevision(5),
            pools = listOf(
                Pool(id = LedgerPoolIds.SAVINGS, kind = PoolKind.SAVINGS),
                Pool(id = LedgerPoolIds.UNALLOCATED, kind = PoolKind.UNALLOCATED),
                Pool(id = budgetPool, kind = PoolKind.BUDGET, budgetId = "b-long"),
            ),
            budgets = listOf(
                Budget(
                    id = "b-long",
                    name = "跨月预算",
                    poolId = budgetPool,
                    startDate = LedgerDate(2026, 8, 1),
                    endDate = LedgerDate(2026, 9, 30),
                    status = BudgetStatus.ACTIVE,
                ),
            ),
            categories = listOf(
                CategoryDefinition(id = "cat-1", name = "购物", icon = "bag.fill"),
                CategoryDefinition(id = "cat-deleted", name = "旧分类", icon = "tag", deletedAt = sepExpTime),
            ),
            transactions = listOf(
                Transaction.create(
                    id = "exp-aug",
                    type = TransactionType.EXPENSE,
                    amount = Money(10_000),
                    occurredAt = augExpTime,
                    recordedAt = augExpTime,
                    category = CategorySnapshot(categoryId = "cat-1", name = "购物"),
                    note = "八月衣服",
                ),
                Transaction.create(
                    id = "exp-sep",
                    type = TransactionType.EXPENSE,
                    amount = Money(15_000),
                    occurredAt = sepExpTime,
                    recordedAt = sepExpTime,
                    category = CategorySnapshot(categoryId = "cat-deleted", name = "冻结旧名"),
                    note = "九月超支消费",
                ),
                Transaction.create(
                    id = "ref-sep",
                    type = TransactionType.REFUND,
                    amount = Money(4_000),
                    occurredAt = sepRefundTime,
                    recordedAt = sepRefundTime,
                    category = CategorySnapshot(categoryId = "cat-1", name = "购物"),
                    originalExpenseId = "exp-aug",
                    note = "九月部分退货",
                ),
            ),
            expenseBudgetLinks = listOf(
                ExpenseBudgetLink(expenseId = "exp-aug", budgetId = "b-long", deductedAmount = Money(10_000)),
                ExpenseBudgetLink(expenseId = "exp-sep", budgetId = "b-long", deductedAmount = Money(15_000)),
            ),
            postings = listOf(
                Posting("p1", "op1", budgetPool, Money(20_000), LedgerDate(2026, 8, 1)),
                Posting("p2", "op2", budgetPool, Money(-10_000), LedgerDate(2026, 8, 30)),
                Posting("p3", "op3", budgetPool, Money(-15_000), LedgerDate(2026, 9, 22)),
                Posting("p4", "op4", budgetPool, Money(4_000), LedgerDate(2026, 8, 30)),
                Posting("p5", "op5", LedgerPoolIds.SAVINGS, Money(50_000), LedgerDate(2026, 9, 1)),
            ),
        )
        val service = LedgerQueryService(FakeReader(gate, snapshot), fixedClock)

        val overview = service.overview()
        assertFalse(overview.isEmpty)
        // Cross-month refund on exp-aug must NOT reduce September's expense (150.00).
        assertEquals(Money(15_000), overview.todayExpense)
        assertEquals(Money(15_000), overview.monthExpense)
        assertEquals(Money(50_000), overview.savingsBalance)
        assertEquals(1, overview.activeBudgets.size)
        val budget = overview.activeBudgets.first()
        // 200 - 100 - 150 + 40 = -10.00 overdrawn; issued stays 200.00 (refund does not inflate issued).
        assertEquals(Money(20_000), budget.issued)
        assertEquals(Money(-1_000), budget.remaining)
        assertEquals(Money(1_000), budget.overdraft)
        assertTrue(budget.isOverBudget)

        val entries = service.ledgerEntries()
        assertEquals(3, entries.size)
        val sepEntry = entries.first { it.id == "exp-sep" }
        assertEquals("冻结旧名", sepEntry.categoryName)
        assertEquals(Money(15_000), sepEntry.refundableAmount)
        val augEntry = entries.first { it.id == "exp-aug" }
        assertEquals(Money(4_000), augEntry.refundedAmount)
        assertEquals(Money(6_000), augEntry.refundableAmount)

        val options = service.quickEntryOptions()
        // Deleted category is excluded from active options.
        assertEquals(1, options.categories.size)
        assertEquals("cat-1", options.categories.first().id)
        assertEquals(2, options.refundableExpenses.size)

        val categoryRows = service.categoryRows()
        assertEquals(2, categoryRows.size)
        assertTrue(categoryRows.first { it.id == "cat-deleted" }.isDeleted)
        assertEquals(1, categoryRows.first { it.id == "cat-deleted" }.transactionCount)
    }

    @Test
    fun lockedGateAndCorruptedOverRefundPropagateExplicitly() = runBlocking {
        val gate = LedgerAccessGate(locked = true)
        val reader = FakeReader(gate, LedgerSnapshot(revision = LedgerRevision.INITIAL))
        val service = LedgerQueryService(reader, fixedClock)

        val lockedErr = runCatching { service.overview() }.exceptionOrNull()
        assertEquals(LedgerCoordinatorError.DatabaseLocked, lockedErr)

        gate.unlock()
        val expTime = Instant.parse("2026-09-22T01:00:00Z")
        reader.snapshot = LedgerSnapshot(
            revision = LedgerRevision(2),
            transactions = listOf(
                Transaction.create("e1", TransactionType.EXPENSE, Money(1_000), expTime, expTime),
                Transaction.create("r1", TransactionType.REFUND, Money(1_500), expTime, expTime, originalExpenseId = "e1"),
            ),
        )
        val corruptErr = runCatching { service.ledgerEntries() }.exceptionOrNull()
        assertTrue(corruptErr is LedgerInvariantViolation.RefundExceedsOriginal)
    }
}
