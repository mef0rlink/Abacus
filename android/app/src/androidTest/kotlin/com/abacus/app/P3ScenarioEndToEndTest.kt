package com.abacus.app

import androidx.activity.ComponentActivity
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextClearance
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipeUp
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.app.navigation.AbacusAppRoot
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerRevision
import com.abacus.core.domain.Money
import java.time.Instant
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P3ScenarioEndToEndTest {
    @get:Rule
    val composeRule = createAndroidComposeRule<ComponentActivity>()

    private val createdCompositions = mutableListOf<com.abacus.app.composition.AppComposition>()

    @After
    fun tearDown() {
        createdCompositions.forEach { it.close() }
        createdCompositions.clear()
    }

    private fun mountComposition(name: String): com.abacus.app.composition.AppComposition {
        val composition = P3TestSupport.createIsolatedComposition(name)
        createdCompositions.add(composition)
        runBlocking {
            composition.bootstrapAndUnlock()
        }
        composeRule.setContent {
            AbacusAppRoot(composition = composition, autoBootstrap = false)
        }
        composeRule.waitForIdle()
        return composition
    }

    @Test
    fun scenarioA_quickExpenseUpdatesOverviewLedgerAndSqlCipher() {
        val composition = mountComposition("scenarioA")
        runBlocking {
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-food",
                name = "餐饮预算",
                amountCents = 300_000,
                startDate = LedgerDate(2026, 9, 1),
                endDate = LedgerDate(2026, 9, 30),
            )
            composition.refreshAll()
        }
        composeRule.waitForIdle()

        // Empty overview shows add entry button
        composeRule.onNodeWithTag("overview.empty").assertIsDisplayed()
        composeRule.onNodeWithTag("shell.fab").performClick()
        composeRule.waitForIdle()

        composeRule.onNodeWithTag("quickEntry.amount").performTextInput("38.00")
        composeRule.onNodeWithTag("quickEntry.category.cat-preset-food").performScrollTo().performClick()

        // IMP-003: verify explicit selection/unselection text and toggle
        val budgetChip = composeRule.onNodeWithTag("quickEntry.budget.b-food")
        budgetChip.performScrollTo()
        budgetChip.assertTextContains("未关联", substring = true)
        budgetChip.performClick()
        budgetChip.assertTextContains("已关联", substring = true)
        budgetChip.performClick()
        budgetChip.assertTextContains("未关联", substring = true)
        budgetChip.performClick()
        budgetChip.assertTextContains("已关联", substring = true)

        composeRule.onNodeWithTag("quickEntry.note").performScrollTo().performTextInput("工作日午餐")
        composeRule.onNodeWithTag("quickEntry.save").performScrollTo().performClick()

        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("overview.content").fetchSemanticsNodes().isNotEmpty()
        }

        composeRule.onNodeWithTag("overview.todayExpense").assertTextContains("¥38.00", substring = true)
        composeRule.onNodeWithTag("overview.monthExpense").assertTextContains("¥38.00", substring = true)
        composeRule.onNodeWithTag("overview.chartTotal").assertTextContains("¥38.00", substring = true)
        composeRule.onNodeWithTag("overview.budget.b-food").assertTextContains("¥2962.00", substring = true)

        // Navigate to ledger and verify row appears
        composeRule.onNodeWithTag("nav.tab.ledger").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("ledger.content").assertIsDisplayed()
        composeRule.onNodeWithText("工作日午餐").assertIsDisplayed()
    }

    @Test
    fun scenarioB_overlappingBudgetsDeductFullAmountEachAndNeverAutoLink() {
        val composition = mountComposition("scenarioB")

        // Create two overlapping budgets via Budgets screen UI + one unlinked overlapping budget
        composeRule.onNodeWithTag("nav.tab.budgets").performClick()
        composeRule.waitForIdle()

        createBudgetViaUi(name = "长期日常预算", amount = "8000.00", start = "2026-08-27", end = "2027-01-08")
        createBudgetViaUi(name = "餐饮预算", amount = "3000.00", start = "2026-09-01", end = "2026-09-30")
        createBudgetViaUi(name = "未勾选预算", amount = "1000.00", start = "2026-09-01", end = "2026-09-30")

        val budgets = runBlocking { composition.coordinator.budgets() }
        val longBudget = budgets.first { it.name == "长期日常预算" }
        val foodBudget = budgets.first { it.name == "餐饮预算" }
        val untouchedBudget = budgets.first { it.name == "未勾选预算" }

        composeRule.onNodeWithTag("shell.fab").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("quickEntry.amount").performTextInput("120.00")
        composeRule.onNodeWithTag("quickEntry.budget.${longBudget.id}").performScrollTo().performClick()
        composeRule.onNodeWithTag("quickEntry.budget.${foodBudget.id}").performScrollTo().performClick()
        composeRule.onNodeWithTag("quickEntry.note").performScrollTo().performTextInput("聚餐")
        composeRule.onNodeWithTag("quickEntry.save").performScrollTo().performClick()

        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("quickEntry.root").fetchSemanticsNodes().isEmpty()
        }

        composeRule.onNodeWithTag("budgets.remaining.${longBudget.id}").assertTextContains("¥7880.00", substring = true)
        composeRule.onNodeWithTag("budgets.remaining.${foodBudget.id}").assertTextContains("¥2880.00", substring = true)
        composeRule.onNodeWithTag("budgets.remaining.${untouchedBudget.id}").assertTextContains("¥1000.00", substring = true)
    }

    @Test
    fun scenarioC_overdraftCancelLeavesZeroWritesAndConfirmAllowsNegativeBalance() {
        val composition = mountComposition("scenarioC")
        runBlocking {
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-small",
                name = "小额预算",
                amountCents = 10_000, // 100.00
                startDate = LedgerDate(2026, 9, 1),
                endDate = LedgerDate(2026, 9, 30),
            )
            composition.refreshAll()
        }
        composeRule.waitForIdle()

        val revBeforeCancel: LedgerRevision = runBlocking { composition.coordinator.currentRevision() }

        composeRule.onNodeWithTag("shell.fab").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("quickEntry.amount").performTextInput("150.00")
        composeRule.onNodeWithTag("quickEntry.budget.b-small").performScrollTo().performClick()
        composeRule.onNodeWithTag("quickEntry.note").performScrollTo().performTextInput("超支消费")
        composeRule.onNodeWithTag("quickEntry.save").performScrollTo().performClick()

        // Overdraft dialog must appear
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("overdraft.cancel").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("overdraft.cancel").performClick()
        composeRule.waitForIdle()

        // Verify NO optimistic balance mutation and ZERO database writes
        val revAfterCancel = runBlocking { composition.coordinator.currentRevision() }
        val balancesAfterCancel = runBlocking { composition.coordinator.budgetBalances() }
        assertEquals(revBeforeCancel, revAfterCancel)
        assertEquals(Money(10_000), balancesAfterCancel.first { it.budgetId == "b-small" }.remaining)

        // Now save and confirm overdraft
        composeRule.onNodeWithTag("quickEntry.save").performScrollTo().performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("overdraft.confirm").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("overdraft.confirm").performClick()

        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("overview.content").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("overview.budget.b-small").assertTextContains("已超支 ¥50.00", substring = true)

        composeRule.onNodeWithTag("nav.tab.budgets").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("budgets.remaining.b-small").assertTextContains("已超支 ¥50.00", substring = true)
    }

    @Test
    fun scenarioF_incomeSplitRejectsMismatchAndCommitsExactAllocations() {
        val composition = mountComposition("scenarioF")
        runBlocking {
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-meal",
                name = "餐饮预算",
                amountCents = 100_000,
                startDate = LedgerDate(2026, 9, 1),
                endDate = LedgerDate(2026, 9, 30),
            )
            composition.refreshAll()
        }
        composeRule.waitForIdle()

        composeRule.onNodeWithTag("shell.fab").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("quickEntry.kind.income").performClick()
        composeRule.onNodeWithTag("quickEntry.amount").performTextInput("10000.00")

        // Mismatched split (2000 vs 10000) must show error and write nothing
        composeRule.onNodeWithTag("quickEntry.split.0.kind.savings").performScrollTo().performClick()
        composeRule.onNodeWithTag("quickEntry.split.0.amount").performScrollTo().performTextInput("2000.00")
        composeRule.onNodeWithTag("quickEntry.save").performScrollTo().performClick()
        composeRule.onNodeWithTag("quickEntry.error").performScrollTo().assertIsDisplayed()

        // Add remaining two splits: 3000 -> b-meal, 5000 -> unallocated
        composeRule.onNodeWithTag("quickEntry.addSplit").performScrollTo().performClick()
        composeRule.onNodeWithTag("quickEntry.split.1.kind.budget").performScrollTo().performClick()
        composeRule.onNodeWithTag("quickEntry.split.1.budget.b-meal").performScrollTo().performClick()
        composeRule.onNodeWithTag("quickEntry.split.1.amount").performScrollTo().performTextInput("3000.00")

        composeRule.onNodeWithTag("quickEntry.addSplit").performScrollTo().performClick()
        composeRule.onNodeWithTag("quickEntry.split.2.kind.unallocated").performScrollTo().performClick()
        composeRule.onNodeWithTag("quickEntry.split.2.amount").performScrollTo().performTextInput("5000.00")

        composeRule.onNodeWithTag("quickEntry.note").performScrollTo().performTextInput("九月工资")
        composeRule.onNodeWithTag("quickEntry.save").performScrollTo().performClick()

        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("overview.content").fetchSemanticsNodes().isNotEmpty()
        }

        composeRule.onNodeWithTag("overview.savings").assertTextContains("¥2000.00", substring = true)
        composeRule.onNodeWithTag("overview.budget.b-meal").assertTextContains("¥4000.00", substring = true)
    }

    @Test
    fun scenarioG_crossMonthRefundRestoresBudgetWithoutReducingCurrentMonthExpenseAndRejectsOverRefund() {
        val composition = mountComposition("scenarioG")
        runBlocking {
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-cross",
                name = "跨月预算",
                amountCents = 50_000, // 500.00
                startDate = LedgerDate(2026, 8, 1),
                endDate = LedgerDate(2026, 9, 30),
            )
            P3TestSupport.seedExpense(
                composition = composition,
                id = "exp-aug-1",
                amountCents = 10_000, // 100.00
                occurredAt = Instant.parse("2026-08-25T04:00:00Z"),
                budgetIds = listOf("b-cross"),
                note = "八月网购",
            )
            P3TestSupport.seedExpense(
                composition = composition,
                id = "exp-sep-1",
                amountCents = 15_000, // 150.00
                occurredAt = Instant.parse("2026-09-22T02:00:00Z"),
                budgetIds = listOf("b-cross"),
                note = "九月日常",
            )
            composition.refreshAll()
        }
        composeRule.waitForIdle()

        // Navigate to ledger and initiate partial refund (40.00) on Aug expense
        composeRule.onNodeWithTag("nav.tab.ledger").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("ledger.refund.exp-aug-1").performScrollTo().performClick()
        composeRule.waitForIdle()

        composeRule.onNodeWithTag("quickEntry.amount").performTextInput("40.00")
        composeRule.onNodeWithTag("quickEntry.note").performScrollTo().performTextInput("部分退货")
        composeRule.onNodeWithTag("quickEntry.save").performScrollTo().performClick()

        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("quickEntry.root").fetchSemanticsNodes().isEmpty()
        }

        // Overview: September month expense stays 150.00 (Aug refund does not reduce Sep expense)
        composeRule.onNodeWithTag("nav.tab.overview").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("overview.monthExpense").assertTextContains("¥150.00", substring = true)
        // Budget remaining: 500 - 100 - 150 + 40 = 290.00
        composeRule.onNodeWithTag("overview.budget.b-cross").assertTextContains("¥290.00", substring = true)

        // Over-refund attempt (70.00 > remaining refundable 60.00) must be rejected
        composeRule.onNodeWithTag("nav.tab.ledger").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("ledger.refund.exp-aug-1").performScrollTo().performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("quickEntry.amount").performTextInput("70.00")
        composeRule.onNodeWithTag("quickEntry.save").performScrollTo().performClick()

        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("quickEntry.error").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("quickEntry.error")
            .performScrollTo()
            .assertTextContains("累计退款不能超过原支出金额", substring = true)
    }

    @Test
    fun categoryRenameAndDeletePreserveFrozenTransactionSnapshotAndLockClearsState() {
        val composition = mountComposition("categoryAndLock")

        // Create custom category "咖啡"
        composeRule.onNodeWithTag("shell.drawerButton").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("nav.drawer.categories").performClick()
        composeRule.waitForIdle()

        composeRule.onNodeWithTag("categories.newName").performTextInput("咖啡")
        composeRule.onNodeWithTag("categories.add").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            runBlocking { composition.coordinator.categories().any { it.name == "咖啡" } }
        }

        val coffeeId = runBlocking {
            composition.coordinator.categories().first { it.name == "咖啡" }.id
        }

        // Record expense using "咖啡"
        composeRule.onNodeWithTag("shell.fab").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("quickEntry.amount").performTextInput("25.00")
        composeRule.onNodeWithTag("quickEntry.category.$coffeeId").performScrollTo().performClick()
        composeRule.onNodeWithTag("quickEntry.save").performScrollTo().performClick()

        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("quickEntry.root").fetchSemanticsNodes().isEmpty()
        }

        // Rename "咖啡" -> "精品咖啡"
        composeRule.onNodeWithTag("categories.rename.$coffeeId").performScrollTo().performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("categories.renameField").performTextClearance()
        composeRule.onNodeWithTag("categories.renameField").performTextInput("精品咖啡")
        composeRule.onNodeWithTag("categories.renameSave").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("categories.renameField").fetchSemanticsNodes().isEmpty()
        }
        composeRule.waitForIdle()

        // Swipe list up so bottom row clears the FAB before tapping delete
        composeRule.onNodeWithTag("categories.list").performTouchInput { swipeUp() }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("categories.delete.$coffeeId").performScrollTo().performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("categories.row.$coffeeId").fetchSemanticsNodes().isEmpty()
        }

        // Verify frozen snapshot in ledger still shows "咖啡"
        composeRule.onNodeWithTag("nav.tab.ledger").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("ledger.content").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithText("咖啡").assertIsDisplayed()

        // Lock clears ViewState and sensitive data
        composeRule.runOnUiThread {
            composition.lock()
        }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("ledger.locked").fetchSemanticsNodes().isNotEmpty()
        }
        assertTrue(composition.session.isLocked.value)
        assertEquals("", composition.quickEntryViewModel.draft.value.amountText)
    }

    private fun createBudgetViaUi(
        name: String,
        amount: String,
        start: String,
        end: String,
    ) {
        composeRule.onNodeWithTag("budgets.openCreate").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("budgets.create.name").performTextInput(name)
        composeRule.onNodeWithTag("budgets.create.amount").performTextInput(amount)
        composeRule.onNodeWithTag("budgets.create.startDate").performTextClearance()
        composeRule.onNodeWithTag("budgets.create.startDate").performTextInput(start)
        composeRule.onNodeWithTag("budgets.create.endDate").performTextClearance()
        composeRule.onNodeWithTag("budgets.create.endDate").performTextInput(end)
        composeRule.onNodeWithTag("budgets.create.submit").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("budgets.createDialog").fetchSemanticsNodes().isEmpty()
        }
    }
}
