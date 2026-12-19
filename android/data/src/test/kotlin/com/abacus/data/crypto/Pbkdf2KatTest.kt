package com.abacus.data.crypto

import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test

class Pbkdf2KatTest {
    private val service = KeyEnvelopeService()

    @Test
    fun rfc6070StyleSha256KnownAnswerVectors() {
        val salt = "salt".toByteArray(Charsets.UTF_8)

        val c1 = service.pbkdf2Sha256("password", salt, iterations = 1, keyLengthBytes = 32)
        assertEquals(
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b",
            c1.toHex(),
        )

        val c2 = service.pbkdf2Sha256("password", salt, iterations = 2, keyLengthBytes = 32)
        assertEquals(
            "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43",
            c2.toHex(),
        )

        val c4096 = service.pbkdf2Sha256("password", salt, iterations = 4096, keyLengthBytes = 32)
        assertEquals(
            "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a",
            c4096.toHex(),
        )
    }

    @Test
    fun nonAsciiUtf8PassphraseMatchesReferenceHmacLoop() {
        val passphrase = "密码Abacus✓"
        val salt = "abacus-salt-2026".toByteArray(Charsets.UTF_8)
        val actual = service.pbkdf2Sha256(passphrase, salt, iterations = 1000, keyLengthBytes = 32)
        val expected = referencePbkdf2HmacSha256(
            password = passphrase.toByteArray(Charsets.UTF_8),
            salt = salt,
            iterations = 1000,
            dkLen = 32,
        )
        assertArrayEquals(expected, actual)
    }

    private fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it) }

    companion object {
        fun referencePbkdf2HmacSha256(
            password: ByteArray,
            salt: ByteArray,
            iterations: Int,
            dkLen: Int,
        ): ByteArray {
            val hLen = 32
            val blockCount = (dkLen + hLen - 1) / hLen
            val mac = Mac.getInstance("HmacSHA256")
            mac.init(SecretKeySpec(password, "HmacSHA256"))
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
}
