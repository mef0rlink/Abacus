package com.abacus.data

import com.abacus.core.application.LocalReminderKind
import com.abacus.core.application.LocalReminderRequest
import com.abacus.core.application.RecurringCadence
import com.abacus.core.application.RecurringPostingMode
import com.abacus.core.application.RecurringTemplate
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import com.abacus.data.platform.AppIconSwitcher
import com.abacus.data.platform.ReminderNotificationSpec
import com.abacus.data.platform.ReminderScheduleCodec
import com.abacus.data.storage.SqlCipherRecurringService
import java.time.Instant
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class P7ReminderAndIconUnitTest {
    private fun shanghai(y: Int, m: Int, d: Int, hour: Int = 0): Instant =
        LedgerDate(y, m, d).startOfDay().plusSeconds(hour * 3600L)

    @Test
    fun notificationCopyIsGenericAndNeverContainsFinancialContent() {
        for (kind in LocalReminderKind.entries) {
            val text = ReminderNotificationSpec.title(kind) + ReminderNotificationSpec.body(kind)
            assertFalse(text.contains("¥"))
            assertFalse(text.any { it.isDigit() })
        }
        assertEquals("Abacus 记账提醒", ReminderNotificationSpec.title(LocalReminderKind.DAILY))
        assertEquals("Abacus 记账提醒", ReminderNotificationSpec.title(LocalReminderKind.EMPTY_DAY))
        assertEquals("到时间了，打开 Abacus 检查今天的账目。", ReminderNotificationSpec.body(LocalReminderKind.DAILY))
        assertEquals("Abacus 周期账目提醒", ReminderNotificationSpec.title(LocalReminderKind.RECURRING))
        assertEquals(
            "有一项周期支出到期。打开 Abacus 完成记账。",
            ReminderNotificationSpec.body(LocalReminderKind.RECURRING),
        )
        LocalReminderKind.entries.forEach {
            assertEquals(it, ReminderNotificationSpec.kindFromWire(ReminderNotificationSpec.wireName(it)))
        }
    }

    @Test
    fun templateJsonUsesMacOsCompatibleKeysAndRoundTrips() {
        val rule = RecurringTemplate(
            id = "r-1",
            name = "房租",
            amount = Money(120_000),
            cadence = RecurringCadence.MONTHLY,
            startDate = LedgerDate(2026, 1, 31),
            categoryId = "cat-housing",
            categoryName = "住房",
            budgetIds = listOf("b1"),
            note = "fixed",
            enabled = true,
            postingMode = RecurringPostingMode.AUTOMATIC,
        )
        val json = SqlCipherRecurringService.encode(rule)
        for (key in listOf("\"id\"", "\"name\"", "\"amount\"", "\"cents\":120000", "\"cadence\":\"monthly\"", "\"startDate\"",
            "\"year\":2026", "\"categoryID\"", "\"categoryName\"", "\"budgetIDs\"", "\"note\"", "\"enabled\"", "\"postingMode\":\"automatic\"")) {
            assertTrue("missing $key in $json", json.contains(key))
        }
        assertEquals(rule, SqlCipherRecurringService.decode(json))

        // Legacy macOS payload without postingMode / optional keys decodes as confirmation mode.
        val legacy = """{"id":"x","name":"订阅","amount":{"cents":500},"cadence":"weekly","startDate":{"year":2026,"month":2,"day":28},"budgetIDs":[],"note":"","enabled":false}"""
        val decoded = SqlCipherRecurringService.decode(legacy)
        assertEquals(RecurringPostingMode.CONFIRMATION, decoded.postingMode)
        assertEquals(RecurringCadence.WEEKLY, decoded.cadence)
        assertEquals(LedgerDate(2026, 2, 28), decoded.startDate)
        assertFalse(decoded.enabled)
        assertNull(decoded.categoryId)
    }

    @Test
    fun storedReminderMetadataHoldsNoFinancialContent() {
        val request = LocalReminderRequest(
            id = "abacus.p7.recurring-rule-1-2026-10-10",
            kind = LocalReminderKind.RECURRING,
            fireAt = shanghai(2026, 10, 10, 21),
            ruleId = "rule-1",
            dueDate = LedgerDate(2026, 10, 10),
        )
        val encoded = ReminderScheduleCodec.encode(listOf(ReminderScheduleCodec.toStored(request)))
        assertFalse(encoded.contains("房租"))
        assertFalse(encoded.contains("cents"))
        assertFalse(encoded.contains("amount"))
        assertEquals(listOf(ReminderScheduleCodec.toStored(request)), ReminderScheduleCodec.decode(encoded))
        assertTrue(ReminderScheduleCodec.decode("not json").isEmpty())
        assertTrue(ReminderScheduleCodec.decode(null).isEmpty())
    }

    @Test
    fun dailyReminderRollsForwardAndExpiredOneShotsAreDropped() {
        val daily = ReminderScheduleCodec.StoredReminder(
            id = "abacus.p7.daily",
            kind = "daily",
            fireAtMillis = shanghai(2026, 10, 10, 21).toEpochMilli(),
            dueDate = "2026-10-10",
            repeats = true,
        )
        val oneShot = daily.copy(id = "abacus.p7.empty.2026-10-10", kind = "emptyDay", repeats = false)
        val future = oneShot.copy(
            id = "abacus.p7.empty.2026-10-20",
            fireAtMillis = shanghai(2026, 10, 20, 21).toEpochMilli(),
            dueDate = "2026-10-20",
        )
        val now = shanghai(2026, 10, 13, 8).toEpochMilli()
        val result = ReminderScheduleCodec.advanceAll(listOf(daily, oneShot, future), now)
        assertEquals(listOf("abacus.p7.daily", "abacus.p7.empty.2026-10-20"), result.map { it.id })
        val rolled = result.first()
        assertEquals(shanghai(2026, 10, 13, 21).toEpochMilli(), rolled.fireAtMillis)
        assertEquals("2026-10-13", rolled.dueDate)
        // Not yet due -> unchanged.
        assertEquals(daily, ReminderScheduleCodec.advanced(daily, shanghai(2026, 10, 10, 9).toEpochMilli()))
    }

    @Test
    fun iconAliasMappingCoversAllThreeThemesWithDistinctComponents() {
        val aliases = AppIconSwitcher.DEFAULT_ALIASES
        assertEquals(setOf("systemNative", "warmLedger", "darkData"), aliases.keys)
        assertEquals(3, aliases.values.toSet().size)
        assertTrue(aliases.values.all { it.startsWith("com.abacus.app.android.MainActivityAlias") })
    }
}
