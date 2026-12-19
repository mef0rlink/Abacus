package com.abacus.data.platform

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import com.abacus.core.application.LocalReminderKind
import com.abacus.core.application.LocalReminderRequest
import com.abacus.core.application.ReminderSchedulerPort
import com.abacus.core.domain.LedgerDate
import java.time.Instant
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

/**
 * Generic, privacy-preserving notification copy. Notifications never contain amounts, notes,
 * category names, budget names or rule names.
 */
object ReminderNotificationSpec {
    const val CHANNEL_ID: String = "abacus_reminders"
    const val CHANNEL_NAME: String = "记账提醒"

    fun title(kind: LocalReminderKind): String =
        when (kind) {
            LocalReminderKind.RECURRING -> "Abacus 周期账目提醒"
            LocalReminderKind.DAILY, LocalReminderKind.EMPTY_DAY -> "Abacus 记账提醒"
        }

    fun body(kind: LocalReminderKind): String =
        when (kind) {
            LocalReminderKind.RECURRING -> "有一项周期支出到期。打开 Abacus 完成记账。"
            LocalReminderKind.DAILY, LocalReminderKind.EMPTY_DAY -> "到时间了，打开 Abacus 检查今天的账目。"
        }

    fun wireName(kind: LocalReminderKind): String =
        when (kind) {
            LocalReminderKind.DAILY -> "daily"
            LocalReminderKind.EMPTY_DAY -> "emptyDay"
            LocalReminderKind.RECURRING -> "recurring"
        }

    fun kindFromWire(value: String?): LocalReminderKind =
        when (value) {
            "daily" -> LocalReminderKind.DAILY
            "recurring" -> LocalReminderKind.RECURRING
            else -> LocalReminderKind.EMPTY_DAY
        }
}

/**
 * Pure (JVM-testable) persistence codec and rescheduling math for stored alarm metadata.
 * Entries intentionally hold only opaque identifiers and timestamps — no financial content.
 */
object ReminderScheduleCodec {
    const val DAY_MILLIS: Long = 86_400_000L

    @Serializable
    data class StoredReminder(
        val id: String,
        val kind: String,
        val fireAtMillis: Long,
        val ruleId: String? = null,
        val dueDate: String,
        val repeats: Boolean,
    )

    private val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
        explicitNulls = false
    }

    fun toStored(request: LocalReminderRequest): StoredReminder =
        StoredReminder(
            id = request.id,
            kind = ReminderNotificationSpec.wireName(request.kind),
            fireAtMillis = request.fireAt.toEpochMilli(),
            ruleId = request.ruleId,
            dueDate = request.dueDate.iso8601,
            repeats = request.repeats,
        )

    fun encode(entries: List<StoredReminder>): String = json.encodeToString(entries)

    fun decode(raw: String?): List<StoredReminder> {
        if (raw.isNullOrEmpty()) return emptyList()
        return try {
            json.decodeFromString<List<StoredReminder>>(raw)
        } catch (_: Throwable) {
            emptyList()
        }
    }

    /**
     * Daily repeating reminders roll forward to the first future occurrence at the same Asia/Shanghai
     * wall-clock time (no DST in the ledger zone, so a fixed 24h step is exact). One-shot reminders
     * that already fired are dropped.
     */
    fun advanced(entry: StoredReminder, nowMillis: Long): StoredReminder? {
        if (entry.fireAtMillis > nowMillis) return entry
        if (!entry.repeats) return null
        val missedDays = (nowMillis - entry.fireAtMillis) / DAY_MILLIS + 1L
        val next = entry.fireAtMillis + missedDays * DAY_MILLIS
        val due = LedgerDate.fromInstant(Instant.ofEpochMilli(next)).iso8601
        return entry.copy(fireAtMillis = next, dueDate = due)
    }

    fun advanceAll(entries: List<StoredReminder>, nowMillis: Long): List<StoredReminder> =
        entries.mapNotNull { advanced(it, nowMillis) }
}

/**
 * Native [AlarmManager] based reminder scheduler. Never opens the encrypted ledger: the alarm
 * receiver only reads the opaque metadata stored here and posts a generic notification.
 */
class AlarmReminderScheduler(
    context: Context,
    private val receiverClassName: String,
    private val nowMillis: () -> Long = { System.currentTimeMillis() },
) : ReminderSchedulerPort {
    private val appContext: Context = context.applicationContext
    private val alarmManager: AlarmManager =
        appContext.getSystemService(Context.ALARM_SERVICE) as AlarmManager
    private val prefs = appContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    override suspend fun refresh(requests: List<LocalReminderRequest>) {
        synchronized(lock) {
            cancelRegistered(load())
            val now = nowMillis()
            val stored = requests.map(ReminderScheduleCodec::toStored)
            save(stored)
            stored.filter { it.fireAtMillis > now }.forEach(::register)
        }
    }

    override fun cancelAll() {
        synchronized(lock) {
            cancelRegistered(load())
            save(emptyList())
        }
    }

    /** Called from the boot / time-change receiver: zero database access. */
    fun rescheduleStored(nowMillis: Long = this.nowMillis()) {
        synchronized(lock) {
            val current = load()
            cancelRegistered(current)
            val advanced = ReminderScheduleCodec.advanceAll(current, nowMillis)
            save(advanced)
            advanced.forEach(::register)
        }
    }

    /** Called after a daily alarm fired so tomorrow's alarm exists even without opening the app. */
    fun advanceDailyAfterFire(requestId: String, nowMillis: Long = this.nowMillis()) {
        synchronized(lock) {
            val current = load()
            val updated = current.mapNotNull { entry ->
                if (entry.id == requestId) {
                    // The fired entry is due now: roll repeating ones to the next day, drop one-shots.
                    val fired = entry.copy(fireAtMillis = minOf(entry.fireAtMillis, nowMillis))
                    ReminderScheduleCodec.advanced(fired, nowMillis)
                } else {
                    entry
                }
            }
            save(updated)
            updated.filter { it.id == requestId }.forEach(::register)
        }
    }

    fun storedRequests(): List<ReminderScheduleCodec.StoredReminder> = synchronized(lock) { load() }

    /** True when an alarm [PendingIntent] for [requestId] is currently registered with the system. */
    fun isRegistered(requestId: String): Boolean {
        val intent = Intent(ACTION_REMINDER)
            .setClassName(appContext.packageName, receiverClassName)
            .setData(Uri.parse("abacus-reminder://$requestId"))
        return PendingIntent.getBroadcast(
            appContext,
            requestId.hashCode(),
            intent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_NO_CREATE,
        ) != null
    }

    private fun load(): List<ReminderScheduleCodec.StoredReminder> =
        ReminderScheduleCodec.decode(prefs.getString(KEY_REQUESTS, null))

    private fun save(entries: List<ReminderScheduleCodec.StoredReminder>) {
        prefs.edit().putString(KEY_REQUESTS, ReminderScheduleCodec.encode(entries)).apply()
    }

    private fun cancelRegistered(entries: List<ReminderScheduleCodec.StoredReminder>) {
        for (entry in entries) {
            val operation = pendingIntent(entry)
            alarmManager.cancel(operation)
            operation.cancel()
        }
    }

    private fun register(entry: ReminderScheduleCodec.StoredReminder) {
        val operation = pendingIntent(entry)
        val canExact = Build.VERSION.SDK_INT < Build.VERSION_CODES.S || alarmManager.canScheduleExactAlarms()
        if (canExact) {
            alarmManager.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, entry.fireAtMillis, operation)
        } else {
            alarmManager.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, entry.fireAtMillis, operation)
        }
    }

    private fun pendingIntent(entry: ReminderScheduleCodec.StoredReminder): PendingIntent {
        val intent = Intent(ACTION_REMINDER)
            .setClassName(appContext.packageName, receiverClassName)
            .setData(Uri.parse("abacus-reminder://${entry.id}"))
            .putExtra(EXTRA_REQUEST_ID, entry.id)
            .putExtra(EXTRA_KIND, entry.kind)
            .putExtra(EXTRA_RULE_ID, entry.ruleId)
            .putExtra(EXTRA_DUE_DATE, entry.dueDate)
        return PendingIntent.getBroadcast(
            appContext,
            entry.id.hashCode(),
            intent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
    }

    companion object {
        const val ACTION_REMINDER: String = "com.abacus.app.action.REMINDER"
        const val EXTRA_REQUEST_ID: String = "requestId"
        const val EXTRA_KIND: String = "kind"
        const val EXTRA_RULE_ID: String = "ruleId"
        const val EXTRA_DUE_DATE: String = "dueDate"
        const val PREFS_NAME: String = "abacus_reminder_schedule"
        private const val KEY_REQUESTS = "requests"
        private val lock = Any()
    }
}
