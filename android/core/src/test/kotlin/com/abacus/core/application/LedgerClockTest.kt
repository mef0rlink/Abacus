package com.abacus.core.application

import java.time.Instant
import java.time.LocalDate
import org.junit.Assert.assertEquals
import org.junit.Test

class LedgerClockTest {
    @Test
    fun fixedLedgerClockIsDeterministic() {
        val instant = Instant.parse("2026-09-22T04:00:00Z")
        val clock = FixedLedgerClock(instant)
        assertEquals(instant, clock.now())
        assertEquals(instant, clock.now())
        assertEquals(LocalDate.of(2026, 9, 22), clock.ledgerToday())
    }

    @Test
    fun ledgerTodayCrossesMidnightAtAsiaShanghaiBoundary() {
        val beforeMidnight = FixedLedgerClock(Instant.parse("2026-09-22T15:59:59Z"))
        assertEquals(LocalDate.of(2026, 9, 22), beforeMidnight.ledgerToday())

        val atMidnight = FixedLedgerClock(Instant.parse("2026-09-22T16:00:00Z"))
        assertEquals(LocalDate.of(2026, 9, 23), atMidnight.ledgerToday())
    }
}
