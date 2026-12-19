package com.abacus.data

import android.util.Log
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.crypto.wipe
import com.abacus.data.storage.SqlCipherDatabase
import com.abacus.data.storage.SqlCipherOpenException
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class WrongKeyTest {
    @Test
    fun wrongKeyRejectedWithoutDeletingOrModifyingDatabase() {
        val k1 = hexPassphrase(ByteArray(32) { (it + 10).toByte() })
        val k2 = hexPassphrase(ByteArray(32) { (it + 90).toByte() })
        val canary = "ABACUS-WRONG-KEY-CANARY"
        try {
            P0TestSupport.withTempDir { dir ->
                val dbFile = File(dir, "wrong-key.db")
                SqlCipherDatabase.open(dbFile, k1).use { db ->
                    db.immediateTransaction {
                        execute("CREATE TABLE p0_probe (id INTEGER PRIMARY KEY, label TEXT NOT NULL)")
                        execute("INSERT INTO p0_probe (id, label) VALUES (?, ?)", arrayOf(1L, canary))
                    }
                }

                assertTrue(dbFile.exists())
                val shaBefore = P0TestSupport.sha256Hex(dbFile)

                try {
                    SqlCipherDatabase.open(dbFile, k2, create = false).use {
                        fail("Opening database with wrong key must fail")
                    }
                } catch (expected: SqlCipherOpenException) {
                    Log.i(P0TestSupport.TAG, "WrongKeyTest rejected wrong key as expected")
                }

                assertTrue("Database file must NOT be deleted on wrong key", dbFile.exists())
                val shaAfter = P0TestSupport.sha256Hex(dbFile)
                assertEquals("Database file SHA-256 must remain unchanged on wrong key", shaBefore, shaAfter)

                SqlCipherDatabase.open(dbFile, k1, create = false).use { db ->
                    val readBack = db.query("SELECT label FROM p0_probe WHERE id = 1") { cursor ->
                        assertTrue(cursor.moveToFirst())
                        cursor.getString(0)
                    }
                    assertEquals(canary, readBack)
                }
            }
        } finally {
            k1.wipe()
            k2.wipe()
        }
    }
}
