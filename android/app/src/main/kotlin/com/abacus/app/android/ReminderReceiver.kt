package com.abacus.app.android

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import com.abacus.app.R
import com.abacus.data.platform.AlarmReminderScheduler
import com.abacus.data.platform.ReminderNotificationSpec

/**
 * Delivers generic privacy-preserving local notifications from [AlarmManager] without touching
 * or opening the encrypted SQLCipher ledger.
 */
class ReminderReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != AlarmReminderScheduler.ACTION_REMINDER) return
        val requestId = intent.getStringExtra(AlarmReminderScheduler.EXTRA_REQUEST_ID) ?: return
        val kind = ReminderNotificationSpec.kindFromWire(
            intent.getStringExtra(AlarmReminderScheduler.EXTRA_KIND),
        )
        val ruleId = intent.getStringExtra(AlarmReminderScheduler.EXTRA_RULE_ID)
        val dueDate = intent.getStringExtra(AlarmReminderScheduler.EXTRA_DUE_DATE)

        AlarmReminderScheduler(
            context = context,
            receiverClassName = ReminderReceiver::class.java.name,
        ).advanceDailyAfterFire(requestId)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            return
        }

        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        ensureChannel(manager)

        val tapIntent = Intent(context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            .putExtra(MainActivity.EXTRA_REMINDER_RULE_ID, ruleId)
            .putExtra(MainActivity.EXTRA_REMINDER_DUE_DATE, dueDate)
            .putExtra(MainActivity.EXTRA_OPEN_QUICK_ENTRY, true)

        val contentPending = PendingIntent.getActivity(
            context,
            requestId.hashCode(),
            tapIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val notification = NotificationCompat.Builder(context, ReminderNotificationSpec.CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_nav_recurring)
            .setContentTitle(ReminderNotificationSpec.title(kind))
            .setContentText(ReminderNotificationSpec.body(kind))
            .setPriority(NotificationCompat.PRIORITY_DEFAULT)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .setAutoCancel(true)
            .setContentIntent(contentPending)
            .build()

        manager.notify(requestId.hashCode(), notification)
    }

    private fun ensureChannel(manager: NotificationManager) {
        if (manager.getNotificationChannel(ReminderNotificationSpec.CHANNEL_ID) != null) return
        val channel = NotificationChannel(
            ReminderNotificationSpec.CHANNEL_ID,
            ReminderNotificationSpec.CHANNEL_NAME,
            NotificationManager.IMPORTANCE_DEFAULT,
        ).apply {
            description = "每日记账与周期支出提醒（不包含任何金额或隐私内容）"
        }
        manager.createNotificationChannel(channel)
    }
}
