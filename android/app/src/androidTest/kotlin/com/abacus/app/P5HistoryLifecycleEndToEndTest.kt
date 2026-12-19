package com.abacus.app

import android.graphics.Bitmap
import androidx.activity.ComponentActivity
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.hasAnyDescendant
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performScrollToKey
import androidx.compose.ui.test.performTextClearance
import androidx.compose.ui.test.performTextInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.abacus.app.composition.AppComposition
import com.abacus.app.navigation.AbacusAppRoot
import com.abacus.app.navigation.AppRoute
import com.abacus.app.theme.MotionPolicy
import com.abacus.app.theme.ThemeId
import com.abacus.core.application.FixedLedgerClock
import com.abacus.core.application.LedgerPoolIds
import com.abacus.core.domain.ArchiveBudgetCommand
import com.abacus.core.domain.CategorySnapshot
import com.abacus.core.domain.IncomeAllocationTarget
import com.abacus.core.domain.IncomeCommand
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerTimeZone
import com.abacus.core.domain.Money
import com.abacus.core.domain.RefundCommand
import com.abacus.core.domain.TransferCommand
import java.io.File
import java.io.FileOutputStream
import java.time.ZonedDateTime
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P5HistoryLifecycleEndToEndTest {
    @get:Rule
    val composeRule = createAndroidComposeRule<ComponentActivity>()

    private val createdCompositions = mutableListOf<AppComposition>()

    @After
    fun tearDown() {
        createdCompositions.forEach { it.close() }
        createdCompositions.clear()
    }

    private fun instantOn(year: Int, month: Int, day: Int) =
        ZonedDateTime.of(year, month, day, 12, 0, 0, 0, LedgerTimeZone.ID).toInstant()

    private fun mountComposition(
        name: String,
        clock: FixedLedgerClock = FixedLedgerClock(instantOn(2026, 9, 22)),
        theme: ThemeId = ThemeId.SYSTEM_NATIVE,
        setContentDirectly: Boolean = true,
    ): AppComposition {
        val composition = P3TestSupport.createIsolatedComposition(
            testName = name,
            clock = clock,
            initialTheme = theme,
        )
        createdCompositions.add(composition)
        runBlocking {
            composition.bootstrapAndUnlock()
        }
        if (setContentDirectly) {
            composeRule.setContent {
                AbacusAppRoot(
                    composition = composition,
                    motionPolicyOverride = MotionPolicy.Reduced,
                    autoBootstrap = false,
                )
            }
            composeRule.waitForIdle()
        }
        return composition
    }

    private fun waitForTag(tag: String, timeoutMs: Long = 5_000L) {
        composeRule.waitUntil(timeoutMillis = timeoutMs) {
            composeRule.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty()
        }
    }

    private fun waitUntilGone(tag: String, timeoutMs: Long = 5_000L) {
        composeRule.waitUntil(timeoutMillis = timeoutMs) {
            composeRule.onAllNodesWithTag(tag).fetchSemanticsNodes().isEmpty()
        }
    }

    private fun saveP5Screenshot(node: SemanticsNodeInteraction, fileName: String) {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val outDir = File(context.getExternalFilesDir(null) ?: context.filesDir, "p5-screenshots")
        outDir.mkdirs()
        val outFile = File(outDir, fileName)
        val bitmap = node.captureToImage().asAndroidBitmap()
        FileOutputStream(outFile).use { fos ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, fos)
        }
        runCatching {
            val uiAuto = instrumentation.uiAutomation
            android.os.ParcelFileDescriptor.AutoCloseInputStream(
                uiAuto.executeShellCommand("mkdir -p /data/local/tmp/abacus-p5-screenshots"),
            ).use { it.readBytes() }
            android.os.ParcelFileDescriptor.AutoCloseInputStream(
                uiAuto.executeShellCommand("cp ${outFile.absolutePath} /data/local/tmp/abacus-p5-screenshots/$fileName"),
            ).use { it.readBytes() }
        }
    }

    @Test
    fun e2eScenarioDArchiveCarryoverAndBackdatedQuickEntryRecovery() {
        val composition = mountComposition(
            name = "p5-e2e-d",
            clock = FixedLedgerClock(instantOn(2026, 10, 5)),
        )
        runBlocking {
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-d",
                name = "餐饮预算",
                amountCents = 20_000,
                startDate = LedgerDate(2026, 9, 1),
                endDate = LedgerDate(2026, 9, 30),
            )
            P3TestSupport.seedExpense(
                composition = composition,
                id = "e-d1",
                amountCents = 10_000,
                occurredAt = instantOn(2026, 9, 10),
                budgetIds = listOf("b-d"),
                note = "日常用餐",
            )
            composition.navigationCoordinator.navigateTo(AppRoute.BUDGETS)
            composition.refreshAll()
        }

        waitForTag("budgets.archive.b-d")
        composeRule.onNodeWithTag("budgets.archive.b-d").performScrollTo().performClick()

        composeRule.waitUntil(timeoutMillis = 5_000L) {
            runBlocking { composition.queryService.savingsOverview().savings.balance == Money(10_000L) }
        }

        // Backdate expense 1: 40.00 -> auto unwinds from savings without manual input
        composeRule.onNodeWithTag("shell.fab").performClick()
        waitForTag("quickEntry.root")
        composeRule.onNodeWithTag("quickEntry.amount").performTextInput("40.00")
        composeRule.onNodeWithTag("quickEntry.date").performTextClearance()
        composeRule.onNodeWithTag("quickEntry.date").performTextInput("2026-09-20")
        composeRule.onNodeWithTag("quickEntry.budget.b-d").performScrollTo().performClick()
        waitForTag("quickEntry.settlementRecovery")
        composeRule.onNodeWithTag("quickEntry.save").performScrollTo().performClick()
        waitUntilGone("quickEntry.root")

        runBlocking {
            assertEquals(Money(6_000L), composition.queryService.savingsOverview().savings.balance)
        }

        // Move remaining 60.00 carried funds to unallocated
        runBlocking {
            val now = composition.clock.now()
            val tr = composition.coordinator.prepare(
                LedgerCommand.Transfer(
                    TransferCommand("tr-d", Money(6_000L), now, now, LedgerPoolIds.SAVINGS, LedgerPoolIds.UNALLOCATED),
                ),
            )
            composition.coordinator.commit(tr)
            composition.refreshAll()
        }

        // Backdate 50.00: must prompt failure until explicit moved same-source is entered
        composeRule.onNodeWithTag("shell.fab").performClick()
        waitForTag("quickEntry.root")
        composeRule.onNodeWithTag("quickEntry.amount").performTextInput("50.00")
        composeRule.onNodeWithTag("quickEntry.date").performTextClearance()
        composeRule.onNodeWithTag("quickEntry.date").performTextInput("2026-09-25")
        composeRule.onNodeWithTag("quickEntry.budget.b-d").performScrollTo().performClick()
        waitForTag("quickEntry.settlementRecovery")
        composeRule.onNodeWithTag("quickEntry.save").performScrollTo().performClick()
        waitForTag("quickEntry.error")

        composeRule.onNodeWithTag("quickEntry.recovery.b-d.0").performScrollTo().performTextInput("50.00")
        composeRule.onNodeWithTag("quickEntry.save").performScrollTo().performClick()
        waitUntilGone("quickEntry.root")

        runBlocking {
            val sav = composition.queryService.savingsOverview()
            assertEquals(Money(1_000L), sav.unallocated.balance)
            assertEquals(Money(1_000L), composition.queryService.settlementRecoveryPreview("b-d").carriedAmount)
        }
    }

    @Test
    fun e2eScenarioEExtendForgottenPeriodManualLinkOnly() {
        val composition = mountComposition(
            name = "p5-e2e-e",
            clock = FixedLedgerClock(instantOn(2026, 10, 8)),
        )
        runBlocking {
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-e",
                name = "购物基金",
                amountCents = 10_000,
                startDate = LedgerDate(2026, 9, 1),
                endDate = LedgerDate(2026, 9, 30),
            )
            val now = composition.clock.now()
            val arch = composition.coordinator.prepare(
                LedgerCommand.ArchiveBudget(ArchiveBudgetCommand("arch-e", "b-e", now, now)),
            )
            composition.coordinator.commit(arch)
            P3TestSupport.seedExpense(
                composition = composition,
                id = "e-forgot",
                amountCents = 2_500,
                occurredAt = instantOn(2026, 10, 5),
                budgetIds = emptyList(),
                note = "生鲜补货",
            )
            composition.navigationCoordinator.navigateTo(AppRoute.BUDGETS)
            composition.refreshAll()
        }

        waitForTag("budgets.extend.b-e")
        composeRule.onNodeWithTag("budgets.extend.b-e").performScrollTo().performClick()
        waitForTag("budgets.extendDialog")
        composeRule.onNodeWithTag("budgets.extension.endText").performTextClearance()
        composeRule.onNodeWithTag("budgets.extension.endText").performTextInput("2026-10-31")
        composeRule.onNodeWithTag("budgets.extension.submit").performClick()

        // Missing expenses dialog appears with e-forgot unchecked by default
        waitForTag("budgets.missingExpensesDialog")
        composeRule.onNodeWithTag("budgets.missing.check.e-forgot").assertIsOff()
        composeRule.onNodeWithTag("budgets.extension.linkSelected").assertIsNotEnabled()

        // Explicitly check and link
        composeRule.onNodeWithTag("budgets.missing.check.e-forgot").performClick()
        composeRule.onNodeWithTag("budgets.extension.linkSelected").assertIsEnabled().performClick()
        waitUntilGone("budgets.missingExpensesDialog")

        composeRule.onNodeWithTag("budgets.remaining.b-e").assertTextContains("¥75.00", substring = true)
    }

    @Test
    fun e2eLedgerFilterEditDeleteAndTrashRestorePurge() {
        val composition = mountComposition(name = "p5-e2e-history")
        runBlocking {
            val now = composition.clock.now()
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-life",
                name = "日常生活",
                amountCents = 20_000,
                startDate = LedgerDate(2026, 9, 1),
                endDate = LedgerDate(2026, 9, 30),
            )
            val exp1 = composition.coordinator.prepare(
                LedgerCommand.RecordExpense(
                    com.abacus.core.domain.ExpenseCommand(
                        id = "e-coffee",
                        amount = Money(4_000),
                        occurredAt = instantOn(2026, 9, 10),
                        recordedAt = now,
                        category = CategorySnapshot("cat-preset-food", "餐饮"),
                        budgetIds = listOf("b-life"),
                        note = "手冲咖啡",
                    ),
                ),
            )
            composition.coordinator.commit(exp1)
            P3TestSupport.seedExpense(
                composition = composition,
                id = "e-misc",
                amountCents = 1_500,
                occurredAt = instantOn(2026, 9, 12),
                budgetIds = emptyList(),
                note = "快递杂费",
            )
            val inc = composition.coordinator.prepare(
                LedgerCommand.RecordIncome(
                    IncomeCommand(
                        id = "inc-sep",
                        amount = Money(30_000),
                        occurredAt = instantOn(2026, 9, 1),
                        recordedAt = now,
                        allocations = listOf(IncomeAllocationTarget(LedgerPoolIds.SAVINGS, Money(30_000))),
                        note = "工资",
                    ),
                ),
            )
            composition.coordinator.commit(inc)
            composition.navigationCoordinator.navigateTo(AppRoute.LEDGER)
            composition.refreshAll()
        }

        // Open filter & search keyword
        waitForTag("ledger.filter.toggle")
        composeRule.onNodeWithTag("ledger.filter.toggle").performClick()
        waitForTag("ledger.filter.card")
        composeRule.onNodeWithTag("ledger.filter.keyword").performTextInput("咖啡")
        composeRule.onNodeWithTag("ledger.filter.apply").performScrollTo().performClick()

        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithTag("ledger.entry.e-misc").fetchSemanticsNodes().isEmpty()
        }
        composeRule.onNodeWithTag("ledger.list").performScrollToKey("summaryStrip")
        composeRule.onNodeWithTag("ledger.summary.expense").assertTextContains("¥40.00", substring = true)
        composeRule.onNodeWithTag("ledger.list").performScrollToKey("e-coffee")
        composeRule.onNodeWithTag("ledger.entry.e-coffee").assertIsDisplayed()

        // Reset filter & verify uncategorized filter
        composeRule.onNodeWithTag("ledger.list").performScrollToKey("filterCard")
        composeRule.onNodeWithTag("ledger.filter.reset").performScrollTo().performClick()
        composeRule.onNodeWithTag("ledger.list").performScrollToKey("e-misc")
        composeRule.onNodeWithTag("ledger.entry.e-misc").assertIsDisplayed()
        composeRule.onNodeWithTag("ledger.list").performScrollToKey("filterCard")
        composeRule.onNodeWithTag("ledger.filter.type.expense").performClick()
        composeRule.onNodeWithTag("ledger.filter.category.uncategorized").performClick()
        composeRule.onNodeWithTag("ledger.filter.apply").performScrollTo().performClick()
        composeRule.waitUntil(timeoutMillis = 5_000L) {
            composeRule.onAllNodesWithTag("ledger.entry.e-coffee").fetchSemanticsNodes().isEmpty()
        }
        composeRule.onNodeWithTag("ledger.list").performScrollToKey("e-misc")
        composeRule.onNodeWithTag("ledger.entry.e-misc").assertIsDisplayed()
        composeRule.onNodeWithTag("ledger.list").performScrollToKey("filterCard")
        composeRule.onNodeWithTag("ledger.filter.reset").performScrollTo().performClick()
        composeRule.onNodeWithTag("ledger.list").performScrollToKey("header")
        composeRule.onNodeWithTag("ledger.filter.toggle").performClick()
        composeRule.onNodeWithTag("ledger.list").performScrollToKey("e-coffee")
        waitForTag("ledger.entry.e-coffee")

        // Edit e-coffee amount & note
        composeRule.onNodeWithTag("ledger.edit.e-coffee").performScrollTo().performClick()
        waitForTag("ledger.editDialog")
        composeRule.onNodeWithTag("ledger.edit.amount").performTextClearance()
        composeRule.onNodeWithTag("ledger.edit.amount").performTextInput("50.00")
        composeRule.onNodeWithTag("ledger.edit.note").performTextClearance()
        composeRule.onNodeWithTag("ledger.edit.note").performTextInput("双倍手冲")
        composeRule.onNodeWithTag("ledger.edit.submit").performClick()
        waitUntilGone("ledger.editDialog")
        composeRule.onNodeWithTag("ledger.entry.e-coffee")
            .assert(hasAnyDescendant(hasText("双倍手冲", substring = true)))
            .assert(hasAnyDescendant(hasText("50.00", substring = true)))

        // Soft delete with impact preview -> verify in Trash -> restore -> delete again -> purge
        composeRule.onNodeWithTag("ledger.delete.e-coffee").performScrollTo().performClick()
        waitForTag("ledger.deleteDialog")
        composeRule.onNodeWithTag("ledger.delete.previewText").assertIsDisplayed()
        composeRule.onNodeWithTag("ledger.delete.confirm").performClick()
        waitUntilGone("ledger.deleteDialog")
        waitUntilGone("ledger.entry.e-coffee")

        runBlocking { composition.navigationCoordinator.navigateTo(AppRoute.TRASH) }
        waitForTag("trash.row.e-coffee")
        composeRule.onNodeWithTag("trash.ttl.e-coffee").assertTextContains("剩余 30 天", substring = true)
        composeRule.onNodeWithTag("trash.restore.e-coffee").performClick()
        waitForTag("trash.restoreDialog")
        composeRule.onNodeWithTag("trash.restore.confirm").performClick()
        waitUntilGone("trash.restoreDialog")
        waitForTag("trash.empty")

        runBlocking { composition.navigationCoordinator.navigateTo(AppRoute.LEDGER) }
        waitForTag("ledger.entry.e-coffee")
        composeRule.onNodeWithTag("ledger.delete.e-coffee").performScrollTo().performClick()
        waitForTag("ledger.deleteDialog")
        composeRule.onNodeWithTag("ledger.delete.confirm").performClick()
        waitUntilGone("ledger.deleteDialog")

        runBlocking { composition.navigationCoordinator.navigateTo(AppRoute.TRASH) }
        waitForTag("trash.purge.e-coffee")
        composeRule.onNodeWithTag("trash.purge.e-coffee").performClick()
        waitForTag("trash.purge.warningText")
        composeRule.onNodeWithTag("trash.purge.confirm").performClick()
        waitUntilGone("trash.purge.warningText")
        waitForTag("trash.empty")

        // Verify scrubbed note & category snapshot + empty trash via store read contract
        runBlocking {
            val store = composition.activeStoreForTest()!!
            val purgedTxn = store.readTransactions().single { it.id == "e-coffee" }
            assertEquals(null, purgedTxn.note)
            assertEquals(null, purgedTxn.category.categoryId)
            assertEquals(null, purgedTxn.category.name)
            assertTrue(store.readSnapshot().trashGroups.isEmpty())
        }
    }

    @Test
    fun e2eStatisticsPeriodsChartsAndOffMainThreadExecution() {
        val composition = mountComposition(name = "p5-e2e-stats")
        runBlocking {
            val now = composition.clock.now()
            val inc = composition.coordinator.prepare(
                LedgerCommand.RecordIncome(
                    IncomeCommand(
                        id = "inc-st",
                        amount = Money(50_000),
                        occurredAt = instantOn(2026, 9, 1),
                        recordedAt = now,
                        allocations = listOf(IncomeAllocationTarget(LedgerPoolIds.SAVINGS, Money(50_000))),
                    ),
                ),
            )
            composition.coordinator.commit(inc)
            val exp1 = composition.coordinator.prepare(
                LedgerCommand.RecordExpense(
                    com.abacus.core.domain.ExpenseCommand(
                        id = "e-st-food",
                        amount = Money(6_000),
                        occurredAt = instantOn(2026, 9, 5),
                        recordedAt = now,
                        category = CategorySnapshot("cat-preset-food", "餐饮"),
                    ),
                ),
            )
            composition.coordinator.commit(exp1)
            P3TestSupport.seedExpense(
                composition = composition,
                id = "e-st-uncat",
                amountCents = 2_000,
                occurredAt = instantOn(2026, 9, 10),
                budgetIds = emptyList(),
                note = "未分类费用",
            )
            val ref = composition.coordinator.prepare(
                LedgerCommand.RecordRefund(
                    RefundCommand("r-st", Money(1_000), instantOn(2026, 9, 18), now, "e-st-food"),
                ),
            )
            composition.coordinator.commit(ref)
            composition.navigationCoordinator.navigateTo(AppRoute.STATISTICS)
            composition.refreshAll()
        }

        waitForTag("statistics.content")
        composeRule.onNodeWithTag("statistics.total.income").assertTextContains("¥500.00", substring = true)
        composeRule.onNodeWithTag("statistics.total.expense").assertTextContains("¥70.00", substring = true)
        composeRule.onNodeWithTag("statistics.total.refundReceived").assertTextContains("¥10.00", substring = true)
        composeRule.onNodeWithTag("statistics.list").performScrollToKey("dailyChart")
        composeRule.onNodeWithTag("statistics.chart.dailyExpense").assertIsDisplayed()
        composeRule.onNodeWithTag("statistics.list").performScrollToKey("categoryChart")
        composeRule.onNodeWithTag("statistics.category.uncategorized").assertIsDisplayed()
        composeRule.onNodeWithTag("statistics.list").performScrollToKey("savingsChart")
        composeRule.onNodeWithTag("statistics.chart.monthlySavings").assertIsDisplayed()

        // Switch Day, Week, Year, Custom periods cleanly
        composeRule.onNodeWithTag("statistics.list").performScrollToKey("periodCard")
        composeRule.onNodeWithTag("statistics.period.day").performClick()
        waitForTag("statistics.rangeText")
        composeRule.onNodeWithTag("statistics.period.week").performClick()
        waitForTag("statistics.rangeText")
        composeRule.onNodeWithTag("statistics.period.year").performClick()
        waitForTag("statistics.rangeText")
        composeRule.onNodeWithTag("statistics.period.custom").performClick()
        waitForTag("statistics.custom.apply")
        composeRule.onNodeWithTag("statistics.custom.apply").performClick()

        val evidence = composition.queryService.aggregationEvidence()
        assertTrue(evidence.isNotEmpty())
        assertTrue(evidence.all { !it.ranOnMainThread })
    }

    @Test
    fun p5ScreensRenderCleanlyAcrossThemesAndLayoutsAndCaptureScreenshots() {
        val composition = mountComposition(
            name = "p5-screenshots",
            clock = FixedLedgerClock(instantOn(2026, 10, 5)),
            theme = ThemeId.WARM_LEDGER,
            setContentDirectly = false,
        )
        runBlocking {
            val now = composition.clock.now()
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-pic",
                name = "餐饮预算",
                amountCents = 15_000,
                startDate = LedgerDate(2026, 9, 1),
                endDate = LedgerDate(2026, 9, 30),
            )
            composition.coordinator.commit(
                composition.coordinator.prepare(
                    LedgerCommand.RecordIncome(
                        IncomeCommand(
                            id = "inc-pic",
                            amount = Money(40_000),
                            occurredAt = instantOn(2026, 9, 1),
                            recordedAt = now,
                            allocations = listOf(IncomeAllocationTarget(LedgerPoolIds.SAVINGS, Money(40_000))),
                        ),
                    ),
                ),
            )
            composition.coordinator.commit(
                composition.coordinator.prepare(
                    LedgerCommand.RecordExpense(
                        com.abacus.core.domain.ExpenseCommand(
                            id = "e-pic1",
                            amount = Money(4_500),
                            occurredAt = instantOn(2026, 9, 12),
                            recordedAt = now,
                            category = CategorySnapshot("cat-preset-food", "餐饮"),
                            budgetIds = listOf("b-pic"),
                            note = "午餐套餐",
                        ),
                    ),
                ),
            )
            P3TestSupport.seedExpense(
                composition = composition,
                id = "e-pic-del",
                amountCents = 1_200,
                occurredAt = instantOn(2026, 9, 15),
                budgetIds = emptyList(),
                note = "待恢复记录",
            )
            composition.coordinator.commit(
                composition.coordinator.prepare(
                    LedgerCommand.DeleteExpense(
                        com.abacus.core.domain.DeleteExpenseCommand("del-pic", "e-pic-del", now),
                    ),
                ),
            )
            composition.coordinator.commit(
                composition.coordinator.prepare(
                    LedgerCommand.ArchiveBudget(
                        ArchiveBudgetCommand("arch-pic", "b-pic", now, now),
                    ),
                ),
            )
            composition.refreshAll()
        }

        var viewportWidth by mutableIntStateOf(411)
        var viewportHeight by mutableIntStateOf(914)
        var darkOverride by mutableIntStateOf(0) // 0=false, 1=true

        composeRule.setContent {
            P3TestSupport.ScaledViewport(widthDp = viewportWidth, heightDp = viewportHeight) {
                AbacusAppRoot(
                    composition = composition,
                    motionPolicyOverride = MotionPolicy.Reduced,
                    systemDarkOverride = darkOverride == 1,
                    autoBootstrap = false,
                )
            }
        }

        // Budgets (Warm phone)
        composeRule.runOnUiThread { composition.navigationCoordinator.navigateTo(AppRoute.BUDGETS) }
        waitForTag("budgets.content")
        saveP5Screenshot(composeRule.onRoot(), "phone-budgets-warm.png")

        // Statistics (Dark phone)
        composeRule.runOnUiThread {
            composition.setTheme(ThemeId.DARK_DATA)
            composition.navigationCoordinator.navigateTo(AppRoute.STATISTICS)
            runBlocking { composition.statisticsViewModel.selectAnchorDate(LedgerDate(2026, 9, 15)) }
        }
        waitForTag("statistics.content")
        saveP5Screenshot(composeRule.onRoot(), "phone-statistics-dark.png")

        // Ledger filter + summary (System tablet)
        composeRule.runOnUiThread {
            composition.setTheme(ThemeId.SYSTEM_NATIVE)
            darkOverride = 0
            viewportWidth = 1280
            viewportHeight = 800
            composition.navigationCoordinator.navigateTo(AppRoute.LEDGER)
        }
        waitForTag("ledger.content")
        composeRule.onNodeWithTag("ledger.filter.toggle").performClick()
        waitForTag("ledger.filter.card")
        saveP5Screenshot(composeRule.onRoot(), "tablet-ledger-system.png")

        // Trash (Warm tablet)
        composeRule.runOnUiThread {
            composition.setTheme(ThemeId.WARM_LEDGER)
            composition.navigationCoordinator.navigateTo(AppRoute.TRASH)
        }
        waitForTag("trash.content")
        saveP5Screenshot(composeRule.onRoot(), "tablet-trash-warm.png")
    }

    @Test
    fun e2eAutoArchiveOnUnlockIsIdempotentAcrossRelock() {
        var currentInstant = instantOn(2026, 9, 10)
        val mutableClock = object : com.abacus.core.application.LedgerClock {
            override fun now() = currentInstant
        }
        val composition = P3TestSupport.createIsolatedComposition(
            testName = "p5-auto-archive-unlock",
            clock = mutableClock,
            initialTheme = ThemeId.SYSTEM_NATIVE,
        )
        createdCompositions.add(composition)

        runBlocking {
            composition.bootstrapAndUnlock()
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-exp",
                name = "过期自动归档",
                amountCents = 10_000,
                startDate = LedgerDate(2026, 9, 1),
                endDate = LedgerDate(2026, 9, 30),
            )
            P3TestSupport.seedExpense(
                composition = composition,
                id = "e-used",
                amountCents = 2_500,
                occurredAt = instantOn(2026, 9, 10),
                budgetIds = listOf("b-exp"),
                note = "部分消费",
            )
            assertEquals(Money.ZERO, composition.queryService.savingsOverview().savings.balance)

            // Lock, advance past end_date (Oct 5), and unlock -> automatic archiving runs cleanly
            composition.lock()
            currentInstant = instantOn(2026, 10, 5)
            composition.bootstrapAndUnlock()

            assertEquals(Money(7_500L), composition.queryService.savingsOverview().savings.balance)
            assertEquals(1, composition.activeStoreForTest()!!.businessTableCounts()["budget_settlements"])

            // Re-lock and re-unlock -> idempotent (no double carryover)
            composition.lock()
            composition.bootstrapAndUnlock()
            assertEquals(Money(7_500L), composition.queryService.savingsOverview().savings.balance)
            assertEquals(1, composition.activeStoreForTest()!!.businessTableCounts()["budget_settlements"])
        }
    }
}
