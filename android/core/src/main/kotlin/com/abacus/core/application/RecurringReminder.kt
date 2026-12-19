package com.abacus.core.application

import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import java.time.Instant

enum class RecurringCadence(
    val wireName: String,
    val title: String,
) {
    DAILY("daily", "每天"),
    WEEKLY("weekly", "每周"),
    MONTHLY("monthly", "每月"),
    ;

    companion object {
        fun fromWireName(value: String?): RecurringCadence =
            entries.firstOrNull { it.wireName == value } ?: MONTHLY
    }
}

enum class RecurringPostingMode(
    val wireName: String,
    val title: String,
) {
    CONFIRMATION("confirmation", "提醒后确认"),
    AUTOMATIC("automatic", "自动入账"),
    ;

    companion object {
        fun fromWireName(value: String?): RecurringPostingMode =
            entries.firstOrNull { it.wireName == value } ?: CONFIRMATION
    }
}

/**
 * Recurring expense template. Existing (pre-IMP-001) templates keep [RecurringPostingMode.CONFIRMATION];
 * automatic posting is an explicit opt-in (the UI form defaults new templates to automatic).
 */
data class RecurringTemplate(
    val id: String,
    val name: String,
    val amount: Money,
    val cadence: RecurringCadence,
    val startDate: LedgerDate,
    val categoryId: String? = null,
    val categoryName: String? = null,
    val budgetIds: List<String> = emptyList(),
    val note: String = "",
    val enabled: Boolean = true,
    val postingMode: RecurringPostingMode = RecurringPostingMode.CONFIRMATION,
) {
    fun draft(on: LedgerDate): QuickEntryDraft =
        QuickEntryDraft(
            kind = QuickEntryKind.EXPENSE,
            amountText = amount.decimalString,
            occurredAt = on.startOfDay(),
            categoryId = categoryId,
            categoryName = categoryName,
            budgetIds = budgetIds,
            note = note,
        )

    /**
     * Next due date strictly after [date]. Monthly rules clamp the configured day to the last day of a
     * shorter month and return to the originally configured day in later longer months.
     */
    fun next(after: LedgerDate): LedgerDate =
        when (cadence) {
            RecurringCadence.DAILY -> after.plusDays(1L)
            RecurringCadence.WEEKLY -> after.plusDays(7L)
            RecurringCadence.MONTHLY -> {
                val nextMonth = after.startOfNextMonth()
                val lastDay = nextMonth.endOfMonth().day
                LedgerDate(nextMonth.year, nextMonth.month, minOf(startDate.day, lastDay))
            }
        }

    /**
     * Fast-forward without replaying years of daily occurrences.
     */
    fun firstOccurrence(onOrAfter: LedgerDate): LedgerDate {
        if (onOrAfter <= startDate) return startDate
        return when (cadence) {
            RecurringCadence.DAILY -> onOrAfter
            RecurringCadence.WEEKLY -> {
                val days = onOrAfter.daysSince(startDate)
                startDate.plusDays(((days + 6L) / 7L) * 7L)
            }
            RecurringCadence.MONTHLY -> {
                val lastDay = onOrAfter.endOfMonth().day
                val candidate = LedgerDate(onOrAfter.year, onOrAfter.month, minOf(startDate.day, lastDay))
                if (candidate >= onOrAfter) candidate else next(candidate)
            }
        }
    }
}

data class RecurringOccurrence(
    val id: String,
    val ruleId: String,
    val ruleName: String,
    val dueDate: LedgerDate,
    val confirmedTransactionId: String? = null,
) {
    companion object {
        fun idFor(ruleId: String, dueDate: LedgerDate): String = "recurring-$ruleId-${dueDate.iso8601}"
    }
}

data class RecurringProcessingResult(
    val transactionIds: List<String> = emptyList(),
    val failures: Map<String, String> = emptyMap(),
)

interface RecurringManaging {
    suspend fun rules(): List<RecurringTemplate>

    suspend fun rulesIncludingPaused(): List<RecurringTemplate>

    suspend fun save(rule: RecurringTemplate, now: Instant)

    suspend fun delete(ruleId: String)

    suspend fun materialize(now: Instant): List<RecurringOccurrence>

    suspend fun pending(): List<RecurringOccurrence>

    suspend fun draft(ruleId: String, on: LedgerDate): QuickEntryDraft?

    suspend fun confirm(ruleId: String, on: LedgerDate, transactionId: String)

    suspend fun confirmedOccurrenceIds(): Set<String>

    suspend fun processDue(now: Instant): RecurringProcessingResult
}

enum class LocalReminderKind {
    DAILY,
    EMPTY_DAY,
    RECURRING,
}

data class LocalReminderRequest(
    val id: String,
    val kind: LocalReminderKind,
    val fireAt: Instant,
    val ruleId: String?,
    val dueDate: LedgerDate,
) {
    val repeats: Boolean
        get() = kind == LocalReminderKind.DAILY
}

class LocalReminderPlanException(message: String) : RuntimeException(message)

/**
 * Bounded local reminder schedule. Regenerated after writes (including deletion down to zero) and on
 * unlock; no background callback ever needs to decrypt a locked ledger.
 */
object LocalReminderPlanner {
    const val PREFIX: String = "abacus.p7."
    const val WINDOW_DAYS: Int = 30
    const val MAX_REQUESTS: Int = 64

    fun requests(
        settings: SecuritySettings,
        recordedDates: Set<LedgerDate>,
        rules: List<RecurringTemplate>,
        confirmedIds: Set<String> = emptySet(),
        now: Instant,
    ): List<LocalReminderRequest> {
        if (settings.reminderHour !in 0..23 || settings.reminderMinute !in 0..59) {
            throw LocalReminderPlanException("invalid reminder time")
        }
        val today = LedgerDate.fromInstant(now)
        val horizon = today.plusDays(WINDOW_DAYS.toLong())
        val minuteOffset = settings.reminderHour.toLong() * 60L + settings.reminderMinute.toLong()

        fun fire(day: LedgerDate): Instant = day.startOfDay().plusSeconds(minuteOffset * 60L)

        val result = ArrayList<LocalReminderRequest>()
        if (settings.dailyReminderEnabled) {
            val due = if (fire(today).isAfter(now)) today else today.plusDays(1L)
            result += LocalReminderRequest(
                id = PREFIX + "daily",
                kind = LocalReminderKind.DAILY,
                fireAt = fire(due),
                ruleId = null,
                dueDate = due,
            )
        }
        if (settings.emptyDayReminderEnabled) {
            for (offset in 0 until WINDOW_DAYS) {
                val day = today.plusDays(offset.toLong())
                if (day !in recordedDates && fire(day).isAfter(now)) {
                    result += LocalReminderRequest(
                        id = PREFIX + "empty." + day.iso8601,
                        kind = LocalReminderKind.EMPTY_DAY,
                        fireAt = fire(day),
                        ruleId = null,
                        dueDate = day,
                    )
                }
            }
        }
        for (rule in rules.filter { it.enabled }) {
            var due = rule.firstOccurrence(today)
            var guard = 0
            while (due < horizon && guard < WINDOW_DAYS + 2) {
                val occurrenceId = RecurringOccurrence.idFor(rule.id, due)
                if (fire(due).isAfter(now) && occurrenceId !in confirmedIds) {
                    result += LocalReminderRequest(
                        id = PREFIX + occurrenceId,
                        kind = LocalReminderKind.RECURRING,
                        fireAt = fire(due),
                        ruleId = rule.id,
                        dueDate = due,
                    )
                }
                due = rule.next(due)
                guard += 1
            }
        }
        return result
            .sortedWith(compareBy<LocalReminderRequest>({ it.fireAt }, { it.id }))
            .take(MAX_REQUESTS)
    }
}

/**
 * Port implemented by the Android alarm scheduler. Implementations must never read the encrypted ledger.
 */
interface ReminderSchedulerPort {
    suspend fun refresh(requests: List<LocalReminderRequest>)

    fun cancelAll()
}
