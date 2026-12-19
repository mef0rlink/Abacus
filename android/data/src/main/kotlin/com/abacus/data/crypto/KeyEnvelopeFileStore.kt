package com.abacus.data.crypto

import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.nio.file.AtomicMoveNotSupportedException
import java.nio.file.Files
import java.nio.file.StandardCopyOption

/**
 * Stores and loads [KeyEnvelope] JSON files outside the encrypted SQLCipher database.
 */
class KeyEnvelopeFileStore {
    fun save(envelope: KeyEnvelope, destination: File) {
        val parent = destination.parentFile
        if (parent != null && !parent.exists() && !parent.mkdirs()) {
            throw IOException("Failed to create parent directory for ${destination.absolutePath}")
        }
        val payload = envelope.encodeJson().toByteArray(Charsets.UTF_8)
        val tmpFile = File(parent ?: File("."), "${destination.name}.tmp")
        try {
            FileOutputStream(tmpFile).use { fos ->
                fos.write(payload)
                fos.flush()
                fos.fd.sync()
            }
            val sourcePath = tmpFile.toPath()
            val targetPath = destination.toPath()
            try {
                Files.move(
                    sourcePath,
                    targetPath,
                    StandardCopyOption.REPLACE_EXISTING,
                    StandardCopyOption.ATOMIC_MOVE,
                )
            } catch (_: AtomicMoveNotSupportedException) {
                Files.move(
                    sourcePath,
                    targetPath,
                    StandardCopyOption.REPLACE_EXISTING,
                )
            }
        } catch (t: Throwable) {
            tmpFile.delete()
            throw t
        }
    }

    fun load(source: File): KeyEnvelope {
        val content = source.readText(Charsets.UTF_8)
        return KeyEnvelope.decodeJson(content)
    }
}
