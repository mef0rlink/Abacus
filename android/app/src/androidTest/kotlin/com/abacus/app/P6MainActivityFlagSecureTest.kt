package com.abacus.app

import android.os.SystemClock
import android.view.WindowManager
import androidx.lifecycle.Lifecycle
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.abacus.app.android.MainActivity
import com.abacus.app.composition.AbacusApplication
import com.abacus.app.composition.AppComposition
import com.abacus.app.composition.AppPhase
import com.abacus.app.composition.InMemoryThemePreferenceStore
import com.abacus.app.theme.ThemeId
import com.abacus.core.application.FixtureContract
import com.abacus.core.application.SecurityServiceException
import com.abacus.data.crypto.LocalCredentialStore
import com.abacus.data.crypto.Pbkdf2Parameters
import java.io.File
import java.util.UUID
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P6MainActivityFlagSecureTest {
    private class NoBiometricCredentialStore : LocalCredentialStore {
        override val biometricAvailable: Boolean = false

        override fun isBiometricEnrolled(generationId: String): Boolean = false

        override suspend fun bindBiometric(dek: ByteArray, generationId: String) = Unit

        override suspend fun unlockBiometric(generationId: String): ByteArray {
            throw SecurityServiceException(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE)
        }

        override fun removeBiometricKey(generationId: String) = Unit

        override fun removeGeneration(generationId: String) = Unit

        override fun invalidate() = Unit

        override fun storeProtectedSecret(account: String, secret: ByteArray?) = Unit

        override fun loadProtectedSecret(account: String): ByteArray? = null
    }

    private fun waitUntilFlagSecure(
        scenario: ActivityScenario<MainActivity>,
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
            if (current == expected) {
                return
            }
            SystemClock.sleep(50L)
        }
        assertEquals("Timed out waiting for FLAG_SECURE=$expected", expected, lastObserved)
    }

    private fun waitUntilPhase(
        composition: AppComposition,
        expected: AppPhase,
        timeoutMillis: Long = 10_000L,
    ) {
        val deadline = SystemClock.uptimeMillis() + timeoutMillis
        while (SystemClock.uptimeMillis() < deadline) {
            if (composition.phase.value == expected) {
                return
            }
            SystemClock.sleep(50L)
        }
        assertEquals("Timed out waiting for phase=$expected", expected, composition.phase.value)
    }

    @Test
    fun mainActivityTogglesFlagSecureAcrossLifecycleAndSecurityPhases() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val app = context.applicationContext as AbacusApplication
        val dir = File(context.filesDir, "p6-main-flag-secure-${UUID.randomUUID()}").apply {
            if (exists()) deleteRecursively()
            mkdirs()
        }
        val composition = AppComposition(
            ledgerDir = dir,
            clock = FixtureContract.fixedClock(),
            themePreferenceStore = InMemoryThemePreferenceStore(ThemeId.SYSTEM_NATIVE),
            credentialStore = NoBiometricCredentialStore(),
            pbkdf2IterationsOverride = Pbkdf2Parameters.MINIMUM_ITERATIONS,
        )
        val recovery = composition.generateRecoveryKeyFormatted()
        var scenario: ActivityScenario<MainActivity>? = null

        app.setCompositionForTesting(composition)
        try {
            scenario = ActivityScenario.launch(MainActivity::class.java)

            // 1. Empty ledgerDir -> NEEDS_SETUP -> FLAG_SECURE must be enabled.
            waitUntilPhase(composition, AppPhase.NEEDS_SETUP)
            waitUntilFlagSecure(scenario, expected = true)

            // 2. Create secure ledger -> READY in foreground with no sensitive dialog -> FLAG_SECURE cleared.
            runBlocking {
                composition.createSecureLedger(
                    password = "P6-flag-password",
                    recoveryFormatted = recovery,
                )
            }
            waitUntilPhase(composition, AppPhase.READY)
            waitUntilFlagSecure(scenario, expected = false)

            // 3. Showing sensitive dialog -> FLAG_SECURE enabled.
            composition.setSensitiveDialogVisible(true)
            waitUntilFlagSecure(scenario, expected = true)

            // 4. Dismissing sensitive dialog -> FLAG_SECURE cleared.
            composition.setSensitiveDialogVisible(false)
            waitUntilFlagSecure(scenario, expected = false)

            // 5. Locking ledger -> LOCKED -> FLAG_SECURE enabled.
            composition.lock(automaticUnlock = false)
            waitUntilPhase(composition, AppPhase.LOCKED)
            waitUntilFlagSecure(scenario, expected = true)

            // 6. Unlocking with password -> READY -> FLAG_SECURE cleared.
            runBlocking {
                composition.unlockWithPassword("P6-flag-password")
            }
            waitUntilPhase(composition, AppPhase.READY)
            waitUntilFlagSecure(scenario, expected = false)

            // 7. Backgrounding via STARTED (triggers MainActivity.onPause()) -> FLAG_SECURE enabled.
            scenario.moveToState(Lifecycle.State.STARTED)
            waitUntilFlagSecure(scenario, expected = true)
        } finally {
            runCatching { scenario?.close() }
            app.setCompositionForTesting(null)
            runCatching { composition.close() }
            dir.deleteRecursively()
        }
    }
}
