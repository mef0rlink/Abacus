package com.abacus.app.features.settings

import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.abacus.app.components.AbacusCard
import com.abacus.app.components.abacusTextFieldColors
import com.abacus.app.theme.LocalAbacusTheme
import com.abacus.app.theme.ThemeId
import com.abacus.core.application.AutoLockInterval
import com.abacus.core.application.BackupFrequency
import com.abacus.core.application.BackupSummary
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.launch

/**
 * Platform SAF picker callbacks wired from MainActivity so SettingsScreen stays decoupled
 * from ActivityResultRegistry while supporting real Android Storage Access Framework flows.
 */
data class SafPickerCallbacks(
    val pickBackupDirectory: (onPicked: (Uri) -> Unit) -> Unit = { _ -> },
    val createBackupFile: (suggestedName: String, onPicked: (Uri) -> Unit) -> Unit = { _, _ -> },
    val openBackupFile: (onPicked: (Uri) -> Unit) -> Unit = { _ -> },
    val createCsvFile: (suggestedName: String, onPicked: (Uri) -> Unit) -> Unit = { _, _ -> },
    val requestNotificationPermission: (onResult: (granted: Boolean) -> Unit) -> Unit = { onResult -> onResult(true) },
    val pinQuickEntryShortcut: () -> Boolean = { false },
)

private val LOCAL_DATE_TIME_PATTERN: DateTimeFormatter = DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm")

private fun formatLocalDateTime(instant: Instant): String =
    LOCAL_DATE_TIME_PATTERN.withZone(ZoneId.systemDefault()).format(instant)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SettingsScreen(
    model: SettingsViewModel,
    currentTheme: ThemeId,
    onSelectTheme: (ThemeId) -> Unit,
    safCallbacks: SafPickerCallbacks = SafPickerCallbacks(),
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val state by model.state.collectAsState()

    var launchAuth by remember(state.settings) {
        mutableStateOf(state.settings.requireAuthenticationAtLaunch)
    }
    var autoLock by remember(state.settings) {
        mutableStateOf(state.settings.autoLock)
    }
    var automaticBackup by remember(state.settings) {
        mutableStateOf(state.settings.automaticBackup)
    }
    var backupFrequency by remember(state.settings) {
        mutableStateOf(state.settings.backupFrequency)
    }
    var backupHour by remember(state.settings) {
        mutableIntStateOf(state.settings.backupHour)
    }
    var backupMinute by remember(state.settings) {
        mutableIntStateOf(state.settings.backupMinute)
    }
    var dailyReminderEnabled by remember(state.settings) {
        mutableStateOf(state.settings.dailyReminderEnabled)
    }
    var emptyDayReminderEnabled by remember(state.settings) {
        mutableStateOf(state.settings.emptyDayReminderEnabled)
    }
    var reminderHour by remember(state.settings) {
        mutableIntStateOf(state.settings.reminderHour)
    }
    var reminderMinute by remember(state.settings) {
        mutableIntStateOf(state.settings.reminderMinute)
    }
    val fieldColors = abacusTextFieldColors()

    var backupPassword by remember { mutableStateOf("") }
    var backupConfirmation by remember { mutableStateOf("") }
    var rememberBackupPassword by remember { mutableStateOf(true) }
    var restorePassword by remember { mutableStateOf("") }

    val lifecycleOwner = LocalLifecycleOwner.current

    LaunchedEffect(Unit) {
        model.load()
    }

    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                model.load()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }

    DisposableEffect(Unit) {
        onDispose {
            backupPassword = ""
            backupConfirmation = ""
            restorePassword = ""
            model.dismissRestorePreview()
            model.dismissResetCredentialsDialog()
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(theme.spacing.lg)
            .testTag("settings.root"),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Column(
            modifier = Modifier
                .widthIn(max = theme.layout.contentMaxWidth)
                .fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(theme.spacing.lg),
        ) {
            Text(
                text = "安全、备份与偏好",
                style = theme.typography.pageTitle,
                color = theme.primaryText,
                modifier = Modifier.semantics { heading() },
            )

            // Theme selector card
            AbacusCard {
                Text(
                    text = "外观主题",
                    style = theme.typography.sectionTitle,
                    color = theme.primaryText,
                )
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                    verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                ) {
                    ThemeId.entries.forEach { option ->
                        FilterChip(
                            selected = option == currentTheme,
                            onClick = { onSelectTheme(option) },
                            label = { Text(option.displayName) },
                            colors = FilterChipDefaults.filterChipColors(
                                selectedContainerColor = theme.accent.copy(alpha = 0.16f),
                                selectedLabelColor = theme.accent,
                            ),
                            modifier = Modifier.testTag("settings.theme.${option.wireName}"),
                        )
                    }
                }
            }

            // App Lock & Credentials card
            AbacusCard {
                Text(
                    text = "应用锁与解锁凭证",
                    style = theme.typography.sectionTitle,
                    color = theme.primaryText,
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "启动时要求认证",
                            style = theme.typography.body,
                            color = theme.primaryText,
                        )
                        Text(
                            text = "关闭后冷启动可直接由本机密钥自动解锁；手动锁定或系统锁屏后仍需解锁。",
                            style = theme.typography.caption,
                            color = theme.secondaryText,
                        )
                    }
                    Switch(
                        checked = launchAuth,
                        onCheckedChange = { launchAuth = it },
                        enabled = !state.busy,
                        colors = SwitchDefaults.colors(checkedTrackColor = theme.accent),
                        modifier = Modifier.testTag("settings.launchAuthentication"),
                    )
                }

                Text(
                    text = "离开应用后自动锁定",
                    style = theme.typography.cardTitle,
                    color = theme.primaryText,
                )
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                    verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                ) {
                    AutoLockInterval.entries.forEach { interval ->
                        FilterChip(
                            selected = interval == autoLock,
                            onClick = { autoLock = interval },
                            enabled = !state.busy,
                            label = { Text(interval.title) },
                            colors = FilterChipDefaults.filterChipColors(
                                selectedContainerColor = theme.accent.copy(alpha = 0.16f),
                                selectedLabelColor = theme.accent,
                            ),
                            modifier = Modifier.testTag("settings.autoLock.${interval.minutes}"),
                        )
                    }
                }

                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                    verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                ) {
                    Button(
                        onClick = {
                            scope.launch {
                                model.saveLockSettings(
                                    requireAuthenticationAtLaunch = launchAuth,
                                    autoLock = autoLock,
                                )
                            }
                        },
                        enabled = !state.busy,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = theme.accent,
                            contentColor = theme.onAccent,
                        ),
                        modifier = Modifier.testTag("settings.saveLock"),
                    ) {
                        Text("保存锁定设置")
                    }

                    OutlinedButton(
                        onClick = { model.lockNow() },
                        enabled = !state.busy,
                        modifier = Modifier.testTag("settings.lockNow"),
                    ) {
                        Text("立即锁定", color = theme.primaryText)
                    }

                    if (state.biometricAvailable) {
                        OutlinedButton(
                            onClick = { scope.launch { model.enableBiometrics() } },
                            enabled = !state.busy,
                            modifier = Modifier.testTag("settings.enableBiometric"),
                        ) {
                            Text(
                                text = if (state.biometricEnrolled) "重新授权生物识别" else "启用生物识别",
                                color = theme.accent,
                            )
                        }
                    }

                    OutlinedButton(
                        onClick = { model.openResetCredentialsDialog() },
                        enabled = !state.busy,
                        modifier = Modifier.testTag("settings.resetCredentials"),
                    ) {
                        Text("重设密码与恢复密钥", color = theme.primaryText)
                    }
                }
                if (!state.biometricAvailable) {
                    Text(
                        text = "生物识别解锁：未检测到已录入的强生物识别，请先在手机系统设置中录入指纹后返回此处启用。",
                        style = theme.typography.caption,
                        color = theme.secondaryText,
                        modifier = Modifier.testTag("settings.biometricUnavailableHint"),
                    )
                }
            }

            // Encrypted Backup card
            AbacusCard {
                Text(
                    text = "加密备份（ABACUSB1）",
                    style = theme.typography.sectionTitle,
                    color = theme.primaryText,
                )
                OutlinedTextField(
                    value = backupPassword,
                    onValueChange = { backupPassword = it },
                    label = { Text("专用备份密码（至少 8 个字符）") },
                    visualTransformation = PasswordVisualTransformation(),
                    singleLine = true,
                    enabled = !state.busy,
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("settings.backupPassword"),
                )
                OutlinedTextField(
                    value = backupConfirmation,
                    onValueChange = { backupConfirmation = it },
                    label = { Text("确认备份密码") },
                    visualTransformation = PasswordVisualTransformation(),
                    singleLine = true,
                    enabled = !state.busy,
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("settings.backupConfirm"),
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable(enabled = !state.busy) { rememberBackupPassword = !rememberBackupPassword },
                ) {
                    Checkbox(
                        checked = rememberBackupPassword,
                        onCheckedChange = { rememberBackupPassword = it },
                        colors = CheckboxDefaults.colors(checkedColor = theme.accent),
                    )
                    Text(
                        text = "在本机安全密钥库保存备份密码（用于自动备份）",
                        style = theme.typography.body,
                        color = theme.primaryText,
                    )
                }

                Text(
                    text = "自动备份目录：${state.backupDirectoryName ?: "未选择"}",
                    style = theme.typography.caption,
                    color = theme.secondaryText,
                    modifier = Modifier.testTag("settings.backupDirectory"),
                )

                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                    verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                ) {
                    OutlinedButton(
                        onClick = {
                            val pw = backupPassword
                            safCallbacks.pickBackupDirectory { uri ->
                                scope.launch {
                                    model.configureBackupDirectory(
                                        backupPassword = pw,
                                        rememberPassword = rememberBackupPassword,
                                        directoryUri = uri,
                                    )
                                    backupPassword = ""
                                    backupConfirmation = ""
                                }
                            }
                        },
                        enabled = !state.busy && backupPassword.length >= 8 && backupPassword == backupConfirmation,
                        modifier = Modifier.testTag("settings.configureBackup"),
                    ) {
                        Text("设置密码并选择 SAF 目录", color = theme.accent)
                    }

                    Button(
                        onClick = {
                            val pw = backupPassword.takeIf { it.isNotEmpty() }
                            safCallbacks.createBackupFile(model.defaultBackupFileName()) { uri ->
                                scope.launch {
                                    model.createManualBackup(
                                        providedPassword = pw,
                                        destinationUri = uri,
                                    )
                                    backupPassword = ""
                                    backupConfirmation = ""
                                }
                            }
                        },
                        enabled = !state.busy &&
                            ((backupPassword.length >= 8 && backupPassword == backupConfirmation) || state.hasBackupCredentials),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = theme.accent,
                            contentColor = theme.onAccent,
                        ),
                        modifier = Modifier.testTag("settings.createBackup"),
                    ) {
                        Text("创建完整加密备份")
                    }
                }

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "自动备份",
                        style = theme.typography.body,
                        color = theme.primaryText,
                    )
                    Switch(
                        checked = automaticBackup,
                        onCheckedChange = { automaticBackup = it },
                        enabled = !state.busy,
                        colors = SwitchDefaults.colors(checkedTrackColor = theme.accent),
                        modifier = Modifier.testTag("settings.automaticBackup"),
                    )
                }

                if (automaticBackup) {
                    Row(horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm)) {
                        BackupFrequency.entries.forEach { freq ->
                            FilterChip(
                                selected = backupFrequency == freq,
                                onClick = { backupFrequency = freq },
                                enabled = !state.busy,
                                label = { Text(freq.title) },
                                colors = FilterChipDefaults.filterChipColors(
                                    selectedContainerColor = theme.accent.copy(alpha = 0.16f),
                                    selectedLabelColor = theme.accent,
                                ),
                            )
                        }
                    }
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        OutlinedButton(onClick = { backupHour = (backupHour + 23) % 24 }) {
                            Text("-1 时")
                        }
                        Text(
                            text = "%02d:%02d".format(backupHour, backupMinute),
                            style = theme.typography.body,
                            color = theme.primaryText,
                        )
                        OutlinedButton(onClick = { backupHour = (backupHour + 1) % 24 }) {
                            Text("+1 时")
                        }
                    }
                }

                Button(
                    onClick = {
                        scope.launch {
                            model.saveBackupSchedule(
                                automaticBackup = automaticBackup,
                                frequency = backupFrequency,
                                hour = backupHour,
                                minute = backupMinute,
                            )
                        }
                    },
                    enabled = !state.busy,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = theme.elevatedSurface,
                        contentColor = theme.primaryText,
                    ),
                    modifier = Modifier.testTag("settings.saveBackupSchedule"),
                ) {
                    Text("保存备份计划")
                }

                state.settings.lastBackupAt?.let { lastAt ->
                    Text(
                        text = "最近自动备份：${formatLocalDateTime(lastAt)}",
                        style = theme.typography.caption,
                        color = theme.secondaryText,
                    )
                }
                Text(
                    text = "保留最近 7 个每日备份和 4 个每周备份；目录离线或锁定时，下次解锁进入前台自动补执行。",
                    style = theme.typography.caption,
                    color = theme.secondaryText,
                )
            }

            // Restore card
            AbacusCard {
                Text(
                    text = "从加密备份恢复",
                    style = theme.typography.sectionTitle,
                    color = theme.primaryText,
                )
                OutlinedTextField(
                    value = restorePassword,
                    onValueChange = { restorePassword = it },
                    label = { Text("所选备份的密码") },
                    visualTransformation = PasswordVisualTransformation(),
                    singleLine = true,
                    enabled = !state.busy,
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("settings.restorePassword"),
                )
                Button(
                    onClick = {
                        val pw = restorePassword
                        safCallbacks.openBackupFile { uri ->
                            scope.launch {
                                model.prepareRestore(backupPassword = pw, sourceUri = uri)
                            }
                        }
                    },
                    enabled = !state.busy && restorePassword.isNotEmpty(),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = theme.accent,
                        contentColor = theme.onAccent,
                    ),
                    modifier = Modifier.testTag("settings.prepareRestore"),
                ) {
                    Text("选择备份并查看摘要")
                }
                Text(
                    text = "支持 Android 与 macOS 版 `.abacusbackup` 双向互通恢复。恢复前自动为当前库创建安全备份，拒绝 schema 降级。",
                    style = theme.typography.caption,
                    color = theme.secondaryText,
                )
            }

            // CSV Export card
            AbacusCard {
                Text(
                    text = "明文 CSV 导出",
                    style = theme.typography.sectionTitle,
                    color = theme.primaryText,
                )
                OutlinedButton(
                    onClick = {
                        safCallbacks.createCsvFile("Abacus.csv") { uri ->
                            scope.launch {
                                model.exportCsv(destinationUri = uri)
                            }
                        }
                    },
                    enabled = !state.busy,
                    modifier = Modifier.testTag("settings.exportCsv"),
                ) {
                    Text("导出账目 CSV", color = theme.accent)
                }
                Text(
                    text = "CSV 包含 UTF-8 BOM 与公式注入防护转义，仅供外部查看账目，不能用于恢复。",
                    style = theme.typography.caption,
                    color = theme.secondaryText,
                )
            }

            // Local Reminders card
            AbacusCard {
                Text(
                    text = "本地记账提醒",
                    style = theme.typography.sectionTitle,
                    color = theme.primaryText,
                    modifier = Modifier.semantics { heading() },
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text("每日固定提醒", style = theme.typography.body, color = theme.primaryText)
                        Text(
                            text = "每天固定时间发出通用提醒，不含任何金额或账目信息。",
                            style = theme.typography.caption,
                            color = theme.secondaryText,
                        )
                    }
                    Switch(
                        checked = dailyReminderEnabled,
                        onCheckedChange = { dailyReminderEnabled = it },
                        enabled = !state.busy,
                        colors = SwitchDefaults.colors(checkedTrackColor = theme.accent),
                        modifier = Modifier.testTag("settings.dailyReminder"),
                    )
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text("当天无记录才提醒", style = theme.typography.body, color = theme.primaryText)
                        Text(
                            text = "当天记账后自动取消当日提醒；删除全部当日记录后自动恢复。",
                            style = theme.typography.caption,
                            color = theme.secondaryText,
                        )
                    }
                    Switch(
                        checked = emptyDayReminderEnabled,
                        onCheckedChange = { emptyDayReminderEnabled = it },
                        enabled = !state.busy,
                        colors = SwitchDefaults.colors(checkedTrackColor = theme.accent),
                        modifier = Modifier.testTag("settings.emptyDayReminder"),
                    )
                }
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                    verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                    itemVerticalAlignment = Alignment.CenterVertically,
                ) {
                    OutlinedButton(
                        onClick = { reminderHour = (reminderHour + 23) % 24 },
                        enabled = !state.busy,
                        modifier = Modifier.testTag("settings.reminderHourMinus"),
                    ) {
                        Text("-1 时", color = theme.primaryText)
                    }
                    Text(
                        text = "%02d:%02d".format(reminderHour, reminderMinute),
                        style = theme.typography.body,
                        color = theme.primaryText,
                        modifier = Modifier.testTag("settings.reminderTime"),
                    )
                    OutlinedButton(
                        onClick = { reminderHour = (reminderHour + 1) % 24 },
                        enabled = !state.busy,
                        modifier = Modifier.testTag("settings.reminderHourPlus"),
                    ) {
                        Text("+1 时", color = theme.primaryText)
                    }
                    OutlinedButton(
                        onClick = { reminderMinute = (reminderMinute + 15) % 60 },
                        enabled = !state.busy,
                        modifier = Modifier.testTag("settings.reminderMinuteStep"),
                    ) {
                        Text("+15 分", color = theme.primaryText)
                    }
                }
                Button(
                    onClick = {
                        if (dailyReminderEnabled || emptyDayReminderEnabled) {
                            safCallbacks.requestNotificationPermission { granted ->
                                scope.launch {
                                    model.saveReminderSettings(
                                        dailyReminderEnabled = dailyReminderEnabled,
                                        emptyDayReminderEnabled = emptyDayReminderEnabled,
                                        reminderHour = reminderHour,
                                        reminderMinute = reminderMinute,
                                        permissionGranted = granted,
                                    )
                                }
                            }
                        } else {
                            scope.launch {
                                model.saveReminderSettings(
                                    dailyReminderEnabled = false,
                                    emptyDayReminderEnabled = false,
                                    reminderHour = reminderHour,
                                    reminderMinute = reminderMinute,
                                    permissionGranted = true,
                                )
                            }
                        }
                    },
                    enabled = !state.busy,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = theme.accent,
                        contentColor = theme.onAccent,
                    ),
                    modifier = Modifier.testTag("settings.saveReminders"),
                ) {
                    Text("保存提醒设置")
                }
                Text(
                    text = "提示：部分系统（如 vivo OriginOS、小米、华为等）默认会冻结后台进程，若定时提醒延迟或未弹出，请在手机系统电池管理中允许 Abacus 后台运行。",
                    style = theme.typography.caption,
                    color = theme.secondaryText,
                    modifier = Modifier.testTag("settings.reminderBackgroundHint"),
                )
            }

            // Quick-entry system matrix card
            AbacusCard {
                Text(
                    text = "快捷记账与桌面入口",
                    style = theme.typography.sectionTitle,
                    color = theme.primaryText,
                    modifier = Modifier.semantics { heading() },
                )
                Text(
                    text = "支持桌面长按/固定快捷方式、下拉控制中心「记一笔」磁贴与零金额隐私桌面小组件。平时零常驻后台服务，触发时走统一解锁流程。",
                    style = theme.typography.caption,
                    color = theme.secondaryText,
                )
                OutlinedButton(
                    onClick = {
                        val pinned = safCallbacks.pinQuickEntryShortcut()
                        model.showQuickEntryShortcutNotice(pinned)
                    },
                    enabled = !state.busy,
                    modifier = Modifier.testTag("settings.pinShortcut"),
                ) {
                    Text("添加桌面「记一笔」快捷方式", color = theme.accent)
                }
            }

            if (state.busy) {
                CircularProgressIndicator(color = theme.accent)
            }
            state.statusMessage?.let { status ->
                Text(
                    text = status,
                    style = theme.typography.body,
                    color = theme.income,
                    modifier = Modifier.testTag("settings.status"),
                )
            }
            state.errorMessage?.let { error ->
                Text(
                    text = error,
                    style = theme.typography.body,
                    color = theme.expense,
                    modifier = Modifier.testTag("settings.error"),
                )
            }
            Spacer(modifier = Modifier.height(theme.spacing.lg))
        }
    }

    state.restorePreview?.let { preview ->
        CredentialConfirmationDialog(
            title = "确认恢复加密备份",
            recoveryKey = preview.generatedRecoveryKey,
            summary = preview.summary,
            confirmLabel = "恢复并替换",
            onDismiss = {
                restorePassword = ""
                model.dismissRestorePreview()
            },
            onConfirm = { newPw, rk ->
                model.commitRestore(newApplicationPassword = newPw, recoveryKey = rk)
                restorePassword = ""
            },
        )
    }

    state.resetRecoveryKey?.let { recoveryKey ->
        CredentialConfirmationDialog(
            title = "重设应用密码与恢复密钥",
            recoveryKey = recoveryKey,
            summary = null,
            confirmLabel = "保存新凭证",
            onDismiss = { model.dismissResetCredentialsDialog() },
            onConfirm = { newPw, rk ->
                model.commitResetCredentials(newPassword = newPw, recoveryKey = rk)
            },
        )
    }
}

@Composable
private fun CredentialConfirmationDialog(
    title: String,
    recoveryKey: String,
    summary: BackupSummary?,
    confirmLabel: String,
    onDismiss: () -> Unit,
    onConfirm: suspend (password: String, recoveryKey: String) -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val clipboard = LocalClipboardManager.current

    var password by remember { mutableStateOf("") }
    var confirmation by remember { mutableStateOf("") }
    var confirmed by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var errorMessage by remember { mutableStateOf<String?>(null) }

    DisposableEffect(Unit) {
        onDispose {
            password = ""
            confirmation = ""
            confirmed = false
        }
    }

    AlertDialog(
        onDismissRequest = { if (!busy) onDismiss() },
        containerColor = theme.surface,
        titleContentColor = theme.primaryText,
        textContentColor = theme.secondaryText,
        title = {
            Text(
                text = title,
                style = theme.typography.sectionTitle,
                color = theme.primaryText,
            )
        },
        text = {
            Column(
                modifier = Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                if (summary != null) {
                    Text(
                        text = "备份时间：${formatLocalDateTime(summary.createdAt)}",
                        style = theme.typography.caption,
                        color = theme.primaryText,
                    )
                    Text(
                        text = "账目：${summary.transactionCount} 笔 · 预算：${summary.budgetCount} 个 · 分类：${summary.categoryCount} 个",
                        style = theme.typography.body,
                        color = theme.primaryText,
                        modifier = Modifier.testTag("settings.restoreSummary"),
                    )
                    Text(
                        text = "当前账本将被替换；执行前会自动保存一份安全备份。",
                        style = theme.typography.caption,
                        color = theme.secondaryText,
                    )
                }

                val dialogFieldColors = abacusTextFieldColors()
                OutlinedTextField(
                    value = password,
                    onValueChange = { password = it },
                    label = { Text("新的应用密码（至少 8 个字符）") },
                    visualTransformation = PasswordVisualTransformation(),
                    singleLine = true,
                    enabled = !busy,
                    colors = dialogFieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("security.newPassword"),
                )
                OutlinedTextField(
                    value = confirmation,
                    onValueChange = { confirmation = it },
                    label = { Text("确认密码") },
                    visualTransformation = PasswordVisualTransformation(),
                    singleLine = true,
                    enabled = !busy,
                    colors = dialogFieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("security.confirmPassword"),
                )

                Surface(
                    color = theme.elevatedSurface,
                    shape = RoundedCornerShape(theme.radius.sm),
                    border = BorderStroke(1.dp, theme.divider),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(modifier = Modifier.padding(theme.spacing.sm)) {
                        Text(
                            text = recoveryKey,
                            style = theme.typography.caption.copy(fontFamily = FontFamily.Monospace),
                            color = theme.primaryText,
                            modifier = Modifier.testTag("security.dialogRecoveryKey"),
                        )
                        TextButton(onClick = { clipboard.setText(AnnotatedString(recoveryKey)) }) {
                            Text("复制恢复密钥", color = theme.accent)
                        }
                    }
                }

                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable(enabled = !busy) { confirmed = !confirmed },
                ) {
                    Checkbox(
                        checked = confirmed,
                        onCheckedChange = { confirmed = it },
                        colors = CheckboxDefaults.colors(checkedColor = theme.accent),
                        modifier = Modifier.testTag("security.dialogRecoveryConfirmed"),
                    )
                    Text(
                        text = "我已保存恢复密钥",
                        style = theme.typography.body,
                        color = theme.primaryText,
                    )
                }

                if (errorMessage != null) {
                    Text(
                        text = errorMessage!!,
                        style = theme.typography.caption,
                        color = theme.expense,
                    )
                }
            }
        },
        confirmButton = {
            Button(
                onClick = {
                    busy = true
                    errorMessage = null
                    val entered = password
                    scope.launch {
                        try {
                            onConfirm(entered, recoveryKey)
                            password = ""
                            confirmation = ""
                        } catch (t: Throwable) {
                            errorMessage = t.message ?: "操作未完成"
                        } finally {
                            busy = false
                        }
                    }
                },
                enabled = password.length >= 8 && password == confirmation && confirmed && !busy,
                colors = ButtonDefaults.buttonColors(
                    containerColor = theme.accent,
                    contentColor = theme.onAccent,
                ),
                modifier = Modifier.testTag("security.confirmCredentials"),
            ) {
                if (busy) {
                    CircularProgressIndicator(
                        color = theme.onAccent,
                        strokeWidth = 2.dp,
                        modifier = Modifier.size(16.dp),
                    )
                } else {
                    Text(confirmLabel)
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !busy) {
                Text("取消", color = theme.secondaryText)
            }
        },
    )
}
