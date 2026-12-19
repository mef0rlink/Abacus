package com.abacus.app.composition

import android.app.Activity
import android.app.Application
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import com.abacus.core.application.AutoLockInterval
import java.lang.ref.WeakReference
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/**
 * Tracks application foreground/background transitions, configuration-change immunity,
 * and system screen-off (`ACTION_SCREEN_OFF`) broadcasts to enforce `AutoLockInterval`
 * and mandatory immediate locking on screen lock.
 */
class AppLifecycleMonitor(
    private val elapsedRealtimeMillis: () -> Long = { SystemClock.elapsedRealtime() },
    private val onBackground: () -> Unit = {},
    private val onAutoLock: () -> Unit,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private val _isForeground = MutableStateFlow(true)
    val isForeground: StateFlow<Boolean> = _isForeground.asStateFlow()

    private val _currentActivity = MutableStateFlow<WeakReference<Activity>?>(null)
    val currentActivity: Activity?
        get() = _currentActivity.value?.get()?.takeIf { !it.isFinishing && !it.isDestroyed }

    private var unlocked: Boolean = false
    private var interval: AutoLockInterval = AutoLockInterval.FIVE_MINUTES
    private var startedActivityCount: Int = 0
    private var waitingConfigChange: Boolean = false
    private var backgroundedAtMillis: Long? = null
    private var timerJob: Job? = null

    private var application: Application? = null
    private var screenOffReceiver: BroadcastReceiver? = null

    private val activityCallbacks = object : Application.ActivityLifecycleCallbacks {
        override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) {
            _currentActivity.value = WeakReference(activity)
        }

        override fun onActivityStarted(activity: Activity) {
            _currentActivity.value = WeakReference(activity)
            startedActivityCount += 1
            if (waitingConfigChange) {
                waitingConfigChange = false
                return
            }
            if (startedActivityCount == 1) {
                setForeground(true)
            }
        }

        override fun onActivityResumed(activity: Activity) {
            _currentActivity.value = WeakReference(activity)
        }

        override fun onActivityPaused(activity: Activity) = Unit

        override fun onActivityStopped(activity: Activity) {
            if (_currentActivity.value?.get() === activity && activity.isFinishing) {
                _currentActivity.value = null
            }
            startedActivityCount = (startedActivityCount - 1).coerceAtLeast(0)
            if (activity.isChangingConfigurations) {
                waitingConfigChange = true
                return
            }
            if (startedActivityCount == 0) {
                setForeground(false)
            }
        }

        override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit

        override fun onActivityDestroyed(activity: Activity) {
            if (_currentActivity.value?.get() === activity) {
                _currentActivity.value = null
            }
        }
    }

    fun start(app: Application) {
        if (application != null) return
        application = app
        app.registerActivityLifecycleCallbacks(activityCallbacks)

        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context?, intent: Intent?) {
                if (intent?.action == Intent.ACTION_SCREEN_OFF) {
                    onSystemScreenOff()
                }
            }
        }
        screenOffReceiver = receiver
        val filter = IntentFilter(Intent.ACTION_SCREEN_OFF)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            app.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            @Suppress("UnspecifiedRegisterReceiverFlag")
            app.registerReceiver(receiver, filter)
        }
    }

    fun stop() {
        timerJob?.cancel()
        timerJob = null
        val app = application ?: return
        app.unregisterActivityLifecycleCallbacks(activityCallbacks)
        screenOffReceiver?.let { receiver ->
            runCatching { app.unregisterReceiver(receiver) }
        }
        screenOffReceiver = null
        application = null
    }

    fun update(unlocked: Boolean, interval: AutoLockInterval) {
        this.unlocked = unlocked
        this.interval = interval
        if (!unlocked) {
            backgroundedAtMillis = null
            timerJob?.cancel()
            timerJob = null
            return
        }
        if (!_isForeground.value) {
            scheduleOrTriggerBackgroundLock()
        } else {
            timerJob?.cancel()
            timerJob = null
        }
    }

    fun setForeground(foreground: Boolean) {
        if (_isForeground.value == foreground) return
        _isForeground.value = foreground
        if (foreground) {
            val bgStart = backgroundedAtMillis
            backgroundedAtMillis = null
            timerJob?.cancel()
            timerJob = null
            val durationMillis = interval.durationMillis
            if (unlocked && bgStart != null && durationMillis != null) {
                val elapsed = elapsedRealtimeMillis() - bgStart
                if (elapsed >= durationMillis) {
                    onAutoLock()
                }
            }
        } else {
            backgroundedAtMillis = if (unlocked) elapsedRealtimeMillis() else null
            if (unlocked) {
                scheduleOrTriggerBackgroundLock()
            }
            onBackground()
        }
    }

    fun onSystemScreenOff() {
        if (!unlocked) return
        backgroundedAtMillis = null
        timerJob?.cancel()
        timerJob = null
        onAutoLock()
    }

    private fun scheduleOrTriggerBackgroundLock() {
        timerJob?.cancel()
        timerJob = null
        if (!unlocked) return
        val durationMillis = interval.durationMillis ?: return
        if (durationMillis <= 0L) {
            onAutoLock()
            return
        }
        timerJob = scope.launch {
            delay(durationMillis)
            if (unlocked && !_isForeground.value) {
                onAutoLock()
            }
        }
    }
}
