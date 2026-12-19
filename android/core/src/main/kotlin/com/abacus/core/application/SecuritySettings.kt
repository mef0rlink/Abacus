package com.abacus.core.application

import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import java.time.DayOfWeek
import java.time.Instant
import java.time.ZoneId
import java.time.temporal.TemporalAdjusters

enum class AutoLockInterval(
    val minutes: Int,
    val title: String,
) {
    IMMEDIATELY(0, "立即"),
    ONE_MINUTE(1, "1 分钟"),
    FIVE_MINUTES(5, "5 分钟"),
    FIFTEEN_MINUTES(15, "15 分钟"),
    THIRTY_MINUTES(30, "30 分钟"),
    NEVER(-1, "永不"),
    ;

    val durationMillis: Long?
        get() = if (this == NEVER) null else minutes.toLong() * 60_000L

    companion object {
        fun fromMinutes(minutes: Int): AutoLockInterval =
            entries.firstOrNull { it.minutes == minutes } ?: FIVE_MINUTES
    }
}

enum class BackupFrequency(
    val wireName: String,
    val title: String,
) {
    DAILY("daily", "每天"),
    WEEKLY("weekly", "每周"),
    ;

    companion object {
        fun fromWireName(value: String?): BackupFrequency =
            entries.firstOrNull { it.wireName == value } ?: DAILY
    }
}

data class FirstBudgetSetup(
    val name: String,
    val amount: Money,
    val start: LedgerDate,
    val end: LedgerDate,
)

data class SecuritySettings(
    val requireAuthenticationAtLaunch: Boolean = true,
    val autoLock: AutoLockInterval = AutoLockInterval.FIVE_MINUTES,
    val automaticBackup: Boolean = false,
    val backupFrequency: BackupFrequency = BackupFrequency.DAILY,
    val backupHour: Int = 22,
    val backupMinute: Int = 0,
    val lastBackupAt: Instant? = null,
    val automaticBackupEnabledAt: Instant? = null,
    val appearanceTheme: String = "systemNative",
    val needsPresetCategories: Boolean = false,
    val onboardingReminderEnabled: Boolean = false,
    val onboardingReminderHour: Int = 21,
    val dailyReminderEnabled: Boolean = false,
    val emptyDayReminderEnabled: Boolean = false,
    val reminderHour: Int = 21,
    val reminderMinute: Int = 0,
    val pendingFirstBudget: FirstBudgetSetup? = null,
) {
    fun backupIsDue(at: Instant): Boolean {
        if (!automaticBackup) return false
        val zoned = at.atZone(SHANGHAI_ZONE)
        val startOfDay = zoned.toLocalDate().atStartOfDay(SHANGHAI_ZONE).toInstant()
        val scheduled = startOfDay.plusSeconds(backupHour.toLong() * 3600L + backupMinute.toLong() * 60L)
        val dueDayDate = if (!at.isBefore(scheduled)) zoned.toLocalDate() else zoned.toLocalDate().minusDays(1)
        val dueDayStart = dueDayDate.atStartOfDay(SHANGHAI_ZONE).toInstant()

        val last = lastBackupAt
        if (last == null) {
            val enabled = automaticBackupEnabledAt ?: return !at.isBefore(scheduled)
            val mostRecentDue = dueDayStart.plusSeconds(backupHour.toLong() * 3600L + backupMinute.toLong() * 60L)
            return !mostRecentDue.isBefore(enabled)
        }
        return when (backupFrequency) {
            BackupFrequency.DAILY -> last.isBefore(dueDayStart)
            BackupFrequency.WEEKLY -> {
                val weekStart = dueDayDate
                    .with(TemporalAdjusters.previousOrSame(DayOfWeek.MONDAY))
                    .atStartOfDay(SHANGHAI_ZONE)
                    .toInstant()
                last.isBefore(weekStart)
            }
        }
    }

    companion object {
        private val SHANGHAI_ZONE: ZoneId = ZoneId.of("Asia/Shanghai")
    }
}

data class BackupSummary(
    val createdAt: Instant,
    val schemaVersion: Int,
    val transactionCount: Int,
    val budgetCount: Int,
    val categoryCount: Int,
    val revision: Long,
)
