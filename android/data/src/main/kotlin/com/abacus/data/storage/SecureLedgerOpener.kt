package com.abacus.data.storage

import com.abacus.core.application.LedgerClock
import com.abacus.core.application.SecurityServiceException
import com.abacus.core.application.SecuritySettings
import com.abacus.data.crypto.KeyEnvelope
import com.abacus.data.crypto.KeyEnvelopeException
import com.abacus.data.crypto.KeyEnvelopeFileStore
import com.abacus.data.crypto.KeyEnvelopeService
import com.abacus.data.crypto.RecoveryKey
import com.abacus.data.crypto.SecurityEnvelope
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.crypto.wipe
import java.io.File
import java.security.SecureRandom
import java.util.UUID
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers

class SecureLedgerOpenResult(
    val store: SqlCipherLedgerStore,
    val generation: LedgerGeneration,
    val dek: ByteArray,
)

/**
 * Handles secure ledger creation, legacy pre-P6 upgrade via encrypted clone,
 * and schema-safe opening with encrypted clone migration.
 */
object SecureLedgerOpener {
    fun createSecureLedger(
        rootDir: File,
        password: String,
        recovery: RecoveryKey,
        clock: LedgerClock,
        legacyPassword: String? = null,
        initialSettings: SecuritySettings? = null,
        iterations: Int? = null,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    ): SecureLedgerOpenResult {
        val store = GenerationStore(rootDir)
        initialSettings?.pendingFirstBudget?.let { first ->
            if (!first.amount.isPositive || first.start > first.end || first.name.isBlank()) {
                throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
            }
        }
        if (store.current() != null) {
            throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION)
        }
        if (store.legacyDatabaseFile.exists() && legacyPassword == null) {
            throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION)
        }

        val id = UUID.randomUUID().toString()
        val folder = store.createDirectory(id)
        var activated = false

        val random = SecureRandom()
        val dek = ByteArray(KeyEnvelope.DEK_BYTE_COUNT).also(random::nextBytes)
        var hexKey: ByteArray? = null
        var legacyDek: ByteArray? = null
        var legacyHex: ByteArray? = null

        try {
            hexKey = hexPassphrase(dek)
            val envelope = SecurityEnvelope.create(
                dek = dek,
                password = password,
                recovery = recovery,
                generationId = id,
                iterations = iterations,
                nowEpochSeconds = clock.now().epochSecond,
                random = random,
            )
            val targetDbFile = store.databaseFile(id)

            if (legacyPassword != null) {
                if (!store.legacyDatabaseFile.exists() || !store.legacyEnvelopeFile.exists()) {
                    throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION)
                }
                val legacyEnvelope = KeyEnvelopeFileStore().load(store.legacyEnvelopeFile)
                legacyDek = try {
                    KeyEnvelopeService(random).unwrapDek(passphrase = legacyPassword, envelope = legacyEnvelope)
                } catch (e: KeyEnvelopeException) {
                    throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP, cause = e)
                }
                legacyHex = hexPassphrase(legacyDek)
                SqlCipherDatabase.open(
                    file = store.legacyDatabaseFile,
                    passphrase = legacyHex,
                    create = true,
                    enableWal = true,
                ).use { original ->
                    val version = original.userVersion
                    if (version > LedgerSchema.CURRENT_VERSION) {
                        throw SecurityServiceException(SecurityServiceException.Reason.UNSUPPORTED_SCHEMA)
                    }
                    ConsistentExportService.exportEncryptedSnapshot(
                        source = original,
                        destination = targetDbFile,
                        destinationPassphrase = hexKey,
                    )
                }
            }

            SqlCipherDatabase.open(
                file = targetDbFile,
                passphrase = hexKey,
                create = true,
                enableWal = true,
            ).use { db ->
                LedgerSchema.migrate(db)
                val now = clock.now()
                if (legacyPassword == null) {
                    val base = initialSettings ?: SecuritySettings()
                    val normalized = base.copy(
                        requireAuthenticationAtLaunch = true,
                        automaticBackup = false,
                        needsPresetCategories = true,
                    )
                    SecuritySettingsStore.saveAuthorized(settings = normalized, database = db, now = now)
                } else if (initialSettings != null) {
                    val existing = SecuritySettingsStore.load(db)
                    val updated = existing.copy(appearanceTheme = initialSettings.appearanceTheme)
                    SecuritySettingsStore.saveAuthorized(settings = updated, database = db, now = now)
                }
                LedgerValidation.validate(db, now = now)
            }

            store.saveEnvelope(envelope)
            val generation = LedgerGeneration(id = id)
            store.activate(generation)
            activated = true

            return openSecureLedger(
                rootDir = rootDir,
                dek = dek,
                clock = clock,
                ioDispatcher = ioDispatcher,
            )
        } finally {
            dek.wipe()
            hexKey?.wipe()
            legacyDek?.wipe()
            legacyHex?.wipe()
            if (!activated && runCatching { store.current()?.id }.getOrNull() != id) {
                folder.deleteRecursively()
            }
        }
    }

    fun openSecureLedger(
        rootDir: File,
        dek: ByteArray,
        clock: LedgerClock,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
        fault: (GenerationFaultPoint) -> Unit = {},
    ): SecureLedgerOpenResult {
        if (dek.size != KeyEnvelope.DEK_BYTE_COUNT) {
            throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
        }
        val generations = GenerationStore(rootDir)
        var generation = generations.current()
            ?: throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION)
        var dbFile = generations.databaseFile(generation.id)
        if (!dbFile.exists()) {
            throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION)
        }
        val hexKey = hexPassphrase(dek)

        try {
            // Open strictly read-only to avoid touching the DB file header or WAL on validation/rejection paths.
            val original = SqlCipherDatabase.open(
                file = dbFile,
                passphrase = hexKey,
                create = false,
                enableWal = false,
                readOnly = true,
            )
            var originalClosed = false
            try {
                val version = original.userVersion
                if (version > LedgerSchema.CURRENT_VERSION || version < 2) {
                    throw SecurityServiceException(SecurityServiceException.Reason.UNSUPPORTED_SCHEMA)
                }

                if (version < LedgerSchema.CURRENT_VERSION) {
                    val newId = UUID.randomUUID().toString()
                    val folder = generations.createDirectory(newId)
                    var switched = false
                    try {
                        val nextDbFile = generations.databaseFile(newId)
                        original.close()
                        originalClosed = true
                        // Copy dbFile to a read-only clone source in temporaryRoot so ATTACH/SQLCipher
                        // never touches the original generation's bytes or header!
                        val tempSource = File(
                            generations.temporaryRoot,
                            "clone-src-${UUID.randomUUID()}.db",
                        )
                        DurableFile.privateDirectory(generations.temporaryRoot)
                        dbFile.copyTo(tempSource, overwrite = true)
                        try {
                            SqlCipherDatabase.open(
                                file = tempSource,
                                passphrase = hexKey,
                                create = true,
                                enableWal = false,
                            ).use { exportSource ->
                                ConsistentExportService.exportEncryptedSnapshot(
                                    source = exportSource,
                                    destination = nextDbFile,
                                    destinationPassphrase = hexKey,
                                )
                            }
                        } finally {
                            tempSource.delete()
                            File(tempSource.absolutePath + "-wal").delete()
                            File(tempSource.absolutePath + "-shm").delete()
                            File(tempSource.absolutePath + "-journal").delete()
                        }
                        fault(GenerationFaultPoint.SNAPSHOT_EXPORTED)

                        SqlCipherDatabase.open(
                            file = nextDbFile,
                            passphrase = hexKey,
                            create = false,
                            enableWal = false,
                        ).use { clone ->
                            LedgerSchema.migrate(clone)
                            LedgerValidation.validate(clone, now = clock.now())
                        }

                        val currentEnvelope = generations.loadEnvelope(generation)
                        generations.saveEnvelope(currentEnvelope.reassigned(toGenerationId = newId))
                        fault(GenerationFaultPoint.GENERATION_VALIDATED)
                        fault(GenerationFaultPoint.BEFORE_POINTER_SWITCH)

                        generation = LedgerGeneration(id = newId, previousId = generation.id)
                        generations.activate(generation)
                        switched = true
                        fault(GenerationFaultPoint.AFTER_POINTER_SWITCH)
                        dbFile = nextDbFile
                    } finally {
                        if (!switched && runCatching { generations.current()?.id }.getOrNull() != newId) {
                            folder.deleteRecursively()
                        }
                    }
                } else {
                    LedgerValidation.validate(original, now = clock.now())
                    original.close()
                    originalClosed = true
                }
            } finally {
                if (!originalClosed) {
                    runCatching { original.close() }
                }
            }

            val store = SqlCipherLedgerStore.open(
                file = dbFile,
                passphrase = hexKey,
                create = true,
                enableWal = true,
                ioDispatcher = ioDispatcher,
                runMigration = false,
            )
            try {
                LedgerValidation.validate(store.database, now = clock.now())
            } catch (t: Throwable) {
                runCatching { store.close() }
                throw t
            }
            return SecureLedgerOpenResult(
                store = store,
                generation = generation,
                dek = dek.copyOf(),
            )
        } finally {
            hexKey.wipe()
        }
    }
}
