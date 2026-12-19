package com.abacus.data

import android.util.Log
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.crypto.wipe
import com.abacus.data.storage.SqlCipherDatabase
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class PlaintextScanTest {
    @Test
    fun openWalDatabaseAndTempDirsContainZeroPlaintextHits() {
        val canary = "ABACUS-P0-CANARY-早餐-3800"
        val needles = P0TestSupport.probeNeedles(canary)

        // Positive control in memory (never written to disk as plaintext)
        val positiveControl = "prefix $canary suffix".toByteArray(Charsets.UTF_8)
        assertEquals(1, P0TestSupport.scanBytes(positiveControl, needles))

        val key = hexPassphrase(ByteArray(32) { (it + 33).toByte() })
        try {
            P0TestSupport.withTempDir { dir ->
                val dbFile = File(dir, "scan.db")
                SqlCipherDatabase.open(dbFile, key, create = true, enableWal = true).use { db ->
                    db.immediateTransaction {
                        execute("CREATE TABLE p0_probe (id INTEGER PRIMARY KEY, label TEXT NOT NULL)")
                        for (i in 1..200) {
                            execute(
                                "INSERT INTO p0_probe (id, label) VALUES (?, ?)",
                                arrayOf(i.toLong(), "$canary-$i"),
                            )
                        }
                    }

                    val walFile = File(dir, "scan.db-wal")
                    assertTrue("WAL file must exist while open", walFile.exists())
                    assertTrue("WAL file must be non-empty", walFile.length() > 0L)

                    val scanDirs = buildList {
                        add(dir)
                        add(P0TestSupport.context().cacheDir)
                        System.getProperty("java.io.tmpdir")?.let { add(File(it)) }
                    }
                    val summary = P0TestSupport.scanDirectories(scanDirs, needles)
                    Log.i(
                        P0TestSupport.TAG,
                        "PlaintextScanTest filesScanned=${summary.filesScanned} bytesScanned=${summary.bytesScanned} hits=${summary.hits}",
                    )
                    assertTrue("Expected at least db and wal files scanned", summary.filesScanned >= 2)
                    assertEquals("Plaintext scan must have zero hits", 0, summary.hits)
                }
            }
        } finally {
            key.wipe()
        }
    }
}
