package com.abacus.app.features.onboarding

import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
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
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import com.abacus.app.R
import com.abacus.app.components.AbacusCard
import com.abacus.app.components.abacusTextFieldColors
import com.abacus.app.theme.LocalAbacusTheme
import com.abacus.app.theme.ThemeId
import com.abacus.core.application.FirstBudgetSetup
import com.abacus.core.application.LedgerClock
import com.abacus.core.application.SecuritySettings
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import kotlinx.coroutines.launch

private enum class OnboardingStep(val title: String) {
    WELCOME("欢迎"),
    PASSWORD("应用密码"),
    BIOMETRICS("生物识别"),
    RECOVERY("恢复密钥"),
    PREFERENCES("外观与提醒"),
    FIRST_BUDGET("第一个预算"),
    FINISH("准备就绪"),
}

@Composable
fun OnboardingScreen(
    isUpgrade: Boolean,
    biometricAvailable: Boolean,
    clock: LedgerClock,
    errorMessage: String?,
    makeRecoveryKey: () -> String,
    onThemeSelected: (ThemeId) -> Unit,
    onCreate: suspend (password: String, recovery: String, legacyPassword: String?, settings: SecuritySettings) -> Unit,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val clipboard = LocalClipboardManager.current
    val fieldColors = abacusTextFieldColors()

    val initialToday = remember { LedgerDate.fromInstant(clock.now()) }

    var step by remember { mutableStateOf(OnboardingStep.WELCOME) }
    var currentPassword by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var confirmation by remember { mutableStateOf("") }
    var recoveryKey by remember { mutableStateOf("") }
    var recoveryConfirmed by remember { mutableStateOf(false) }
    var copiedNotice by remember { mutableStateOf(false) }
    var selectedTheme by remember { mutableStateOf(ThemeId.SYSTEM_NATIVE) }
    var reminderEnabled by remember { mutableStateOf(false) }
    var reminderHour by remember { mutableIntStateOf(21) }
    var createFirstBudget by remember { mutableStateOf(false) }
    var budgetName by remember { mutableStateOf("") }
    var budgetAmount by remember { mutableStateOf("") }
    var budgetStartText by remember { mutableStateOf(initialToday.startOfMonth().iso8601) }
    var budgetEndText by remember { mutableStateOf(initialToday.endOfMonth().iso8601) }
    var isWorking by remember { mutableStateOf(false) }
    var localError by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(Unit) {
        if (recoveryKey.isEmpty()) {
            runCatching { makeRecoveryKey() }
                .onSuccess { recoveryKey = it }
                .onFailure { localError = "无法生成恢复密钥" }
        }
    }

    DisposableEffect(Unit) {
        onDispose {
            currentPassword = ""
            password = ""
            confirmation = ""
            recoveryKey = ""
            recoveryConfirmed = false
            budgetName = ""
            budgetAmount = ""
        }
    }

    val firstBudget: FirstBudgetSetup? = remember(
        createFirstBudget,
        budgetName,
        budgetAmount,
        budgetStartText,
        budgetEndText,
    ) {
        if (!createFirstBudget) {
            null
        } else {
            val trimmedName = budgetName.trim()
            val money = Money.parseDecimalOrNull(budgetAmount.trim())
            val start = LedgerDate.parseIsoOrNull(budgetStartText.trim())
            val end = LedgerDate.parseIsoOrNull(budgetEndText.trim())
            if (trimmedName.isNotEmpty() && money != null && money.isPositive && start != null && end != null && start <= end) {
                FirstBudgetSetup(name = trimmedName, amount = money, start = start, end = end)
            } else {
                null
            }
        }
    }

    val validPassword = password.length >= 8 &&
        password == confirmation &&
        (!isUpgrade || currentPassword.isNotEmpty())

    val canAdvance = when (step) {
        OnboardingStep.WELCOME -> true
        OnboardingStep.PASSWORD -> validPassword
        OnboardingStep.BIOMETRICS -> true
        OnboardingStep.RECOVERY -> recoveryConfirmed && recoveryKey.isNotEmpty()
        OnboardingStep.PREFERENCES -> true
        OnboardingStep.FIRST_BUDGET -> !createFirstBudget || firstBudget != null
        OnboardingStep.FINISH -> validPassword && recoveryConfirmed && recoveryKey.isNotEmpty() && (!createFirstBudget || firstBudget != null)
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(theme.background)
            .testTag("setup.root"),
        contentAlignment = Alignment.TopCenter,
    ) {
        Column(
            modifier = Modifier
                .widthIn(max = 560.dp)
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(theme.spacing.lg),
            verticalArrangement = Arrangement.spacedBy(theme.spacing.lg),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                Icon(
                    painter = painterResource(id = R.drawable.ic_lock),
                    contentDescription = null,
                    tint = theme.accent,
                    modifier = Modifier.size(28.dp),
                )
                Column {
                    Text(
                        text = "Abacus",
                        style = theme.typography.pageTitle,
                        color = theme.primaryText,
                    )
                    Text(
                        text = "第 ${step.ordinal + 1} / ${OnboardingStep.entries.size} 步 · ${step.title}",
                        style = theme.typography.caption,
                        color = theme.secondaryText,
                    )
                }
            }

            AnimatedContent(targetState = step, label = "onboardingStep") { currentStep ->
                AbacusCard {
                    when (currentStep) {
                        OnboardingStep.WELCOME -> {
                            Text(
                                text = if (isUpgrade) "完善账本保护" else "欢迎使用 Abacus",
                                style = theme.typography.sectionTitle,
                                color = theme.primaryText,
                            )
                            Text(
                                text = "账本保存在本机加密存储中，完全离线运行，不申请任何网络权限。",
                                style = theme.typography.body,
                                color = theme.secondaryText,
                            )
                            Text(
                                text = "接下来将创建应用密码与 256-bit 恢复密钥，并支持本机生物识别解锁。",
                                style = theme.typography.caption,
                                color = theme.secondaryText,
                            )
                        }

                        OnboardingStep.PASSWORD -> {
                            Text(
                                text = "设置应用密码",
                                style = theme.typography.sectionTitle,
                                color = theme.primaryText,
                            )
                            if (isUpgrade) {
                                OutlinedTextField(
                                    value = currentPassword,
                                    onValueChange = { currentPassword = it },
                                    label = { Text("现有账本密码") },
                                    visualTransformation = PasswordVisualTransformation(),
                                    singleLine = true,
                                    colors = fieldColors,
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .testTag("setup.currentPassword"),
                                )
                            }
                            OutlinedTextField(
                                value = password,
                                onValueChange = { password = it },
                                label = { Text(if (isUpgrade) "新密码（至少 8 个字符）" else "密码（至少 8 个字符）") },
                                visualTransformation = PasswordVisualTransformation(),
                                singleLine = true,
                                colors = fieldColors,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .testTag("setup.password"),
                            )
                            OutlinedTextField(
                                value = confirmation,
                                onValueChange = { confirmation = it },
                                label = { Text("确认密码") },
                                visualTransformation = PasswordVisualTransformation(),
                                singleLine = true,
                                colors = fieldColors,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .testTag("setup.confirm"),
                            )
                            if (password.isNotEmpty() && password.length < 8) {
                                Text(
                                    text = "密码至少需要 8 个字符",
                                    style = theme.typography.caption,
                                    color = theme.warning,
                                )
                            } else if (confirmation.isNotEmpty() && confirmation != password) {
                                Text(
                                    text = "两次输入的密码不一致",
                                    style = theme.typography.caption,
                                    color = theme.expense,
                                )
                            }
                        }

                        OnboardingStep.BIOMETRICS -> {
                            Text(
                                text = "生物识别解锁",
                                style = theme.typography.sectionTitle,
                                color = theme.primaryText,
                            )
                            Text(
                                text = if (biometricAvailable) {
                                    "创建账本后将自动请求指纹或面容授权。应用密码和恢复密钥始终保持独立可用；若系统录入新指纹，生物识别将自动失效以保护数据安全。"
                                } else {
                                    "当前设备暂未启用强生物识别，可使用应用密码和恢复密钥解锁，后续可在设置中开启。"
                                },
                                style = theme.typography.body,
                                color = theme.secondaryText,
                            )
                        }

                        OnboardingStep.RECOVERY -> {
                            Text(
                                text = "保存恢复密钥",
                                style = theme.typography.sectionTitle,
                                color = theme.primaryText,
                            )
                            Surface(
                                color = theme.elevatedSurface,
                                shape = RoundedCornerShape(theme.radius.sm),
                                border = BorderStroke(1.dp, theme.divider),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Column(
                                    modifier = Modifier.padding(theme.spacing.md),
                                    verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                                ) {
                                    Text(
                                        text = recoveryKey,
                                        style = theme.typography.body.copy(fontFamily = FontFamily.Monospace),
                                        color = theme.primaryText,
                                        modifier = Modifier.testTag("security.recoveryKey"),
                                    )
                                    Row(
                                        horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        TextButton(
                                            onClick = {
                                                clipboard.setText(AnnotatedString(recoveryKey))
                                                copiedNotice = true
                                            },
                                        ) {
                                            Text("复制密钥", color = theme.accent)
                                        }
                                        if (copiedNotice) {
                                            Text(
                                                text = "已复制",
                                                style = theme.typography.caption,
                                                color = theme.income,
                                            )
                                        }
                                    }
                                }
                            }
                            Text(
                                text = "请务必妥善保存恢复密钥。忘记密码或生物识别失效时，仅可凭此密钥解锁账本。",
                                style = theme.typography.caption,
                                color = theme.secondaryText,
                            )
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable { recoveryConfirmed = !recoveryConfirmed },
                            ) {
                                Checkbox(
                                    checked = recoveryConfirmed,
                                    onCheckedChange = { recoveryConfirmed = it },
                                    colors = CheckboxDefaults.colors(checkedColor = theme.accent),
                                    modifier = Modifier.testTag("security.recoveryConfirmed"),
                                )
                                Text(
                                    text = "我已保存恢复密钥",
                                    style = theme.typography.body,
                                    color = theme.primaryText,
                                )
                            }
                        }

                        OnboardingStep.PREFERENCES -> {
                            Text(
                                text = "外观与提醒偏好",
                                style = theme.typography.sectionTitle,
                                color = theme.primaryText,
                            )
                            Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.sm)) {
                                ThemeId.entries.forEach { option ->
                                    val selected = option == selectedTheme
                                    val shape = RoundedCornerShape(theme.radius.sm)
                                    Surface(
                                        shape = shape,
                                        color = if (selected) theme.accent.copy(alpha = 0.14f) else theme.elevatedSurface,
                                        border = BorderStroke(
                                            width = if (selected) 2.dp else 1.dp,
                                            color = if (selected) theme.accent else theme.divider,
                                        ),
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .clip(shape)
                                            .clickable {
                                                selectedTheme = option
                                                onThemeSelected(option)
                                            }
                                            .testTag("setup.theme.${option.wireName}"),
                                    ) {
                                        Column(modifier = Modifier.padding(theme.spacing.md)) {
                                            Text(
                                                text = option.displayName,
                                                style = theme.typography.cardTitle,
                                                color = if (selected) theme.accent else theme.primaryText,
                                            )
                                            Text(
                                                text = option.subtitle,
                                                style = theme.typography.caption,
                                                color = theme.secondaryText,
                                            )
                                        }
                                    }
                                }
                            }
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = "每日记账提醒（可跳过）",
                                        style = theme.typography.body,
                                        color = theme.primaryText,
                                    )
                                    Text(
                                        text = "默认每晚 $reminderHour:00，进入设置可随时调整。",
                                        style = theme.typography.caption,
                                        color = theme.secondaryText,
                                    )
                                }
                                Switch(
                                    checked = reminderEnabled,
                                    onCheckedChange = { reminderEnabled = it },
                                    colors = SwitchDefaults.colors(checkedTrackColor = theme.accent),
                                )
                            }
                            if (reminderEnabled) {
                                Row(
                                    horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    OutlinedButton(onClick = { reminderHour = (reminderHour + 23) % 24 }) {
                                        Text("-1 小时")
                                    }
                                    Text(
                                        text = "每天 %02d:00".format(reminderHour),
                                        style = theme.typography.body,
                                        color = theme.primaryText,
                                    )
                                    OutlinedButton(onClick = { reminderHour = (reminderHour + 1) % 24 }) {
                                        Text("+1 小时")
                                    }
                                }
                            }
                        }

                        OnboardingStep.FIRST_BUDGET -> {
                            Text(
                                text = "第一个预算（可跳过）",
                                style = theme.typography.sectionTitle,
                                color = theme.primaryText,
                            )
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = "创建第一个预算",
                                    style = theme.typography.body,
                                    color = theme.primaryText,
                                )
                                Switch(
                                    checked = createFirstBudget,
                                    onCheckedChange = { createFirstBudget = it },
                                    colors = SwitchDefaults.colors(checkedTrackColor = theme.accent),
                                    modifier = Modifier.testTag("setup.createBudgetToggle"),
                                )
                            }
                            if (createFirstBudget) {
                                OutlinedTextField(
                                    value = budgetName,
                                    onValueChange = { budgetName = it },
                                    label = { Text("预算名称") },
                                    singleLine = true,
                                    colors = fieldColors,
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .testTag("setup.budgetName"),
                                )
                                OutlinedTextField(
                                    value = budgetAmount,
                                    onValueChange = { budgetAmount = it },
                                    label = { Text("预算金额（元）") },
                                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                                    singleLine = true,
                                    colors = fieldColors,
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .testTag("setup.budgetAmount"),
                                )
                                OutlinedTextField(
                                    value = budgetStartText,
                                    onValueChange = { budgetStartText = it },
                                    label = { Text("开始日期（YYYY-MM-DD）") },
                                    singleLine = true,
                                    colors = fieldColors,
                                    modifier = Modifier.fillMaxWidth(),
                                )
                                OutlinedTextField(
                                    value = budgetEndText,
                                    onValueChange = { budgetEndText = it },
                                    label = { Text("结束日期（YYYY-MM-DD）") },
                                    singleLine = true,
                                    colors = fieldColors,
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            }
                        }

                        OnboardingStep.FINISH -> {
                            Text(
                                text = "准备打开账本",
                                style = theme.typography.sectionTitle,
                                color = theme.primaryText,
                            )
                            Text(
                                text = "主题：${selectedTheme.displayName}",
                                style = theme.typography.body,
                                color = theme.primaryText,
                            )
                            Text(
                                text = "恢复密钥：${if (recoveryConfirmed) "已确认保存" else "未确认"}",
                                style = theme.typography.body,
                                color = theme.primaryText,
                            )
                            firstBudget?.let { budget ->
                                Text(
                                    text = "第一个预算：${budget.name}（¥${budget.amount.decimalString}）",
                                    style = theme.typography.body,
                                    color = theme.primaryText,
                                )
                            }
                        }
                    }
                }
            }

            val shownError = localError ?: errorMessage
            if (shownError != null) {
                Text(
                    text = shownError,
                    style = theme.typography.body,
                    color = theme.expense,
                    modifier = Modifier.testTag("setup.error"),
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OutlinedButton(
                    onClick = {
                        val prev = OnboardingStep.entries.getOrNull(step.ordinal - 1)
                        if (prev != null) step = prev
                    },
                    enabled = step != OnboardingStep.WELCOME && !isWorking,
                    modifier = Modifier.testTag("setup.back"),
                ) {
                    Text("上一步")
                }

                if (step == OnboardingStep.FINISH) {
                    Button(
                        onClick = {
                            if (!canAdvance || isWorking) return@Button
                            isWorking = true
                            localError = null
                            val enteredPw = password
                            val enteredLegacy = if (isUpgrade) currentPassword else null
                            val enteredRecovery = recoveryKey
                            val initialSettings = SecuritySettings(
                                appearanceTheme = selectedTheme.wireName,
                                onboardingReminderEnabled = reminderEnabled,
                                onboardingReminderHour = reminderHour,
                                dailyReminderEnabled = reminderEnabled,
                                reminderHour = reminderHour,
                                pendingFirstBudget = firstBudget,
                            )
                            scope.launch {
                                try {
                                    onCreate(enteredPw, enteredRecovery, enteredLegacy, initialSettings)
                                    password = ""
                                    confirmation = ""
                                    currentPassword = ""
                                } catch (t: Throwable) {
                                    localError = t.message ?: "创建失败"
                                } finally {
                                    isWorking = false
                                }
                            }
                        },
                        enabled = canAdvance && !isWorking,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = theme.accent,
                            contentColor = theme.onAccent,
                        ),
                        modifier = Modifier.testTag("setup.create"),
                    ) {
                        if (isWorking) {
                            CircularProgressIndicator(
                                color = theme.onAccent,
                                strokeWidth = 2.dp,
                                modifier = Modifier.size(18.dp),
                            )
                        } else {
                            Text(if (isUpgrade) "保存并打开账本" else "创建账本")
                        }
                    }
                } else {
                    Button(
                        onClick = {
                            val next = if (isUpgrade && step == OnboardingStep.PREFERENCES) {
                                OnboardingStep.FINISH
                            } else {
                                OnboardingStep.entries.getOrNull(step.ordinal + 1) ?: OnboardingStep.FINISH
                            }
                            step = next
                        },
                        enabled = canAdvance && !isWorking,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = theme.accent,
                            contentColor = theme.onAccent,
                        ),
                        modifier = Modifier.testTag("setup.next"),
                    ) {
                        Text("继续")
                    }
                }
            }
            Spacer(modifier = Modifier.height(theme.spacing.lg))
        }
    }
}
