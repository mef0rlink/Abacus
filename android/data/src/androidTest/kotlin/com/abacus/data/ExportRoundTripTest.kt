package com.abacus.data

import android.util.Log
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.crypto.wipe
import com.abacus.data.storage.ConsistentExportService
import com.abacus.data.storage.SqlCipherDatabase
import com.abacus.data.storage.SqlCipherOpenException
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class ExportRoundTripTest {
    @Test
    fun sqlCipherExportAndRestoreRoundTripPreservesSchemaRowsAndUserVersion() {
        val k1 = hexPassphrase(ByteArray(32) { (it + 1).toByte() })
        val k2 = hexPassphrase(ByteArray(32) { (it + 2).toByte() })
        val k3 = hexPassphrase(ByteArray(32) { (it + 3).toByte() })
        val canary = "ABACUS-EXPORT-CANARY-午餐-3800"
        val needles = P0TestSupport.probeNeedles(canary)

        try {
            P0TestSupport.withTempDir { dir ->
                val sourceFile = File(dir, "source.db")
                val snapshotDir = File(dir, "snapshot")
                val snapshotFile = File(snapshotDir, "export.db")
                val restoredDir = File(dir, "restored")
                val restoredFile = File(restoredDir, "restored.db")

                val sourceFingerprint = SqlCipherDatabase.open(sourceFile, k1).use { source ->
                    source.immediateTransaction {
                        execute("CREATE TABLE p0_probe (id INTEGER PRIMARY KEY, label TEXT NOT NULL)")
                        execute("INSERT INTO p0_probe (id, label) VALUES (?, ?)", arrayOf(1L, "$canary-1"))
                        execute("INSERT INTO p0_probe (id, label) VALUES (?, ?)", arrayOf(2L, "$canary-2"))
                        execute("INSERT INTO p0_probe (id, label) VALUES (?, ?)", arrayOf(3L, "九月工资-1000000"))
                    }
                    source.userVersion = 5
                    val fp = P0TestSupport.fingerprint(source)

                    ConsistentExportService.exportEncryptedSnapshot(
                        source = source,
                        destination = snapshotFile,
                        destinationPassphrase = k2,
                    )

                    try {
                        ConsistentExportService.exportEncryptedSnapshot(
                            source = source,
                            destination = snapshotFile,
                            destinationPassphrase = k2,
                        )
                        fail("Export to existing destination must be rejected")
                    } catch (_: IllegalStateException) {
                        // expected
                    }
                    fp
                }

                assertTrue(snapshotFile.exists())
                val snapshotShaBefore = P0TestSupport.sha256Hex(snapshotFile)
                try {
                    SqlCipherDatabase.open(snapshotFile, k3, create = false).use {
                        fail("Opening snapshot with wrong key must fail")
                    }
                } catch (_: SqlCipherOpenException) {
                    // expected
                }
                assertEquals(snapshotShaBefore, P0TestSupport.sha256Hex(snapshotFile))

                SqlCipherDatabase.open(snapshotFile, k2, create = false).use { snapshot ->
                    assertEquals(5, snapshot.userVersion)
                    val snapshotFp = P0TestSupport.fingerprint(snapshot)
                    assertEquals(sourceFingerprint, snapshotFp)
                }

                ConsistentExportService.restoreSnapshot(
                    snapshot = snapshotFile,
                    snapshotPassphrase = k2,
                    target = restoredFile,
                    targetPassphrase = k3,
                )

                SqlCipherDatabase.open(restoredFile, k3, create = false).use { restored ->
                    assertEquals(5, restored.userVersion)
                    val restoredFp = P0TestSupport.fingerprint(restored)
                    assertEquals(sourceFingerprint, restoredFp)
                }

                val scan = P0TestSupport.scanDirectories(listOf(snapshotDir, restoredDir), needles)
                Log.i(
                    P0TestSupport.TAG,
                    "ExportRoundTripTest userVersion=${sourceFingerprint.userVersion} rows=${sourceFingerprint.rowCount} scanHits=${scan.hits}",
                )
                assertEquals(0, scan.hits)
            }
        } finally {
            k1.wipe()
            k2.wipe()
            k3.wipe()
        }
    }
}
