package com.abacus.app.android

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.drawable.IconCompat
import com.abacus.app.R
import com.abacus.app.composition.AbacusApplication
import com.abacus.app.composition.AppComposition
import com.abacus.app.composition.AppPhase
import com.abacus.app.features.settings.SafPickerCallbacks
import com.abacus.core.domain.LedgerDate
import kotlinx.coroutines.flow.MutableStateFlow

class MainActivity : ComponentActivity() {
    private var pendingDirectoryCallback: ((Uri) -> Unit)? = null
    private var pendingCreateBackupCallback: ((Uri) -> Unit)? = null
    private var pendingOpenBackupCallback: ((Uri) -> Unit)? = null
    private var pendingCreateCsvCallback: ((Uri) -> Unit)? = null
    private var pendingNotificationPermissionCallback: ((Boolean) -> Unit)? = null

    private var activeComposition: AppComposition? = null
    private val isForegroundFlow = MutableStateFlow(false)

    private val openDirectoryTreeLauncher = registerForActivityResult(
        ActivityResultContracts.OpenDocumentTree(),
    ) { uri ->
        val callback = pendingDirectoryCallback
        pendingDirectoryCallback = null
        if (uri != null) {
            callback?.invoke(uri)
        }
    }

    private val createBackupLauncher = registerForActivityResult(
        ActivityResultContracts.CreateDocument("application/octet-stream"),
    ) { uri ->
        val callback = pendingCreateBackupCallback
        pendingCreateBackupCallback = null
        if (uri != null) {
            callback?.invoke(uri)
        }
    }

    private val openBackupLauncher = registerForActivityResult(
        ActivityResultContracts.OpenDocument(),
    ) { uri ->
        val callback = pendingOpenBackupCallback
        pendingOpenBackupCallback = null
        if (uri != null) {
            callback?.invoke(uri)
        }
    }

    private val createCsvLauncher = registerForActivityResult(
        ActivityResultContracts.CreateDocument("text/csv"),
    ) { uri ->
        val callback = pendingCreateCsvCallback
        pendingCreateCsvCallback = null
        if (uri != null) {
            callback?.invoke(uri)
        }
    }

    private val notificationPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted ->
        val callback = pendingNotificationPermissionCallback
        pendingNotificationPermissionCallback = null
        callback?.invoke(granted)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val app = application as AbacusApplication
        val composition = app.composition()
        activeComposition = composition
        handleLaunchIntent(intent, composition)
        updateSecureWindowFlag(
            phase = composition.phase.value,
            sensitiveDialog = composition.showingSensitiveDialog.value,
            resumed = isForegroundFlow.value,
        )

        val safCallbacks = SafPickerCallbacks(
            pickBackupDirectory = { onPicked ->
                pendingDirectoryCallback = onPicked
                openDirectoryTreeLauncher.launch(null)
            },
            createBackupFile = { suggestedName, onPicked ->
                pendingCreateBackupCallback = onPicked
                createBackupLauncher.launch(suggestedName)
            },
            openBackupFile = { onPicked ->
                pendingOpenBackupCallback = onPicked
                openBackupLauncher.launch(arrayOf("*/*"))
            },
            createCsvFile = { suggestedName, onPicked ->
                pendingCreateCsvCallback = onPicked
                createCsvLauncher.launch(suggestedName)
            },
            requestNotificationPermission = { onResult ->
                if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
                    checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
                ) {
                    onResult(true)
                } else {
                    pendingNotificationPermissionCallback = onResult
                    notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                }
            },
            pinQuickEntryShortcut = {
                pinQuickEntryShortcut()
            },
        )

        setContent {
            val phase by composition.phase.collectAsState()
            val sensitiveDialog by composition.showingSensitiveDialog.collectAsState()
            val isForeground by isForegroundFlow.collectAsState()

            LaunchedEffect(phase, sensitiveDialog, isForeground) {
                updateSecureWindowFlag(
                    phase = phase,
                    sensitiveDialog = sensitiveDialog,
                    resumed = isForeground,
                )
            }

            com.abacus.app.navigation.AbacusAppRoot(
                composition = composition,
                useProductionSecurityBootstrap = true,
                isForeground = isForeground,
                safCallbacks = safCallbacks,
            )
        }
    }

    override fun onResume() {
        super.onResume()
        isForegroundFlow.value = true
        activeComposition?.let { comp ->
            comp.prepareUnlockForPresentation()
            updateSecureWindowFlag(
                phase = comp.phase.value,
                sensitiveDialog = comp.showingSensitiveDialog.value,
                resumed = true,
            )
        }
    }

    override fun onPause() {
        isForegroundFlow.value = false
        // Always mask Android Recents snapshot when leaving foreground.
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        super.onPause()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        activeComposition?.let { handleLaunchIntent(intent, it) }
    }

    private fun handleLaunchIntent(intent: Intent?, composition: AppComposition) {
        if (intent == null) return
        val openQuick = intent.getBooleanExtra(EXTRA_OPEN_QUICK_ENTRY, false)
        val ruleId = intent.getStringExtra(EXTRA_REMINDER_RULE_ID)
        val dueDate = intent.getStringExtra(EXTRA_REMINDER_DUE_DATE)?.let(LedgerDate::parseIsoOrNull)
        if (openQuick || (ruleId != null && dueDate != null)) {
            composition.requestQuickEntry(ruleId = ruleId, dueDate = dueDate)
            intent.removeExtra(EXTRA_OPEN_QUICK_ENTRY)
            intent.removeExtra(EXTRA_REMINDER_RULE_ID)
            intent.removeExtra(EXTRA_REMINDER_DUE_DATE)
        }
    }

    private fun pinQuickEntryShortcut(): Boolean {
        if (!ShortcutManagerCompat.isRequestPinShortcutSupported(this)) return false
        val launchIntent = Intent(this, QuickEntryActivity::class.java)
            .setAction(Intent.ACTION_VIEW)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        val shortcut = ShortcutInfoCompat.Builder(this, "quick_entry")
            .setShortLabel(getString(R.string.quick_entry_label))
            .setLongLabel(getString(R.string.quick_entry_long_label))
            .setIcon(IconCompat.createWithResource(this, R.drawable.ic_widget_mark))
            .setIntent(launchIntent)
            .build()
        return ShortcutManagerCompat.requestPinShortcut(this, shortcut, null)
    }

    private fun updateSecureWindowFlag(
        phase: AppPhase,
        sensitiveDialog: Boolean,
        resumed: Boolean,
    ) {
        val requireSecure = !resumed || phase != AppPhase.READY || sensitiveDialog
        if (requireSecure) {
            window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        } else {
            window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
        }
    }

    companion object {
        const val EXTRA_OPEN_QUICK_ENTRY: String = "com.abacus.app.extra.OPEN_QUICK_ENTRY"
        const val EXTRA_REMINDER_RULE_ID: String = "com.abacus.app.extra.REMINDER_RULE_ID"
        const val EXTRA_REMINDER_DUE_DATE: String = "com.abacus.app.extra.REMINDER_DUE_DATE"
    }
}
