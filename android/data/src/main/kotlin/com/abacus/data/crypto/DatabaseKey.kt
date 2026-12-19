package com.abacus.data.crypto

private val HEX_DIGITS = "0123456789abcdef".toByteArray(Charsets.US_ASCII)

/**
 * Encodes a 256-bit DEK into the 64-byte lowercase hex ASCII passphrase expected by SQLCipher,
 * matching the macOS LedgerFactory hexPassphrase contract.
 */
fun hexPassphrase(dek: ByteArray): ByteArray {
    require(dek.size == KeyEnvelope.DEK_BYTE_COUNT) {
        "DEK must be ${KeyEnvelope.DEK_BYTE_COUNT} bytes, got ${dek.size}"
    }
    val out = ByteArray(dek.size * 2)
    for (i in dek.indices) {
        val v = dek[i].toInt() and 0xFF
        out[i * 2] = HEX_DIGITS[v ushr 4]
        out[i * 2 + 1] = HEX_DIGITS[v and 0x0F]
    }
    return out
}

fun ByteArray.wipe() {
    fill(0)
}
