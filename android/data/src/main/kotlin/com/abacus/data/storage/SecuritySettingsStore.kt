package com.abacus.data.storage

import com.abacus.core.application.AutoLockInterval
import com.abacus.core.application.BackupFrequency
import com.abacus.core.application.FirstBudgetSetup
import com.abacus.core.application.LedgerAccessGate
import com.abacus.core.application.SecurityServiceException
import com.abacus.core.application.SecuritySettings
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import java.time.Instant
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

object SecuritySettingsStore {
    private const val SETTINGS_KEY = "p6.security"
    internal const val APPLE_REFERENCE_EPOCH_OFFSET_SECONDS: Double = 978_307_200.0

    private val wireJson = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    @Serializable
    private data class FirstBudgetWire(
        val name: String,
        val amount: Long,
        val start: String,
        val end: String,
    )

    @Serializable
    private data class SecuritySettingsWire(
        val requireAuthenticationAtLaunch: Boolean = true,
        val autoLock: Int = AutoLockInterval.FIVE_MINUTES.minutes,
        val automaticBackup: Boolean = false,
        val backupFrequency: String = BackupFrequency.DAILY.wireName,
        val backupHour: Int = 22,
        val backupMinute: Int = 0,
        val lastBackupAt: Double? = null,
        val automaticBackupEnabledAt: Double? = null,
        val appearanceTheme: String = "systemNative",
        val needsPresetCategories: Boolean = false,
        val onboardingReminderEnabled: Boolean = false,
        val onboardingReminderHour: Int = 21,
        val dailyReminderEnabled: Boolean = false,
        val emptyDayReminderEnabled: Boolean = false,
        val reminderHour: Int = 21,
        val reminderMinute: Int = 0,
        val pendingFirstBudget: FirstBudgetWire? = null,
    )

    fun load(database: SqlCipherDatabase): SecuritySettings =
        database.readConsistent {
            val raw = query(
                "SELECT value FROM settings WHERE key = ?",
                arrayOf(SETTINGS_KEY),
            ) { cursor ->
                if (cursor.moveToFirst() && !cursor.isNull(0)) cursor.getString(0) else null
            } ?: return@readConsistent SecuritySettings()

            val wire = try {
                wireJson.decodeFromString<SecuritySettingsWire>(raw)
            } catch (t: Throwable) {
                throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED, cause = t)
            }
            val settings = wire.toDomain()
            validate(settings)
            settings
        }

    fun save(
        settings: SecuritySettings,
        database: SqlCipherDatabase,
        access: LedgerAccessGate,
        now: Instant,
    ) {
        val permit = access.beginMaintenance()
        try {
            saveAuthorized(settings = settings, database = database, now = now)
        } finally {
            permit.release()
        }
    }

    fun saveAuthorized(
        settings: SecuritySettings,
        database: SqlCipherDatabase,
        now: Instant,
    ) {
        validate(settings)
        val encoded = wireJson.encodeToString(settings.toWire())
        database.immediateTransaction {
            executeUpdate(
                """
                INSERT INTO settings (key, value, updated_at)
                VALUES (?, ?, ?)
                ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at
                """.trimIndent(),
                arrayOf<Any?>(SETTINGS_KEY, encoded, now.toEpochSecondsDouble()),
            )
        }
    }

    private fun validate(settings: SecuritySettings) {
        if (settings.backupHour !in 0..23 ||
            settings.backupMinute !in 0..59 ||
            settings.onboardingReminderHour !in 0..23 ||
            settings.reminderHour !in 0..23 ||
            settings.reminderMinute !in 0..59
        ) {
            throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
        }
    }

    internal fun Instant.toAppleEpochDouble(): Double =
        (epochSecond.toDouble() + nano / 1_000_000_000.0) - APPLE_REFERENCE_EPOCH_OFFSET_SECONDS

    internal fun Double.toInstantFromAppleEpoch(): Instant {
        if (!isFinite()) {
            throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED)
        }
        val unixSeconds = this + APPLE_REFERENCE_EPOCH_OFFSET_SECONDS
        val millis = kotlin.math.round(unixSeconds * 1000.0).toLong()
        return Instant.ofEpochMilli(millis)
    }

    private fun SecuritySettingsWire.toDomain(): SecuritySettings =
        SecuritySettings(
            requireAuthenticationAtLaunch = requireAuthenticationAtLaunch,
            autoLock = AutoLockInterval.fromMinutes(autoLock),
            automaticBackup = automaticBackup,
            backupFrequency = BackupFrequency.fromWireName(backupFrequency),
            backupHour = backupHour,
            backupMinute = backupMinute,
            lastBackupAt = lastBackupAt?.toInstantFromAppleEpoch(),
            automaticBackupEnabledAt = automaticBackupEnabledAt?.toInstantFromAppleEpoch(),
            appearanceTheme = appearanceTheme,
            needsPresetCategories = needsPresetCategories,
            onboardingReminderEnabled = onboardingReminderEnabled,
            onboardingReminderHour = onboardingReminderHour,
            dailyReminderEnabled = dailyReminderEnabled,
            emptyDayReminderEnabled = emptyDayReminderEnabled,
            reminderHour = reminderHour,
            reminderMinute = reminderMinute,
            pendingFirstBudget = pendingFirstBudget?.let {
                FirstBudgetSetup(
                    name = it.name,
                    amount = Money(it.amount),
                    start = LedgerDate.parseIsoOrNull(it.start)
                        ?: throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED),
                    end = LedgerDate.parseIsoOrNull(it.end)
                        ?: throw SecurityServiceException(SecurityServiceException.Reason.VALIDATION_FAILED),
                )
            },
        )

    private fun SecuritySettings.toWire(): SecuritySettingsWire =
        SecuritySettingsWire(
            requireAuthenticationAtLaunch = requireAuthenticationAtLaunch,
            autoLock = autoLock.minutes,
            automaticBackup = automaticBackup,
            backupFrequency = backupFrequency.wireName,
            backupHour = backupHour,
            backupMinute = backupMinute,
            lastBackupAt = lastBackupAt?.toAppleEpochDouble(),
            automaticBackupEnabledAt = automaticBackupEnabledAt?.toAppleEpochDouble(),
            appearanceTheme = appearanceTheme,
            needsPresetCategories = needsPresetCategories,
            onboardingReminderEnabled = onboardingReminderEnabled,
            onboardingReminderHour = onboardingReminderHour,
            dailyReminderEnabled = dailyReminderEnabled,
            emptyDayReminderEnabled = emptyDayReminderEnabled,
            reminderHour = reminderHour,
            reminderMinute = reminderMinute,
            pendingFirstBudget = pendingFirstBudget?.let {
                FirstBudgetWire(
                    name = it.name,
                    amount = it.amount.cents,
                    start = it.start.iso8601,
                    end = it.end.iso8601,
                )
            },
        )
}
