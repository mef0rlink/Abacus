package com.abacus.data.storage

import com.abacus.core.application.SecurityServiceException
import com.abacus.data.crypto.SecurityEnvelope
import java.io.File
import java.io.FileOutputStream
import java.nio.channels.FileChannel
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption
import java.util.UUID
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

@Serializable
data class LedgerGeneration(
    val id: String,
    val previousId: String? = null,
)

enum class GenerationFaultPoint {
    SNAPSHOT_EXPORTED,
    GENERATION_VALIDATED,
    BEFORE_POINTER_SWITCH,
    AFTER_POINTER_SWITCH,
    AFTER_REOPEN,
}

object DurableFile {
    fun privateDirectory(directory: File) {
        if (!directory.exists() && !directory.mkdirs()) {
            throw SecurityServiceException(SecurityServiceException.Reason.IO_FAILURE)
        }
    }

    fun writeAtomic(bytes: ByteArray, destination: File) {
        val parent = destination.parentFile
            ?: throw SecurityServiceException(SecurityServiceException.Reason.IO_FAILURE)
        privateDirectory(parent)
        val temporary = File(parent, ".pending-${UUID.randomUUID()}")
        try {
            FileOutputStream(temporary).use { out ->
                out.write(bytes)
                out.fd.sync()
            }
            replace(temporary = temporary, destination = destination)
        } catch (e: SecurityServiceException) {
            throw e
        } catch (t: Throwable) {
            throw SecurityServiceException(SecurityServiceException.Reason.IO_FAILURE, cause = t)
        } finally {
            if (temporary.exists()) {
                temporary.delete()
            }
        }
    }

    fun replace(temporary: File, destination: File) {
        val parent = destination.parentFile
            ?: throw SecurityServiceException(SecurityServiceException.Reason.IO_FAILURE)
        try {
            Files.move(
                temporary.toPath(),
                destination.toPath(),
                StandardCopyOption.REPLACE_EXISTING,
                StandardCopyOption.ATOMIC_MOVE,
            )
        } catch (_: Throwable) {
            try {
                Files.move(
                    temporary.toPath(),
                    destination.toPath(),
                    StandardCopyOption.REPLACE_EXISTING,
                )
            } catch (t: Throwable) {
                throw SecurityServiceException(SecurityServiceException.Reason.IO_FAILURE, cause = t)
            }
        }
        syncDirectory(parent)
    }

    fun syncFile(file: File) {
        try {
            FileChannel.open(file.toPath(), StandardOpenOption.READ).use { channel ->
                channel.force(true)
            }
        } catch (t: Throwable) {
            throw SecurityServiceException(SecurityServiceException.Reason.IO_FAILURE, cause = t)
        }
    }

    fun syncDirectory(directory: File) {
        runCatching {
            FileChannel.open(directory.toPath(), StandardOpenOption.READ).use { channel ->
                channel.force(true)
            }
        }
    }
}

class GenerationStore(val rootDir: File) {
    val pointerFile: File = File(rootDir, "active_generation.json")
    val generationsRoot: File = File(rootDir, "generations")
    val safetyBackupsDir: File = File(rootDir, "safety-backups")
    val temporaryRoot: File = File(rootDir, "temporary")

    val legacyDatabaseFile: File = File(rootDir, "ledger.db")
    val legacyEnvelopeFile: File = File(rootDir, "envelope.json")

    val hasExistingLedger: Boolean
        get() = pointerFile.exists() || legacyDatabaseFile.exists()

    val requiresSecurityUpgrade: Boolean
        get() = legacyDatabaseFile.exists() && !pointerFile.exists()

    fun directory(id: String): File = File(generationsRoot, id)

    fun databaseFile(id: String): File = File(directory(id), "ledger.db")

    fun envelopeFile(id: String): File = File(directory(id), "envelope.json")

    fun current(): LedgerGeneration? {
        if (!pointerFile.exists()) return null
        return try {
            val bytes = pointerFile.readBytes()
            if (bytes.size >= 4096) {
                throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION)
            }
            val generation = strictJson.decodeFromString<LedgerGeneration>(bytes.toString(Charsets.UTF_8))
            UUID.fromString(generation.id)
            generation.previousId?.let { UUID.fromString(it) }
            if (!databaseFile(generation.id).exists() || !envelopeFile(generation.id).exists()) {
                throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION)
            }
            generation
        } catch (e: SecurityServiceException) {
            throw e
        } catch (t: Throwable) {
            throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION, cause = t)
        }
    }

    fun createDirectory(id: String): File {
        val validUuid = runCatching { UUID.fromString(id) }.isSuccess
        if (!validUuid) {
            throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION)
        }
        val target = directory(id)
        if (target.exists()) {
            throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION)
        }
        DurableFile.privateDirectory(target)
        return target
    }

    fun loadEnvelope(generation: LedgerGeneration): SecurityEnvelope {
        val file = envelopeFile(generation.id)
        val bytes = try {
            file.readBytes()
        } catch (t: Throwable) {
            throw SecurityServiceException(SecurityServiceException.Reason.UNSUPPORTED_ENVELOPE, cause = t)
        }
        if (bytes.size >= 64 * 1024) {
            throw SecurityServiceException(SecurityServiceException.Reason.UNSUPPORTED_ENVELOPE)
        }
        val envelope = SecurityEnvelope.decodeJson(bytes.toString(Charsets.UTF_8))
        if (envelope.generationID != generation.id) {
            throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION)
        }
        return envelope
    }

    fun saveEnvelope(envelope: SecurityEnvelope) {
        val json = envelope.encodeJson()
        DurableFile.writeAtomic(
            bytes = json.toByteArray(Charsets.UTF_8),
            destination = envelopeFile(envelope.generationID),
        )
    }

    fun activate(generation: LedgerGeneration) {
        val validUuid = runCatching { UUID.fromString(generation.id) }.isSuccess
        if (!validUuid) {
            throw SecurityServiceException(SecurityServiceException.Reason.INVALID_GENERATION)
        }
        DurableFile.syncFile(databaseFile(generation.id))
        DurableFile.syncFile(envelopeFile(generation.id))
        DurableFile.syncDirectory(directory(generation.id))
        DurableFile.syncDirectory(generationsRoot)
        val encoded = strictJson.encodeToString(generation).toByteArray(Charsets.UTF_8)
        DurableFile.writeAtomic(bytes = encoded, destination = pointerFile)
    }

    companion object {
        private val strictJson = Json {
            ignoreUnknownKeys = false
            encodeDefaults = true
        }
    }
}
