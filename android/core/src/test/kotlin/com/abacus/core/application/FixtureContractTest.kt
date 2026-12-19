package com.abacus.core.application

import java.io.File
import java.time.LocalDate
import java.util.Currency
import java.util.Locale
import java.util.TimeZone
import kotlinx.serialization.json.Json
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class FixtureContractTest {
    private val json = Json { ignoreUnknownKeys = false }

    @Test
    fun jsonMatchesKotlinContract() {
        val path = requireNotNull(System.getProperty("abacus.fixtureFile")) {
            "abacus.fixtureFile system property must be set"
        }
        val file = File(path)
        assertTrue("Fixture file missing: $path", file.exists())

        val decoded = json.decodeFromString<FixtureDocument>(file.readText())
        assertEquals(FixtureContract.document, decoded)
    }

    @Test
    fun contractDataIntegrity() {
        val doc = FixtureContract.document
        assertEquals(1, doc.schemaVersion)
        assertEquals("Asia/Shanghai", doc.timeZone)
        assertEquals("zh-Hans", doc.locale)
        assertEquals("CNY", doc.currency)

        val txnIds = doc.transactions.map { it.id }
        assertEquals(txnIds.size, txnIds.distinct().size)
        doc.transactions.forEach { txn ->
            assertTrue("Transaction ${txn.id} amount must be > 0", txn.amountCents > 0)
            assertTrue(
                "Transaction ${txn.id} occurredAt must carry +08:00",
                txn.occurredAt.endsWith("+08:00"),
            )
            assertTrue(txn.kind in DemoTransaction.ALLOWED_KINDS)
        }

        val budgetIds = doc.budgets.map { it.id }
        assertEquals(budgetIds.size, budgetIds.distinct().size)
        doc.budgets.forEach { budget ->
            assertTrue("Budget ${budget.id} amount must be > 0", budget.amountCents > 0)
            val start = LocalDate.parse(budget.startDate)
            val end = LocalDate.parse(budget.endDate)
            assertTrue(!start.isAfter(end))
        }

        val locale = Locale.forLanguageTag("zh-Hans")
        assertEquals("zh", locale.language)
        assertEquals("Hans", locale.script)
        assertEquals(2, Currency.getInstance("CNY").defaultFractionDigits)
    }

    @Test
    fun fixedClockTodayRemainsAsiaShanghaiRegardlessOfJvmTimeZone() {
        val original = TimeZone.getDefault()
        val expected = LocalDate.of(2026, 9, 22)
        try {
            val clock = FixtureContract.fixedClock()
            TimeZone.setDefault(TimeZone.getTimeZone("America/Los_Angeles"))
            assertEquals(expected, clock.ledgerToday())

            TimeZone.setDefault(TimeZone.getTimeZone("Pacific/Kiritimati"))
            assertEquals(expected, clock.ledgerToday())
        } finally {
            TimeZone.setDefault(original)
        }
    }
}
