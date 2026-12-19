package com.abacus.core.application

import java.time.Instant
import java.time.LocalDate

/**
 * Deterministic clock abstraction for ledger operations and testing.
 */
interface LedgerClock {
    fun now(): Instant
}

/**
 * Production clock backed by the system UTC clock.
 */
object SystemLedgerClock : LedgerClock {
    override fun now(): Instant = Instant.now()
}

/**
 * Deterministic clock returning a fixed instant.
 */
class FixedLedgerClock(private val instant: Instant) : LedgerClock {
    override fun now(): Instant = instant
}

/**
 * Compatibility alias to the domain-owned [com.abacus.core.domain.LedgerTimeZone].
 */
typealias LedgerTimeZone = com.abacus.core.domain.LedgerTimeZone

/**
 * Returns today's accounting date in [LedgerTimeZone.ID] (Asia/Shanghai).
 * Uses Instant.atZone().toLocalDate() for Android API 26 compatibility.
 */
fun LedgerClock.ledgerToday(): LocalDate = now().atZone(LedgerTimeZone.ID).toLocalDate()
