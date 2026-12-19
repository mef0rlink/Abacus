package com.abacus.app

import android.os.ParcelFileDescriptor
import android.os.SystemClock
import androidx.activity.ComponentActivity
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextClearance
import androidx.compose.ui.test.performTextInput
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.abacus.app.composition.AppComposition
import com.abacus.app.composition.AppLifecycleMonitor
import com.abacus.app.composition.AppPhase
import com.abacus.app.composition.InMemoryThemePreferenceStore
import com.abacus.app.navigation.AbacusAppRoot
import com.abacus.app.navigation.AppRoute
import com.abacus.app.theme.MotionPolicy
import com.abacus.app.theme.ThemeId
import com.abacus.core.application.AutoLockInterval
import com.abacus.core.application.FixtureContract
import com.abacus.core.application.SecurityServiceException
import com.abacus.core.application.SecuritySettings
import com.abacus.data.crypto.KeyEnvelope
import com.abacus.data.crypto.LocalCredentialStore
import com.abacus.data.crypto.Pbkdf2Parameters
import com.abacus.data.crypto.wipe
import java.io.File
import java.util.UUID
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P6SecurityEndToEndTest {
    @get:Rule
    val composeRule = createAndroidComposeRule<ComponentActivity>()

    private val createdCompositions = mutableListOf<AppComposition>()
    private val dirCounter = AtomicInteger(0)

    @After
    fun tearDown() {
        createdCompositions.forEach { it.close() }
        createdCompositions.clear()
    }

    private class FakeCredentialStore(
        override var biometricAvailable: Boolean = true,
    ) : LocalCredentialStore {
        val biometricKeys = HashMap<String, ByteArray>()
        val enrolled = HashSet<String>()
        val secrets = HashMap<String, ByteArray>()
        var failBiometricAttemptsRemaining: Int = 0
        var biometricRequests: Int = 0
        var invalidatedCount: Int = 0

        override fun isBiometricEnrolled(generationId: String): Boolean =
            generationId in enrolled

        override suspend fun bindBiometric(dek: ByteArray, generationId: String) {
            biometricKeys[generationId] = dek.copyOf()
            enrolled.add(generationId)
        }

        override suspend fun unlockBiometric(generationId: String): ByteArray {
            biometricRequests += 1
            if (failBiometricAttemptsRemaining > 0) {
                failBiometricAttemptsRemaining -= 1
                throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_AUTHENTICATION_FAILED)
            }
            val stored = biometricKeys[generationId]
                ?: throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE)
            return stored.copyOf()
        }

        override fun removeBiometricKey(generationId: String) {
            biometricKeys.remove(generationId)?.wipe()
        }

        override fun removeGeneration(generationId: String) {
            removeBiometricKey(generationId)
            enrolled.remove(generationId)
            secrets.remove("automatic-$generationId")?.wipe()
        }

        override fun invalidate() {
            invalidatedCount += 1
        }

        override fun storeProtectedSecret(account: String, secret: ByteArray?) {
            if (secret == null) {
                secrets.remove(account)?.wipe()
            } else {
                secrets[account] = secret.copyOf()
            }
        }

        override fun loadProtectedSecret(account: String): ByteArray? =
            secrets[account]?.copyOf()
    }

    private fun newLedgerDir(name: String): File {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val dir = File(
            context.filesDir,
            "p6-ui-$name-${dirCounter.incrementAndGet()}-${UUID.randomUUID()}",
        )
        if (dir.exists()) dir.deleteRecursively()
        dir.mkdirs()
        return dir
    }

    private fun createSecureComposition(
        dir: File,
        credentials: LocalCredentialStore,
        initialTheme: ThemeId = ThemeId.SYSTEM_NATIVE,
        lifecycleMonitor: AppLifecycleMonitor? = null,
    ): AppComposition {
        val comp = AppComposition(
            ledgerDir = dir,
            clock = FixtureContract.fixedClock(),
            themePreferenceStore = InMemoryThemePreferenceStore(initialTheme),
            credentialStore = credentials,
            lifecycleMonitor = lifecycleMonitor,
            pbkdf2IterationsOverride = Pbkdf2Parameters.MINIMUM_ITERATIONS,
        )
        createdCompositions.add(comp)
        return comp
    }

    private fun waitForTag(tag: String, timeoutMillis: Long = 10_000L) {
        composeRule.waitUntil(timeoutMillis = timeoutMillis) {
            composeRule.onAllNodesWithTag(tag).fetchSemanticsNodes().isNotEmpty()
        }
    }

    private fun waitUntilGone(tag: String, timeoutMillis: Long = 10_000L) {
        composeRule.waitUntil(timeoutMillis = timeoutMillis) {
            composeRule.onAllNodesWithTag(tag).fetchSemanticsNodes().isEmpty()
        }
    }

    private fun saveP6Screenshot(fileName: String) {
        val outFile = P3TestSupport.saveScreenshot(composeRule.onRoot(), fileName)
        runCatching {
            val uiAuto = InstrumentationRegistry.getInstrumentation().uiAutomation
            ParcelFileDescriptor.AutoCloseInputStream(
                uiAuto.executeShellCommand("mkdir -p /data/local/tmp/abacus-p6-screenshots"),
            ).use { it.readBytes() }
            ParcelFileDescriptor.AutoCloseInputStream(
                uiAuto.executeShellCommand("cp ${outFile.absolutePath} /data/local/tmp/abacus-p6-screenshots/$fileName"),
            ).use { it.readBytes() }
        }
    }

    @Test
    fun onboardingRequiresRecoveryConfirmationAndSupportsThreePathUnlockAndAutoRelock() {
        val dir = newLedgerDir("onboarding-unlock")
        val credentials = FakeCredentialStore(biometricAvailable = true)
        var monitorRef: AppLifecycleMonitor? = null
        var compositionRef: AppComposition? = null
        val monitor = AppLifecycleMonitor {
            compositionRef?.lock(automaticUnlock = true)
        }
        monitorRef = monitor
        val composition = createSecureComposition(
            dir = dir,
            credentials = credentials,
            lifecycleMonitor = monitor,
        )
        compositionRef = composition

        val isForegroundState = mutableStateOf(true)
        composeRule.setContent {
            val phase = composition.phase.value
            AbacusAppRoot(
                composition = composition,
                motionPolicyOverride = MotionPolicy.Reduced,
                autoBootstrap = true,
                useProductionSecurityBootstrap = true,
                isForeground = isForegroundState.value,
            )
        }

        // Step 1: Welcome
        waitForTag("setup.root")
        saveP6Screenshot("p6-onboarding-welcome.png")
        composeRule.onNodeWithTag("setup.next").performClick()

        // Step 2: Password (>= 8 chars & confirmation)
        waitForTag("setup.password")
        composeRule.onNodeWithTag("setup.next").assertIsNotEnabled()
        composeRule.onNodeWithTag("setup.password").performTextInput("P6-test-password")
        composeRule.onNodeWithTag("setup.confirm").performTextInput("P6-test-password")
        composeRule.onNodeWithTag("setup.next").performClick()

        // Step 3: Biometrics info
        composeRule.onNodeWithTag("setup.next").performClick()

        // Step 4: Recovery key mandatory confirmation
        waitForTag("security.recoveryKey")
        composeRule.onNodeWithTag("setup.next").assertIsNotEnabled()
        val recoveryNode = composeRule.onNodeWithTag("security.recoveryKey").fetchSemanticsNode()
        val recoveryText = recoveryNode.config[androidx.compose.ui.semantics.SemanticsProperties.Text]
            .joinToString("") { it.text }
        assertTrue(recoveryText.length >= 58)
        composeRule.onNodeWithTag("security.recoveryConfirmed").performClick()
        composeRule.onNodeWithTag("setup.next").performClick()

        // Step 5: Theme & reminder
        composeRule.onNodeWithTag("setup.theme.warmLedger").performScrollTo().performClick()
        composeRule.onNodeWithTag("setup.next").performClick()

        // Step 6: Optional first budget (skip)
        composeRule.onNodeWithTag("setup.next").performClick()

        // Step 7: Create ledger
        waitForTag("setup.create")
        composeRule.onNodeWithTag("setup.create").performClick()

        try {
            waitForTag("shell.lockButton", timeoutMillis = 15_000L)
        } catch (t: Throwable) {
            throw AssertionError(
                "Onboarding create did not reach READY: phase=${composition.phase.value}, authError=${composition.authError.value}, securityNotice=${composition.securityNotice.value}, hasSetupError=${composeRule.onAllNodesWithTag("setup.error").fetchSemanticsNodes().isNotEmpty()}",
                t,
            )
        }
        assertEquals(AppPhase.READY, composition.phase.value)
        assertEquals(10, runBlocking { composition.coordinator.categories() }.size)

        // Manual lock clears sensitive overview content & mounts LockScreen
        composeRule.onNodeWithTag("shell.lockButton").performClick()
        waitForTag("unlock.root")
        waitForTag("unlock.password")
        assertTrue(composeRule.onAllNodesWithTag("overview.todayExpense").fetchSemanticsNodes().isEmpty())
        saveP6Screenshot("p6-lock-warm.png")

        // Wrong password shows error
        composeRule.onNodeWithTag("unlock.password").performTextInput("wrong-password")
        composeRule.onNodeWithTag("unlock.submit").performScrollTo().performClick()
        waitForTag("unlock.error")

        // Correct password unlocks
        composeRule.onNodeWithTag("unlock.password").performScrollTo().performTextClearance()
        composeRule.onNodeWithTag("unlock.password").performTextInput("P6-test-password")
        composeRule.onNodeWithTag("unlock.submit").performScrollTo().performClick()
        try {
            waitForTag("shell.lockButton", timeoutMillis = 15_000L)
        } catch (t: Throwable) {
            throw AssertionError(
                "Password unlock did not reach READY: phase=${composition.phase.value}, authError=${composition.authError.value}, flow=${composition.unlockFlow.current}",
                t,
            )
        }

        // Recovery key unlock works independently
        composeRule.onNodeWithTag("shell.lockButton").performClick()
        waitForTag("unlock.mode.recovery")
        composeRule.onNodeWithTag("unlock.mode.recovery").performClick()
        composeRule.onNodeWithTag("unlock.recovery").performTextInput(recoveryText)
        composeRule.onNodeWithTag("unlock.submit").performScrollTo().performClick()
        waitForTag("shell.lockButton", timeoutMillis = 15_000L)

        // IMP-002 / IMP-005: Automatic biometric unlock, 3 consecutive failures -> fallback to focused password
        runBlocking {
            composition.saveSecuritySettings(
                composition.securitySettings.value.copy(autoLock = AutoLockInterval.IMMEDIATELY),
            )
        }
        credentials.failBiometricAttemptsRemaining = 3
        val requestsBefore = credentials.biometricRequests
        composeRule.runOnUiThread {
            isForegroundState.value = false
            monitorRef.setForeground(false)
        }
        waitForTag("unlock.root")
        assertEquals(requestsBefore, credentials.biometricRequests)
        assertTrue(composeRule.onAllNodesWithTag("unlock.password").fetchSemanticsNodes().isEmpty())

        composeRule.runOnUiThread {
            isForegroundState.value = true
            monitorRef.setForeground(true)
        }
        waitForTag("unlock.password", timeoutMillis = 10_000L)
        assertEquals(requestsBefore + 3, credentials.biometricRequests)
        composeRule.onNodeWithTag("unlock.password").assertIsFocused()

        // Valid biometric unlock via biometric button
        composeRule.onNodeWithTag("unlock.biometric").performScrollTo().performClick()
        waitForTag("shell.lockButton", timeoutMillis = 15_000L)

        // AutoLockInterval.NEVER stays unlocked on backgrounding, but screen-off ALWAYS locks
        runBlocking {
            composition.saveSecuritySettings(
                composition.securitySettings.value.copy(autoLock = AutoLockInterval.NEVER),
            )
        }
        composeRule.runOnUiThread {
            monitorRef.setForeground(false)
        }
        composeRule.waitForIdle()
        assertEquals(AppPhase.READY, composition.phase.value)

        // Invalidate biometric key before screen-off -> refuses biometric access and falls back cleanly
        credentials.biometricKeys.clear()
        composeRule.runOnUiThread {
            monitorRef.setForeground(true)
            monitorRef.onSystemScreenOff()
        }
        waitForTag("unlock.password", timeoutMillis = 10_000L)
        composeRule.onNodeWithTag("unlock.password").performScrollTo().performTextInput("P6-test-password")
        composeRule.onNodeWithTag("unlock.submit").performScrollTo().performClick()
        waitForTag("shell.lockButton", timeoutMillis = 15_000L)
    }

    @Test
    fun settingsLaunchAuthToggleAndScenarioHBackupRestoreCsv() {
        val dir = newLedgerDir("settings-h")
        val credentials = FakeCredentialStore(biometricAvailable = false)
        val composition = createSecureComposition(
            dir = dir,
            credentials = credentials,
            initialTheme = ThemeId.DARK_DATA,
        )

        val recovery = composition.generateRecoveryKeyFormatted()
        runBlocking {
            composition.createSecureLedger(
                password = "P6-settings-password",
                recoveryFormatted = recovery,
                initialSettings = SecuritySettings(appearanceTheme = ThemeId.DARK_DATA.wireName),
            )
            P3TestSupport.seedExpense(
                composition = composition,
                id = "e-p6",
                amountCents = 4_200L,
                occurredAt = composition.clock.now(),
                budgetIds = emptyList(),
                note = "P6设置页导出样本",
            )
            composition.navigationCoordinator.navigateTo(AppRoute.SETTINGS)
            composition.refreshAll()
        }

        composeRule.setContent {
            AbacusAppRoot(
                composition = composition,
                motionPolicyOverride = MotionPolicy.Reduced,
                autoBootstrap = false,
                useProductionSecurityBootstrap = true,
            )
        }

        waitForTag("settings.root")
        assertEquals(ThemeId.DARK_DATA, composition.themeId.value)
        saveP6Screenshot("p6-settings-dark.png")

        // Toggle requireAuthenticationAtLaunch OFF and verify cold relaunch auto-unlocks
        composeRule.onNodeWithTag("settings.launchAuthentication").performScrollTo().performClick()
        composeRule.onNodeWithTag("settings.saveLock").performScrollTo().performClick()
        waitForTag("settings.status")
        assertFalse(composition.securitySettings.value.requireAuthenticationAtLaunch)
        assertTrue(credentials.secrets.keys.any { it.startsWith("automatic-") })

        // Cold relaunch simulation with same ledgerDir and credentialStore
        composition.lock(automaticUnlock = false)
        val relaunched = createSecureComposition(dir = dir, credentials = credentials)
        runBlocking {
            relaunched.bootstrap()
        }
        assertEquals(AppPhase.READY, relaunched.phase.value)

        // Toggle requireAuthenticationAtLaunch back ON and verify cold relaunch stays LOCKED
        runBlocking {
            relaunched.saveSecuritySettings(
                relaunched.securitySettings.value.copy(requireAuthenticationAtLaunch = true),
            )
        }
        relaunched.lock(automaticUnlock = false)
        val protectedLaunch = createSecureComposition(dir = dir, credentials = credentials)
        runBlocking {
            protectedLaunch.bootstrap()
        }
        assertEquals(AppPhase.LOCKED, protectedLaunch.phase.value)

        // Unlock protectedLaunch and exercise backup, restore preview + commit, and CSV export via SettingsViewModel
        runBlocking {
            protectedLaunch.unlockWithPassword("P6-settings-password")
            val externalDir = File(dir.parentFile, "external-${UUID.randomUUID()}")
            externalDir.mkdirs()
            val backupFile = File(externalDir, "ui-manual.abacusbackup")
            val csvFile = File(externalDir, "ui-export.csv")

            protectedLaunch.settingsViewModel.configureBackupDirectory(
                backupPassword = "backup-ui-password",
                rememberPassword = true,
                localDirectory = externalDir,
            )
            protectedLaunch.settingsViewModel.createManualBackup(
                providedPassword = "backup-ui-password",
                destinationFile = backupFile,
            )
            assertTrue(backupFile.exists())

            protectedLaunch.settingsViewModel.exportCsv(destinationFile = csvFile)
            assertTrue(csvFile.exists())
            assertTrue(csvFile.readText(Charsets.UTF_8).contains("42.00"))

            protectedLaunch.settingsViewModel.prepareRestore(
                backupPassword = "backup-ui-password",
                sourceFile = backupFile,
            )
            val preview = protectedLaunch.settingsViewModel.state.value.restorePreview
            assertTrue(preview != null)
            protectedLaunch.settingsViewModel.commitRestore(
                newApplicationPassword = "P6-restored-password",
                recoveryKey = preview!!.generatedRecoveryKey,
            )
            assertEquals(AppPhase.READY, protectedLaunch.phase.value)
            assertEquals(1, protectedLaunch.coordinator.transactions().count { it.isLive })
            externalDir.deleteRecursively()
        }
    }
}
