package com.abacus.app

import android.os.SystemClock
import android.view.WindowManager
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.printToString
import androidx.lifecycle.Lifecycle
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.abacus.app.android.QuickEntryActivity
import com.abacus.app.composition.AbacusApplication
import com.abacus.app.composition.AppComposition
import com.abacus.app.composition.AppPhase
import com.abacus.app.composition.InMemoryThemePreferenceStore
import com.abacus.app.theme.ThemeId
import com.abacus.core.application.FixtureContract
import com.abacus.core.application.SecurityServiceException
import com.abacus.core.domain.Money
import com.abacus.data.crypto.LocalCredentialStore
import com.abacus.data.crypto.Pbkdf2Parameters
import com.abacus.data.crypto.wipe
import java.io.File
import java.util.UUID
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P7QuickEntryActivityTest {
    @get:Rule
    val composeRule = createEmptyComposeRule()

    private val createdCompositions = mutableListOf<AppComposition>()
    private val createdDirs = mutableListOf<File>()

    @After
    fun tearDown() {
        createdCompositions.forEach { runCatching { it.close() } }
        createdCompositions.clear()
        createdDirs.forEach { runCatching { it.deleteRecursively() } }
        createdDirs.clear()
    }

    private class ScriptedBiometricCredentialStore(
        var failRemaining: Int = 3,
    ) : LocalCredentialStore {
        private val secrets = HashMap<String, ByteArray>()
        private val bioKeys = HashMap<String, ByteArray>()
        var attempts = 0

        override val biometricAvailable: Boolean = true

        override fun isBiometricEnrolled(generationId: String): Boolean = generationId in bioKeys

        override suspend fun bindBiometric(dek: ByteArray, generationId: String) {
            bioKeys[generationId] = dek.copyOf()
        }

        override suspend fun unlockBiometric(generationId: String): ByteArray {
            attempts += 1
            if (failRemaining > 0) {
                failRemaining -= 1
                throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_AUTHENTICATION_FAILED)
            }
            return bioKeys[generationId]?.copyOf()
                ?: throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE)
        }

        override fun removeBiometricKey(generationId: String) {
            bioKeys.remove(generationId)?.wipe()
        }

        override fun removeGeneration(generationId: String) {
            removeBiometricKey(generationId)
            secrets.remove("automatic-$generationId")?.wipe()
        }

        override fun invalidate() = Unit

        override fun storeProtectedSecret(account: String, secret: ByteArray?) {
            secrets.remove(account)?.wipe()
            if (secret != null) secrets[account] = secret.copyOf()
        }

        override fun loadProtectedSecret(account: String): ByteArray? = secrets[account]?.copyOf()
    }

    @Test
    fun quickEntryActivityEnforcesFlagSecureThreeTryFallbackAndSavesEntry() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val app = context.applicationContext as AbacusApplication
        val dir = File(context.filesDir, "p7-quick-act-${UUID.randomUUID()}").apply {
            mkdirs()
            createdDirs.add(this)
        }
        val creds = ScriptedBiometricCredentialStore(failRemaining = 3)
        val composition = AppComposition(
            ledgerDir = dir,
            clock = FixtureContract.fixedClock(),
            themePreferenceStore = InMemoryThemePreferenceStore(ThemeId.DARK_DATA),
            credentialStore = creds,
            pbkdf2IterationsOverride = Pbkdf2Parameters.MINIMUM_ITERATIONS,
        )
        createdCompositions.add(composition)
        val recovery = composition.generateRecoveryKeyFormatted()
        runBlocking {
            composition.createSecureLedger(password = "P7-quick-pass", recoveryFormatted = recovery)
            composition.lock(automaticUnlock = true)
        }

        app.setCompositionForTesting(composition)
        var scenario: ActivityScenario<QuickEntryActivity>? = null
        try {
            scenario = ActivityScenario.launch(QuickEntryActivity::class.java)
            waitUntil(10_000) { composition.phase.value == AppPhase.LOCKED }
            // Biometrics fail 3 times -> IMP-002 / IMP-005 auto-falls back to password and focuses field
            composeRule.waitUntil(10_000) {
                composeRule.onAllNodesWithTag("unlock.password").fetchSemanticsNodes().isNotEmpty()
            }
            assertEquals(3, creds.attempts)
            assertEquals(0, composeRule.onAllNodesWithTag("quickEntry.root").fetchSemanticsNodes().size)
            scenario.onActivity { act ->
                val secure = (act.window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE) != 0
                assertTrue("Locked QuickEntryActivity must have FLAG_SECURE", secure)
            }
            composeRule.onNodeWithTag("unlock.password").assertIsFocused()
            P3TestSupport.saveScreenshot(composeRule.onRoot(), "p7-quick-entry-locked.png")

            // Unlock with password
            composeRule.onNodeWithTag("unlock.password").performScrollTo().performTextInput("P7-quick-pass")
            composeRule.onNodeWithTag("unlock.submit").performScrollTo().performClick()

            try {
                composeRule.waitUntil(15_000) {
                    composeRule.onAllNodesWithTag("quickEntry.root").fetchSemanticsNodes().isNotEmpty()
                }
            } catch (t: Throwable) {
                val tree = runCatching { composeRule.onRoot().printToString() }.getOrElse { it.toString() }
                throw AssertionError(
                    "quickEntry.root not shown; phase=${composition.phase.value}, scenario=${scenario.state}, authError=${composition.authError.value}, startupError=${composition.startupError.value}, tree=$tree",
                    t,
                )
            }
            waitUntilFlagSecure(scenario, expected = false)
            P3TestSupport.saveScreenshot(composeRule.onRoot(), "p7-quick-entry-unlocked.png")

            composeRule.onNodeWithTag("quickEntry.amount").performScrollTo().performTextInput("28.50")
            composeRule.onNodeWithTag("quickEntry.note").performScrollTo().performTextInput("咖啡")
            composeRule.onNodeWithTag("quickEntry.save").performScrollTo().performClick()

            waitUntil(10_000) {
                runBlocking {
                    composition.coordinator.transactions().any { it.amount == Money(2_850L) && it.note == "咖啡" }
                }
            }

            // Re-open locked QuickEntryActivity and verify backgrounding sets FLAG_SECURE
            scenario.close()
            scenario = null
            runBlocking { composition.lock(automaticUnlock = false) }
            scenario = ActivityScenario.launch(QuickEntryActivity::class.java)
            waitUntilFlagSecure(scenario, expected = true)
            scenario.moveToState(Lifecycle.State.STARTED)
            waitUntilFlagSecure(scenario, expected = true)
        } finally {
            runCatching { scenario?.close() }
            app.setCompositionForTesting(null)
        }
    }

    private fun waitUntil(timeoutMillis: Long, predicate: () -> Boolean) {
        val deadline = SystemClock.uptimeMillis() + timeoutMillis
        while (SystemClock.uptimeMillis() < deadline) {
            if (predicate()) return
            SystemClock.sleep(50L)
        }
        assertTrue("Timed out after ${timeoutMillis}ms", predicate())
    }

    private fun waitUntilFlagSecure(
        scenario: ActivityScenario<QuickEntryActivity>,
        expected: Boolean,
        timeoutMillis: Long = 10_000L,
    ) {
        val deadline = SystemClock.uptimeMillis() + timeoutMillis
        var lastObserved: Boolean? = null
        while (SystemClock.uptimeMillis() < deadline) {
            var current = false
            scenario.onActivity { activity ->
                current = (activity.window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE) != 0
            }
            lastObserved = current
            if (current == expected) return
            SystemClock.sleep(50L)
        }
        assertEquals("Timed out waiting for FLAG_SECURE=$expected", expected, lastObserved)
    }
}
