package com.abacus.app.features.budgets

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.abacus.app.R
import com.abacus.app.components.AbacusCard
import com.abacus.app.components.BudgetProgressBar
import com.abacus.app.components.DateFormat
import com.abacus.app.components.ErrorStateView
import com.abacus.app.components.LoadingStateView
import com.abacus.app.components.LockedStateView
import com.abacus.app.components.MoneyFormat
import com.abacus.app.theme.LocalAbacusTheme
import com.abacus.core.application.BudgetProgress
import com.abacus.core.application.ViewState
import com.abacus.core.domain.BudgetStatus
import kotlinx.coroutines.launch

@Composable
fun BudgetsScreen(
    model: BudgetsViewModel,
    onAddExpenseForBudget: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val state by model.state.collectAsState()
    val pendingConfirmation by model.pendingConfirmation.collectAsState()
    val pendingDeletePreview by model.pendingDeletePreview.collectAsState()
    val missingBudgetId by model.missingBudgetId.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()
    val scope = rememberCoroutineScope()

    var showCreateDialog by remember { mutableStateOf(false) }
    var adjustingBudget by remember { mutableStateOf<BudgetProgress?>(null) }
    var extendingBudget by remember { mutableStateOf<BudgetProgress?>(null) }

    when (val current = state) {
        ViewState.Locked -> LockedStateView(
            message = "解锁后可查看预算",
            tag = "budgets.locked",
            modifier = modifier,
        )
        ViewState.Loading -> LoadingStateView(modifier = modifier)
        is ViewState.Error -> ErrorStateView(
            error = current.error,
            onRetry = { scope.launch { model.load() } },
            modifier = modifier,
        )
        ViewState.Empty, is ViewState.Content -> {
            val budgets = current.contentOrNull.orEmpty()
            BudgetsContent(
                budgets = budgets,
                errorMessage = errorMessage,
                onOpenCreate = {
                    model.clearError()
                    showCreateDialog = true
                },
                onAddExpenseForBudget = onAddExpenseForBudget,
                onOpenAdjust = { budget ->
                    model.clearError()
                    adjustingBudget = budget
                },
                onOpenExtend = { budget ->
                    model.clearError()
                    extendingBudget = budget
                },
                onArchive = { budget ->
                    scope.launch { model.archiveBudget(budget.budgetId) }
                },
                onDelete = { budget ->
                    scope.launch { model.prepareDeleteBudget(budget) }
                },
                modifier = modifier,
            )
        }
    }

    if (showCreateDialog) {
        CreateBudgetDialog(
            model = model,
            onDismiss = {
                model.clearError()
                showCreateDialog = false
            },
        )
    }

    adjustingBudget?.let { target ->
        AdjustBudgetDialog(
            budget = target,
            model = model,
            onDismiss = {
                model.clearError()
                adjustingBudget = null
            },
        )
    }

    extendingBudget?.let { target ->
        ExtendBudgetDialog(
            budget = target,
            model = model,
            onDismiss = {
                model.clearError()
                extendingBudget = null
            },
        )
    }

    missingBudgetId?.let { targetBudgetId ->
        MissingExpensesDialog(
            budgetId = targetBudgetId,
            model = model,
            onDismiss = { model.dismissMissingExpenses() },
        )
    }

    pendingDeletePreview?.let { preview ->
        DeleteBudgetPreviewDialog(
            preview = preview,
            model = model,
        )
    }

    pendingConfirmation?.let { confirmation ->
        AlertDialog(
            onDismissRequest = { model.cancelOverdraft() },
            containerColor = LocalAbacusTheme.current.surface,
            titleContentColor = LocalAbacusTheme.current.primaryText,
            textContentColor = LocalAbacusTheme.current.secondaryText,
            title = { Text("预算将超支", style = LocalAbacusTheme.current.typography.sectionTitle) },
            text = {
                Text(
                    text = "「${confirmation.budgetName}」调整后将超支 ${MoneyFormat.yuan(confirmation.overdraftTotal)}，是否仍然保存？",
                    style = LocalAbacusTheme.current.typography.body,
                )
            },
            dismissButton = {
                TextButton(
                    onClick = { model.cancelOverdraft() },
                    modifier = Modifier.testTag("budgets.overdraft.cancel"),
                ) {
                    Text("返回修改", color = LocalAbacusTheme.current.secondaryText)
                }
            },
            confirmButton = {
                Button(
                    onClick = {
                        scope.launch {
                            if (model.confirmOverdraft()) {
                                adjustingBudget = null
                                extendingBudget = null
                            }
                        }
                    },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = LocalAbacusTheme.current.expense,
                        contentColor = LocalAbacusTheme.current.onAccent,
                    ),
                    modifier = Modifier.testTag("budgets.overdraft.confirm"),
                ) {
                    Text("确认调整")
                }
            },
        )
    }
}

@Composable
private fun BudgetsContent(
    budgets: List<BudgetProgress>,
    errorMessage: String?,
    onOpenCreate: () -> Unit,
    onAddExpenseForBudget: (String) -> Unit,
    onOpenAdjust: (BudgetProgress) -> Unit,
    onOpenExtend: (BudgetProgress) -> Unit,
    onArchive: (BudgetProgress) -> Unit,
    onDelete: (BudgetProgress) -> Unit,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(theme.background)
            .testTag("budgets.content"),
        contentAlignment = Alignment.TopCenter,
    ) {
        LazyColumn(
            modifier = Modifier
                .widthIn(max = theme.layout.contentMaxWidth)
                .fillMaxSize(),
            contentPadding = PaddingValues(
                start = theme.layout.pagePadding,
                top = theme.layout.pagePadding,
                end = theme.layout.pagePadding,
                bottom = theme.layout.pagePadding + 80.dp,
            ),
            verticalArrangement = Arrangement.spacedBy(theme.layout.cardSpacing),
        ) {
            item(key = "header") {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "预算",
                            style = theme.typography.pageTitle,
                            color = theme.primaryText,
                            modifier = Modifier.semantics { heading() },
                        )
                        Text(
                            text = "支持任意起止周期与重叠，手动勾选全额扣减",
                            style = theme.typography.caption,
                            color = theme.secondaryText,
                        )
                    }
                    Spacer(modifier = Modifier.width(theme.spacing.sm))
                    Button(
                        onClick = onOpenCreate,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = theme.accent,
                            contentColor = theme.onAccent,
                        ),
                        modifier = Modifier.testTag("budgets.openCreate"),
                    ) {
                        Icon(
                            painter = painterResource(id = R.drawable.ic_add),
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                        Spacer(modifier = Modifier.width(theme.spacing.xs))
                        Text(text = "新建预算")
                    }
                }
            }

            if (errorMessage != null) {
                item(key = "errorBanner") {
                    Text(
                        text = errorMessage,
                        style = theme.typography.caption,
                        color = theme.expense,
                        modifier = Modifier.testTag("budgets.error"),
                    )
                }
            }

            if (budgets.isEmpty()) {
                item(key = "emptyCard") {
                    AbacusCard {
                        Text(
                            text = "还没有预算",
                            style = theme.typography.sectionTitle,
                            color = theme.primaryText,
                        )
                        Spacer(modifier = Modifier.height(theme.spacing.xs))
                        Text(
                            text = "创建一个任意起止日期的预算，记账时即可手动关联。",
                            style = theme.typography.body,
                            color = theme.secondaryText,
                        )
                    }
                }
            } else {
                items(budgets, key = { it.budgetId }) { budget ->
                    BudgetItemCard(
                        budget = budget,
                        onAddExpense = { onAddExpenseForBudget(budget.budgetId) },
                        onAdjust = { onOpenAdjust(budget) },
                        onExtend = { onOpenExtend(budget) },
                        onArchive = { onArchive(budget) },
                        onDelete = { onDelete(budget) },
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun BudgetItemCard(
    budget: BudgetProgress,
    onAddExpense: () -> Unit,
    onAdjust: () -> Unit,
    onExtend: () -> Unit,
    onArchive: () -> Unit,
    onDelete: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val statusText = when (budget.status) {
        BudgetStatus.FUTURE -> "未开始"
        BudgetStatus.ACTIVE -> "进行中"
        BudgetStatus.ARCHIVED -> "已归档"
        BudgetStatus.DELETED -> "已删除"
    }

    AbacusCard(modifier = Modifier.testTag("budgets.row.${budget.budgetId}")) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
                modifier = Modifier.weight(1f),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = budget.name,
                    style = theme.typography.sectionTitle,
                    color = theme.primaryText,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                Spacer(modifier = Modifier.width(theme.spacing.sm))
                Text(
                    text = statusText,
                    style = theme.typography.caption,
                    color = theme.tertiaryText,
                    modifier = Modifier.testTag("budgets.status.${budget.budgetId}"),
                )
            }
            Spacer(modifier = Modifier.width(theme.spacing.sm))
            Text(
                text = if (budget.isOverBudget) {
                    "已超支 ${MoneyFormat.yuan(budget.overdraft)}"
                } else {
                    "剩余 ${MoneyFormat.yuan(budget.remaining)}"
                },
                style = theme.typography.cardTitle,
                color = if (budget.isOverBudget) theme.expense else theme.primaryText,
                modifier = Modifier.testTag("budgets.remaining.${budget.budgetId}"),
            )
        }

        Spacer(modifier = Modifier.height(theme.spacing.sm))
        BudgetProgressBar(
            remaining = budget.remaining,
            issued = budget.issued,
            isOverBudget = budget.isOverBudget,
        )
        Spacer(modifier = Modifier.height(theme.spacing.xs))
        val carriedSuffix = if (budget.carriedAmount.isPositive) {
            " · 已结转储蓄 ${MoneyFormat.yuan(budget.carriedAmount)}"
        } else {
            ""
        }
        Text(
            text = "${DateFormat.slashDate(budget.startDate)} — ${DateFormat.slashDate(budget.endDate)} · 共发放 ${MoneyFormat.yuan(budget.issued)}$carriedSuffix",
            style = theme.typography.caption,
            color = theme.tertiaryText,
        )
        Spacer(modifier = Modifier.height(theme.spacing.sm))
        FlowRow(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs, Alignment.End),
            verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
        ) {
            OutlinedButton(
                onClick = onAdjust,
                border = BorderStroke(1.dp, theme.divider),
                modifier = Modifier.testTag("budgets.adjust.${budget.budgetId}"),
            ) {
                Text(text = "调整", color = theme.secondaryText)
            }
            OutlinedButton(
                onClick = onExtend,
                border = BorderStroke(1.dp, theme.divider),
                modifier = Modifier.testTag("budgets.extend.${budget.budgetId}"),
            ) {
                Text(text = "延期", color = theme.secondaryText)
            }
            if (budget.status == BudgetStatus.ARCHIVED) {
                OutlinedButton(
                    onClick = onArchive,
                    border = BorderStroke(1.dp, theme.accent),
                    modifier = Modifier.testTag("budgets.archive.${budget.budgetId}"),
                ) {
                    Text(text = "结算归档", color = theme.accent)
                }
            }
            OutlinedButton(
                onClick = onDelete,
                border = BorderStroke(1.dp, theme.expense.copy(alpha = 0.6f)),
                modifier = Modifier.testTag("budgets.delete.${budget.budgetId}"),
            ) {
                Text(text = "删除", color = theme.expense)
            }
            Button(
                onClick = onAddExpense,
                colors = ButtonDefaults.buttonColors(
                    containerColor = theme.accent,
                    contentColor = theme.onAccent,
                ),
                modifier = Modifier.testTag("budgets.link.${budget.budgetId}"),
            ) {
                Text(text = "记一笔关联支出")
            }
        }
    }
}

@Composable
private fun CreateBudgetDialog(
    model: BudgetsViewModel,
    onDismiss: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val isSaving by model.isSaving.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()
    val defaults = remember { model.defaultDateRange() }

    var name by remember { mutableStateOf("") }
    var amountText by remember { mutableStateOf("") }
    var startDateText by remember { mutableStateOf(defaults.first.iso8601) }
    var endDateText by remember { mutableStateOf(defaults.second.iso8601) }

    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedTextColor = theme.primaryText,
        unfocusedTextColor = theme.primaryText,
        focusedBorderColor = theme.focusRing,
        unfocusedBorderColor = theme.divider,
        focusedContainerColor = theme.elevatedSurface,
        unfocusedContainerColor = theme.elevatedSurface,
        cursorColor = theme.accent,
    )

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = theme.surface,
        titleContentColor = theme.primaryText,
        textContentColor = theme.secondaryText,
        title = { Text("新建预算", style = theme.typography.sectionTitle, color = theme.primaryText) },
        text = {
            Column(
                modifier = Modifier.testTag("budgets.createDialog"),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                OutlinedTextField(
                    value = name,
                    onValueChange = { name = it },
                    label = { Text("预算名称") },
                    singleLine = true,
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("budgets.create.name"),
                )
                OutlinedTextField(
                    value = amountText,
                    onValueChange = { amountText = it },
                    label = { Text("初始额度（元）") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("budgets.create.amount"),
                )
                OutlinedTextField(
                    value = startDateText,
                    onValueChange = { startDateText = it },
                    label = { Text("开始日期（YYYY-MM-DD）") },
                    singleLine = true,
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("budgets.create.startDate"),
                )
                OutlinedTextField(
                    value = endDateText,
                    onValueChange = { endDateText = it },
                    label = { Text("结束日期（YYYY-MM-DD）") },
                    singleLine = true,
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("budgets.create.endDate"),
                )
                if (errorMessage != null) {
                    Text(
                        text = errorMessage.orEmpty(),
                        style = theme.typography.caption,
                        color = theme.expense,
                        modifier = Modifier.testTag("budgets.create.error"),
                    )
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("取消", color = theme.secondaryText)
            }
        },
        confirmButton = {
            Button(
                enabled = !isSaving,
                onClick = {
                    scope.launch {
                        if (model.createBudget(name, amountText, startDateText, endDateText)) {
                            onDismiss()
                        }
                    }
                },
                colors = ButtonDefaults.buttonColors(
                    containerColor = theme.accent,
                    contentColor = theme.onAccent,
                ),
                modifier = Modifier.testTag("budgets.create.submit"),
            ) {
                Text("创建预算")
            }
        },
    )
}

@Composable
private fun AdjustBudgetDialog(
    budget: BudgetProgress,
    model: BudgetsViewModel,
    onDismiss: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val isSaving by model.isSaving.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()

    var newName by remember(budget.budgetId) { mutableStateOf(budget.name) }
    var newEndDateText by remember(budget.budgetId) { mutableStateOf(budget.endDate.iso8601) }
    var amountDeltaText by remember(budget.budgetId) { mutableStateOf("") }
    var note by remember(budget.budgetId) { mutableStateOf("") }

    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedTextColor = theme.primaryText,
        unfocusedTextColor = theme.primaryText,
        focusedBorderColor = theme.focusRing,
        unfocusedBorderColor = theme.divider,
        focusedContainerColor = theme.elevatedSurface,
        unfocusedContainerColor = theme.elevatedSurface,
        cursorColor = theme.accent,
    )

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = theme.surface,
        titleContentColor = theme.primaryText,
        textContentColor = theme.secondaryText,
        title = { Text("调整预算 · ${budget.name}", style = theme.typography.sectionTitle, color = theme.primaryText) },
        text = {
            Column(
                modifier = Modifier.testTag("budgets.adjustDialog"),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                OutlinedTextField(
                    value = newName,
                    onValueChange = { newName = it },
                    label = { Text("预算名称") },
                    singleLine = true,
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("budgets.adjust.name"),
                )
                OutlinedTextField(
                    value = newEndDateText,
                    onValueChange = { newEndDateText = it },
                    label = { Text("结束日期（YYYY-MM-DD）") },
                    singleLine = true,
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("budgets.adjust.endDate"),
                )
                OutlinedTextField(
                    value = amountDeltaText,
                    onValueChange = { amountDeltaText = it },
                    label = { Text("额度变动（正数增加，负数减少）") },
                    singleLine = true,
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("budgets.adjust.delta"),
                )
                OutlinedTextField(
                    value = note,
                    onValueChange = { note = it },
                    label = { Text("调整备注（选填）") },
                    singleLine = true,
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("budgets.adjust.note"),
                )
                if (errorMessage != null) {
                    Text(
                        text = errorMessage.orEmpty(),
                        style = theme.typography.caption,
                        color = theme.expense,
                        modifier = Modifier.testTag("budgets.adjust.error"),
                    )
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("取消", color = theme.secondaryText)
            }
        },
        confirmButton = {
            Button(
                enabled = !isSaving,
                onClick = {
                    scope.launch {
                        if (model.adjustBudget(budget, newName, newEndDateText, amountDeltaText, note)) {
                            onDismiss()
                        }
                    }
                },
                colors = ButtonDefaults.buttonColors(
                    containerColor = theme.accent,
                    contentColor = theme.onAccent,
                ),
                modifier = Modifier.testTag("budgets.adjust.submit"),
            ) {
                Text("保存调整")
            }
        },
    )
}

@Composable
private fun ExtendBudgetDialog(
    budget: BudgetProgress,
    model: BudgetsViewModel,
    onDismiss: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val isSaving by model.isSaving.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()
    val preview by model.settlementPreview.collectAsState()
    val poolNames by model.extensionPoolNames.collectAsState()
    val sourceAmounts by model.settlementSourceAmounts.collectAsState()

    var newEndDateText by remember(budget.budgetId) {
        mutableStateOf(budget.endDate.plusDays(1).iso8601)
    }

    LaunchedEffect(budget.budgetId) {
        model.loadExtensionSources(budget.budgetId)
    }

    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedTextColor = theme.primaryText,
        unfocusedTextColor = theme.primaryText,
        focusedBorderColor = theme.focusRing,
        unfocusedBorderColor = theme.divider,
        focusedContainerColor = theme.elevatedSurface,
        unfocusedContainerColor = theme.elevatedSurface,
        cursorColor = theme.accent,
    )

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = theme.surface,
        titleContentColor = theme.primaryText,
        textContentColor = theme.secondaryText,
        title = {
            Text(
                text = "延期 · ${budget.name}",
                style = theme.typography.sectionTitle,
                color = theme.primaryText,
            )
        },
        text = {
            Column(
                modifier = Modifier
                    .verticalScroll(rememberScrollState())
                    .testTag("budgets.extendDialog"),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                OutlinedTextField(
                    value = newEndDateText,
                    onValueChange = { newEndDateText = it },
                    label = { Text("新的结束日期（YYYY-MM-DD）") },
                    singleLine = true,
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("budgets.extension.endText"),
                )
                val currentPreview = preview
                if (currentPreview != null && currentPreview.carriedAmount.isPositive) {
                    Text(
                        text = "需取回 ${MoneyFormat.yuan(currentPreview.carriedAmount)} 的结转资金。",
                        style = theme.typography.formLabel,
                        color = theme.primaryText,
                    )
                    Text(
                        text = "资金仍在储蓄时可自动取回；若原资金已使用，请填写替代来源要取回的金额：",
                        style = theme.typography.caption,
                        color = theme.secondaryText,
                    )
                    val sources = currentPreview.sameSourceCandidates + currentPreview.alternativeSources
                    sources.forEachIndexed { index, source ->
                        val key = model.sourceKey(source)
                        val poolLabel = poolNames[source.poolId] ?: source.poolId
                        val kindLabel = if (source.isAlternative) "替代来源" else "原同源资金"
                        OutlinedTextField(
                            value = sourceAmounts[key].orEmpty(),
                            onValueChange = { model.updateExtensionSourceAmount(source, it) },
                            label = { Text("$poolLabel（$kindLabel · 可用 ${MoneyFormat.yuan(source.available)}）") },
                            placeholder = { Text("留空则自动计算", color = theme.tertiaryText) },
                            prefix = { Text("¥ ", color = theme.secondaryText) },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                            colors = fieldColors,
                            modifier = Modifier
                                .fillMaxWidth()
                                .testTag("budgets.extension.source.$index"),
                        )
                    }
                }
                if (errorMessage != null) {
                    Text(
                        text = errorMessage.orEmpty(),
                        style = theme.typography.caption,
                        color = theme.expense,
                        modifier = Modifier.testTag("budgets.extension.error"),
                    )
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("取消", color = theme.secondaryText)
            }
        },
        confirmButton = {
            Button(
                enabled = !isSaving,
                onClick = {
                    scope.launch {
                        if (model.extendBudget(budget, newEndDateText)) {
                            onDismiss()
                        }
                    }
                },
                colors = ButtonDefaults.buttonColors(
                    containerColor = theme.accent,
                    contentColor = theme.onAccent,
                ),
                modifier = Modifier.testTag("budgets.extension.submit"),
            ) {
                Text("确认延期")
            }
        },
    )
}

@Composable
private fun MissingExpensesDialog(
    budgetId: String,
    model: BudgetsViewModel,
    onDismiss: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val isSaving by model.isSaving.collectAsState()
    val missingExpenses by model.missingExpenses.collectAsState()
    val selectedIds by model.selectedMissingExpenseIds.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = theme.surface,
        titleContentColor = theme.primaryText,
        textContentColor = theme.secondaryText,
        title = {
            Text(
                text = "延期已保存 · 补入遗漏期间支出",
                style = theme.typography.sectionTitle,
                color = theme.primaryText,
            )
        },
        text = {
            Column(
                modifier = Modifier
                    .verticalScroll(rememberScrollState())
                    .testTag("budgets.missingExpensesDialog"),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
            ) {
                Text(
                    text = "遗漏期间的支出默认不自动关联，请逐笔勾选需要扣减到该预算的支出：",
                    style = theme.typography.caption,
                    color = theme.secondaryText,
                )
                missingExpenses.forEach { candidate ->
                    val checked = candidate.expenseId in selectedIds
                    val label = candidate.note?.takeIf { it.isNotBlank() } ?: candidate.categoryName
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .testTag("budgets.missing.${candidate.expenseId}"),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Checkbox(
                            checked = checked,
                            onCheckedChange = { model.toggleMissingExpense(candidate.expenseId) },
                            colors = CheckboxDefaults.colors(
                                checkedColor = theme.accent,
                                uncheckedColor = theme.secondaryText,
                                checkmarkColor = theme.onAccent,
                            ),
                            modifier = Modifier.testTag("budgets.missing.check.${candidate.expenseId}"),
                        )
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = "${DateFormat.compact(candidate.accountingDate)} · $label",
                                style = theme.typography.body,
                                color = theme.primaryText,
                            )
                            Text(
                                text = "${MoneyFormat.yuan(candidate.amount)}（当前剩余可扣）",
                                style = theme.typography.caption,
                                color = theme.secondaryText,
                            )
                        }
                    }
                }
                if (errorMessage != null) {
                    Text(
                        text = errorMessage.orEmpty(),
                        style = theme.typography.caption,
                        color = theme.expense,
                    )
                }
            }
        },
        dismissButton = {
            TextButton(
                onClick = onDismiss,
                modifier = Modifier.testTag("budgets.extension.skipMissing"),
            ) {
                Text("暂不补入", color = theme.secondaryText)
            }
        },
        confirmButton = {
            Button(
                enabled = !isSaving && selectedIds.isNotEmpty(),
                onClick = {
                    scope.launch {
                        model.linkSelectedMissingExpenses(budgetId)
                    }
                },
                colors = ButtonDefaults.buttonColors(
                    containerColor = theme.accent,
                    contentColor = theme.onAccent,
                ),
                modifier = Modifier.testTag("budgets.extension.linkSelected"),
            ) {
                Text("补入已选支出")
            }
        },
    )
}

@Composable
private fun DeleteBudgetPreviewDialog(
    preview: BudgetDeletePreview,
    model: BudgetsViewModel,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val isSaving by model.isSaving.collectAsState()
    val message = buildString {
        append("确定将预算「${preview.budget.name}」移入回收站吗？（保留 30 天，逾期自动彻底清理脱敏）\n")
        if (preview.carriedAmount.isPositive) {
            append("• 该预算已结转 ${MoneyFormat.yuan(preview.carriedAmount)}，删除后将保留资金流向凭证记录。\n")
        }
        append("• 预计影响分录数：${preview.postingCount} 条。")
        if (preview.requiresOverdraftConfirm) {
            append("\n• 警告：删除后将导致关联资金池超支 ${MoneyFormat.yuan(preview.overdraftTotal)}。")
        }
    }

    AlertDialog(
        onDismissRequest = { model.cancelDeleteBudget() },
        containerColor = theme.surface,
        titleContentColor = theme.primaryText,
        textContentColor = theme.secondaryText,
        title = {
            Text(
                text = "删除预算影响预览",
                style = theme.typography.sectionTitle,
                color = theme.primaryText,
            )
        },
        text = {
            Text(
                text = message,
                style = theme.typography.body,
                color = if (preview.requiresOverdraftConfirm) theme.expense else theme.secondaryText,
                modifier = Modifier.testTag("budgets.delete.previewText"),
            )
        },
        dismissButton = {
            TextButton(
                onClick = { model.cancelDeleteBudget() },
                modifier = Modifier.testTag("budgets.delete.cancel"),
            ) {
                Text("取消", color = theme.secondaryText)
            }
        },
        confirmButton = {
            Button(
                enabled = !isSaving,
                onClick = { scope.launch { model.confirmDeleteBudget() } },
                colors = ButtonDefaults.buttonColors(
                    containerColor = theme.expense,
                    contentColor = theme.onAccent,
                ),
                modifier = Modifier.testTag("budgets.delete.confirm"),
            ) {
                Text("确认移入回收站")
            }
        },
    )
}
