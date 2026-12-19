package com.abacus.app.android

import android.content.Intent
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import com.abacus.app.R
import com.abacus.app.components.EmptyStateView
import com.abacus.app.components.LoadingStateView
import com.abacus.app.components.MoneyFormat
import com.abacus.app.composition.AbacusApplication
import com.abacus.app.composition.AppComposition
import com.abacus.app.composition.AppPhase
import com.abacus.app.features.lock.LockScreen
import com.abacus.app.features.quickentry.QuickEntryFormBody
import com.abacus.app.theme.AbacusTheme
import com.abacus.app.theme.LocalAbacusTheme
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch

/**
 * Lightweight translucent host for quick entry opened via App Shortcut, Quick Settings Tile,
 * or the zero-amount privacy widget.
 *
 * Security invariants:
 * - Shares [AppComposition] & [UnlockFlow] with [MainActivity] (`IMP-002` / `IMP-005`).
 * - Never reads or displays any ledger data or drafts until unlocked (`AppPhase.READY`).
 * - Applies `FLAG_SECURE` when locked, initializing, backgrounded, or showing sensitive state.
 */
class QuickEntryActivity : ComponentActivity() {
    private var activeComposition: AppComposition? = null
    private val isForegroundFlow = MutableStateFlow(false)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val app = application as AbacusApplication
        val composition = app.composition()
        activeComposition = composition
        updateSecureWindowFlag(
            phase = composition.phase.value,
            sensitiveDialog = composition.showingSensitiveDialog.value,
            resumed = isForegroundFlow.value,
        )

        setContent {
            val themeId by composition.themeId.collectAsState()
            val phase by composition.phase.collectAsState()
            val authError by composition.authError.collectAsState()
            val startupError by composition.startupError.collectAsState()
            val sensitiveDialog by composition.showingSensitiveDialog.collectAsState()
            val isForeground by isForegroundFlow.collectAsState()

            LaunchedEffect(composition) {
                runCatching { composition.bootstrap() }
            }

            LaunchedEffect(phase, sensitiveDialog, isForeground) {
                updateSecureWindowFlag(
                    phase = phase,
                    sensitiveDialog = sensitiveDialog,
                    resumed = isForeground,
                )
            }

            AbacusTheme(themeId = themeId) {
                when (phase) {
                    AppPhase.STARTING,
                    AppPhase.RESTORING -> LoadingStateView(
                        message = "正在准备记账…",
                        modifier = Modifier.testTag("quickWindow.loading"),
                    )
                    AppPhase.NEEDS_SETUP,
                    AppPhase.NEEDS_SECURITY_UPGRADE -> EmptyStateView(
                        title = "请先打开 Abacus 完成账本设置",
                        message = "首次使用或需要安全升级时，请在主应用中完成密码与恢复密钥设置。",
                        iconRes = R.drawable.ic_lock,
                        actionLabel = "打开 Abacus",
                        actionTag = "quickWindow.openMain",
                        onAction = {
                            startActivity(
                                Intent(this@QuickEntryActivity, MainActivity::class.java)
                                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP),
                            )
                            finish()
                        },
                        tag = "quickWindow.needsSetup",
                    )
                    AppPhase.LOCKED -> LockScreen(
                        unlockFlow = composition.unlockFlow,
                        biometricAvailable = composition.biometricUnlockAvailable,
                        isForeground = isForeground,
                        errorMessage = authError,
                        onBiometricUnlock = { composition.unlockWithBiometrics() },
                        onPasswordUnlock = { pw -> composition.unlockWithPassword(pw) },
                        onRecoveryUnlock = { rk -> composition.unlockWithRecoveryKey(rk) },
                        onUsePassword = { composition.usePasswordUnlock() },
                    )
                    AppPhase.FAILED -> EmptyStateView(
                        title = "账本无法打开",
                        message = startupError ?: authError ?: "请重试",
                        iconRes = R.drawable.ic_lock,
                        actionLabel = "关闭",
                        onAction = { finish() },
                        tag = "quickWindow.failed",
                    )
                    AppPhase.READY -> QuickEntryWindowContent(
                        composition = composition,
                        onDismiss = { finish() },
                    )
                }
            }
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
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        super.onPause()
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
}

@Composable
private fun QuickEntryWindowContent(
    composition: AppComposition,
    onDismiss: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val model = composition.quickEntryViewModel
    val initialSavedSequence = remember(model) { model.savedSequence.value }
    val savedSequence by model.savedSequence.collectAsState()
    val pendingConfirmation by model.pendingConfirmation.collectAsState()

    LaunchedEffect(model) {
        model.startExpense(null)
        model.loadOptions()
    }

    LaunchedEffect(savedSequence) {
        if (savedSequence > initialSavedSequence) {
            onDismiss()
        }
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .testTag("quickWindow.ready"),
        contentAlignment = Alignment.BottomCenter,
    ) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(theme.background.copy(alpha = 0.55f))
                .clickable(
                    interactionSource = remember { MutableInteractionSource() },
                    indication = null,
                    onClick = onDismiss,
                ),
        )
        Surface(
            shape = RoundedCornerShape(theme.radius.lg),
            color = theme.background,
            contentColor = theme.primaryText,
            shadowElevation = 8.dp,
            modifier = Modifier
                .padding(horizontal = theme.spacing.md, vertical = theme.spacing.lg)
                .widthIn(max = 560.dp)
                .fillMaxWidth()
                .pointerInput(Unit) { detectTapGestures { } },
        ) {
            QuickEntryFormBody(
                model = model,
                onDismiss = onDismiss,
                modifier = Modifier.padding(top = theme.spacing.sm),
            )
        }
    }

    pendingConfirmation?.let { confirmation ->
        val firstWarning = confirmation.warnings.firstOrNull()
        val message = if (firstWarning != null) {
            "「${firstWarning.budgetName}」保存后将变为 ${MoneyFormat.yuan(firstWarning.remainingAfter)}，" +
                "超支 ${MoneyFormat.yuan(firstWarning.overdraft)}。是否仍然保存？"
        } else {
            "该操作会使预算超支 ${MoneyFormat.yuan(confirmation.overdraftTotal)}，是否仍然保存？"
        }
        AlertDialog(
            onDismissRequest = { model.cancelOverdraft() },
            containerColor = theme.surface,
            titleContentColor = theme.primaryText,
            textContentColor = theme.secondaryText,
            title = {
                Text(
                    text = "预算将超支",
                    style = theme.typography.sectionTitle,
                    color = theme.primaryText,
                )
            },
            text = {
                Text(
                    text = message,
                    style = theme.typography.body,
                    color = theme.secondaryText,
                )
            },
            dismissButton = {
                TextButton(
                    onClick = { model.cancelOverdraft() },
                    modifier = Modifier.testTag("overdraft.cancel"),
                ) {
                    Text(text = "返回修改", color = theme.secondaryText)
                }
            },
            confirmButton = {
                Button(
                    onClick = { scope.launch { model.confirmOverdraft() } },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = theme.expense,
                        contentColor = theme.onAccent,
                    ),
                    modifier = Modifier.testTag("overdraft.confirm"),
                ) {
                    Text(text = "确认超支并保存")
                }
            },
        )
    }
}
