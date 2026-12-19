package com.abacus.data.storage

import java.time.Instant
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class TimestampCodecTest {
    @Test
    fun epochSecondsDoubleRoundTripsMillisecondInstantsLosslessly() {
        val samples = listOf(
            Instant.EPOCH,
            Instant.parse("2026-09-22T12:34:56.789Z"),
            Instant.parse("2026-08-31T23:59:59.999Z"),
            Instant.parse("1969-12-31T23:59:59.123Z"),
            Instant.parse("9999-12-31T23:59:59.000Z"),
        )
        for (sample in samples) {
            val encoded = sample.toEpochSecondsDouble()
            val decoded = encoded.toInstantFromEpochSeconds("test.column")
            assertEquals("Round-trip mismatch for $sample", sample, decoded)
        }
    }

    @Test
    fun nonFiniteAndOutOfRangeTimestampsThrowLedgerDataCorrupt() {
        assertThrows(LedgerDataCorruptException::class.java) {
            Double.NaN.toInstantFromEpochSeconds("test.nan")
        }
        assertThrows(LedgerDataCorruptException::class.java) {
            Double.POSITIVE_INFINITY.toInstantFromEpochSeconds("test.inf")
        }
        assertThrows(LedgerDataCorruptException::class.java) {
            1.0e15.toInstantFromEpochSeconds("test.huge")
        }
    }
}
