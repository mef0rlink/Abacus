package com.abacus.data.crypto

import org.junit.Assert.assertEquals
import org.junit.Test

class DatabaseKeyTest {
    @Test
    fun hexPassphraseFormats32BytesTo64LowercaseAscii() {
        val dek = ByteArray(32) { it.toByte() }
        val hexBytes = hexPassphrase(dek)
        assertEquals(64, hexBytes.size)
        assertEquals(
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            String(hexBytes, Charsets.US_ASCII),
        )
    }
}
