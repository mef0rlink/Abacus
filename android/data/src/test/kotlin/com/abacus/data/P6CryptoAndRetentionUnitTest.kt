package com.abacus.data

import com.abacus.core.application.LedgerClock
import com.abacus.core.domain.CategorySnapshot
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerRevision
import com.abacus.core.domain.LedgerSnapshot
import com.abacus.core.domain.Money
import com.abacus.core.domain.Transaction
import com.abacus.core.domain.TransactionType
import com.abacus.data.crypto.HkdfSha256
import com.abacus.data.crypto.RecoveryKey
import com.abacus.data.crypto.SecurityEnvelope
import com.abacus.data.crypto.hexPassphrase
import com.abacus.data.crypto.wipe
import com.abacus.data.storage.BackupRetention
import com.abacus.data.storage.CsvExportService
import java.io.File
import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime
import java.util.UUID
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P6CryptoAndRetentionUnitTest {
    private fun shanghaiInstant(
        year: Int,
        month: Int,
        day: Int,
        hour: Int = 12,
        minute: Int = 0,
    ): Instant = ZonedDateTime.of(year, month, day, hour, minute, 0, 0, ZoneId.of("Asia/Shanghai")).toInstant()

    @Test
    fun hkdfSha256MatchesRfc5869TestVectors() {
        // RFC 5869 Appendix A.1 (Test Case 1)
        val ikm1 = ByteArray(22) { 0x0b }
        val salt1 = ByteArray(13) { it.toByte() }
        val info1 = ByteArray(10) { (0xf0 + it).toByte() }
        val expectedOkm1 = hexToBytes(
            "3cb25f25faacd57a90434f64d0362f2a" +
                "2d2d0a90cf1a5a4c5db02d56ecc4c5bf" +
                "34007208d5b887185865",
        )
        assertArrayEquals(expectedOkm1, HkdfSha256.deriveKey(ikm1, salt1, info1, 42))

        // RFC 5869 Appendix A.3 (Test Case 3: empty salt & info)
        val ikm3 = ByteArray(22) { 0x0b }
        val expectedOkm3 = hexToBytes(
            "8da4e775a563c18f715f802a063c5a31" +
                "b8a11f5c5ee1879ec3454e5f3c738d2d" +
                "9d201395faa4b61a96c8",
        )
        assertArrayEquals(expectedOkm3, HkdfSha256.deriveKey(ikm3, ByteArray(0), ByteArray(0), 42))
    }

    @Test
    fun recoveryKeyNormalizesValidatesChecksumAndRejectsTampering() {
        val generated = RecoveryKey.generate()
        val formatted = generated.formatted
        assertEquals(69, formatted.length)
        assertEquals(58, formatted.replace("-", "").length)

        val reparsed = RecoveryKey.parse(formatted.lowercase().replace("-", " "))
        assertEquals(generated, reparsed)

        val firstChar = if (formatted[0] == 'A') 'B' else 'A'
        val tampered = firstChar + formatted.drop(1)
        assertThrows(RuntimeException::class.java) {
            RecoveryKey.parse(tampered)
        }
        assertThrows(RuntimeException::class.java) {
            RecoveryKey.parse("short-key")
        }
        generated.wipe()
        reparsed.wipe()
    }

    @Test
    fun securityEnvelopeSupportsIndependentPasswordAndRecoveryPaths() {
        val dek = ByteArray(32) { (it + 7).toByte() }
        val recovery = RecoveryKey.generate()
        val envelope = SecurityEnvelope.create(
            dek = dek,
            password = "test-application-password",
            recovery = recovery,
            generationId = UUID.randomUUID().toString(),
            iterations = 100_000,
        )

        val pwDek = envelope.unwrapWithPassword("test-application-password")
        val rkDek = envelope.unwrapWithRecovery(recovery)
        assertArrayEquals(hexPassphrase(dek), hexPassphrase(pwDek))
        assertArrayEquals(hexPassphrase(dek), hexPassphrase(rkDek))

        assertThrows(RuntimeException::class.java) {
            envelope.unwrapWithPassword("wrong-password")
        }
        assertThrows(RuntimeException::class.java) {
            envelope.unwrapWithRecovery(RecoveryKey.generate())
        }

        val json = envelope.encodeJson()
        assertFalse(json.contains("test-application-password"))
        assertFalse(json.contains(recovery.formatted))

        // Tampering recovery path does not affect password path; tampered recovery path fails.
        val tamperedRecovery = envelope.copy(
            recoveryWrappedDEK = java.util.Base64.getEncoder().encodeToString(ByteArray(60) { 1 }),
        )
        assertThrows(RuntimeException::class.java) {
            tamperedRecovery.unwrapWithRecovery(recovery)
        }
        assertArrayEquals(dek, tamperedRecovery.unwrapWithPassword("test-application-password"))

        dek.wipe()
        pwDek.wipe()
        rkDek.wipe()
        recovery.wipe()
    }

    @Test
    fun retentionKeepsSevenDailyAndFourWeeklyWhileIgnoringSafetyAndUserFiles() {
        val now = shanghaiInstant(2026, 10, 9, 22, 0)
        val entries = mutableListOf<Pair<String, String>>()
        val safetyName = BackupRetention.fileName(at = now, safety = true)
        val unrelatedName = "family-backup.abacusbackup"
        entries += safetyName to safetyName
        entries += unrelatedName to unrelatedName

        for (day in 0 until 40) {
            val date = now.minusSeconds(day.toLong() * 86_400L)
            val name = BackupRetention.fileName(at = date)
            entries += name to name
        }

        val victims = BackupRetention.itemsToDelete(entries).toSet()
        val kept = entries.map { it.first }.filter { it !in victims }
        assertTrue(safetyName in kept)
        assertTrue(unrelatedName in kept)
        val autoKeptCount = kept.count { it.startsWith("abacus-auto-") }
        assertTrue("Expected 7..11 kept auto backups, got $autoKeptCount", autoKeptCount in 7..11)
    }

    @Test
    fun csvFormatUsesBomCrlfRfc3339AndFormulaInjectionDefense() {
        val occurred = shanghaiInstant(2026, 10, 9, 12, 0)
        val tx = Transaction(
            id = "csv-row",
            type = TransactionType.EXPENSE,
            amount = Money(12_345L),
            occurredAt = occurred,
            accountingDate = LedgerDate(2026, 10, 9),
            recordedAt = occurred,
            category = CategorySnapshot(categoryId = null, name = "=1+1"),
            note = " \t@SUM(1,2)\r\n\"quoted\"",
        )
        val bytes = CsvExportService.encode(
            LedgerSnapshot(
                revision = LedgerRevision(0),
                transactions = listOf(tx),
            ),
        )
        assertEquals(0xEF.toByte(), bytes[0])
        assertEquals(0xBB.toByte(), bytes[1])
        assertEquals(0xBF.toByte(), bytes[2])
        val csv = bytes.copyOfRange(3, bytes.size).toString(Charsets.UTF_8)
        assertTrue(csv.contains("2026-10-09T12:00:00+08:00"))
        assertTrue(csv.contains("\"123.45\""))
        assertTrue(csv.contains("\"'=1+1\""))
        assertTrue(csv.contains("\"' \t@SUM(1,2)\r\n\"\"quoted\"\"\""))
        assertTrue(csv.endsWith("\r\n"))
    }

    private fun hexToBytes(hex: String): ByteArray =
        ByteArray(hex.length / 2) { i ->
            hex.substring(i * 2, i * 2 + 2).toInt(16).toByte()
        }
}
