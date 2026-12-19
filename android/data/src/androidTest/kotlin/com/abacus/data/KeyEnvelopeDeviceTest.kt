package com.abacus.data

import android.util.Log
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.data.crypto.KeyEnvelopeException
import com.abacus.data.crypto.KeyEnvelopeFileStore
import com.abacus.data.crypto.KeyEnvelopeService
import com.abacus.data.crypto.Pbkdf2Parameters
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.crypto.wipe
import com.abacus.data.storage.SqlCipherDatabase
import java.io.File
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class KeyEnvelopeDeviceTest {
    private val service = KeyEnvelopeService()
    private val fileStore = KeyEnvelopeFileStore()

    @Test
    fun calibrationKatFileStoreAndSqlCipherOpenOnDevice() {
        // 1. Calibration on device
        val calibrated = service.calibratedIterations(targetMillis = 300L)
        assertTrue(calibrated in Pbkdf2Parameters.MINIMUM_ITERATIONS..Pbkdf2Parameters.MAXIMUM_ITERATIONS)

        val salt = "0123456789abcdef".toByteArray(Charsets.UTF_8)
        val start = System.nanoTime()
        val derived = service.pbkdf2Sha256("CalibrationProbe", salt, calibrated, 32)
        val measuredMs = (System.nanoTime() - start) / 1_000_000L
        derived.wipe()
        Log.i(
            P0TestSupport.TAG,
            "KeyEnvelopeDeviceTest calibratedIterations=$calibrated measuredMs=$measuredMs",
        )

        // 2. PBKDF2 KAT on device (RFC + non-ASCII)
        val rfcSalt = "salt".toByteArray(Charsets.UTF_8)
        val c1 = service.pbkdf2Sha256("password", rfcSalt, iterations = 1, keyLengthBytes = 32)
        assertEquals(
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b",
            c1.joinToString("") { "%02x".format(it) },
        )

        val nonAsciiPass = "密码Abacus✓"
        val nonAsciiActual = service.pbkdf2Sha256(nonAsciiPass, salt, iterations = 1000, keyLengthBytes = 32)
        val nonAsciiExpected = P0TestSupport.referencePbkdf2HmacSha256(
            password = nonAsciiPass.toByteArray(Charsets.UTF_8),
            salt = salt,
            iterations = 1000,
            dkLen = 32,
        )
        assertArrayEquals(
            "Device PBKDF2 non-ASCII UTF-8 must match reference HMAC loop",
            nonAsciiExpected,
            nonAsciiActual,
        )

        // 3. Create envelope -> save/load -> unwrap -> open SQLCipher
        P0TestSupport.withTempDir { dir ->
            val created = service.createEnvelope(
                passphrase = "密码Abacus✓-passphrase",
                iterations = calibrated,
            )
            val envelopeFile = File(dir, "envelope.json")
            fileStore.save(created.envelope, envelopeFile)
            val loaded = fileStore.load(envelopeFile)
            assertEquals(created.envelope, loaded)

            val unwrapped = service.unwrapDek("密码Abacus✓-passphrase", loaded)
            assertArrayEquals(created.dek, unwrapped)

            try {
                service.unwrapDek("wrong-passphrase", loaded)
                fail("Wrong passphrase must fail unwrap")
            } catch (e: KeyEnvelopeException) {
                assertEquals(KeyEnvelopeException.Reason.AUTHENTICATION_FAILED, e.reason)
            }

            val dbKey = hexPassphrase(unwrapped)
            created.dek.wipe()
            unwrapped.wipe()

            try {
                val dbFile = File(dir, "envelope-ledger.db")
                SqlCipherDatabase.open(dbFile, dbKey).use { db ->
                    db.immediateTransaction {
                        execute("CREATE TABLE p0_probe (id INTEGER PRIMARY KEY, label TEXT NOT NULL)")
                        execute("INSERT INTO p0_probe (id, label) VALUES (?, ?)", arrayOf(1L, "envelope-ok"))
                    }
                    val label = db.query("SELECT label FROM p0_probe WHERE id = 1") { c ->
                        assertTrue(c.moveToFirst())
                        c.getString(0)
                    }
                    assertEquals("envelope-ok", label)
                }
            } finally {
                dbKey.wipe()
            }
        }
    }
}
