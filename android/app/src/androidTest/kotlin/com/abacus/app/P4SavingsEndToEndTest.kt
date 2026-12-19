package com.abacus.app

import android.graphics.Bitmap
import androidx.activity.ComponentActivity
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.captureToImage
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
import com.abacus.core.application.LedgerPoolIds
import com.abacus.core.application.UserConfirmation
import com.abacus.core.domain.IncomeAllocationTarget
import com.abacus.core.domain.IncomeCommand
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import com.abacus.core.domain.TransferCommand
import java.io.File
import java.io.FileOutputStream
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P4SavingsEndToEndTest {
    @get:Rule
    val composeRule = createAndroidComposeRule<ComponentActivity>()

    private val createdCompositions = mutableListOf<AppComposition>()

    @After
    fun tearDown() {
        createdCompositions.forEach { it.close() }
        createdCompositions.clear()
    }

    private fun mountComposition(
        name: String,
        theme: ThemeId = ThemeId.SYSTEM_NATIVE,
        setContentDirectly: Boolean = true,
    ): AppComposition {
        val composition = P3TestSupport.createIsolatedComposition(name, initialTheme = theme)
        createdCompositions.add(composition)
        runBlocking {
            composition.bootstrapAndUnlock()
        }
        if (setContentDirectly) {
            composeRule.setContent {
                AbacusAppRoot(composition = composition, autoBootstrap = false)
            }
            composeRule.waitForIdle()
        }
        return composition
    }

    private fun saveP4Screenshot(node: SemanticsNodeInteraction, fileName: String) {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val outDir = File(context.getExternalFilesDir(null) ?: context.filesDir, "p4-screenshots")
        outDir.mkdirs()
        val outFile = File(outDir, fileName)
        val bitmap = node.captureToImage().asAndroidBitmap()
        FileOutputStream(outFile).use { fos ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, fos)
        }
        runCatching {
            val uiAuto = instrumentation.uiAutomation
            android.os.ParcelFileDescriptor.AutoCloseInputStream(
                uiAuto.executeShellCommand("mkdir -p /data/local/tmp/abacus-p4-screenshots"),
            ).use { it.readBytes() }
            android.os.ParcelFileDescriptor.AutoCloseInputStream(
                uiAuto.executeShellCommand("cp ${outFile.absolutePath} /data/local/tmp/abacus-p4-screenshots/$fileName"),
            ).use { it.readBytes() }
        }
    }

    @Test
    fun overviewSavingsCardNavigatesAndTransferUpdatesBalancesWithoutChangingStatistics() {
        val composition = mountComposition("p4-transfer-e2e")
        val now = composition.clock.now()
        runBlocking {
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-food",
                name = "餐饮预算",
                amountCents = 50_000,
                startDate = LedgerDate(2026, 9, 1),
                endDate = LedgerDate(2026, 9, 30),
            )
            val inc = composition.coordinator.prepare(
                LedgerCommand.RecordIncome(
                    IncomeCommand(
                        id = "inc-1",
                        amount = Money(30_000),
                        occurredAt = now,
                        recordedAt = now,
                        allocations = listOf(
                            IncomeAllocationTarget(LedgerPoolIds.SAVINGS, Money(20_000)),
                            IncomeAllocationTarget(LedgerPoolIds.UNALLOCATED, Money(10_000)),
                        ),
                    ),
                ),
            )
            composition.coordinator.commit(inc)
            P3TestSupport.seedExpense(
                composition = composition,
                id = "exp-1",
                amountCents = 5_000,
                occurredAt = now,
                budgetIds = listOf("b-food"),
                note = "午餐",
            )
            composition.refreshAll()
        }
        composeRule.waitForIdle()

        // Tap Overview savings card directly -> navigates to Savings screen.
        composeRule.onNodeWithTag("overview.savings").assertTextContains("¥200.00", substring = true)
        composeRule.onNodeWithTag("overview.savings").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("savings.content").fetchSemanticsNodes().isNotEmpty()
        }

        composeRule.onNodeWithTag("savings.balance").assertTextContains("¥200.00", substring = true)
        composeRule.onNodeWithTag("savings.unallocated").assertTextContains("¥100.00", substring = true)

        // Over-balance transfer must fail and leave committed balances untouched.
        composeRule.onNodeWithTag("savings.transfer.source.${LedgerPoolIds.SAVINGS}").performScrollTo().performClick()
        composeRule.onNodeWithTag("savings.transfer.destination.${LedgerPoolIds.UNALLOCATED}").performScrollTo().performClick()
        composeRule.onNodeWithTag("savings.transfer.amount").performScrollTo().performTextInput("300.00")
        composeRule.onNodeWithTag("savings.transfer.submit").performScrollTo().performClick()

        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("savings.error").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("savings.balance").assertTextContains("¥200.00", substring = true)
        composeRule.onNodeWithTag("savings.unallocated").assertTextContains("¥100.00", substring = true)

        // Valid transfer 80.00 savings -> unallocated.
        composeRule.onNodeWithTag("savings.transfer.amount").performScrollTo().performTextClearance()
        composeRule.onNodeWithTag("savings.transfer.amount").performScrollTo().performTextInput("80.00")
        composeRule.onNodeWithTag("savings.transfer.submit").performScrollTo().performClick()

        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("savings.success").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("savings.balance").assertTextContains("¥120.00", substring = true)
        composeRule.onNodeWithTag("savings.unallocated").assertTextContains("¥180.00", substring = true)
        composeRule.onNodeWithTag("savings.list").performScrollToKey("fundFlowsCard")
        composeRule.onNodeWithTag("savings.flows.card").assertIsDisplayed()

        // Navigate back to Overview -> month expense remains ¥50.00 (transfer does not enter statistics).
        composeRule.onNodeWithTag("nav.tab.overview").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("overview.monthExpense").assertTextContains("¥50.00", substring = true)
        composeRule.onNodeWithTag("overview.savings").assertTextContains("¥120.00", substring = true)

        assertEquals(
            0,
            runBlocking { composition.activeStoreForTest()!!.businessTableCounts()["budget_settlements"] },
        )
    }

    @Test
    fun explicitAlternativeRecoveryDialogCommitsAtomicRepaymentAndLockClearsDrafts() {
        val composition = mountComposition("p4-recovery-e2e")
        val now = composition.clock.now()
        runBlocking {
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-a",
                name = "旅游预算",
                amountCents = 10_000,
                startDate = LedgerDate(2026, 9, 1),
                endDate = LedgerDate(2026, 9, 30),
            )
            // Transfer 100.00 from b-a -> savings
            composition.coordinator.commit(
                composition.coordinator.prepare(
                    LedgerCommand.Transfer(
                        TransferCommand("tx-1", Money(10_000), now, now, "pool-budget-b-a", LedgerPoolIds.SAVINGS),
                    ),
                ),
            )
            // Income 80.00 -> unallocated
            composition.coordinator.commit(
                composition.coordinator.prepare(
                    LedgerCommand.RecordIncome(
                        IncomeCommand(
                            "inc-alt",
                            Money(8_000),
                            now,
                            now,
                            allocations = listOf(IncomeAllocationTarget(LedgerPoolIds.UNALLOCATED, Money(8_000))),
                        ),
                    ),
                ),
            )
            // Overdraft expense 60.00 on b-a -> 60.00 unresolved gap
            val exp = composition.coordinator.prepare(
                LedgerCommand.RecordExpense(
                    com.abacus.core.domain.ExpenseCommand("exp-gap", Money(6_000), now, now, budgetIds = listOf("b-a")),
                ),
            )
            composition.coordinator.commit(exp, UserConfirmation.CONFIRMED)
            composition.refreshAll()
        }
        composeRule.waitForIdle()

        // Navigate to Savings via drawer
        composeRule.onNodeWithTag("shell.drawerButton").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("nav.drawer.savings").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("savings.content").fetchSemanticsNodes().isNotEmpty()
        }

        val option = runBlocking { composition.queryService.savingsOverview().recoveryOptions.single() }
        val sameSourceLot = option.candidates.single()
        val altLot = option.alternativeSources.first { it.poolId == LedgerPoolIds.UNALLOCATED }

        composeRule.onNodeWithTag("savings.list").performScrollToKey("recoveryCard")
        composeRule.onNodeWithTag("savings.recovery.open.${option.key}").performScrollTo().performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("savings.recovery.dialog").fetchSemanticsNodes().isNotEmpty()
        }

        // Defaults to empty (¥0.00) and submit disabled
        composeRule.onNodeWithTag("savings.recovery.selectedTotal").assertTextContains("¥0.00", substring = true)
        composeRule.onNodeWithTag("savings.recovery.submit").assertIsNotEnabled()

        // Partial amount (20.00) still disabled
        composeRule.onNodeWithTag("savings.recovery.alternative.amount.${altLot.lotId}")
            .performScrollTo()
            .performTextInput("20.00")
        composeRule.onNodeWithTag("savings.recovery.selectedTotal").assertTextContains("¥20.00", substring = true)
        composeRule.onNodeWithTag("savings.recovery.submit").assertIsNotEnabled()

        // Add remaining 40.00 from same-source -> total ¥60.00 enables submit
        composeRule.onNodeWithTag("savings.recovery.candidate.amount.${sameSourceLot.lotId}")
            .performScrollTo()
            .performTextInput("40.00")
        composeRule.onNodeWithTag("savings.recovery.selectedTotal").assertTextContains("¥60.00", substring = true)
        composeRule.onNodeWithTag("savings.recovery.submit").assertIsEnabled().performClick()

        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("savings.recovery.dialog").fetchSemanticsNodes().isEmpty()
        }
        composeRule.onNodeWithTag("savings.list").performScrollToKey("recoveryCard")
        composeRule.onNodeWithTag("savings.recovery.empty").assertIsDisplayed()
        composeRule.onNodeWithTag("savings.list").performScrollToKey("statCards")
        composeRule.onNodeWithTag("savings.balance").assertTextContains("¥60.00", substring = true)
        composeRule.onNodeWithTag("savings.unallocated").assertTextContains("¥60.00", substring = true)
        assertEquals(
            Money.ZERO,
            runBlocking { composition.coordinator.budgetBalances().first { it.budgetId == "b-a" }.remaining },
        )

        // Lock clears transfer draft and renders locked state
        composeRule.onNodeWithTag("savings.list").performScrollToKey("transferCard")
        composeRule.onNodeWithTag("savings.transfer.amount").performScrollTo().performTextInput("12.34")
        composeRule.runOnUiThread { composition.lock() }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("savings.locked").fetchSemanticsNodes().isNotEmpty()
        }
        assertTrue(composition.session.isLocked.value)
        assertEquals("", composition.savingsViewModel.transferAmountText.value)
    }

    @Test
    fun savingsScreenRendersCleanlyAcrossThemesAndLayoutsAndCapturesScreenshots() {
        val composition = mountComposition("p4-screenshots", theme = ThemeId.WARM_LEDGER, setContentDirectly = false)
        val now = composition.clock.now()
        runBlocking {
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-trip",
                name = "旅行预算",
                amountCents = 20_000,
                startDate = LedgerDate(2026, 9, 1),
                endDate = LedgerDate(2026, 9, 30),
            )
            composition.coordinator.commit(
                composition.coordinator.prepare(
                    LedgerCommand.Transfer(
                        TransferCommand("tx-seed", Money(12_000), now, now, "pool-budget-b-trip", LedgerPoolIds.SAVINGS),
                    ),
                ),
            )
            composition.coordinator.commit(
                composition.coordinator.prepare(
                    LedgerCommand.RecordIncome(
                        IncomeCommand(
                            "inc-seed",
                            Money(15_000),
                            now,
                            now,
                            allocations = listOf(IncomeAllocationTarget(LedgerPoolIds.UNALLOCATED, Money(15_000))),
                        ),
                    ),
                ),
            )
            val exp = composition.coordinator.prepare(
                LedgerCommand.RecordExpense(
                    com.abacus.core.domain.ExpenseCommand("exp-s", Money(10_000), now, now, budgetIds = listOf("b-trip")),
                ),
            )
            composition.coordinator.commit(exp, UserConfirmation.CONFIRMED)
            composition.navigationCoordinator.navigateTo(AppRoute.SAVINGS)
            composition.refreshAll()
        }

        var viewportWidth by mutableIntStateOf(411)
        var viewportHeight by mutableIntStateOf(914)

        composeRule.setContent {
            P3TestSupport.ScaledViewport(
                widthDp = viewportWidth,
                heightDp = viewportHeight,
            ) {
                AbacusAppRoot(
                    composition = composition,
                    motionPolicyOverride = MotionPolicy.Reduced,
                    systemDarkOverride = false,
                    autoBootstrap = false,
                )
            }
        }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("savings.content").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("savings.balance").assertIsDisplayed()
        composeRule.onNodeWithTag("savings.unallocated").assertIsDisplayed()
        assertNonOverlapping(listOf("savings.balance", "savings.unallocated"))
        saveP4Screenshot(composeRule.onRoot(), "phone-savings-warm.png")

        composeRule.runOnUiThread { composition.setTheme(ThemeId.DARK_DATA) }
        composeRule.waitForIdle()
        saveP4Screenshot(composeRule.onRoot(), "phone-savings-dark.png")

        composeRule.runOnUiThread {
            composition.setTheme(ThemeId.SYSTEM_NATIVE)
            viewportWidth = 1280
            viewportHeight = 800
        }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("shell.rail").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("savings.balance").assertIsDisplayed()
        composeRule.onNodeWithTag("savings.unallocated").assertIsDisplayed()
        assertNonOverlapping(listOf("savings.balance", "savings.unallocated"))
        saveP4Screenshot(composeRule.onRoot(), "tablet-savings-system.png")
    }

    private fun assertNonOverlapping(tags: List<String>) {
        val rects = tags.map { composeRule.onNodeWithTag(it).fetchSemanticsNode().boundsInRoot }
        for (rect in rects) {
            assertTrue("Expected positive width and height for $rect", rect.width > 0f && rect.height > 0f)
        }
        for (i in rects.indices) {
            for (j in i + 1 until rects.size) {
                assertTrue(
                    "Nodes ${tags[i]} and ${tags[j]} overlap: ${rects[i]} vs ${rects[j]}",
                    !rects[i].overlaps(rects[j]),
                )
            }
        }
    }
}
