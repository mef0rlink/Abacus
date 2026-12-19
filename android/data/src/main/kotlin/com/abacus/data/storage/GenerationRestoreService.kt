package com.abacus.data.storage

import com.abacus.core.application.LedgerAccessGate
import com.abacus.core.application.SecurityServiceException
import com.abacus.data.crypto.KeyEnvelope
import com.abacus.data.crypto.RecoveryKey
import com.abacus.data.crypto.SecurityEnvelope
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.crypto.wipe
import java.io.File
import java.security.MessageDigest
import java.security.SecureRandom
import java.time.Instant
import java.util.UUID

class RestoredGeneration(
    val generation: LedgerGeneration,
    val dek: ByteArray,
)

/**
 * Atomic generation switch restore service.
 * Always creates a safety backup of the active ledger first, re-encrypts the restored backup
 * under a brand-new local DEK, validates schema/invariants/envelope unwrap before touching
 * the active pointer, and atomically switches `active_generation.json`.
 */
object GenerationRestoreService {
    fun restore(
        backup: PreparedBackup,
        current: SqlCipherDatabase,
        access: LedgerAccessGate,
        rootDir: File,
        backupPassword: String,
        safetyBackupFile: File,
        applicationPassword: String,
        recovery: RecoveryKey,
        now: Instant = Instant.now(),
        iterations: Int? = null,
        fault: (GenerationFaultPoint) -> Unit = {},
    ): RestoredGeneration {
        val permit = access.beginMaintenance()
        var closedCurrent = false
        try {
            val store = GenerationStore(rootDir)
            val previous = store.current()

            EncryptedBackupService.createAuthorized(
                source = current,
                password = backupPassword,
                destination = safetyBackupFile,
                temporaryRoot = store.temporaryRoot,
                now = now,
                iterations = iterations,
            )

            val id = UUID.randomUUID().toString()
            val folder = store.createDirectory(id)
            var completed = false

            val random = SecureRandom()
            val newDek = ByteArray(KeyEnvelope.DEK_BYTE_COUNT).also(random::nextBytes)
            var backupHex: ByteArray? = null
            var newHex: ByteArray? = null
            var pwUnwrapped: ByteArray? = null
            var rkUnwrapped: ByteArray? = null

            try {
                backupHex = hexPassphrase(backup.key)
                newHex = hexPassphrase(newDek)

                val envelope = SecurityEnvelope.create(
                    dek = newDek,
                    password = applicationPassword,
                    recovery = recovery,
                    generationId = id,
                    iterations = iterations,
                    nowEpochSeconds = now.epochSecond,
                    random = random,
                )

                val candidateDbFile = store.databaseFile(id)
                SqlCipherDatabase.open(
                    file = backup.databaseFile,
                    passphrase = backupHex,
                    create = true,
                    enableWal = false,
                ).use { imported ->
                    LedgerValidation.validate(imported, now = now)
                    val importedSchemaDigest = LedgerValidation.schemaDigest(imported)
                    ConsistentExportService.exportEncryptedSnapshot(
                        source = imported,
                        destination = candidateDbFile,
                        destinationPassphrase = newHex,
                    )
                    fault(GenerationFaultPoint.SNAPSHOT_EXPORTED)

                    SqlCipherDatabase.open(
                        file = candidateDbFile,
                        passphrase = newHex,
                        create = false,
                        enableWal = false,
                    ).use { candidate ->
                        val loaded = SecuritySettingsStore.load(candidate)
                        val resetSettings = loaded.copy(
                            requireAuthenticationAtLaunch = true,
                            automaticBackup = false,
                            lastBackupAt = null,
                            automaticBackupEnabledAt = null,
                        )
                        SecuritySettingsStore.saveAuthorized(
                            settings = resetSettings,
                            database = candidate,
                            now = now,
                        )
                        LedgerValidation.validate(candidate, now = now)
                        val candidateSchemaDigest = LedgerValidation.schemaDigest(candidate)
                        if (!MessageDigest.isEqual(importedSchemaDigest, candidateSchemaDigest)) {
                            throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
                        }
                    }
                }

                store.saveEnvelope(envelope)
                pwUnwrapped = envelope.unwrapWithPassword(applicationPassword)
                rkUnwrapped = envelope.unwrapWithRecovery(recovery)
                if (!MessageDigest.isEqual(pwUnwrapped, newDek) ||
                    !MessageDigest.isEqual(rkUnwrapped, newDek)
                ) {
                    throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
                }

                fault(GenerationFaultPoint.GENERATION_VALIDATED)
                fault(GenerationFaultPoint.BEFORE_POINTER_SWITCH)

                current.close()
                closedCurrent = true

                val generation = LedgerGeneration(id = id, previousId = previous?.id)
                store.activate(generation)
                fault(GenerationFaultPoint.AFTER_POINTER_SWITCH)

                val pwHex = hexPassphrase(pwUnwrapped)
                try {
                    SqlCipherDatabase.open(
                        file = candidateDbFile,
                        passphrase = pwHex,
                        create = false,
                        enableWal = true,
                    ).use { reopened ->
                        LedgerValidation.validate(reopened, now = now)
                    }
                } finally {
                    pwHex.wipe()
                }
                fault(GenerationFaultPoint.AFTER_REOPEN)

                completed = true
                return RestoredGeneration(generation = generation, dek = newDek.copyOf())
            } finally {
                newDek.wipe()
                backupHex?.wipe()
                newHex?.wipe()
                pwUnwrapped?.wipe()
                rkUnwrapped?.wipe()
                if (!completed && runCatching { store.current()?.id }.getOrNull() != id) {
                    folder.deleteRecursively()
                }
            }
        } finally {
            permit.release(lockLedger = closedCurrent)
        }
    }
}
