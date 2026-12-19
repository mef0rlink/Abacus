package com.abacus.app.android

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.widget.RemoteViews
import com.abacus.app.R

/**
 * Privacy-preserving Home Screen Widget built purely with [RemoteViews] (no Glance overhead).
 * Never queries the encrypted ledger and never displays balances or amounts.
 */
class QuickEntryWidgetProvider : AppWidgetProvider() {
    override fun onUpdate(
        context: Context,
        appWidgetManager: AppWidgetManager,
        appWidgetIds: IntArray,
    ) {
        for (appWidgetId in appWidgetIds) {
            val options = appWidgetManager.getAppWidgetOptions(appWidgetId)
            appWidgetManager.updateAppWidget(appWidgetId, buildRemoteViews(context, options))
        }
    }

    override fun onAppWidgetOptionsChanged(
        context: Context,
        appWidgetManager: AppWidgetManager,
        appWidgetId: Int,
        newOptions: Bundle,
    ) {
        appWidgetManager.updateAppWidget(appWidgetId, buildRemoteViews(context, newOptions))
    }

    companion object {
        fun buildRemoteViews(context: Context, options: Bundle? = null): RemoteViews {
            val minWidth = options?.getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH, 110) ?: 110
            val layoutId = if (minWidth < 100) {
                R.layout.widget_quick_entry_compact
            } else {
                R.layout.widget_quick_entry
            }
            val intent = Intent(context, QuickEntryActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
            val pending = PendingIntent.getActivity(
                context,
                7102,
                intent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            return RemoteViews(context.packageName, layoutId).apply {
                setOnClickPendingIntent(R.id.widget_root, pending)
            }
        }
    }
}
