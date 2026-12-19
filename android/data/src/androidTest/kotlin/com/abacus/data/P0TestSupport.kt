package com.abacus.data

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import com.abacus.data.storage.SqlCipherDatabase
import java.io.File
import java.security.MessageDigest
import java.util.UUID

internal object P0TestSupport {
    const val TAG = "AbacusP0"

    fun context(): Context = ApplicationProvider.getApplicationContext()

    inline fun withTempDir(block: (dir: File) -> Unit) {
        val base = File(context().noBackupFilesDir, "p0-tests/${UUID.randomUUID()}")
        base.mkdirs()
        try {
            block(base)
        } finally {
            base.deleteRecursively()
        }
    }

    fun sha256Hex(file: File): String = sha256Hex(file.readBytes())

    fun sha256Hex(bytes: ByteArray): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
        return digest.joinToString("") { "%02x".format(it) }
    }

    fun countOccurrences(haystack: ByteArray, needle: ByteArray): Int {
        if (needle.isEmpty() || haystack.size < needle.size) return 0
        var count = 0
        var i = 0
        val limit = haystack.size - needle.size
        while (i <= limit) {
            var matched = true
            for (j in needle.indices) {
                if (haystack[i + j] != needle[j]) {
                    matched = false
                    break
                }
            }
            if (matched) {
                count++
                i += needle.size
            } else {
                i++
            }
        }
        return count
    }

    fun scanBytes(bytes: ByteArray, needles: List<ByteArray>): Int {
        var total = 0
        for (needle in needles) {
            total += countOccurrences(bytes, needle)
        }
        return total
    }

    data class ScanSummary(
        val filesScanned: Int,
        val bytesScanned: Long,
        val hits: Int,
    )

    fun scanDirectories(directories: List<File>, needles: List<ByteArray>): ScanSummary {
        var files = 0
        var bytes = 0L
        var hits = 0
        val visited = HashSet<String>()
        for (dir in directories) {
            if (!dir.exists()) continue
            val canonicalRoot = dir.canonicalPath
            if (!visited.add(canonicalRoot)) continue
            dir.walkTopDown().forEach { entry ->
                if (entry.isFile && entry.canRead()) {
                    val data = entry.readBytes()
                    files++
                    bytes += data.size.toLong()
                    hits += scanBytes(data, needles)
                }
            }
        }
        return ScanSummary(filesScanned = files, bytesScanned = bytes, hits = hits)
    }

    data class DbFingerprint(
        val userVersion: Int,
        val schemaStatements: List<String>,
        val rowCount: Int,
        val rowsSha256: String,
    )

    fun fingerprint(db: SqlCipherDatabase, table: String = "p0_probe"): DbFingerprint {
        val rowsText = StringBuilder()
        var count = 0
        db.query("SELECT id, label FROM $table ORDER BY id ASC") { cursor ->
            while (cursor.moveToNext()) {
                count++
                rowsText.append(cursor.getLong(0))
                    .append('|')
                    .append(cursor.getString(1))
                    .append('\n')
            }
        }
        return DbFingerprint(
            userVersion = db.userVersion,
            schemaStatements = db.schemaStatements(),
            rowCount = count,
            rowsSha256 = sha256Hex(rowsText.toString().toByteArray(Charsets.UTF_8)),
        )
    }

    fun probeNeedles(canary: String): List<ByteArray> = listOf(
        canary.toByteArray(Charsets.UTF_8),
        canary.toByteArray(Charsets.UTF_16LE),
        canary.toByteArray(Charsets.UTF_16BE),
        "CREATE TABLE p0_probe".toByteArray(Charsets.UTF_8),
    )

    fun referencePbkdf2HmacSha256(
        password: ByteArray,
        salt: ByteArray,
        iterations: Int,
        dkLen: Int,
    ): ByteArray {
        val hLen = 32
        val blockCount = (dkLen + hLen - 1) / hLen
        val mac = javax.crypto.Mac.getInstance("HmacSHA256")
        mac.init(javax.crypto.spec.SecretKeySpec(password, "HmacSHA256"))
        val result = ByteArray(blockCount * hLen)
        for (blockIndex in 1..blockCount) {
            val intBytes = byteArrayOf(
                (blockIndex ushr 24).toByte(),
                (blockIndex ushr 16).toByte(),
                (blockIndex ushr 8).toByte(),
                blockIndex.toByte(),
            )
            mac.reset()
            mac.update(salt)
            var u = mac.doFinal(intBytes)
            val t = u.copyOf()
            for (iter in 2..iterations) {
                mac.reset()
                u = mac.doFinal(u)
                for (j in t.indices) {
                    t[j] = (t[j].toInt() xor u[j].toInt()).toByte()
                }
            }
            System.arraycopy(t, 0, result, (blockIndex - 1) * hLen, hLen)
        }
        return result.copyOf(dkLen)
    }
}
