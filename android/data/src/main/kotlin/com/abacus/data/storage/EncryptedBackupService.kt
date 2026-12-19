package com.abacus.data.storage

import com.abacus.core.application.BackupSummary
import com.abacus.core.application.LedgerAccessGate
import com.abacus.core.application.SecurityServiceException
import com.abacus.data.crypto.HkdfSha256
import com.abacus.data.crypto.KeyEnvelope
import com.abacus.data.crypto.KeyEnvelopeException
import com.abacus.data.crypto.KeyEnvelopeService
import com.abacus.data.crypto.SecurityEnvelope
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.crypto.wipe
import com.abacus.data.storage.SecuritySettingsStore.toAppleEpochDouble
import com.abacus.data.storage.SecuritySettingsStore.toInstantFromAppleEpoch
import java.io.EOFException
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.nio.ByteBuffer
import java.security.GeneralSecurityException
import java.security.MessageDigest
import java.security.SecureRandom
import java.time.Instant
import java.util.Base64
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

class PreparedBackup internal constructor(
    val summary: BackupSummary,
    val directory: File,
    internal val key: ByteArray,
) {
    val databaseFile: File
        get() = File(directory, "ledger.db")

    fun discard() {
        key.wipe()
        directory.deleteRecursively()
    }
}

/**
 * Cross-platform `ABACUSB1` encrypted backup container service.
 * Wire-compatible with macOS `EncryptedBackupService.swift`.
 */
object EncryptedBackupService {
    private val MAGIC = "ABACUSB1".toByteArray(Charsets.US_ASCII)
    private val MANIFEST_INFO = "Abacus authenticated backup manifest v1".toByteArray(Charsets.UTF_8)
    private const val FORMAT_VERSION: Int = 1
    private const val MAX_HEADER_BYTES: Int = 1024 * 1024
    private const val MAX_DATABASE_BYTES: Long = 4L * 1024L * 1024L * 1024L
    private const val BUFFER_BYTES: Int = 1024 * 1024

    private val wireJson = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    @Serializable
    private data class HeaderWire(
        val formatVersion: Int,
        val envelope: KeyEnvelope,
        val encryptedManifest: String,
    )

    @Serializable
    private data class BackupSummaryWire(
        val createdAt: Double,
        val schemaVersion: Int,
        val transactionCount: Int,
        val budgetCount: Int,
        val categoryCount: Int,
        val revision: Long,
    )

    @Serializable
    private data class ManifestWire(
        val summary: BackupSummaryWire,
        val databaseDigest: String,
        val schemaDigest: String,
        val databaseByteCount: Long,
    )

    fun create(
        source: SqlCipherDatabase,
        access: LedgerAccessGate,
        password: String,
        destination: File,
        temporaryRoot: File,
        now: Instant = Instant.now(),
        iterations: Int? = null,
        fault: (GenerationFaultPoint) -> Unit = {},
    ): BackupSummary {
        val permit = access.beginMaintenance()
        return try {
            createAuthorized(
                source = source,
                password = password,
                destination = destination,
                temporaryRoot = temporaryRoot,
                now = now,
                iterations = iterations,
                fault = fault,
            )
        } finally {
            permit.release()
        }
    }

    internal fun createAuthorized(
        source: SqlCipherDatabase,
        password: String,
        destination: File,
        temporaryRoot: File,
        now: Instant = Instant.now(),
        iterations: Int? = null,
        fault: (GenerationFaultPoint) -> Unit = {},
    ): BackupSummary {
        if (password.length < SecurityEnvelope.MINIMUM_PASSWORD_LENGTH) {
            throw SecurityServiceException(SecurityServiceException.Reason.PASSWORD_TOO_SHORT)
        }
        val destParent = destination.parentFile
            ?: throw SecurityServiceException(SecurityServiceException.Reason.DIRECTORY_UNAVAILABLE)
        if (!destParent.exists() && !destParent.mkdirs()) {
            throw SecurityServiceException(SecurityServiceException.Reason.DIRECTORY_UNAVAILABLE)
        }

        val folder = File(temporaryRoot, "backup-${UUID.randomUUID()}")
        DurableFile.privateDirectory(folder)
        val pendingFile = File(destParent, ".abacus-pending-${UUID.randomUUID()}")

        val random = SecureRandom()
        val keyService = KeyEnvelopeService(random)
        val resolvedIterations = iterations ?: keyService.calibratedIterations()
        val created = keyService.createEnvelope(
            passphrase = password,
            iterations = resolvedIterations,
            nowEpochSeconds = now.epochSecond,
        )
        val dek = created.dek
        var hexKey: ByteArray? = null

        try {
            val exportedFile = File(folder, "ledger.db")
            hexKey = hexPassphrase(dek)
            ConsistentExportService.exportEncryptedSnapshot(
                source = source,
                destination = exportedFile,
                destinationPassphrase = hexKey,
            )
            fault(GenerationFaultPoint.SNAPSHOT_EXPORTED)

            val summary: BackupSummary
            val schemaDigest: ByteArray
            SqlCipherDatabase.open(exportedFile, hexKey, create = false, enableWal = false).use { exported ->
                summary = LedgerValidation.validate(exported, now = now)
                schemaDigest = LedgerValidation.schemaDigest(exported)
                val sourceSchemaDigest = LedgerValidation.schemaDigest(source)
                if (!MessageDigest.isEqual(sourceSchemaDigest, schemaDigest)) {
                    throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
                }
            }

            val size = exportedFile.length()
            if (size <= 0L || size > MAX_DATABASE_BYTES) {
                throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
            }

            val encoder = Base64.getEncoder()
            val manifest = ManifestWire(
                summary = BackupSummaryWire(
                    createdAt = summary.createdAt.toAppleEpochDouble(),
                    schemaVersion = summary.schemaVersion,
                    transactionCount = summary.transactionCount,
                    budgetCount = summary.budgetCount,
                    categoryCount = summary.categoryCount,
                    revision = summary.revision,
                ),
                databaseDigest = encoder.encodeToString(LedgerValidation.fileDigest(exportedFile)),
                schemaDigest = encoder.encodeToString(schemaDigest),
                databaseByteCount = size,
            )
            val manifestJsonBytes = wireJson.encodeToString(manifest)
                .replace("/", "\\/")
                .toByteArray(Charsets.UTF_8)

            val encryptedManifest = sealManifest(
                manifestJsonBytes = manifestJsonBytes,
                backupDek = dek,
                random = random,
            )
            val headerBytes = wireJson.encodeToString(
                HeaderWire(
                    formatVersion = FORMAT_VERSION,
                    envelope = created.envelope,
                    encryptedManifest = encoder.encodeToString(encryptedManifest),
                ),
            ).toByteArray(Charsets.UTF_8)

            if (headerBytes.size > MAX_HEADER_BYTES) {
                throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
            }

            FileOutputStream(pendingFile).use { out ->
                out.write(MAGIC)
                out.write(ByteBuffer.allocate(4).putInt(headerBytes.size).array())
                out.write(headerBytes)
                FileInputStream(exportedFile).use { input ->
                    val buffer = ByteArray(BUFFER_BYTES)
                    while (true) {
                        val read = input.read(buffer)
                        if (read <= 0) break
                        out.write(buffer, 0, read)
                    }
                }
                out.fd.sync()
            }

            // Authenticate and inspect the completed container before publishing it.
            val verified = prepare(file = pendingFile, password = password, temporaryRoot = temporaryRoot)
            verified.discard()

            DurableFile.syncFile(pendingFile)
            DurableFile.replace(temporary = pendingFile, destination = destination)
            return summary
        } finally {
            dek.wipe()
            hexKey?.wipe()
            folder.deleteRecursively()
            if (pendingFile.exists()) {
                pendingFile.delete()
            }
        }
    }

    fun prepare(
        file: File,
        password: String,
        temporaryRoot: File,
    ): PreparedBackup {
        if (!file.exists()) {
            throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
        }
        val folder = File(temporaryRoot, "restore-${UUID.randomUUID()}")
        DurableFile.privateDirectory(folder)
        var dek: ByteArray? = null
        var hexKey: ByteArray? = null
        try {
            val manifest: ManifestWire
            val summary: BackupSummary
            val dbFile = File(folder, "ledger.db")

            FileInputStream(file).use { input ->
                val magic = readExactly(input, MAGIC.size)
                if (!MessageDigest.isEqual(magic, MAGIC)) {
                    throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
                }
                val lengthBytes = readExactly(input, 4)
                val headerLength = ByteBuffer.wrap(lengthBytes).getInt()
                if (headerLength <= 0 || headerLength > MAX_HEADER_BYTES) {
                    throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
                }
                val headerText = readExactly(input, headerLength).toString(Charsets.UTF_8)
                val header = wireJson.decodeFromString<HeaderWire>(headerText)
                if (header.formatVersion != FORMAT_VERSION) {
                    throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
                }

                dek = try {
                    KeyEnvelopeService().unwrapDek(passphrase = password, envelope = header.envelope)
                } catch (e: KeyEnvelopeException) {
                    throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP, cause = e)
                }

                val encryptedManifest = Base64.getDecoder().decode(header.encryptedManifest)
                val manifestBytes = openManifest(encryptedManifest = encryptedManifest, backupDek = dek!!)
                manifest = wireJson.decodeFromString<ManifestWire>(manifestBytes.toString(Charsets.UTF_8))

                val schemaVersion = manifest.summary.schemaVersion
                if (schemaVersion <= 0 || schemaVersion > LedgerSchema.CURRENT_VERSION) {
                    throw SecurityServiceException(SecurityServiceException.Reason.UNSUPPORTED_SCHEMA)
                }
                if (manifest.databaseByteCount <= 0L || manifest.databaseByteCount > MAX_DATABASE_BYTES) {
                    throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
                }

                summary = BackupSummary(
                    createdAt = manifest.summary.createdAt.toInstantFromAppleEpoch(),
                    schemaVersion = schemaVersion,
                    transactionCount = manifest.summary.transactionCount,
                    budgetCount = manifest.summary.budgetCount,
                    categoryCount = manifest.summary.categoryCount,
                    revision = manifest.summary.revision,
                )

                FileOutputStream(dbFile).use { output ->
                    copyExact(input = input, output = output, byteCount = manifest.databaseByteCount)
                    output.fd.sync()
                }
                // Reject trailing corrupted bytes beyond declared payload length.
                if (input.read() != -1) {
                    throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
                }
            }

            val expectedDigest = Base64.getDecoder().decode(manifest.databaseDigest)
            if (!MessageDigest.isEqual(LedgerValidation.fileDigest(dbFile), expectedDigest)) {
                throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
            }

            hexKey = hexPassphrase(dek!!)
            val expectedSchemaDigest = Base64.getDecoder().decode(manifest.schemaDigest)
            SqlCipherDatabase.open(dbFile, hexKey, create = true, enableWal = false).use { database ->
                if (database.userVersion != summary.schemaVersion) {
                    throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
                }
                if (!MessageDigest.isEqual(LedgerValidation.schemaDigest(database), expectedSchemaDigest)) {
                    throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
                }
                if (database.userVersion < LedgerSchema.CURRENT_VERSION) {
                    LedgerSchema.migrate(database)
                }
                val actual = LedgerValidation.validate(database, now = summary.createdAt)
                if (actual.transactionCount != summary.transactionCount ||
                    actual.budgetCount != summary.budgetCount ||
                    actual.categoryCount != summary.categoryCount ||
                    actual.revision != summary.revision
                ) {
                    throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
                }
            }

            val retainedKey = dek!!
            dek = null
            return PreparedBackup(summary = summary, directory = folder, key = retainedKey)
        } catch (e: SecurityServiceException) {
            dek?.wipe()
            folder.deleteRecursively()
            throw e
        } catch (t: Throwable) {
            dek?.wipe()
            folder.deleteRecursively()
            throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP, cause = t)
        } finally {
            hexKey?.wipe()
        }
    }

    private fun manifestKey(backupDek: ByteArray): ByteArray =
        HkdfSha256.deriveKey(
            ikm = backupDek,
            salt = MAGIC,
            info = MANIFEST_INFO,
            outputLength = 32,
        )

    private fun sealManifest(
        manifestJsonBytes: ByteArray,
        backupDek: ByteArray,
        random: SecureRandom,
    ): ByteArray {
        val key = manifestKey(backupDek)
        val nonce = ByteArray(KeyEnvelope.NONCE_BYTE_COUNT).also(random::nextBytes)
        return try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(
                Cipher.ENCRYPT_MODE,
                SecretKeySpec(key, "AES"),
                GCMParameterSpec(KeyEnvelope.TAG_BYTE_COUNT * 8, nonce),
            )
            cipher.updateAAD(MAGIC)
            val sealed = cipher.doFinal(manifestJsonBytes)
            ByteArray(nonce.size + sealed.size).also { out ->
                System.arraycopy(nonce, 0, out, 0, nonce.size)
                System.arraycopy(sealed, 0, out, nonce.size, sealed.size)
            }
        } finally {
            key.wipe()
        }
    }

    private fun openManifest(
        encryptedManifest: ByteArray,
        backupDek: ByteArray,
    ): ByteArray {
        if (encryptedManifest.size <= KeyEnvelope.NONCE_BYTE_COUNT + KeyEnvelope.TAG_BYTE_COUNT) {
            throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
        }
        val key = manifestKey(backupDek)
        val nonce = encryptedManifest.copyOfRange(0, KeyEnvelope.NONCE_BYTE_COUNT)
        val body = encryptedManifest.copyOfRange(KeyEnvelope.NONCE_BYTE_COUNT, encryptedManifest.size)
        return try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(
                Cipher.DECRYPT_MODE,
                SecretKeySpec(key, "AES"),
                GCMParameterSpec(KeyEnvelope.TAG_BYTE_COUNT * 8, nonce),
            )
            cipher.updateAAD(MAGIC)
            cipher.doFinal(body)
        } catch (e: GeneralSecurityException) {
            throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP, cause = e)
        } finally {
            key.wipe()
        }
    }

    private fun readExactly(input: FileInputStream, count: Int): ByteArray {
        val buffer = ByteArray(count)
        var offset = 0
        while (offset < count) {
            val read = input.read(buffer, offset, count - offset)
            if (read <= 0) throw EOFException("Unexpected EOF reading backup header")
            offset += read
        }
        return buffer
    }

    private fun copyExact(input: FileInputStream, output: FileOutputStream, byteCount: Long) {
        val buffer = ByteArray(BUFFER_BYTES)
        var remaining = byteCount
        while (remaining > 0L) {
            val toRead = kotlin.math.min(remaining, buffer.size.toLong()).toInt()
            val read = input.read(buffer, 0, toRead)
            if (read <= 0) {
                throw SecurityServiceException(SecurityServiceException.Reason.INVALID_BACKUP)
            }
            output.write(buffer, 0, read)
            remaining -= read.toLong()
        }
    }
}
