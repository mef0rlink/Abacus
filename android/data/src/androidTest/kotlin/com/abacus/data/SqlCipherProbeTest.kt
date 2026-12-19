package com.abacus.data

import android.util.Log
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.crypto.wipe
import com.abacus.data.storage.SqlCipherDatabase
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class SqlCipherProbeTest {
    @Test
    fun sqlCipherActiveWithExpectedPragmasAndEncryptedHeader() {
        val dek = ByteArray(32) { (it + 1).toByte() }
        val passphrase = hexPassphrase(dek)
        dek.wipe()
        try {
            P0TestSupport.withTempDir { dir ->
                val dbFile = File(dir, "probe.db")
                SqlCipherDatabase.open(dbFile, passphrase).use { db ->
                    val cipherVersion = db.cipherVersion()
                    val cipherProvider = db.cipherProvider()
                    val journalMode = db.journalMode()
                    val tempStore = db.tempStore()
                    val foreignKeys = db.foreignKeys()

                    Log.i(
                        P0TestSupport.TAG,
                        "SqlCipherProbeTest cipher_version=$cipherVersion cipher_provider=$cipherProvider journal_mode=$journalMode temp_store=$tempStore foreign_keys=$foreignKeys",
                    )

                    assertTrue("cipher_version must be non-empty", cipherVersion.isNotBlank())
                    assertTrue(
                        "journal_mode expected wal, got $journalMode",
                        journalMode.equals("wal", ignoreCase = true),
                    )
                    assertEquals(2, tempStore)
                    assertEquals(1, foreignKeys)

                    db.immediateTransaction {
                        execute("CREATE TABLE p0_probe (id INTEGER PRIMARY KEY, label TEXT NOT NULL)")
                        execute("INSERT INTO p0_probe (id, label) VALUES (?, ?)", arrayOf(1L, "probe-ok"))
                    }
                }

                assertTrue(dbFile.exists())
                val header = dbFile.inputStream().use { input ->
                    ByteArray(16).also { buf ->
                        val read = input.read(buf)
                        assertEquals(16, read)
                    }
                }
                val sqlitePlaintextHeader = "SQLite format 3\u0000".toByteArray(Charsets.US_ASCII)
                assertFalse(
                    "Database file must not start with plaintext SQLite header",
                    header.contentEquals(sqlitePlaintextHeader),
                )
            }
        } finally {
            passphrase.wipe()
        }
    }
}
