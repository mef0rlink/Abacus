package com.abacus.app.features.recurring

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import com.abacus.app.components.AbacusCard
import com.abacus.app.components.BudgetSelectionCard
import com.abacus.app.components.ErrorStateView
import com.abacus.app.components.LoadingStateView
import com.abacus.app.components.LockedStateView
import com.abacus.app.components.MoneyFormat
import com.abacus.app.components.SectionCard
import com.abacus.app.theme.LocalAbacusTheme
import com.abacus.core.application.QuickEntryDraft
import com.abacus.core.application.RecurringCadence
import com.abacus.core.application.RecurringOccurrence
import com.abacus.core.application.RecurringPostingMode
import com.abacus.core.application.RecurringTemplate
import com.abacus.core.application.ViewState
import com.abacus.core.domain.LedgerDate
import kotlinx.coroutines.launch

@Composable
fun RecurringScreen(
    model: RecurringViewModel,
    onOpenDraft: (RecurringOccurrence, QuickEntryDraft) -> Unit,
    modifier: Modifier = Modifier,
) {
    val state by model.state.collectAsState()
    val scope = rememberCoroutineScope()

    LaunchedEffect(model) {
        model.load(processDueNow = true)
    }

    when (val current = state) {
        ViewState.Locked -> LockedStateView(
            message = "解锁后可管理周期支出",
            tag = "recurring.locked",
            modifier = modifier,
        )
        ViewState.Loading -> LoadingStateView(modifier = modifier)
        ViewState.Empty -> Unit
        is ViewState.Error -> ErrorStateView(
            error = current.error,
            onRetry = { scope.launch { model.load(processDueNow = true) } },
            modifier = modifier,
        )
        is ViewState.Content -> RecurringContent(
            data = current.data,
            model = model,
            onOpenDraft = onOpenDraft,
            modifier = modifier,
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun RecurringContent(
    data: RecurringScreenData,
    model: RecurringViewModel,
    onOpenDraft: (RecurringOccurrence, QuickEntryDraft) -> Unit,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val form by model.form.collectAsState()
    val busy by model.busy.collectAsState()
    val statusMessage by model.statusMessage.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()

    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedTextColor = theme.primaryText,
        unfocusedTextColor = theme.primaryText,
        focusedBorderColor = theme.focusRing,
        unfocusedBorderColor = theme.divider,
        focusedContainerColor = theme.elevatedSurface,
        unfocusedContainerColor = theme.elevatedSurface,
        focusedLabelColor = theme.accent,
        unfocusedLabelColor = theme.secondaryText,
        cursorColor = theme.accent,
    )

    val parsedDate = LedgerDate.parseIsoOrNull(form.startDateText.trim())
        ?.takeIf { it.iso8601 == form.startDateText.trim() }
    val validCategoryIds = data.options.categories.mapTo(HashSet()) { it.id }
    val validBudgetIds = data.options.budgets.mapTo(HashSet()) { it.id }
    val staleBudgetIds = form.budgetIds.filter { it !in validBudgetIds }

    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(theme.background)
            .testTag("recurring.content"),
        contentAlignment = Alignment.TopCenter,
    ) {
        LazyColumn(
            modifier = Modifier
                .widthIn(max = theme.layout.contentMaxWidth)
                .fillMaxSize()
                .testTag("recurring.list"),
            contentPadding = PaddingValues(
                start = theme.layout.pagePadding,
                top = theme.layout.pagePadding,
                end = theme.layout.pagePadding,
                bottom = theme.layout.pagePadding + 88.dp,
            ),
            verticalArrangement = Arrangement.spacedBy(theme.layout.cardSpacing),
        ) {
            item(key = "header") {
                Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.xs)) {
                    Text(
                        text = "周期支出",
                        style = theme.typography.pageTitle,
                        color = theme.primaryText,
                        modifier = Modifier.semantics { heading() },
                    )
                    Text(
                        text = "固定支出设置一次，到期自动记账。软件关闭或账本锁定时，下一次打开并解锁后补记。也可选择提醒后确认。",
                        style = theme.typography.caption,
                        color = theme.secondaryText,
                    )
                }
            }

            if (data.pending.isNotEmpty()) {
                item(key = "pending") {
                    SectionCard(
                        title = "待处理（${data.pending.size}）",
                        modifier = Modifier.testTag("recurring.pending"),
                    ) {
                        Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.sm)) {
                            data.pending.forEachIndexed { idx, occurrence ->
                                if (idx > 0) HorizontalDivider(color = theme.divider.copy(alpha = 0.6f))
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Column(
                                        modifier = Modifier.weight(1f),
                                        verticalArrangement = Arrangement.spacedBy(2.dp),
                                    ) {
                                        Text(
                                            text = occurrence.ruleName,
                                            style = theme.typography.cardTitle,
                                            color = theme.primaryText,
                                        )
                                        Text(
                                            text = "到期日：${occurrence.dueDate.iso8601}",
                                            style = theme.typography.caption,
                                            color = theme.secondaryText,
                                        )
                                        data.failures[occurrence.id]?.let { reason ->
                                            Text(
                                                text = reason,
                                                style = theme.typography.caption,
                                                color = theme.expense,
                                                modifier = Modifier.testTag("recurring.failure.${occurrence.id}"),
                                            )
                                        }
                                    }
                                    Button(
                                        onClick = {
                                            scope.launch {
                                                val draft = model.buildDraftForOccurrence(occurrence) ?: return@launch
                                                onOpenDraft(occurrence, draft)
                                            }
                                        },
                                        colors = ButtonDefaults.buttonColors(
                                            containerColor = theme.accent,
                                            contentColor = theme.onAccent,
                                        ),
                                        modifier = Modifier.testTag("recurring.confirm.${occurrence.id}"),
                                    ) {
                                        Text("检查并记账")
                                    }
                                }
                            }
                        }
                    }
                }
            }

            item(key = "form") {
                SectionCard(
                    title = if (form.editingRule == null) "建立周期支出" else "修改周期支出",
                ) {
                    Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.sm)) {
                        OutlinedTextField(
                            value = form.name,
                            onValueChange = { model.updateName(it) },
                            label = { Text("名称，如房租或订阅") },
                            singleLine = true,
                            enabled = !busy,
                            colors = fieldColors,
                            modifier = Modifier
                                .fillMaxWidth()
                                .testTag("recurring.name"),
                        )
                        OutlinedTextField(
                            value = form.amountText,
                            onValueChange = { model.updateAmount(it) },
                            label = { Text("金额（元）") },
                            prefix = { Text("¥ ", color = theme.secondaryText) },
                            singleLine = true,
                            enabled = !busy,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                            colors = fieldColors,
                            modifier = Modifier
                                .fillMaxWidth()
                                .testTag("recurring.amount"),
                        )

                        Text(
                            text = "周期",
                            style = theme.typography.formLabel,
                            color = theme.secondaryText,
                        )
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                            verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                        ) {
                            RecurringCadence.entries.forEach { cadence ->
                                FilterChip(
                                    selected = form.cadence == cadence,
                                    onClick = { model.selectCadence(cadence) },
                                    enabled = !busy,
                                    label = { Text(cadence.title) },
                                    colors = FilterChipDefaults.filterChipColors(
                                        selectedContainerColor = theme.accent.copy(alpha = 0.16f),
                                        selectedLabelColor = theme.accent,
                                    ),
                                    modifier = Modifier.testTag("recurring.cadence.${cadence.wireName}"),
                                )
                            }
                        }

                        Text(
                            text = "入账方式",
                            style = theme.typography.formLabel,
                            color = theme.secondaryText,
                        )
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                            verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                        ) {
                            listOf(RecurringPostingMode.AUTOMATIC, RecurringPostingMode.CONFIRMATION).forEach { mode ->
                                FilterChip(
                                    selected = form.postingMode == mode,
                                    onClick = { model.selectPostingMode(mode) },
                                    enabled = !busy,
                                    label = { Text(mode.title) },
                                    colors = FilterChipDefaults.filterChipColors(
                                        selectedContainerColor = theme.accent.copy(alpha = 0.16f),
                                        selectedLabelColor = theme.accent,
                                    ),
                                    modifier = Modifier.testTag("recurring.mode.${mode.wireName}"),
                                )
                            }
                        }

                        OutlinedTextField(
                            value = form.startDateText,
                            onValueChange = { model.updateStartDateText(it) },
                            label = { Text("首次到期（YYYY-MM-DD）") },
                            singleLine = true,
                            enabled = !busy,
                            isError = parsedDate == null,
                            colors = fieldColors,
                            modifier = Modifier
                                .fillMaxWidth()
                                .testTag("recurring.date"),
                        )

                        Text(
                            text = "分类（选填）",
                            style = theme.typography.formLabel,
                            color = theme.secondaryText,
                        )
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                            verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                        ) {
                            FilterChip(
                                selected = form.categoryId == null,
                                onClick = { model.selectCategory(null) },
                                enabled = !busy,
                                label = { Text("未分类") },
                                colors = FilterChipDefaults.filterChipColors(
                                    selectedContainerColor = theme.accent.copy(alpha = 0.16f),
                                    selectedLabelColor = theme.accent,
                                ),
                                modifier = Modifier.testTag("recurring.category.uncategorized"),
                            )
                            data.options.categories.forEach { category ->
                                FilterChip(
                                    selected = form.categoryId == category.id,
                                    onClick = { model.selectCategory(category.id) },
                                    enabled = !busy,
                                    label = { Text(category.name) },
                                    colors = FilterChipDefaults.filterChipColors(
                                        selectedContainerColor = theme.accent.copy(alpha = 0.16f),
                                        selectedLabelColor = theme.accent,
                                    ),
                                    modifier = Modifier.testTag("recurring.category.${category.id}"),
                                )
                            }
                        }

                        if (form.categoryId != null && form.categoryId !in validCategoryIds) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text("原分类已失效", style = theme.typography.caption, color = theme.expense)
                                TextButton(onClick = { model.selectCategory(null) }) {
                                    Text("改为未分类", color = theme.accent)
                                }
                            }
                        }

                        if (data.options.budgets.isNotEmpty()) {
                            Text(
                                text = "关联预算（可多选，每预算全额扣减）",
                                style = theme.typography.formLabel,
                                color = theme.secondaryText,
                            )
                            Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.xs)) {
                                data.options.budgets.forEach { budget ->
                                    BudgetSelectionCard(
                                        name = budget.name,
                                        selected = budget.id in form.budgetIds,
                                        subtitle = "剩余 ${MoneyFormat.yuan(budget.remaining)}",
                                        tag = "recurring.budget.${budget.id}",
                                        onToggle = { if (!busy) model.toggleBudget(budget.id) },
                                    )
                                }
                            }
                        }

                        staleBudgetIds.forEach { staleId ->
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text("原关联预算已失效", style = theme.typography.caption, color = theme.expense)
                                TextButton(onClick = { model.toggleBudget(staleId) }) {
                                    Text("移除关联", color = theme.expense)
                                }
                            }
                        }

                        OutlinedTextField(
                            value = form.note,
                            onValueChange = { model.updateNote(it) },
                            label = { Text("备注（选填）") },
                            singleLine = true,
                            enabled = !busy,
                            colors = fieldColors,
                            modifier = Modifier
                                .fillMaxWidth()
                                .testTag("recurring.note"),
                        )

                        if (form.postingMode == RecurringPostingMode.AUTOMATIC) {
                            Text(
                                text = "首次到期日在过去时会按原日期补记；月末 29/30/31 日遇短月自动按当月最后一天执行。预算超支或关联失效时保留为待处理。",
                                style = theme.typography.caption,
                                color = theme.secondaryText,
                            )
                        }

                        Row(
                            horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Button(
                                onClick = { scope.launch { model.saveRule() } },
                                enabled = !busy,
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = theme.accent,
                                    contentColor = theme.onAccent,
                                ),
                                modifier = Modifier.testTag("recurring.save"),
                            ) {
                                Text(if (form.editingRule == null) "保存周期支出" else "保存修改")
                            }
                            if (form.editingRule != null) {
                                OutlinedButton(
                                    onClick = { model.clearForm() },
                                    enabled = !busy,
                                    border = BorderStroke(1.dp, theme.divider),
                                    modifier = Modifier.testTag("recurring.cancelEdit"),
                                ) {
                                    Text("取消修改", color = theme.primaryText)
                                }
                            }
                        }

                        statusMessage?.let { status ->
                            Text(
                                text = status,
                                style = theme.typography.caption,
                                color = theme.income,
                                modifier = Modifier.testTag("recurring.status"),
                            )
                        }
                        errorMessage?.let { err ->
                            Text(
                                text = err,
                                style = theme.typography.caption,
                                color = theme.expense,
                                modifier = Modifier.testTag("recurring.error"),
                            )
                        }
                    }
                }
            }

            item(key = "rulesHeader") {
                Text(
                    text = "已设置（${data.rules.size}）",
                    style = theme.typography.sectionTitle,
                    color = theme.primaryText,
                    modifier = Modifier.semantics { heading() },
                )
            }

            if (data.rules.isEmpty()) {
                item(key = "emptyRules") {
                    AbacusCard {
                        Text(
                            text = "尚未设置周期支出",
                            style = theme.typography.body,
                            color = theme.secondaryText,
                            modifier = Modifier.testTag("recurring.emptyRules"),
                        )
                    }
                }
            } else {
                items(data.rules, key = { it.id }) { rule ->
                    RecurringRuleRow(
                        rule = rule,
                        busy = busy,
                        onEdit = { model.edit(rule) },
                        onToggle = { scope.launch { model.toggleEnabled(rule) } },
                        onDelete = { scope.launch { model.deleteRule(rule.id) } },
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun RecurringRuleRow(
    rule: RecurringTemplate,
    busy: Boolean,
    onEdit: () -> Unit,
    onToggle: () -> Unit,
    onDelete: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    AbacusCard(modifier = Modifier.testTag("recurring.rule.${rule.id}")) {
        Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.xs)) {
            Text(
                text = rule.name,
                style = theme.typography.cardTitle,
                color = theme.primaryText,
            )
            val statusTag = if (rule.enabled) "" else " · 已暂停"
            Text(
                text = "${rule.cadence.title} · ${MoneyFormat.yuan(rule.amount)} · ${rule.postingMode.title} · 起始 ${rule.startDate.iso8601}$statusTag",
                style = theme.typography.caption,
                color = theme.secondaryText,
            )
            Spacer(modifier = Modifier.height(theme.spacing.xxs))
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
            ) {
                OutlinedButton(
                    onClick = onEdit,
                    enabled = !busy,
                    border = BorderStroke(1.dp, theme.divider),
                    modifier = Modifier.testTag("recurring.edit.${rule.id}"),
                ) {
                    Text("修改", color = theme.primaryText)
                }
                OutlinedButton(
                    onClick = onToggle,
                    enabled = !busy,
                    border = BorderStroke(1.dp, theme.accent),
                    modifier = Modifier.testTag("recurring.toggle.${rule.id}"),
                ) {
                    Text(if (rule.enabled) "暂停" else "启用", color = theme.accent)
                }
                OutlinedButton(
                    onClick = onDelete,
                    enabled = !busy,
                    border = BorderStroke(1.dp, theme.expense.copy(alpha = 0.65f)),
                    modifier = Modifier.testTag("recurring.delete.${rule.id}"),
                ) {
                    Text("移除", color = theme.expense)
                }
            }
        }
    }
}
