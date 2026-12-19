package com.abacus.data.crypto

import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import kotlin.math.min

/**
 * Pure Kotlin RFC 5869 HKDF-SHA256 using JDK HmacSHA256.
 */
object HkdfSha256 {
    private const val HASH_LEN = 32

    fun extract(salt: ByteArray?, ikm: ByteArray): ByteArray {
        val actualSalt = if (salt == null || salt.isEmpty()) ByteArray(HASH_LEN) else salt
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(actualSalt, "HmacSHA256"))
        return mac.doFinal(ikm)
    }

    fun expand(prk: ByteArray, info: ByteArray, outputLength: Int): ByteArray {
        require(outputLength in 1..(255 * HASH_LEN)) { "Invalid HKDF outputLength $outputLength" }
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(prk, "HmacSHA256"))
        val out = ByteArray(outputLength)
        var t = ByteArray(0)
        var offset = 0
        var counter = 1
        try {
            while (offset < outputLength) {
                mac.reset()
                if (t.isNotEmpty()) mac.update(t)
                if (info.isNotEmpty()) mac.update(info)
                mac.update(counter.toByte())
                val nextT = mac.doFinal()
                t.wipe()
                t = nextT
                val toCopy = min(t.size, outputLength - offset)
                System.arraycopy(t, 0, out, offset, toCopy)
                offset += toCopy
                counter += 1
            }
            return out
        } finally {
            t.wipe()
        }
    }

    fun deriveKey(ikm: ByteArray, salt: ByteArray?, info: ByteArray, outputLength: Int = HASH_LEN): ByteArray {
        val prk = extract(salt = salt, ikm = ikm)
        return try {
            expand(prk = prk, info = info, outputLength = outputLength)
        } finally {
            prk.wipe()
        }
    }
}
