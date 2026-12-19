package com.abacus.app

import android.appwidget.AppWidgetManager
import android.os.Bundle
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performScrollToKey
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performTextClearance
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.unit.Density
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.abacus.app.android.QuickEntryWidgetProvider
import com.abacus.app.composition.AppComposition
import com.abacus.app.composition.InMemoryThemePreferenceStore
import com.abacus.app.navigation.AbacusAppRoot
import com.abacus.app.navigation.AppRoute
import com.abacus.app.theme.MotionPolicy
import com.abacus.app.theme.ThemeId
import com.abacus.core.application.FixtureContract
import com.abacus.core.application.LocalReminderKind
import com.abacus.core.application.LocalReminderRequest
import com.abacus.core.application.ReminderSchedulerPort
import com.abacus.core.domain.DeleteExpenseCommand
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import com.abacus.core.domain.TransactionType
import com.abacus.data.crypto.Pbkdf2Parameters
import com.abacus.data.platform.AppIconSwitcher
import java.io.File
import java.util.UUID
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P7SystemIntegrationEndToEndTest {
    @get:Rule
    val composeRule = createAndroidComposeRule<ComponentActivity>()

    private val createdCompositions = mutableListOf<AppComposition>()
    private val createdDirs = mutableListOf<File>()

    @After
    fun tearDown() {
        createdCompositions.forEach { runCatching { it.close() } }
        createdCompositions.clear()
        createdDirs.forEach { runCatching { it.deleteRecursively() } }
        createdDirs.clear()
    }

    private class FakeReminderScheduler : ReminderSchedulerPort {
        var latest: List<LocalReminderRequest> = emptyList()
        var refreshCount: Int = 0

        override suspend fun refresh(requests: List<LocalReminderRequest>) {
            latest = requests
            refreshCount += 1
        }

        override fun cancelAll() {
            latest = emptyList()
        }
    }

    private fun newDir(name: String): File {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        return File(context.filesDir, "p7-e2e-$name-${UUID.randomUUID()}").apply {
            mkdirs()
            createdDirs.add(this)
        }
    }

    @Test
    fun recurringEndToEndUiAutoPostsHandlesOverdraftPauseEditAndDelete() {
        val composition = P3TestSupport.createIsolatedComposition(
            testName = "p7-recurring",
            initialTheme = ThemeId.WARM_LEDGER,
        )
        createdCompositions.add(composition)
        runBlocking {
            composition.bootstrapAndUnlock()
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-rent",
                name = "住房预算",
                amountCents = 150_000L, // ¥1500.00
                startDate = LedgerDate(2026, 8, 1),
                endDate = LedgerDate(2026, 12, 31),
            )
            composition.refreshAll()
        }

        composeRule.setContent {
            P3TestSupport.ScaledViewport(widthDp = 411, heightDp = 914) {
                AbacusAppRoot(composition = composition, autoBootstrap = false)
            }
        }
        composeRule.waitForIdle()

        // Open drawer -> Recurring page
        composeRule.onNodeWithTag("shell.drawerButton").performClick()
        composeRule.onNodeWithTag("nav.drawer.recurring").performClick()
        composeRule.waitUntil(5_000) {
            composeRule.onAllNodesWithTag("recurring.content").fetchSemanticsNodes().isNotEmpty()
        }

        // Create automatic rule starting last month (2026-08-22 -> 2026-08-22 and 2026-09-22 both auto-post)
        composeRule.onNodeWithTag("recurring.name").performScrollTo().performTextInput("房租")
        composeRule.onNodeWithTag("recurring.amount").performScrollTo().performTextInput("500")
        composeRule.onNodeWithTag("recurring.date").performScrollTo().performTextClearance()
        composeRule.onNodeWithTag("recurring.date").performTextInput("2026-08-22")
        composeRule.onNodeWithTag("recurring.budget.b-rent").performScrollTo().performClick()
        composeRule.onNodeWithTag("recurring.save").performScrollTo().performClick()

        composeRule.waitUntil(5_000) {
            runBlocking { composition.coordinator.transactions().count { it.type == TransactionType.EXPENSE } == 2 }
        }
        val afterRentBalance = runBlocking {
            composition.coordinator.budgetBalances().first { it.budgetId == "b-rent" }.remaining
        }
        assertEquals(Money(50_000L), afterRentBalance) // 1500 - 500*2 = 500

        // Create a second automatic rule that overdraws the remaining ¥500 budget (¥600)
        composeRule.onNodeWithTag("recurring.name").performScrollTo().performTextInput("物业费")
        composeRule.onNodeWithTag("recurring.amount").performScrollTo().performTextInput("600")
        composeRule.onNodeWithTag("recurring.date").performScrollTo().performTextClearance()
        composeRule.onNodeWithTag("recurring.date").performTextInput("2026-09-22")
        composeRule.onNodeWithTag("recurring.budget.b-rent").performScrollTo().performClick()
        composeRule.onNodeWithTag("recurring.save").performScrollTo().performClick()

        composeRule.waitUntil(5_000) {
            runBlocking { composition.recurringService!!.pending().isNotEmpty() }
        }
        composeRule.onNodeWithTag("recurring.list").performScrollToKey("pending")
        composeRule.waitUntil(5_000) {
            composeRule.onAllNodesWithTag("recurring.pending").fetchSemanticsNodes().isNotEmpty()
        }
        P3TestSupport.saveScreenshot(composeRule.onRoot(), "p7-recurring-warm.png")

        // Confirm pending occurrence via QuickEntryBottomSheet + overdraft dialog
        val pendingOcc = runBlocking { composition.recurringService!!.pending().first() }
        composeRule.onNodeWithTag("recurring.confirm.${pendingOcc.id}").performScrollTo().performClick()
        composeRule.waitUntil(5_000) {
            composeRule.onAllNodesWithTag("quickEntry.root").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("quickEntry.save").performScrollTo().performClick()
        composeRule.waitUntil(5_000) {
            composeRule.onAllNodesWithTag("overdraft.confirm").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("overdraft.confirm").performClick()

        composeRule.waitUntil(5_000) {
            runBlocking { composition.recurringService!!.pending().isEmpty() }
        }
        val finalBalance = runBlocking {
            composition.coordinator.budgetBalances().first { it.budgetId == "b-rent" }.remaining
        }
        assertEquals(Money(-10_000L), finalBalance) // 500 - 600 = -100

        // Pause, edit, and delete rule via UI
        val rules = runBlocking { composition.recurringService!!.rulesIncludingPaused() }
        val rentRule = rules.first { it.name == "房租" }
        composeRule.onNodeWithTag("recurring.list").performScrollToNode(hasTestTag("recurring.toggle.${rentRule.id}"))
        composeRule.onNodeWithTag("recurring.toggle.${rentRule.id}").performClick()
        composeRule.waitUntil(5_000) {
            runBlocking { !composition.recurringService!!.rulesIncludingPaused().first { it.id == rentRule.id }.enabled }
        }
        composeRule.onNodeWithTag("recurring.list").performScrollToNode(hasTestTag("recurring.edit.${rentRule.id}"))
        composeRule.onNodeWithTag("recurring.edit.${rentRule.id}").performClick()
        composeRule.onNodeWithTag("recurring.list").performScrollToKey("form")
        composeRule.onNodeWithTag("recurring.amount").performScrollTo().performTextClearance()
        composeRule.onNodeWithTag("recurring.amount").performTextInput("550")
        composeRule.onNodeWithTag("recurring.save").performScrollTo().performClick()
        composeRule.waitUntil(5_000) {
            runBlocking { composition.recurringService!!.rulesIncludingPaused().first { it.id == rentRule.id }.amount == Money(55_000L) }
        }
        composeRule.onNodeWithTag("recurring.list").performScrollToNode(hasTestTag("recurring.delete.${rentRule.id}"))
        composeRule.onNodeWithTag("recurring.delete.${rentRule.id}").performClick()
        composeRule.waitUntil(5_000) {
            runBlocking { composition.recurringService!!.rulesIncludingPaused().none { it.id == rentRule.id } }
        }
    }

    @Test
    fun settingsRemindersScheduleAndUpdateOnExpenseWriteAndDelete() {
        val scheduler = FakeReminderScheduler()
        val composition = AppComposition(
            ledgerDir = newDir("reminders"),
            clock = FixtureContract.fixedClock(), // 2026-09-22T04:30:00Z = 12:30 Asia/Shanghai
            themePreferenceStore = InMemoryThemePreferenceStore(ThemeId.SYSTEM_NATIVE),
            reminderScheduler = scheduler,
            pbkdf2IterationsOverride = Pbkdf2Parameters.MINIMUM_ITERATIONS,
        )
        createdCompositions.add(composition)
        runBlocking { composition.bootstrapAndUnlock() }

        composeRule.setContent {
            P3TestSupport.ScaledViewport(widthDp = 411, heightDp = 914) {
                AbacusAppRoot(composition = composition, autoBootstrap = false)
            }
        }
        composeRule.waitForIdle()

        composeRule.onNodeWithTag("shell.drawerButton").performClick()
        composeRule.onNodeWithTag("nav.drawer.settings").performClick()
        composeRule.waitUntil(5_000) {
            composeRule.onAllNodesWithTag("settings.root").fetchSemanticsNodes().isNotEmpty()
        }

        composeRule.onNodeWithTag("settings.dailyReminder").performScrollTo().performClick()
        composeRule.onNodeWithTag("settings.emptyDayReminder").performScrollTo().performClick()
        composeRule.onNodeWithTag("settings.reminderHourMinus").performScrollTo().performClick() // 20:00
        composeRule.onNodeWithTag("settings.saveReminders").performScrollTo().performClick()

        composeRule.waitUntil(5_000) {
            scheduler.latest.any { it.kind == LocalReminderKind.DAILY } &&
                scheduler.latest.any { it.kind == LocalReminderKind.EMPTY_DAY }
        }
        P3TestSupport.saveScreenshot(composeRule.onRoot(), "p7-settings-reminders.png")

        val today = LedgerDate(2026, 9, 22)
        assertTrue(scheduler.latest.any { it.kind == LocalReminderKind.EMPTY_DAY && it.dueDate == today })

        // Recording an expense today cancels today's empty-day reminder
        runBlocking {
            P3TestSupport.seedExpense(
                composition = composition,
                id = "e-today",
                amountCents = 2_500L,
                occurredAt = FixtureContract.fixedClock().now(),
                budgetIds = emptyList(),
                note = "午饭",
            )
            composition.refreshAll()
        }
        assertFalse(scheduler.latest.any { it.kind == LocalReminderKind.EMPTY_DAY && it.dueDate == today })

        // Deleting that expense restores today's empty-day reminder
        runBlocking {
            val del = LedgerCommand.DeleteExpense(
                DeleteExpenseCommand(
                    id = "del-today",
                    expenseId = "e-today",
                    recordedAt = FixtureContract.fixedClock().now(),
                ),
            )
            composition.coordinator.commit(composition.coordinator.prepare(del))
            composition.refreshAll()
        }
        assertTrue(scheduler.latest.any { it.kind == LocalReminderKind.EMPTY_DAY && it.dueDate == today })
    }

    @Test
    fun privacyWidgetContainsZeroFinancialTextAndIconSwitcherUsesSingleAlias() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        for (minWidth in listOf(40, 140)) {
            val options = Bundle().apply { putInt(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH, minWidth) }
            val remoteViews = QuickEntryWidgetProvider.buildRemoteViews(context, options)
            val host = FrameLayout(context)
            val view = remoteViews.apply(context, host)
            val texts = collectTextViews(view).map { it.text.toString() }
            for (text in texts) {
                assertFalse("Widget must not display currency symbol: $text", text.contains("¥") || text.contains("$"))
                assertFalse("Widget must not display numeric amounts: $text", text.any { it.isDigit() })
                assertTrue("Unexpected widget text: $text", text in setOf("Abacus", "记一笔"))
            }
        }

        val switcher = AppIconSwitcher(context)
        try {
            switcher.setDesiredTheme(ThemeId.WARM_LEDGER.wireName)
            switcher.applyPendingIfNeeded()
            assertEquals(ThemeId.WARM_LEDGER.wireName, switcher.activeAliasTheme())
            assertEquals(listOf(ThemeId.WARM_LEDGER.wireName), switcher.enabledThemes())

            switcher.setDesiredTheme(ThemeId.DARK_DATA.wireName)
            switcher.applyPendingIfNeeded()
            assertEquals(ThemeId.DARK_DATA.wireName, switcher.activeAliasTheme())
            assertEquals(listOf(ThemeId.DARK_DATA.wireName), switcher.enabledThemes())
        } finally {
            switcher.setDesiredTheme(ThemeId.SYSTEM_NATIVE.wireName)
            switcher.applyPendingIfNeeded()
        }
        assertEquals(ThemeId.SYSTEM_NATIVE.wireName, switcher.activeAliasTheme())
    }

    @Test
    fun scenarioIAccessibilityHeadingsLargeFontAndZeroMotionAcrossThemes() {
        val composition = P3TestSupport.createIsolatedComposition(
            testName = "p7-a11y",
            initialTheme = ThemeId.DARK_DATA,
        )
        createdCompositions.add(composition)
        runBlocking { composition.bootstrapAndUnlock() }

        var fontScale by mutableStateOf(1.5f)
        var motionPolicy by mutableStateOf(MotionPolicy(animatorDurationScale = 0f))

        composeRule.setContent {
            val baseDensity = LocalDensity.current
            CompositionLocalProvider(
                LocalDensity provides Density(density = baseDensity.density, fontScale = fontScale),
            ) {
                AbacusAppRoot(
                    composition = composition,
                    motionPolicyOverride = motionPolicy,
                    autoBootstrap = false,
                )
            }
        }
        composeRule.waitForIdle()
        assertTrue(motionPolicy.reduceMotion)
        assertTrue(motionPolicy.pageDurationMs <= 120)

        // Check Recurring, Trash, Settings in DarkData + fontScale=1.5f + zero animator scale
        val headingMatcher = SemanticsMatcher.keyIsDefined(SemanticsProperties.Heading)
        for (route in listOf(AppRoute.RECURRING, AppRoute.TRASH, AppRoute.SETTINGS)) {
            composeRule.runOnUiThread { composition.navigationCoordinator.navigateTo(route) }
            composeRule.waitForIdle()
            assertTrue(
                "Route ${route.id} should expose at least one accessibility heading",
                composeRule.onAllNodes(headingMatcher).fetchSemanticsNodes().isNotEmpty(),
            )
        }

        composeRule.runOnUiThread { composition.navigationCoordinator.navigateTo(AppRoute.RECURRING) }
        composeRule.waitUntil(5_000) {
            composeRule.onAllNodesWithTag("recurring.save").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("recurring.save").performScrollTo().assertIsDisplayed()
        P3TestSupport.saveScreenshot(composeRule.onRoot(), "p7-recurring-largefont-dark.png")

        // Switch themes under reduced motion
        for (theme in listOf(ThemeId.WARM_LEDGER, ThemeId.SYSTEM_NATIVE)) {
            composeRule.runOnUiThread { composition.setTheme(theme) }
            composeRule.waitForIdle()
            composeRule.onNodeWithTag("recurring.content").assertIsDisplayed()
        }
    }

    private fun collectTextViews(root: View): List<TextView> {
        val out = ArrayList<TextView>()
        if (root is TextView) out += root
        if (root is ViewGroup) {
            for (i in 0 until root.childCount) {
                out += collectTextViews(root.getChildAt(i))
            }
        }
        return out
    }
}
