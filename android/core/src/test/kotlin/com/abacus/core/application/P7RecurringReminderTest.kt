package com.abacus.core.application

import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import java.time.Instant
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class P7RecurringReminderTest {
    private fun date(y: Int, m: Int, d: Int) = LedgerDate(y, m, d)

    private fun shanghai(y: Int, m: Int, d: Int, hour: Int = 0, minute: Int = 0): Instant =
        date(y, m, d).startOfDay().plusSeconds(hour * 3600L + minute * 60L)

    private fun rule(
        id: String = "rule",
        cadence: RecurringCadence = RecurringCadence.MONTHLY,
        start: LedgerDate = date(2026, 10, 10),
        enabled: Boolean = true,
        mode: RecurringPostingMode = RecurringPostingMode.AUTOMATIC,
    ) = RecurringTemplate(
        id = id,
        name = "房租",
        amount = Money(10_000),
        cadence = cadence,
        startDate = start,
        enabled = enabled,
        postingMode = mode,
    )

    @Test
    fun dailyAndWeeklyAdvanceByFixedDays() {
        assertEquals(date(2026, 10, 11), rule(cadence = RecurringCadence.DAILY).next(date(2026, 10, 10)))
        assertEquals(date(2026, 10, 17), rule(cadence = RecurringCadence.WEEKLY).next(date(2026, 10, 10)))
        assertEquals(date(2027, 1, 1), rule(cadence = RecurringCadence.DAILY).next(date(2026, 12, 31)))
    }

    @Test
    fun monthlyDay31ClampsToShortMonthsAndReturnsToOriginalDay() {
        val r = rule(start = date(2026, 1, 31))
        val feb = r.next(date(2026, 1, 31))
        assertEquals(date(2026, 2, 28), feb)
        val mar = r.next(feb)
        assertEquals(date(2026, 3, 31), mar)
        val apr = r.next(mar)
        assertEquals(date(2026, 4, 30), apr)
        assertEquals(date(2026, 5, 31), r.next(apr))
    }

    @Test
    fun monthlyDay29And30HandleLeapAndCommonYears() {
        val d29 = rule(start = date(2027, 1, 29))
        assertEquals(date(2027, 2, 28), d29.next(date(2027, 1, 29)))
        assertEquals(date(2027, 3, 29), d29.next(date(2027, 2, 28)))
        val leap = rule(start = date(2028, 1, 29))
        assertEquals(date(2028, 2, 29), leap.next(date(2028, 1, 29)))
        val d30 = rule(start = date(2027, 1, 30))
        assertEquals(date(2027, 2, 28), d30.next(date(2027, 1, 30)))
        assertEquals(date(2027, 3, 30), d30.next(date(2027, 2, 28)))
        assertEquals(date(2028, 1, 15), rule(start = date(2027, 12, 15)).next(date(2027, 12, 15)))
    }

    @Test
    fun firstOccurrenceFastForwardsWithoutReplay() {
        val start = date(2026, 1, 31)
        assertEquals(start, rule(start = start).firstOccurrence(date(2025, 12, 1)))
        assertEquals(start, rule(start = start).firstOccurrence(start))
        assertEquals(date(2027, 5, 1), rule(cadence = RecurringCadence.DAILY, start = start).firstOccurrence(date(2027, 5, 1)))
        // Weekly: Jan 31 2026 is a Saturday; next on-or-after Feb 10 is Feb 14.
        assertEquals(
            date(2026, 2, 14),
            rule(cadence = RecurringCadence.WEEKLY, start = start).firstOccurrence(date(2026, 2, 10)),
        )
        assertEquals(
            date(2026, 2, 14),
            rule(cadence = RecurringCadence.WEEKLY, start = start).firstOccurrence(date(2026, 2, 14)),
        )
        // Monthly day 31: Feb 28 candidate is earlier than Feb 28? equal -> Feb 28.
        assertEquals(date(2026, 2, 28), rule(start = start).firstOccurrence(date(2026, 2, 5)))
        assertEquals(date(2026, 3, 31), rule(start = start).firstOccurrence(date(2026, 3, 1)))
        // Past the month's candidate -> next month.
        assertEquals(date(2026, 4, 30), rule(start = start).firstOccurrence(date(2026, 3, 31).plusDays(1)))
    }

    @Test
    fun draftCarriesTemplateFieldsAsExpense() {
        val r = rule().copy(categoryId = "cat-food", categoryName = "餐饮", budgetIds = listOf("b1", "b2"), note = "固定")
        val draft = r.draft(date(2026, 10, 10))
        assertEquals(QuickEntryKind.EXPENSE, draft.kind)
        assertEquals("100.00", draft.amountText)
        assertEquals(date(2026, 10, 10).startOfDay(), draft.occurredAt)
        assertEquals(listOf("b1", "b2"), draft.budgetIds)
        assertEquals("固定", draft.note)
        assertEquals("cat-food", draft.categoryId)
    }

    @Test
    fun wireNamesRoundTripAndDefaultSafely() {
        RecurringCadence.entries.forEach { assertEquals(it, RecurringCadence.fromWireName(it.wireName)) }
        RecurringPostingMode.entries.forEach { assertEquals(it, RecurringPostingMode.fromWireName(it.wireName)) }
        assertEquals(RecurringPostingMode.CONFIRMATION, RecurringPostingMode.fromWireName(null))
        assertEquals(RecurringPostingMode.CONFIRMATION, RecurringPostingMode.fromWireName("unknown"))
    }

    @Test
    fun dailyReminderIsTodayWhenNotYetPassedOtherwiseTomorrow() {
        val settings = SecuritySettings(dailyReminderEnabled = true, reminderHour = 21, reminderMinute = 0)
        val morning = LocalReminderPlanner.requests(settings, emptySet(), emptyList(), now = shanghai(2026, 10, 10, 9))
        assertEquals(1, morning.size)
        assertEquals(LocalReminderKind.DAILY, morning[0].kind)
        assertTrue(morning[0].repeats)
        assertEquals(date(2026, 10, 10), morning[0].dueDate)
        assertEquals(shanghai(2026, 10, 10, 21), morning[0].fireAt)
        assertEquals("abacus.p7.daily", morning[0].id)

        val night = LocalReminderPlanner.requests(settings, emptySet(), emptyList(), now = shanghai(2026, 10, 10, 22))
        assertEquals(date(2026, 10, 11), night[0].dueDate)
        assertEquals(shanghai(2026, 10, 11, 21), night[0].fireAt)
    }

    @Test
    fun emptyDayReminderSkipsDaysWithRecordsAndRestoresAfterDeletion() {
        val settings = SecuritySettings(emptyDayReminderEnabled = true, reminderHour = 21, reminderMinute = 30)
        val now = shanghai(2026, 10, 10, 9)
        val withRecord = LocalReminderPlanner.requests(settings, setOf(date(2026, 10, 10)), emptyList(), now = now)
        assertFalse(withRecord.any { it.dueDate == date(2026, 10, 10) })
        assertEquals(29, withRecord.size)
        assertTrue(withRecord.all { it.kind == LocalReminderKind.EMPTY_DAY && !it.repeats })

        val afterDelete = LocalReminderPlanner.requests(settings, emptySet(), emptyList(), now = now)
        assertEquals(30, afterDelete.size)
        assertEquals("abacus.p7.empty.2026-10-10", afterDelete.first().id)
        assertEquals(shanghai(2026, 10, 10, 21, 30), afterDelete.first().fireAt)

        // Passed reminder time on today: not scheduled.
        val late = LocalReminderPlanner.requests(settings, emptySet(), emptyList(), now = shanghai(2026, 10, 10, 22))
        assertFalse(late.any { it.dueDate == date(2026, 10, 10) })
    }

    @Test
    fun recurringRemindersSkipConfirmedAndDisabledRules() {
        val settings = SecuritySettings(reminderHour = 8, reminderMinute = 0)
        val now = shanghai(2026, 10, 10, 6)
        val enabled = rule(id = "rent", cadence = RecurringCadence.WEEKLY, start = date(2026, 10, 10), mode = RecurringPostingMode.CONFIRMATION)
        val disabled = rule(id = "off", enabled = false)
        val all = LocalReminderPlanner.requests(settings, emptySet(), listOf(enabled, disabled), now = now)
        assertTrue(all.all { it.kind == LocalReminderKind.RECURRING && it.ruleId == "rent" })
        assertEquals(listOf("2026-10-10", "2026-10-17", "2026-10-24", "2026-10-31", "2026-11-07"), all.map { it.dueDate.iso8601 })
        val confirmed = setOf(RecurringOccurrence.idFor("rent", date(2026, 10, 10)))
        val filtered = LocalReminderPlanner.requests(settings, emptySet(), listOf(enabled), confirmed, now)
        assertEquals("2026-10-17", filtered.first().dueDate.iso8601)
        assertEquals(4, filtered.size)
    }

    @Test
    fun invalidReminderTimeIsRejected() {
        val now = shanghai(2026, 10, 10)
        for (bad in listOf(SecuritySettings(reminderHour = 24), SecuritySettings(reminderMinute = 60), SecuritySettings(reminderHour = -1))) {
            try {
                LocalReminderPlanner.requests(bad, emptySet(), emptyList(), now = now)
                fail("expected LocalReminderPlanException")
            } catch (_: LocalReminderPlanException) {
            }
        }
    }

    @Test
    fun requestsAreCappedAtSixtyFourEarliestFirst() {
        val settings = SecuritySettings(
            dailyReminderEnabled = true,
            emptyDayReminderEnabled = true,
            reminderHour = 21,
        )
        val rules = (0 until 5).map { rule(id = "r$it", cadence = RecurringCadence.DAILY, start = date(2026, 10, 1)) }
        val result = LocalReminderPlanner.requests(settings, emptySet(), rules, now = shanghai(2026, 10, 10, 9))
        assertEquals(LocalReminderPlanner.MAX_REQUESTS, result.size)
        val sorted = result.sortedWith(compareBy({ it.fireAt }, { it.id }))
        assertEquals(sorted, result)
    }
}
