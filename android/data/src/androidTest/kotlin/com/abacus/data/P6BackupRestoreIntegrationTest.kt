package com.abacus.data

import android.os.ParcelFileDescriptor
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.abacus.core.application.AutoLockInterval
import com.abacus.core.application.FixedLedgerClock
import com.abacus.core.application.LedgerAccessGate
import com.abacus.core.application.LedgerCoordinator
import com.abacus.core.application.LedgerCoordinatorError
import com.abacus.core.application.LedgerPoolIds
import com.abacus.core.application.SecurityServiceException
import com.abacus.core.application.SecuritySettings
import com.abacus.core.application.UserConfirmation
import com.abacus.core.domain.CreateBudgetCommand
import com.abacus.core.domain.ExpenseCommand
import com.abacus.core.domain.IncomeAllocationTarget
import com.abacus.core.domain.IncomeCommand
import com.abacus.core.domain.LedgerCommand
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import com.abacus.core.domain.RefundCommand
import com.abacus.core.domain.TransferCommand
import com.abacus.data.crypto.AndroidBiometricKeyStore
import com.abacus.data.crypto.RecoveryKey
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.crypto.wipe
import com.abacus.data.storage.BackupRetention
import com.abacus.data.storage.CsvExportService
import com.abacus.data.storage.EncryptedBackupService
import com.abacus.data.storage.GenerationFaultPoint
import com.abacus.data.storage.GenerationRestoreService
import com.abacus.data.storage.GenerationStore
import com.abacus.data.storage.LedgerSchema
import com.abacus.data.storage.LedgerValidation
import com.abacus.data.storage.SecureLedgerOpener
import com.abacus.data.storage.SecuritySettingsStore
import com.abacus.data.storage.SqlCipherDatabase
import com.abacus.data.storage.SqlCipherOpenException
import java.io.File
import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime
import java.util.UUID
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P6BackupRestoreIntegrationTest {
    private fun shanghaiInstant(year: Int, month: Int, day: Int): Instant =
        ZonedDateTime.of(year, month, day, 12, 0, 0, 0, ZoneId.of("Asia/Shanghai")).toInstant()

    private suspend fun commit(coordinator: LedgerCoordinator, command: LedgerCommand) {
        val prepared = coordinator.prepare(command = command)
        coordinator.commit(prepared, confirmation = UserConfirmation.CONFIRMED)
    }

    @Test
    fun scenarioHIncludesWalRefundsTransfersSettingsAndAtomicGenerationSwitch() = runBlocking {
        P0TestSupport.withTempDir { root ->
            val now = shanghaiInstant(2026, 10, 9)
            val day = LedgerDate(2026, 10, 9)
            val clock = FixedLedgerClock(now)
            val initialRecovery = RecoveryKey.generate()
            val access = LedgerAccessGate(locked = false)

            val created = SecureLedgerOpener.createSecureLedger(
                rootDir = root,
                password = "local-test-password",
                recovery = initialRecovery,
                clock = clock,
                iterations = 100_000,
            )
            val coordinator = LedgerCoordinator(store = created.store, access = access, clock = clock)
            assertEquals("wal", created.store.database.journalMode()?.lowercase())

            commit(
                coordinator,
                LedgerCommand.CreateBudget(
                    CreateBudgetCommand(
                        id = "budget-h",
                        name = "H",
                        amount = Money(10_000L),
                        startDate = day,
                        endDate = LedgerDate(2026, 10, 31),
                        occurredAt = now,
                        recordedAt = now,
                    ),
                ),
            )
            commit(
                coordinator,
                LedgerCommand.RecordIncome(
                    IncomeCommand(
                        id = "income-h",
                        amount = Money(50_000L),
                        occurredAt = now,
                        recordedAt = now,
                        allocations = listOf(IncomeAllocationTarget(LedgerPoolIds.UNALLOCATED, Money(50_000L))),
                        note = "P6-secret-canary",
                    ),
                ),
            )
            commit(
                coordinator,
                LedgerCommand.RecordExpense(
                    ExpenseCommand(
                        id = "expense-h",
                        amount = Money(1_000L),
                        occurredAt = now,
                        recordedAt = now,
                        budgetIds = listOf("budget-h"),
                    ),
                ),
            )
            commit(
                coordinator,
                LedgerCommand.RecordRefund(
                    RefundCommand(
                        id = "refund-h",
                        amount = Money(200L),
                        occurredAt = now,
                        recordedAt = now,
                        originalExpenseId = "expense-h",
                    ),
                ),
            )
            commit(
                coordinator,
                LedgerCommand.Transfer(
                    TransferCommand(
                        id = "transfer-h",
                        amount = Money(15_000L),
                        sourcePoolId = LedgerPoolIds.UNALLOCATED,
                        destinationPoolId = LedgerPoolIds.SAVINGS,
                        occurredAt = now,
                        recordedAt = now,
                    ),
                ),
            )

            SecuritySettingsStore.save(
                settings = SecuritySettings(autoLock = AutoLockInterval.FIFTEEN_MINUTES),
                database = created.store.database,
                access = access,
                now = now,
            )

            val expectedSnapshot = created.store.readSnapshot()
            val backupFile = File(root, "manual.abacusbackup")
            val tempDir = File(root, "tmp")
            val summary = EncryptedBackupService.create(
                source = created.store.database,
                access = access,
                password = "backup-test-password",
                destination = backupFile,
                temporaryRoot = tempDir,
                now = now,
                iterations = 100_000,
            )
            assertEquals(expectedSnapshot.transactions.count { it.isLive }, summary.transactionCount)

            val backupBytes = backupFile.readBytes()
            val canaryBytes = "P6-secret-canary".toByteArray(Charsets.UTF_8)
            assertEquals(0, P0TestSupport.scanBytes(backupBytes, listOf(canaryBytes)))

            try {
                EncryptedBackupService.prepare(
                    file = backupFile,
                    password = "wrong-password",
                    temporaryRoot = tempDir,
                )
                fail("Wrong backup password must fail")
            } catch (_: SecurityServiceException) {
                // expected
            }

            val prepared = EncryptedBackupService.prepare(
                file = backupFile,
                password = "backup-test-password",
                temporaryRoot = tempDir,
            )
            val newRecovery = RecoveryKey.generate()
            val safetyFile = File(root, "safety.abacusbackup")
            val restored = try {
                GenerationRestoreService.restore(
                    backup = prepared,
                    current = created.store.database,
                    access = access,
                    rootDir = root,
                    backupPassword = "backup-test-password",
                    safetyBackupFile = safetyFile,
                    applicationPassword = "restored-local-password",
                    recovery = newRecovery,
                    now = now,
                    iterations = 100_000,
                )
            } finally {
                prepared.discard()
            }

            assertFalse(access.isUnlocked)
            assertFalse(hexPassphrase(created.dek).contentEquals(hexPassphrase(restored.dek)))
            assertTrue(safetyFile.exists())

            val store = GenerationStore(root)
            assertTrue(store.directory(created.generation.id).exists())

            // Old DEK must fail to open the restored generation database.
            val oldHex = hexPassphrase(created.dek)
            try {
                SqlCipherDatabase.open(
                    file = store.databaseFile(restored.generation.id),
                    passphrase = oldHex,
                    create = false,
                ).close()
                fail("Old DEK must not open restored generation")
            } catch (_: SqlCipherOpenException) {
                // expected
            } finally {
                oldHex.wipe()
            }

            // Recovery key unwraps the restored generation independently.
            val envelope = store.loadEnvelope(restored.generation)
            val unwrappedByRecovery = envelope.unwrapWithRecovery(newRecovery)
            assertArrayEquals(restored.dek, unwrappedByRecovery)

            val reopened = SecureLedgerOpener.openSecureLedger(
                rootDir = root,
                dek = unwrappedByRecovery,
                clock = clock,
            )
            assertEquals(expectedSnapshot, reopened.store.readSnapshot())
            val restoredSettings = SecuritySettingsStore.load(reopened.store.database)
            assertEquals(AutoLockInterval.FIFTEEN_MINUTES, restoredSettings.autoLock)
            assertTrue(restoredSettings.requireAuthenticationAtLaunch)
            assertFalse(restoredSettings.automaticBackup)

            reopened.store.close()
            reopened.dek.wipe()
            unwrappedByRecovery.wipe()
            restored.dek.wipe()
            created.dek.wipe()
            initialRecovery.wipe()
            newRecovery.wipe()
        }
    }

    @Test
    fun interruptedRestoreAtEveryFaultPointLeavesCompleteOldOrNewGeneration() = runBlocking {
        val now = shanghaiInstant(2026, 10, 9)
        val clock = FixedLedgerClock(now)

        for (faultPoint in GenerationFaultPoint.entries) {
            P0TestSupport.withTempDir { root ->
                val oldRecovery = RecoveryKey.generate()
                val newRecovery = RecoveryKey.generate()
                val access = LedgerAccessGate(locked = false)
                val runtime = SecureLedgerOpener.createSecureLedger(
                    rootDir = root,
                    password = "old-local-password",
                    recovery = oldRecovery,
                    clock = clock,
                    iterations = 100_000,
                )
                val backupFile = File(root, "backup.abacusbackup")
                val tempDir = File(root, "tmp")
                EncryptedBackupService.create(
                    source = runtime.store.database,
                    access = access,
                    password = "backup-test-password",
                    destination = backupFile,
                    temporaryRoot = tempDir,
                    now = now,
                    iterations = 100_000,
                )
                val prepared = EncryptedBackupService.prepare(
                    file = backupFile,
                    password = "backup-test-password",
                    temporaryRoot = tempDir,
                )
                val safetyFile = File(root, "safety.abacusbackup")

                try {
                    GenerationRestoreService.restore(
                        backup = prepared,
                        current = runtime.store.database,
                        access = access,
                        rootDir = root,
                        backupPassword = "backup-test-password",
                        safetyBackupFile = safetyFile,
                        applicationPassword = "new-local-password",
                        recovery = newRecovery,
                        now = now,
                        iterations = 100_000,
                        fault = { observed ->
                            if (observed == faultPoint) {
                                throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
                            }
                        },
                    )
                    fail("Fault point $faultPoint must abort restore")
                } catch (_: SecurityServiceException) {
                    // expected
                } finally {
                    prepared.discard()
                    runCatching { runtime.store.close() }
                }

                val generations = GenerationStore(root)
                val active = generations.current()
                assertNotNull("Active generation must exist after fault at $faultPoint", active)
                val envelope = generations.loadEnvelope(active!!)
                val password = if (active.id == runtime.generation.id) "old-local-password" else "new-local-password"
                val dek = envelope.unwrapWithPassword(password)
                val hex = hexPassphrase(dek)
                try {
                    SqlCipherDatabase.open(
                        file = generations.databaseFile(active.id),
                        passphrase = hex,
                        create = true,
                        enableWal = true,
                    ).use { reopened ->
                        LedgerValidation.validate(reopened, now = now)
                    }
                } finally {
                    hex.wipe()
                    dek.wipe()
                    runtime.dek.wipe()
                    oldRecovery.wipe()
                    newRecovery.wipe()
                }
                assertTrue("Safety backup must survive fault at $faultPoint", safetyFile.exists())
            }
        }
    }

    @Test
    fun tamperedBackupExportInterruptionAndLockedCsvAreRejected() {
        P0TestSupport.withTempDir { root ->
            val now = shanghaiInstant(2026, 10, 9)
            val clock = FixedLedgerClock(now)
            val recovery = RecoveryKey.generate()
            val access = LedgerAccessGate(locked = false)
            val runtime = SecureLedgerOpener.createSecureLedger(
                rootDir = root,
                password = "local-test-password",
                recovery = recovery,
                clock = clock,
                iterations = 100_000,
            )

            val backupFile = File(root, "backup.abacusbackup")
            val tempDir = File(root, "tmp")
            val originalContent = "existing encrypted backup placeholder".toByteArray(Charsets.UTF_8)
            backupFile.writeBytes(originalContent)

            try {
                EncryptedBackupService.create(
                    source = runtime.store.database,
                    access = access,
                    password = "backup-test-password",
                    destination = backupFile,
                    temporaryRoot = tempDir,
                    now = now,
                    iterations = 100_000,
                    fault = {
                        throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
                    },
                )
                fail("Interrupted export must fail")
            } catch (_: SecurityServiceException) {
                // expected
            }
            assertArrayEquals(originalContent, backupFile.readBytes())

            // Valid export then tamper last byte.
            EncryptedBackupService.create(
                source = runtime.store.database,
                access = access,
                password = "backup-test-password",
                destination = backupFile,
                temporaryRoot = tempDir,
                now = now,
                iterations = 100_000,
            )
            val bytes = backupFile.readBytes()
            bytes[bytes.lastIndex] = (bytes[bytes.lastIndex].toInt() xor 1).toByte()
            backupFile.writeBytes(bytes)
            try {
                EncryptedBackupService.prepare(backupFile, "backup-test-password", tempDir)
                fail("Tampered backup must fail")
            } catch (_: SecurityServiceException) {
                // expected
            }
            assertTrue(tempDir.listFiles().orEmpty().isEmpty())

            // Locked CSV export is refused and writes no file.
            access.lock()
            val csvFile = File(root, "forbidden.csv")
            try {
                CsvExportService.export(
                    database = runtime.store.database,
                    access = access,
                    destination = csvFile,
                )
                fail("Locked CSV export must be refused")
            } catch (_: LedgerCoordinatorError.DatabaseLocked) {
                // expected
            }
            assertFalse(csvFile.exists())

            runtime.store.close()
            runtime.dek.wipe()
            recovery.wipe()
        }
    }

    @Test
    fun schemaDowngradeInconsistentSchemaAndFailedCloneMigrationLeaveOriginalUnchanged() = runBlocking {
        val now = shanghaiInstant(2026, 10, 9)
        val clock = FixedLedgerClock(now)

        // 1. Newer schema downgrade rejected without changing pointer
        P0TestSupport.withTempDir { root ->
            val recovery = RecoveryKey.generate()
            val runtime = SecureLedgerOpener.createSecureLedger(
                rootDir = root,
                password = "local-test-password",
                recovery = recovery,
                clock = clock,
                iterations = 100_000,
            )
            runtime.store.database.userVersion = LedgerSchema.CURRENT_VERSION + 1
            runtime.store.close()

            val pointerBefore = GenerationStore(root).pointerFile.readBytes()
            try {
                SecureLedgerOpener.openSecureLedger(rootDir = root, dek = runtime.dek, clock = clock)
                fail("Future schema version must be rejected")
            } catch (e: SecurityServiceException) {
                assertEquals(SecurityServiceException.Reason.UNSUPPORTED_SCHEMA, e.reason)
            }
            assertArrayEquals(pointerBefore, GenerationStore(root).pointerFile.readBytes())
            runtime.dek.wipe()
            recovery.wipe()
        }

        // 2. Inconsistent schema (missing grdb_migrations row) rejected without migrating original
        P0TestSupport.withTempDir { root ->
            val recovery = RecoveryKey.generate()
            val runtime = SecureLedgerOpener.createSecureLedger(
                rootDir = root,
                password = "local-test-password",
                recovery = recovery,
                clock = clock,
                iterations = 100_000,
            )
            val dbFile = GenerationStore(root).databaseFile(runtime.generation.id)
            runtime.store.database.executeUpdate(
                "DELETE FROM grdb_migrations WHERE identifier = ?",
                arrayOf(LedgerSchema.Migration.BUDGET_SETTLEMENTS),
            )
            runtime.store.database.query("PRAGMA wal_checkpoint(TRUNCATE)") { c -> c.moveToFirst() }
            runtime.store.close()
            val beforeBytes = dbFile.readBytes()
            try {
                SecureLedgerOpener.openSecureLedger(rootDir = root, dek = runtime.dek, clock = clock)
                fail("Inconsistent grdb_migrations must fail validation")
            } catch (_: SecurityServiceException) {
                // expected
            }
            assertArrayEquals(beforeBytes, dbFile.readBytes())
            runtime.dek.wipe()
            recovery.wipe()
        }

        // 3. Failed encrypted clone migration leaves original bytes and pointer untouched
        P0TestSupport.withTempDir { root ->
            val recovery = RecoveryKey.generate()
            val runtime = SecureLedgerOpener.createSecureLedger(
                rootDir = root,
                password = "local-test-password",
                recovery = recovery,
                clock = clock,
                iterations = 100_000,
            )
            val dbFile = GenerationStore(root).databaseFile(runtime.generation.id)
            runtime.store.database.executeUpdate(
                "DELETE FROM grdb_migrations WHERE identifier = ?",
                arrayOf(LedgerSchema.Migration.BUDGET_SETTLEMENTS),
            )
            runtime.store.database.userVersion = 3
            runtime.store.database.executeUpdate("UPDATE ledger_meta SET schema_version = 3")
            // Checkpoint WAL back into ledger.db so test bytes match settled on-disk file prior to failed open.
            runtime.store.database.query("PRAGMA wal_checkpoint(TRUNCATE)") { c -> c.moveToFirst() }
            runtime.store.close()

            val beforeBytes = dbFile.readBytes()
            val pointerBefore = GenerationStore(root).pointerFile.readBytes()
            try {
                SecureLedgerOpener.openSecureLedger(
                    rootDir = root,
                    dek = runtime.dek,
                    clock = clock,
                    fault = { point ->
                        if (point == GenerationFaultPoint.GENERATION_VALIDATED) {
                            throw SecurityServiceException(SecurityServiceException.Reason.OPERATION_CANCELLED)
                        }
                    },
                )
                fail("Failed clone migration must abort")
            } catch (_: SecurityServiceException) {
                // expected
            }
            assertArrayEquals(beforeBytes, dbFile.readBytes())
            assertArrayEquals(pointerBefore, GenerationStore(root).pointerFile.readBytes())
            runtime.dek.wipe()
            recovery.wipe()
        }

        // 4. Closed DB rejects late async reads without crashing
        P0TestSupport.withTempDir { root ->
            val recovery = RecoveryKey.generate()
            val runtime = SecureLedgerOpener.createSecureLedger(
                rootDir = root,
                password = "local-test-password",
                recovery = recovery,
                clock = clock,
                iterations = 100_000,
            )
            runtime.store.close()
            try {
                runtime.store.readSnapshot()
                fail("Closed store must reject late reads with DatabaseLocked")
            } catch (_: LedgerCoordinatorError.DatabaseLocked) {
                // expected
            }
            runtime.dek.wipe()
            recovery.wipe()
        }
    }

    @Test
    fun androidKeyStoreSecretProtectionAndBiometricInvalidationFallback() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val ns = "p6-ks-${UUID.randomUUID()}"
        val keyStore = AndroidBiometricKeyStore(
            context = context,
            activityProvider = { null },
            namespace = ns,
        )
        val genId = UUID.randomUUID().toString()
        val secret = ByteArray(32) { (it + 11).toByte() }
        keyStore.storeProtectedSecret("automatic-$genId", secret)
        val loaded = keyStore.loadProtectedSecret("automatic-$genId")
        assertNotNull(loaded)
        assertArrayEquals(secret, loaded)

        // When biometric enrollment is invalidated/removed, unlockBiometric refuses access.
        keyStore.removeBiometricKey(genId)
        try {
            runBlocking { keyStore.unlockBiometric(genId) }
            fail("Missing or invalidated biometric key must refuse unlock")
        } catch (e: SecurityServiceException) {
            assertEquals(SecurityServiceException.Reason.BIOMETRIC_UNAVAILABLE, e.reason)
        }
        keyStore.removeGeneration(genId)
        assertNull(keyStore.loadProtectedSecret("automatic-$genId"))
        secret.wipe()
        loaded?.wipe()
    }

    @Test
    fun realMacOsBackupRestoresAndValidatesCleanlyOnAndroid() = runBlocking {
        P0TestSupport.withTempDir { root ->
            val now = shanghaiInstant(2026, 10, 9)
            val clock = FixedLedgerClock(now)
            val context = InstrumentationRegistry.getInstrumentation().context
            val macosBackupFile = File(root, "macos-sample.abacusbackup")
            context.assets.open("macos-sample.abacusbackup").use { input ->
                macosBackupFile.outputStream().use { output ->
                    input.copyTo(output)
                }
            }

            // Prepare & verify macOS ABACUSB1 container (header, PBKDF2, HKDF manifest, fileDigest, schemaDigest, invariants).
            val prepared = EncryptedBackupService.prepare(
                file = macosBackupFile,
                password = "backup-test-password",
                temporaryRoot = File(root, "tmp"),
            )
            assertEquals(5, prepared.summary.schemaVersion)
            assertEquals(3, prepared.summary.transactionCount)
            assertEquals(1, prepared.summary.budgetCount)

            val access = LedgerAccessGate(locked = false)
            val initialRecovery = RecoveryKey.generate()
            val current = SecureLedgerOpener.createSecureLedger(
                rootDir = root,
                password = "initial-android-password",
                recovery = initialRecovery,
                clock = clock,
                iterations = 100_000,
            )

            val newRecovery = RecoveryKey.generate()
            val safetyFile = File(root, BackupRetention.fileName(at = now, safety = true))
            val restored = try {
                GenerationRestoreService.restore(
                    backup = prepared,
                    current = current.store.database,
                    access = access,
                    rootDir = root,
                    backupPassword = "backup-test-password",
                    safetyBackupFile = safetyFile,
                    applicationPassword = "restored-from-macos-pw",
                    recovery = newRecovery,
                    now = now,
                    iterations = 100_000,
                )
            } finally {
                prepared.discard()
            }

            val opened = SecureLedgerOpener.openSecureLedger(
                rootDir = root,
                dek = restored.dek,
                clock = clock,
            )
            val snapshot = opened.store.readSnapshot()
            assertEquals(3, snapshot.transactions.count { it.isLive })
            assertEquals("P6-secret-canary", snapshot.transactions.first { it.id == "income-h" }.note)
            assertTrue(snapshot.budgets.any { it.id == "budget-h" })
            val balances = runBlocking { opened.store.poolBalances() }.associateBy { it.poolId }
            assertEquals(Money(15_000L), balances[LedgerPoolIds.SAVINGS]?.balance)
            assertEquals(Money(35_000L), balances[LedgerPoolIds.UNALLOCATED]?.balance)

            val settings = SecuritySettingsStore.load(opened.store.database)
            assertEquals(AutoLockInterval.FIFTEEN_MINUTES, settings.autoLock)

            opened.store.close()
            opened.dek.wipe()
            restored.dek.wipe()
            current.dek.wipe()
            initialRecovery.wipe()
            newRecovery.wipe()
        }
    }

    @Test
    fun exportAndroidBackupForReverseMacOsVerification() = runBlocking {
        P0TestSupport.withTempDir { root ->
            val now = Instant.ofEpochSecond(1_791_518_400L) // matches P6AcceptanceProbe.now
            val clock = FixedLedgerClock(now)
            val recovery = RecoveryKey.generate()
            val access = LedgerAccessGate(locked = false)
            val runtime = SecureLedgerOpener.createSecureLedger(
                rootDir = root,
                password = "P6-probe-local-password",
                recovery = recovery,
                clock = clock,
                iterations = 100_000,
            )
            assertEquals("wal", runtime.store.database.journalMode()?.lowercase())
            val coordinator = LedgerCoordinator(store = runtime.store, access = access, clock = clock)
            commit(
                coordinator,
                LedgerCommand.RecordExpense(
                    ExpenseCommand(
                        id = "in-backup",
                        amount = Money(12_345L),
                        occurredAt = now,
                        recordedAt = now,
                        note = "P6 disposable crash canary",
                    ),
                ),
            )

            val exportFile = File(root, "android-to-macos.abacusbackup")
            val summary = EncryptedBackupService.create(
                source = runtime.store.database,
                access = access,
                password = "P6-probe-backup-password",
                destination = exportFile,
                temporaryRoot = File(root, "tmp"),
                now = now,
                iterations = 100_000,
            )
            assertEquals(1, summary.transactionCount)
            assertTrue(exportFile.length() > 1024)

            // Copy via external files dir so host adb/shell can pull it for macOS P6AcceptanceProbe verify.
            val context = InstrumentationRegistry.getInstrumentation().targetContext
            val externalFile = File(
                context.getExternalFilesDir(null) ?: context.filesDir,
                "abacus-p6-android-export.abacusbackup",
            )
            exportFile.copyTo(externalFile, overwrite = true)
            val uiAuto = InstrumentationRegistry.getInstrumentation().uiAutomation
            ParcelFileDescriptor.AutoCloseInputStream(
                uiAuto.executeShellCommand("cp ${externalFile.absolutePath} /data/local/tmp/abacus-p6-android-export.abacusbackup"),
            ).use { it.readBytes() }
            externalFile.delete()

            runtime.store.close()
            runtime.dek.wipe()
            recovery.wipe()
        }
    }
}
