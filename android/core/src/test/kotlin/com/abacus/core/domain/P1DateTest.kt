package com.abacus.core.domain

import java.time.Instant
import java.time.LocalDate
import java.time.ZoneOffset
import java.util.TimeZone
import kotlinx.serialization.SerializationException
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class P1DateTest {
    private val json = Json { ignoreUnknownKeys = false }

    @Test
    fun ledgerTimeZoneIsFixedToAsiaShanghai() {
        assertEquals("Asia/Shanghai", LedgerTimeZone.IDENTIFIER)
        assertEquals("Asia/Shanghai", LedgerTimeZone.ID.id)
    }

    @Test
    fun iso8601ParsingRejectsInvalidDates() {
        assertEquals(P1.date(2026, 9, 22), LedgerDate.parseIsoOrNull("2026-09-22"))
        assertEquals(P1.date(2024, 2, 29), LedgerDate.parseIsoOrNull("2024-02-29"))
        assertEquals(P1.date(2026, 9, 22), LedgerDate.parseIsoOrNull("2026-9-22"))

        assertNull(LedgerDate.parseIsoOrNull("2023-02-29"))
        assertNull(LedgerDate.parseIsoOrNull("2100-02-29"))
        assertNull(LedgerDate.parseIsoOrNull("2026-13-01"))
        assertNull(LedgerDate.parseIsoOrNull("2026-09-31"))
        assertNull(LedgerDate.parseIsoOrNull("10000-01-01"))
        assertNull(LedgerDate.parseIsoOrNull("0000-01-01"))
        assertNull(LedgerDate.parseIsoOrNull("nope"))
        assertNull(LedgerDate.parseIsoOrNull("2026--01"))
    }

    @Test
    fun dateArithmeticAcrossBoundaries() {
        assertEquals(P1.date(2026, 2, 1), P1.date(2026, 1, 31).nextDay())
        assertEquals(P1.date(2024, 2, 29), P1.date(2024, 2, 28).nextDay())
        assertEquals(P1.date(2024, 3, 1), P1.date(2024, 2, 29).nextDay())
        assertEquals(P1.date(2024, 2, 29), P1.date(2024, 3, 1).previousDay())
        assertEquals(P1.date(2027, 1, 1), P1.date(2026, 12, 31).nextDay())
        assertEquals(2L, P1.date(2024, 3, 1).daysSince(P1.date(2024, 2, 28)))
    }

    @Test
    fun weekStartsOnMonday() {
        val monday = P1.date(2026, 9, 7)
        val sunday = P1.date(2026, 9, 13)
        assertEquals(0, monday.mondayBasedWeekdayIndex)
        assertEquals(monday, monday.startOfWeek())
        assertEquals(6, sunday.mondayBasedWeekdayIndex)
        assertEquals(monday, sunday.startOfWeek())
        assertEquals(sunday, monday.plusDays(6L))
    }

    @Test
    fun monthBounds() {
        assertEquals(P1.date(2026, 9, 1), P1.date(2026, 9, 22).startOfMonth())
        assertEquals(P1.date(2026, 9, 30), P1.date(2026, 9, 22).endOfMonth())
        assertEquals(P1.date(2024, 2, 29), P1.date(2024, 2, 10).endOfMonth())
        assertEquals(P1.date(2027, 1, 1), P1.date(2026, 12, 5).startOfNextMonth())
    }

    @Test
    fun dateArithmeticFailsExplicitlyWhenOutOfRange() {
        assertNull(LedgerDate.ofOrNull(0, 1, 1))
        assertNull(LedgerDate.ofOrNull(10_000, 1, 1))

        val last = P1.date(9999, 12, 31)
        val nextEx = assertThrows(LocalDateException.OutOfSupportedRange::class.java) {
            last.nextDay()
        }
        assertEquals(LocalDateException.OutOfSupportedRange(9999, 12, 31), nextEx)

        val nextMonthEx = assertThrows(LocalDateException.OutOfSupportedRange::class.java) {
            last.startOfNextMonth()
        }
        assertEquals(LocalDateException.OutOfSupportedRange(9999, 12, 31), nextMonthEx)

        val first = P1.date(1, 1, 1)
        val prevEx = assertThrows(LocalDateException.OutOfSupportedRange::class.java) {
            first.previousDay()
        }
        assertEquals(LocalDateException.OutOfSupportedRange(1, 1, 1), prevEx)

        val day = P1.date(2026, 9, 22)
        assertNotEquals(Instant.EPOCH, day.startOfDay())
        assertEquals(day, LedgerDate.fromInstant(day.startOfDay()))
        assertEquals(P1.instant(day, hour = 0), day.startOfDay())
        assertEquals(0L, day.daysSince(day))
        assertEquals(1L, P1.date(2026, 9, 23).daysSince(day))
    }

    @Test
    fun inclusiveVsHalfOpenAndOverlaps() {
        val range = P1.range(P1.date(2026, 8, 1), P1.date(2026, 8, 31))
        assertTrue(P1.date(2026, 8, 1) in range)
        assertTrue(P1.date(2026, 8, 31) in range)
        assertFalse(P1.date(2026, 9, 1) in range)
        assertEquals(P1.date(2026, 9, 1), range.halfOpenEnd())
        assertTrue(range.containsHalfOpen(P1.date(2026, 8, 31)))
        assertFalse(range.containsHalfOpen(P1.date(2026, 9, 1)))

        val a = P1.range(P1.date(2026, 8, 27), P1.date(2027, 1, 8))
        val b = P1.range(P1.date(2026, 9, 1), P1.date(2026, 9, 30))
        val c = P1.range(P1.date(2027, 1, 9), P1.date(2027, 2, 1))
        assertTrue(a.overlaps(b))
        assertTrue(b.overlaps(a))
        assertFalse(a.overlaps(c))
    }

    @Test
    fun invertedRangeThrowsInvalidDateRange() {
        val ex = assertThrows(LedgerInvariantViolation.InvalidDateRange::class.java) {
            P1.range(P1.date(2026, 9, 2), P1.date(2026, 9, 1))
        }
        assertEquals(
            LedgerInvariantViolation.InvalidDateRange(P1.date(2026, 9, 2), P1.date(2026, 9, 1)),
            ex,
        )
    }

    @Test
    fun accountingDateUsesAsiaShanghaiRegardlessOfJvmTimeZone() {
        val original = TimeZone.getDefault()
        try {
            // 2026-08-31 17:00 UTC is 2026-09-01 01:00 in Asia/Shanghai.
            val occurred = LocalDate.of(2026, 8, 31).atTime(17, 0).toInstant(ZoneOffset.UTC)
            val recorded = LocalDate.of(2026, 9, 2).atTime(2, 0).toInstant(ZoneOffset.UTC)

            TimeZone.setDefault(TimeZone.getTimeZone("America/Los_Angeles"))
            val ts1 = LedgerTimestamps.create(occurredAt = occurred, recordedAt = recorded)
            assertEquals(P1.date(2026, 9, 1), ts1.accountingDate)
            assertEquals(P1.date(2026, 9, 2), ts1.recordedDate())

            TimeZone.setDefault(TimeZone.getTimeZone("Pacific/Kiritimati"))
            val ts2 = LedgerTimestamps.create(occurredAt = occurred, recordedAt = recorded)
            assertEquals(P1.date(2026, 9, 1), ts2.accountingDate)
        } finally {
            TimeZone.setDefault(original)
        }
    }

    @Test
    fun instantAndJavaDateBoundsThrowOutOfSupportedRange() {
        val bceInstant = LocalDate.of(0, 3, 15).atStartOfDay(ZoneOffset.UTC).toInstant()
        val bceEx = assertThrows(LocalDateException.OutOfSupportedRange::class.java) {
            LedgerDate.fromInstant(bceInstant)
        }
        assertEquals(0, bceEx.year)

        val beyondInstant = LocalDate.of(10_000, 1, 1).atStartOfDay(ZoneOffset.UTC).toInstant()
        val beyondEx = assertThrows(LocalDateException.OutOfSupportedRange::class.java) {
            LedgerDate.fromInstant(beyondInstant)
        }
        assertEquals(LocalDateException.OutOfSupportedRange(10_000, 1, 1), beyondEx)

        assertThrows(LocalDateException.OutOfSupportedRange::class.java) {
            LedgerDate.fromJavaLocalDate(LocalDate.of(0, 1, 1))
        }
        assertThrows(LocalDateException.OutOfSupportedRange::class.java) {
            LedgerDate.fromJavaLocalDate(LocalDate.of(10_000, 1, 1))
        }
        assertThrows(LocalDateException.OutOfSupportedRange::class.java) {
            P1.date(2026, 9, 22).plusDays(Long.MAX_VALUE)
        }
        assertThrows(LocalDateException.OutOfSupportedRange::class.java) {
            P1.date(2026, 9, 22).plusDays(Long.MIN_VALUE)
        }

        val validInstant = P1.instant(P1.date(2026, 9, 22))
        assertThrows(LocalDateException.OutOfSupportedRange::class.java) {
            LedgerTimestamps.create(occurredAt = beyondInstant, recordedAt = validInstant)
        }

        val lazyTs = LedgerTimestamps.create(occurredAt = validInstant, recordedAt = beyondInstant)
        assertThrows(LocalDateException.OutOfSupportedRange::class.java) {
            lazyTs.recordedDate()
        }
    }

    @Test
    fun jsonSerializationValidatesDateComponents() {
        val date = P1.date(2026, 9, 22)
        val encoded = json.encodeToString(date)
        assertEquals(date, json.decodeFromString<LedgerDate>(encoded))

        val decoded = json.decodeFromString<LedgerDate>("""{"year":2026,"month":9,"day":22}""")
        assertEquals(date, decoded)
        assertEquals(P1.instant(decoded, hour = 0), decoded.startOfDay())

        assertThrows(SerializationException::class.java) {
            json.decodeFromString<LedgerDate>("""{"year":2026,"month":2,"day":30}""")
        }
        assertThrows(SerializationException::class.java) {
            json.decodeFromString<LedgerDate>("""{"year":0,"month":1,"day":1}""")
        }
    }

    @Test
    fun timestampsRejectMismatchedAccountingDate() {
        val day = P1.date(2026, 9, 22)
        val occurred = P1.instant(day)
        val mismatched = P1.date(2026, 9, 23)
        assertThrows(IllegalArgumentException::class.java) {
            LedgerTimestamps(
                occurredAt = occurred,
                accountingDate = mismatched,
                recordedAt = occurred,
            )
        }
    }
}
