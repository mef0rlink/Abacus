package com.abacus.app

import androidx.activity.ComponentActivity
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.app.navigation.AbacusAppRoot
import com.abacus.app.navigation.AppRoute
import com.abacus.app.theme.MotionPolicy
import com.abacus.app.theme.ThemeId
import com.abacus.core.domain.LedgerDate
import java.time.Instant
import kotlin.math.abs
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P3AdaptiveThemeMotionTest {
    @get:Rule
    val composeRule = createAndroidComposeRule<ComponentActivity>()

    private val createdCompositions = mutableListOf<com.abacus.app.composition.AppComposition>()

    @After
    fun tearDown() {
        createdCompositions.forEach { it.close() }
        createdCompositions.clear()
    }

    private fun seededComposition(name: String): com.abacus.app.composition.AppComposition {
        val composition = P3TestSupport.createIsolatedComposition(name)
        createdCompositions.add(composition)
        runBlocking {
            composition.bootstrapAndUnlock()
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-demo-1",
                name = "长期日常预算",
                amountCents = 800_000,
                startDate = LedgerDate(2026, 8, 27),
                endDate = LedgerDate(2027, 1, 8),
            )
            P3TestSupport.seedBudget(
                composition = composition,
                id = "b-demo-2",
                name = "餐饮预算",
                amountCents = 300_000,
                startDate = LedgerDate(2026, 9, 1),
                endDate = LedgerDate(2026, 9, 30),
            )
            P3TestSupport.seedExpense(
                composition = composition,
                id = "e-demo-1",
                amountCents = 3_800,
                occurredAt = Instant.parse("2026-09-22T04:30:00Z"),
                budgetIds = listOf("b-demo-1", "b-demo-2"),
                note = "工作日午餐",
            )
            P3TestSupport.seedExpense(
                composition = composition,
                id = "e-demo-2",
                amountCents = 12_000,
                occurredAt = Instant.parse("2026-09-21T01:15:00Z"),
                budgetIds = listOf("b-demo-1"),
                note = "地铁月票",
            )
            composition.refreshAll()
        }
        return composition
    }

    @Test
    fun adaptiveLayoutsRenderWithoutClippingOrOverlapOnPhoneAndTabletAndCaptureScreenshots() {
        val composition = seededComposition("adaptive")
        var widthDp by mutableIntStateOf(411)
        var heightDp by mutableIntStateOf(914)

        composeRule.setContent {
            P3TestSupport.ScaledViewport(widthDp = widthDp, heightDp = heightDp) {
                AbacusAppRoot(composition = composition, autoBootstrap = false)
            }
        }
        composeRule.waitForIdle()

        // 1. Phone portrait (411x914): Bottom bar + FAB + drawer button, no rail
        composeRule.onNodeWithTag("shell.bottomBar").assertIsDisplayed()
        composeRule.onNodeWithTag("shell.fab").assertIsDisplayed()
        composeRule.onNodeWithTag("shell.drawerButton").assertIsDisplayed()
        assertEquals(0, composeRule.onAllNodesWithTag("shell.rail").fetchSemanticsNodes().size)
        assertBoundsWithinRootAndNonOverlapping(
            listOf("overview.todayExpense", "overview.monthExpense", "overview.savings"),
        )
        P3TestSupport.saveScreenshot(composeRule.onRoot(), "phone-portrait-system.png")

        // Switch theme to WarmLedger and capture screenshot
        composeRule.runOnUiThread { composition.setTheme(ThemeId.WARM_LEDGER) }
        composeRule.waitForIdle()
        P3TestSupport.saveScreenshot(composeRule.onRoot(), "phone-portrait-warm.png")

        // Switch theme to DarkData and capture screenshot
        composeRule.runOnUiThread { composition.setTheme(ThemeId.DARK_DATA) }
        composeRule.waitForIdle()
        P3TestSupport.saveScreenshot(composeRule.onRoot(), "phone-portrait-dark.png")

        // 2. Compact phone (360x640): still no clipping or overlap
        composeRule.runOnUiThread {
            composition.setTheme(ThemeId.WARM_LEDGER)
            widthDp = 360
            heightDp = 640
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("shell.bottomBar").assertIsDisplayed()
        assertBoundsWithinRootAndNonOverlapping(
            listOf("overview.todayExpense", "overview.monthExpense", "overview.savings"),
        )
        P3TestSupport.saveScreenshot(composeRule.onRoot(), "phone-compact-warm.png")

        // 3. Tablet landscape (1280x800): NavigationRail shown, no bottomBar
        composeRule.runOnUiThread {
            composition.setTheme(ThemeId.SYSTEM_NATIVE)
            widthDp = 1280
            heightDp = 800
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("shell.rail").assertIsDisplayed()
        composeRule.onNodeWithTag("shell.fab").assertIsDisplayed()
        assertEquals(0, composeRule.onAllNodesWithTag("shell.bottomBar").fetchSemanticsNodes().size)
        assertBoundsWithinRootAndNonOverlapping(
            listOf("overview.todayExpense", "overview.monthExpense", "overview.savings"),
        )
        P3TestSupport.saveScreenshot(composeRule.onRoot(), "tablet-landscape-system.png")
    }

    @Test
    fun switchingThreeThemesPreservesIdenticalLayoutBounds() {
        val composition = seededComposition("themeLayout")
        composeRule.setContent {
            P3TestSupport.ScaledViewport(widthDp = 411, heightDp = 914) {
                AbacusAppRoot(composition = composition, autoBootstrap = false, systemDarkOverride = false)
            }
        }
        composeRule.waitForIdle()

        val trackedTags = listOf(
            "overview.addEntry",
            "overview.todayExpense",
            "overview.monthExpense",
            "overview.savings",
            "overview.chart",
            "shell.bottomBar",
            "shell.fab",
        )

        val systemBounds = trackedTags.associateWith { tag ->
            composeRule.onNodeWithTag(tag).fetchSemanticsNode().boundsInRoot
        }

        for (nextTheme in listOf(ThemeId.WARM_LEDGER, ThemeId.DARK_DATA)) {
            composeRule.runOnUiThread { composition.setTheme(nextTheme) }
            composeRule.waitForIdle()
            for (tag in trackedTags) {
                val actual = composeRule.onNodeWithTag(tag).fetchSemanticsNode().boundsInRoot
                val expected = systemBounds.getValue(tag)
                assertTrue(
                    "Theme $nextTheme changed bounds for $tag: expected=$expected actual=$actual",
                    boundsClose(expected, actual),
                )
            }
        }
    }

    @Test
    fun rapidRouteSwitchingIsInterruptibleAndZeroAnimatorScaleDegradesMotion() {
        val reduced = MotionPolicy(animatorDurationScale = 0f)
        assertTrue(reduced.reduceMotion)
        assertFalse(reduced.allowsTranslation)
        assertEquals(0, reduced.horizontalOffsetDp)
        assertTrue(reduced.pageDurationMs <= 120)

        val composition = seededComposition("motionInterrupt")
        var motionPolicy by mutableStateOf(MotionPolicy(animatorDurationScale = 1f))

        composeRule.setContent {
            P3TestSupport.ScaledViewport(widthDp = 411, heightDp = 914) {
                AbacusAppRoot(
                    composition = composition,
                    motionPolicyOverride = motionPolicy,
                    autoBootstrap = false,
                )
            }
        }
        composeRule.waitForIdle()

        // Rapid consecutive navigation interrupts mid-flight without locking input
        composeRule.onNodeWithTag("nav.tab.ledger").performClick()
        composeRule.onNodeWithTag("nav.tab.budgets").performClick()
        composeRule.onNodeWithTag("nav.tab.overview").performClick()
        composeRule.onNodeWithTag("nav.tab.ledger").performClick()

        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("ledger.content").fetchSemanticsNodes().isNotEmpty()
        }
        assertEquals(AppRoute.LEDGER, composition.navigationCoordinator.state.value.currentRoute)

        // Apply ANIMATOR_DURATION_SCALE = 0f degradation and navigate cleanly
        composeRule.runOnUiThread {
            motionPolicy = MotionPolicy(animatorDurationScale = 0f)
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("nav.tab.budgets").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("budgets.content").fetchSemanticsNodes().isNotEmpty()
        }
        assertEquals(AppRoute.BUDGETS, composition.navigationCoordinator.state.value.currentRoute)
    }

    private fun assertBoundsWithinRootAndNonOverlapping(tags: List<String>) {
        val rootBounds = composeRule.onRoot().fetchSemanticsNode().boundsInRoot
        val boxes = tags.map { tag ->
            val node = composeRule.onNodeWithTag(tag).fetchSemanticsNode()
            val rect = node.boundsInRoot
            assertTrue("Node $tag has empty size: $rect", rect.width > 0f && rect.height > 0f)
            assertTrue(
                "Node $tag exceeds root bounds ($rootBounds): $rect",
                rect.left >= rootBounds.left - 1f &&
                    rect.top >= rootBounds.top - 1f &&
                    rect.right <= rootBounds.right + 1f &&
                    rect.bottom <= rootBounds.bottom + 1f,
            )
            tag to rect
        }

        for (i in boxes.indices) {
            for (j in i + 1 until boxes.size) {
                val (tagA, a) = boxes[i]
                val (tagB, b) = boxes[j]
                val overlaps = a.left < b.right - 1f &&
                    a.right > b.left + 1f &&
                    a.top < b.bottom - 1f &&
                    a.bottom > b.top + 1f
                assertFalse("Nodes $tagA ($a) and $tagB ($b) overlap", overlaps)
            }
        }
    }

    private fun boundsClose(a: Rect, b: Rect, tolerancePx: Float = 2f): Boolean =
        abs(a.left - b.left) <= tolerancePx &&
            abs(a.top - b.top) <= tolerancePx &&
            abs(a.right - b.right) <= tolerancePx &&
            abs(a.bottom - b.bottom) <= tolerancePx
}
