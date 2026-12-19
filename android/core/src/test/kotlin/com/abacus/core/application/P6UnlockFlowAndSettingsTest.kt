package com.abacus.core.application

import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.yield
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P6UnlockFlowAndSettingsTest {
    private fun shanghaiInstant(
        year: Int,
        month: Int,
        day: Int,
        hour: Int = 0,
        minute: Int = 0,
    ): Instant = ZonedDateTime.of(year, month, day, hour, minute, 0, 0, ZoneId.of("Asia/Shanghai")).toInstant()

    @Test
    fun automaticUnlockSuccessUnavailableAndFailureLimit() = runBlocking {
        val flow = UnlockFlow()
        var requests = 0

        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        assertEquals(1, requests)
        assertFalse(flow.current.showsPassword)
        assertFalse(flow.current.isAuthenticating)

        flow.reset(automatic = true)
        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.AUTHENTICATION_FAILED
        }
        assertEquals(4, requests)
        assertEquals(3, flow.current.failedRequests)
        assertTrue(flow.current.showsPassword)

        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        assertEquals(4, requests)

        flow.reset(automatic = true)
        flow.startAutomatically(available = false) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        assertEquals(4, requests)
        assertTrue(flow.current.showsPassword)

        flow.reset(automatic = true)
        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.USE_PASSWORD
        }
        assertEquals(5, requests)
        assertTrue(flow.current.showsPassword)
        assertEquals(0, flow.current.failedRequests)

        flow.reset(automatic = false)
        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        assertEquals(5, requests)
        assertTrue(flow.current.showsPassword)
    }

    @Test
    fun automaticUnlockCoalescesRequestsAndDiscardsLateResultAfterLock() = runBlocking {
        val flow = UnlockFlow()
        val pending = CompletableDeferred<BiometricUnlockResult>()
        var requests = 0
        var entered = false

        val job = async {
            flow.startAutomatically(available = true) {
                requests += 1
                entered = true
                pending.await()
            }
        }
        while (!entered) {
            yield()
        }

        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        flow.requestBiometrics(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        assertEquals(1, requests)
        assertTrue(flow.current.isAuthenticating)

        flow.reset(automatic = false)
        pending.complete(BiometricUnlockResult.AUTHENTICATION_FAILED)
        job.await()

        assertEquals(1, requests)
        assertTrue(flow.current.showsPassword)
        assertFalse(flow.current.isAuthenticating)
        assertEquals(0, flow.current.failedRequests)
    }

    @Test
    fun lifecycleRelockWaitsForPresentationAndSharesMainAndQuickEntryRequest() = runBlocking {
        val flow = UnlockFlow()
        var requests = 0

        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        flow.reset(automatic = true)
        flow.startAutomatically(available = true, isPresented = false) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        assertEquals(1, requests)

        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.AUTHENTICATION_FAILED
        }
        assertEquals(4, requests)
        assertEquals(3, flow.current.failedRequests)
        assertTrue(flow.current.showsPassword)

        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        assertEquals(4, requests)

        flow.reset(automatic = true)
        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        assertEquals(5, requests)
        assertEquals(0, flow.current.failedRequests)
        assertFalse(flow.current.showsPassword)
    }

    @Test
    fun choosingPasswordStopsRetryAndIgnoresLateBiometricResult() = runBlocking {
        val flow = UnlockFlow()
        val pending = CompletableDeferred<BiometricUnlockResult>()
        var requests = 0
        var entered = false

        val job = async {
            flow.startAutomatically(available = true) {
                requests += 1
                entered = true
                pending.await()
            }
        }
        while (!entered) {
            yield()
        }

        flow.usePassword()
        assertTrue(flow.current.showsPassword)
        assertFalse(flow.current.isAuthenticating)

        pending.complete(BiometricUnlockResult.AUTHENTICATION_FAILED)
        job.await()

        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        assertEquals(1, requests)
        assertEquals(0, flow.current.failedRequests)
        assertTrue(flow.current.showsPassword)

        flow.requestBiometrics(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        assertEquals(2, requests)
        assertFalse(flow.current.showsPassword)
    }

    @Test
    fun choosingPasswordBeforePresentationPreventsAutomaticPrompt() = runBlocking {
        val flow = UnlockFlow()
        flow.usePassword()
        var requests = 0
        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        assertEquals(0, requests)
        assertTrue(flow.current.showsPassword)
    }

    @Test
    fun manualLockWaitsForReentryAndPasswordFallbackSurvivesPresentationChanges() = runBlocking {
        val flow = UnlockFlow()
        var requests = 0

        flow.reset(automatic = false)
        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        assertEquals(0, requests)
        assertTrue(flow.current.showsPassword)

        flow.prepareForUserPresentation()
        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.AUTHENTICATION_FAILED
        }
        assertEquals(3, requests)
        assertTrue(flow.current.showsPassword)

        flow.prepareForUserPresentation()
        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        assertEquals(3, requests)
        assertTrue(flow.current.showsPassword)

        flow.reset(automatic = false)
        flow.usePassword()
        flow.prepareForUserPresentation()
        flow.startAutomatically(available = true) {
            requests += 1
            BiometricUnlockResult.UNLOCKED
        }
        assertEquals(3, requests)
        assertTrue(flow.current.showsPassword)
    }

    @Test
    fun backupScheduleCatchesUpOnlyAfterDueTime() {
        var settings = SecuritySettings()
        val before = shanghaiInstant(2026, 10, 9, 21, 59)
        val after = shanghaiInstant(2026, 10, 9, 22, 1)
        assertFalse(settings.backupIsDue(after))

        settings = settings.copy(automaticBackup = true)
        assertFalse(settings.backupIsDue(before))
        assertTrue(settings.backupIsDue(after))

        settings = settings.copy(lastBackupAt = after)
        assertFalse(settings.backupIsDue(after.plusSeconds(60)))
        assertTrue(settings.backupIsDue(shanghaiInstant(2026, 10, 10, 22, 1)))

        settings = settings.copy(backupFrequency = BackupFrequency.WEEKLY)
        assertFalse(settings.backupIsDue(shanghaiInstant(2026, 10, 10, 22, 1)))
        assertTrue(settings.backupIsDue(shanghaiInstant(2026, 10, 12, 22, 1)))

        settings = settings.copy(
            backupFrequency = BackupFrequency.DAILY,
            lastBackupAt = shanghaiInstant(2026, 10, 7, 22, 1),
        )
        assertTrue(settings.backupIsDue(shanghaiInstant(2026, 10, 9, 12, 0)))

        settings = settings.copy(
            lastBackupAt = null,
            automaticBackupEnabledAt = shanghaiInstant(2026, 10, 8, 20, 0),
        )
        assertTrue(settings.backupIsDue(shanghaiInstant(2026, 10, 9, 12, 0)))

        settings = settings.copy(automaticBackupEnabledAt = shanghaiInstant(2026, 10, 9, 12, 0))
        assertFalse(settings.backupIsDue(shanghaiInstant(2026, 10, 9, 12, 0)))

        assertNull(AutoLockInterval.NEVER.durationMillis)
        assertEquals(300_000L, AutoLockInterval.FIVE_MINUTES.durationMillis)
    }

    @Test
    fun maintenancePinsSessionAndRefusesNewWrites() {
        val gate = LedgerAccessGate(locked = false)
        val permit = gate.beginMaintenance()
        assertThrows(LedgerCoordinatorError.WriteBarrierActive::class.java) {
            gate.authorizeWrite()
        }
        permit.release(lockLedger = true)
        assertThrows(LedgerCoordinatorError.DatabaseLocked::class.java) {
            gate.authorizeRead()
        }
        // Idempotent second release does nothing.
        permit.release(lockLedger = false)
        gate.unlock()
        assertThrows(LedgerCoordinatorError.SessionExpired::class.java) {
            gate.validateSession(permit.session)
        }
    }
}
