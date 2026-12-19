package com.abacus.data.crypto

import com.abacus.core.application.SecurityServiceException
import java.security.MessageDigest
import java.security.SecureRandom

/**
 * 256-bit recovery key with 4-byte SHA-256 checksum encoded as 58-char Base32 grouped in 5-char chunks,
 * matching macOS `RecoveryKey.swift` byte-for-byte.
 */
class RecoveryKey private constructor(
    private val keyBytes: ByteArray,
) {
    val formatted: String by lazy {
        val checksum = sha256Prefix4(keyBytes)
        val input = ByteArray(36)
        System.arraycopy(keyBytes, 0, input, 0, 32)
        System.arraycopy(checksum, 0, input, 32, 4)

        val chars = StringBuilder(58)
        var accumulator = 0
        var bits = 0
        for (b in input) {
            accumulator = (accumulator shl 8) or (b.toInt() and 0xFF)
            bits += 8
            while (bits >= 5) {
                bits -= 5
                chars.append(ALPHABET[(accumulator ushr bits) and 0x1F])
            }
        }
        if (bits > 0) {
            chars.append(ALPHABET[(accumulator shl (5 - bits)) and 0x1F])
        }
        input.wipe()

        val grouped = StringBuilder(69)
        for (i in 0 until chars.length) {
            if (i > 0 && i % 5 == 0) grouped.append('-')
            grouped.append(chars[i])
        }
        grouped.toString()
    }

    fun wrappingKey(salt: ByteArray): ByteArray =
        HkdfSha256.deriveKey(
            ikm = keyBytes,
            salt = salt,
            info = RECOVERY_DEK_INFO,
            outputLength = 32,
        )

    fun copyBytes(): ByteArray = keyBytes.copyOf()

    fun wipe() {
        keyBytes.wipe()
    }

    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is RecoveryKey) return false
        return MessageDigest.isEqual(keyBytes, other.keyBytes)
    }

    override fun hashCode(): Int = keyBytes.contentHashCode()

    companion object {
        private const val ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"
        private val RECOVERY_DEK_INFO = "Abacus recovery DEK v1".toByteArray(Charsets.UTF_8)
        private val ALPHABET_INDEX = IntArray(128) { -1 }.apply {
            for (i in ALPHABET.indices) {
                this[ALPHABET[i].code] = i
            }
        }

        fun generate(random: SecureRandom = SecureRandom()): RecoveryKey {
            val bytes = ByteArray(32).also(random::nextBytes)
            return RecoveryKey(bytes)
        }

        fun parse(formatted: String): RecoveryKey {
            val raw = buildString(64) {
                for (ch in formatted) {
                    if (!ch.isWhitespace() && ch != '-') {
                        append(ch.uppercaseChar())
                    }
                }
            }
            if (raw.length != 58) {
                throw SecurityServiceException(SecurityServiceException.Reason.INVALID_RECOVERY_KEY)
            }
            var accumulator = 0
            var bits = 0
            val decoded = ByteArray(36)
            var outIdx = 0
            for (ch in raw) {
                val code = ch.code
                val value = if (code in 0..127) ALPHABET_INDEX[code] else -1
                if (value < 0) {
                    decoded.wipe()
                    throw SecurityServiceException(SecurityServiceException.Reason.INVALID_RECOVERY_KEY)
                }
                accumulator = (accumulator shl 5) or value
                bits += 5
                if (bits >= 8) {
                    bits -= 8
                    if (outIdx >= decoded.size) {
                        decoded.wipe()
                        throw SecurityServiceException(SecurityServiceException.Reason.INVALID_RECOVERY_KEY)
                    }
                    decoded[outIdx++] = ((accumulator ushr bits) and 0xFF).toByte()
                }
            }
            val trailingMask = (1 shl bits) - 1
            if (outIdx != 36 || (accumulator and trailingMask) != 0) {
                decoded.wipe()
                throw SecurityServiceException(SecurityServiceException.Reason.INVALID_RECOVERY_KEY)
            }
            val key = decoded.copyOfRange(0, 32)
            val expectedChecksum = sha256Prefix4(key)
            val actualChecksum = decoded.copyOfRange(32, 36)
            decoded.wipe()
            if (!MessageDigest.isEqual(expectedChecksum, actualChecksum)) {
                key.wipe()
                throw SecurityServiceException(SecurityServiceException.Reason.INVALID_RECOVERY_KEY)
            }
            return RecoveryKey(key)
        }

        private fun sha256Prefix4(data: ByteArray): ByteArray =
            MessageDigest.getInstance("SHA-256").digest(data).copyOfRange(0, 4)
    }
}
