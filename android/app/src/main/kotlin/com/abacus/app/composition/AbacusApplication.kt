package com.abacus.app.composition

import android.app.Application
import com.abacus.app.android.ReminderReceiver
import com.abacus.data.crypto.AndroidBiometricKeyStore
import com.abacus.data.platform.AlarmReminderScheduler
import com.abacus.data.platform.AppIconSwitcher
import com.abacus.data.platform.SafDirectoryStore
import java.io.File

class AbacusApplication : Application() {
    private val lock = Any()
    private var ownedComposition: AppComposition? = null
    private var testComposition: AppComposition? = null
    private var lifecycleMonitor: AppLifecycleMonitor? = null

    fun composition(): AppComposition {
        synchronized(lock) {
            testComposition?.let { return it }
            val existing = ownedComposition
            if (existing != null) return existing

            var created: AppComposition? = null
            val iconSwitcher = AppIconSwitcher(context = this)
            val monitor = AppLifecycleMonitor(
                onBackground = { iconSwitcher.applyPendingIfNeeded() },
                onAutoLock = { created?.lock(automaticUnlock = true) },
            )
            monitor.start(this)
            lifecycleMonitor = monitor

            val credentialStore = AndroidBiometricKeyStore(
                context = this,
                activityProvider = { monitor.currentActivity },
                namespace = "default",
            )
            val safStore = SafDirectoryStore(context = this)
            val reminderScheduler = AlarmReminderScheduler(
                context = this,
                receiverClassName = ReminderReceiver::class.java.name,
            )

            created = AppComposition(
                ledgerDir = File(filesDir, "ledger"),
                themePreferenceStore = SharedPrefsThemePreferenceStore(this),
                credentialStore = credentialStore,
                safDirectoryStore = safStore,
                lifecycleMonitor = monitor,
                reminderScheduler = reminderScheduler,
                appIconSwitcher = iconSwitcher,
            )
            ownedComposition = created
            return created
        }
    }

    fun setCompositionForTesting(composition: AppComposition?) {
        synchronized(lock) {
            testComposition = composition
        }
    }

    override fun onTerminate() {
        synchronized(lock) {
            lifecycleMonitor?.stop()
            lifecycleMonitor = null
            ownedComposition?.close()
            ownedComposition = null
        }
        super.onTerminate()
    }
}
