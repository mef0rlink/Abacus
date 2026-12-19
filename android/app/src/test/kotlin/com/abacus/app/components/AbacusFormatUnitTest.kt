package com.abacus.app.components

import com.abacus.core.domain.Money
import com.abacus.core.domain.TransactionType
import java.time.Instant
import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Test

class AbacusFormatUnitTest {
    @Test
    fun yuanFormatsNegativeAmountsWithLeadingMinusBeforeCurrencySymbol() {
        assertEquals("¥0.00", MoneyFormat.yuan(Money.ZERO))
        assertEquals("¥42.50", MoneyFormat.yuan(Money(4250)))
        assertEquals("-¥42.00", MoneyFormat.yuan(Money(-4200)))
        assertEquals("-¥0.05", MoneyFormat.yuan(Money(-5)))
        assertEquals("-¥42.00", MoneyFormat.signed(TransactionType.EXPENSE, Money(4200)))
    }

    @Test
    fun greetingUsesProvidedOrSystemTimezoneInsteadOfHardcodedShanghai() {
        // 2026-12-19T07:30:00Z = 02:30 in America/New_York (EST) = 15:30 in Asia/Shanghai (CST)
        val instant = Instant.parse("2026-12-19T07:30:00Z")
        assertEquals("夜深了", DateFormat.greeting(instant, ZoneId.of("America/New_York")))
        assertEquals("下午好", DateFormat.greeting(instant, ZoneId.of("Asia/Shanghai")))

        val morningUtc = Instant.parse("2026-12-19T14:00:00Z") // 09:00 EST
        assertEquals("早上好", DateFormat.greeting(morningUtc, ZoneId.of("America/New_York")))

        val noonUtc = Instant.parse("2026-12-19T17:30:00Z") // 12:30 EST
        assertEquals("中午好", DateFormat.greeting(noonUtc, ZoneId.of("America/New_York")))

        val eveningUtc = Instant.parse("2026-12-19T23:30:00Z") // 18:30 EST
        assertEquals("晚上好", DateFormat.greeting(eveningUtc, ZoneId.of("America/New_York")))
    }
}
