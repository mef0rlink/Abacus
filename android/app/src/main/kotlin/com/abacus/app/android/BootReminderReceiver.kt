package com.abacus.app.android

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import com.abacus.data.platform.AlarmReminderScheduler

/**
 * Re-registers persisted opaque reminder alarms after device reboot or system clock/timezone change
 * without accessing the encrypted SQLCipher database.
 */
class BootReminderReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val action = intent.action ?: return
        if (action == Intent.ACTION_BOOT_COMPLETED ||
            action == Intent.ACTION_TIME_CHANGED ||
            action == Intent.ACTION_TIMEZONE_CHANGED
        ) {
            AlarmReminderScheduler(
                context = context,
                receiverClassName = ReminderReceiver::class.java.name,
            ).rescheduleStored()
        }
    }
}
