package com.abacus.app.features.ledger

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.abacus.app.R
import com.abacus.app.components.AbacusCard
import com.abacus.app.components.BudgetSelectionCard
import com.abacus.app.components.DateFormat
import com.abacus.app.components.EmptyStateView
import com.abacus.app.components.EntryTypeBadge
import com.abacus.app.components.ErrorStateView
import com.abacus.app.components.LoadingStateView
import com.abacus.app.components.LockedStateView
import com.abacus.app.components.MoneyFormat
import com.abacus.app.components.StatCard
import com.abacus.app.theme.LocalAbacusTheme
import com.abacus.core.application.BudgetProgress
import com.abacus.core.application.CategoryRow
import com.abacus.core.application.FilteredLedgerPage
import com.abacus.core.application.IncomeSplitKind
import com.abacus.core.application.LedgerEntryRow
import com.abacus.core.application.ViewState
import com.abacus.core.domain.BudgetStatus
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.LedgerEntryFilter
import com.abacus.core.domain.TransactionType
import kotlinx.coroutines.launch

@Composable
fun LedgerScreen(
    model: LedgerViewModel,
    onAddEntry: () -> Unit,
    onRefund: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val state by model.state.collectAsState()
    val filterUi by model.filterUi.collectAsState()
    val filterCategories by model.filterCategories.collectAsState()
    val filterBudgets by model.filterBudgets.collectAsState()
    val editSession by model.editSession.collectAsState()
    val deletePreview by model.deletePreview.collectAsState()
    val pendingConfirmation by model.pendingConfirmation.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()
    val scope = rememberCoroutineScope()

    when (val current = state) {
        ViewState.Locked -> LockedStateView(
            message = "解锁后可查看账目流水",
            tag = "ledger.locked",
            modifier = modifier,
        )
        ViewState.Loading -> LoadingStateView(modifier = modifier)
        ViewState.Empty -> EmptyStateView(
            title = "暂无账目流水",
            message = "记录支出、收入或退款后，明细会按时间显示在这里。",
            iconRes = R.drawable.ic_nav_ledger,
            actionLabel = "记一笔",
            actionTag = "ledger.emptyAdd",
            onAction = onAddEntry,
            tag = "ledger.empty",
            modifier = modifier,
        )
        is ViewState.Error -> ErrorStateView(
            error = current.error,
            onRetry = { scope.launch { model.load() } },
            modifier = modifier,
        )
        is ViewState.Content -> LedgerListContent(
            page = current.data,
            filterUi = filterUi,
            categories = filterCategories,
            budgets = filterBudgets,
            errorMessage = errorMessage,
            model = model,
            onRefund = onRefund,
            onEdit = { entry -> scope.launch { model.startEdit(entry) } },
            onDelete = { entry -> scope.launch { model.startDelete(entry) } },
            modifier = modifier,
        )
    }

    editSession?.let { sessionState ->
        LedgerEditDialog(
            sessionState = sessionState,
            model = model,
        )
    }

    deletePreview?.let { preview ->
        LedgerDeletePreviewDialog(
            preview = preview,
            model = model,
        )
    }

    pendingConfirmation?.let { confirmation ->
        val theme = LocalAbacusTheme.current
        AlertDialog(
            onDismissRequest = { model.cancelOverdraft() },
            containerColor = theme.surface,
            titleContentColor = theme.primaryText,
            textContentColor = theme.secondaryText,
            title = { Text(confirmation.title, style = theme.typography.sectionTitle) },
            text = {
                Text(
                    text = "该历史改动将导致关联预算或资金池超支 ${MoneyFormat.yuan(confirmation.overdraftTotal)}，是否继续保存？",
                    style = theme.typography.body,
                )
            },
            dismissButton = {
                TextButton(
                    onClick = { model.cancelOverdraft() },
                    modifier = Modifier.testTag("ledger.overdraft.cancel"),
                ) {
                    Text("返回修改", color = theme.secondaryText)
                }
            },
            confirmButton = {
                Button(
                    onClick = { scope.launch { model.confirmOverdraft() } },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = theme.expense,
                        contentColor = theme.onAccent,
                    ),
                    modifier = Modifier.testTag("ledger.overdraft.confirm"),
                ) {
                    Text("确认保存")
                }
            },
        )
    }
}

@Composable
private fun LedgerListContent(
    page: FilteredLedgerPage,
    filterUi: LedgerFilterUiState,
    categories: List<CategoryRow>,
    budgets: List<BudgetProgress>,
    errorMessage: String?,
    model: LedgerViewModel,
    onRefund: (String) -> Unit,
    onEdit: (LedgerEntryRow) -> Unit,
    onDelete: (LedgerEntryRow) -> Unit,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    var filterExpanded by remember { mutableStateOf(false) }

    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(theme.background)
            .testTag("ledger.content"),
        contentAlignment = Alignment.TopCenter,
    ) {
        LazyColumn(
            modifier = Modifier
                .widthIn(max = theme.layout.contentMaxWidth)
                .fillMaxSize()
                .testTag("ledger.list"),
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
                            text = "账目流水",
                            style = theme.typography.pageTitle,
                            color = theme.primaryText,
                            modifier = Modifier.semantics { heading() },
                        )
                        Text(
                            text = "共 ${page.entries.size} 条${if (filterUi.hasActiveFilter) "（已筛选）" else ""}",
                            style = theme.typography.caption,
                            color = theme.secondaryText,
                        )
                    }
                    OutlinedButton(
                        onClick = { filterExpanded = !filterExpanded },
                        border = BorderStroke(1.dp, if (filterUi.hasActiveFilter) theme.accent else theme.divider),
                        modifier = Modifier.testTag("ledger.filter.toggle"),
                    ) {
                        Text(
                            text = if (filterExpanded) "收起筛选" else "筛选条件",
                            color = if (filterUi.hasActiveFilter) theme.accent else theme.secondaryText,
                        )
                    }
                }
            }

            if (filterExpanded || filterUi.hasActiveFilter) {
                item(key = "filterCard") {
                    LedgerFilterCard(
                        filterUi = filterUi,
                        categories = categories,
                        budgets = budgets,
                        errorMessage = errorMessage,
                        model = model,
                        onApply = { scope.launch { model.applyFilter() } },
                        onReset = { scope.launch { model.resetFilter() } },
                    )
                }
            }

            item(key = "summaryStrip") {
                LedgerSummaryStrip(summary = page.summary)
            }

            if (page.entries.isEmpty()) {
                item(key = "filteredEmpty") {
                    AbacusCard(modifier = Modifier.testTag("ledger.filteredEmpty")) {
                        Text(
                            text = "未找到符合条件的账目",
                            style = theme.typography.sectionTitle,
                            color = theme.primaryText,
                        )
                        Spacer(modifier = Modifier.height(theme.spacing.xs))
                        Text(
                            text = "请调整关键词、日期范围或分类预算条件，或重置筛选查看全部记录。",
                            style = theme.typography.body,
                            color = theme.secondaryText,
                        )
                        Spacer(modifier = Modifier.height(theme.spacing.sm))
                        OutlinedButton(
                            onClick = { scope.launch { model.resetFilter() } },
                            border = BorderStroke(1.dp, theme.accent),
                            modifier = Modifier.testTag("ledger.filteredEmpty.reset"),
                        ) {
                            Text("重置筛选", color = theme.accent)
                        }
                    }
                }
            } else {
                items(page.entries, key = { it.id }) { entry ->
                    LedgerEntryCard(
                        entry = entry,
                        onRefund = onRefund,
                        onEdit = { onEdit(entry) },
                        onDelete = { onDelete(entry) },
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun LedgerFilterCard(
    filterUi: LedgerFilterUiState,
    categories: List<CategoryRow>,
    budgets: List<BudgetProgress>,
    errorMessage: String?,
    model: LedgerViewModel,
    onApply: () -> Unit,
    onReset: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedTextColor = theme.primaryText,
        unfocusedTextColor = theme.primaryText,
        focusedBorderColor = theme.focusRing,
        unfocusedBorderColor = theme.divider,
        focusedContainerColor = theme.elevatedSurface,
        unfocusedContainerColor = theme.elevatedSurface,
        cursorColor = theme.accent,
    )
    AbacusCard(modifier = Modifier.testTag("ledger.filter.card")) {
        Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.sm)) {
            OutlinedTextField(
                value = filterUi.keyword,
                onValueChange = { model.updateKeyword(it) },
                label = { Text("关键词搜索（备注或分类）") },
                singleLine = true,
                colors = fieldColors,
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("ledger.filter.keyword"),
            )

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                OutlinedTextField(
                    value = filterUi.startDateText,
                    onValueChange = { model.updateStartDate(it) },
                    label = { Text("开始日期") },
                    placeholder = { Text("YYYY-MM-DD", color = theme.tertiaryText) },
                    singleLine = true,
                    colors = fieldColors,
                    modifier = Modifier
                        .weight(1f)
                        .testTag("ledger.filter.startDate"),
                )
                OutlinedTextField(
                    value = filterUi.endDateText,
                    onValueChange = { model.updateEndDate(it) },
                    label = { Text("结束日期") },
                    placeholder = { Text("YYYY-MM-DD", color = theme.tertiaryText) },
                    singleLine = true,
                    colors = fieldColors,
                    modifier = Modifier
                        .weight(1f)
                        .testTag("ledger.filter.endDate"),
                )
            }

            Text(text = "交易类型", style = theme.typography.formLabel, color = theme.secondaryText)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
            ) {
                FilterChip(
                    label = "全部",
                    selected = filterUi.type == null,
                    tag = "ledger.filter.type.all",
                    onClick = { model.selectType(null) },
                )
                FilterChip(
                    label = "支出",
                    selected = filterUi.type == TransactionType.EXPENSE,
                    tag = "ledger.filter.type.expense",
                    onClick = { model.selectType(TransactionType.EXPENSE) },
                )
                FilterChip(
                    label = "收入",
                    selected = filterUi.type == TransactionType.INCOME,
                    tag = "ledger.filter.type.income",
                    onClick = { model.selectType(TransactionType.INCOME) },
                )
                FilterChip(
                    label = "退款",
                    selected = filterUi.type == TransactionType.REFUND,
                    tag = "ledger.filter.type.refund",
                    onClick = { model.selectType(TransactionType.REFUND) },
                )
            }

            Text(text = "分类（退款继承原支出分类）", style = theme.typography.formLabel, color = theme.secondaryText)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
            ) {
                FilterChip(
                    label = "全部",
                    selected = filterUi.category == LedgerEntryFilter.Category.All,
                    tag = "ledger.filter.category.all",
                    onClick = { model.selectFilterCategory(LedgerEntryFilter.Category.All) },
                )
                FilterChip(
                    label = "未分类",
                    selected = filterUi.category == LedgerEntryFilter.Category.Uncategorized,
                    tag = "ledger.filter.category.uncategorized",
                    onClick = { model.selectFilterCategory(LedgerEntryFilter.Category.Uncategorized) },
                )
                categories.forEach { cat ->
                    FilterChip(
                        label = cat.name,
                        selected = filterUi.category == LedgerEntryFilter.Category.ById(cat.id),
                        tag = "ledger.filter.category.${cat.id}",
                        onClick = { model.selectFilterCategory(LedgerEntryFilter.Category.ById(cat.id)) },
                    )
                }
            }

            if (budgets.isNotEmpty()) {
                Text(text = "预算", style = theme.typography.formLabel, color = theme.secondaryText)
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                    verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                ) {
                    FilterChip(
                        label = "全部预算",
                        selected = filterUi.budgetId == null,
                        tag = "ledger.filter.budget.all",
                        onClick = { model.selectFilterBudget(null) },
                    )
                    budgets.forEach { budget ->
                        FilterChip(
                            label = budget.name,
                            selected = filterUi.budgetId == budget.budgetId,
                            tag = "ledger.filter.budget.${budget.budgetId}",
                            onClick = { model.selectFilterBudget(budget.budgetId) },
                        )
                    }
                }
            }

            if (errorMessage != null) {
                Text(
                    text = errorMessage,
                    style = theme.typography.caption,
                    color = theme.expense,
                    modifier = Modifier.testTag("ledger.filter.error"),
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OutlinedButton(
                    onClick = onReset,
                    border = BorderStroke(1.dp, theme.divider),
                    modifier = Modifier.testTag("ledger.filter.reset"),
                ) {
                    Text("重置", color = theme.secondaryText)
                }
                Spacer(modifier = Modifier.width(theme.spacing.sm))
                Button(
                    onClick = onApply,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = theme.accent,
                        contentColor = theme.onAccent,
                    ),
                    modifier = Modifier.testTag("ledger.filter.apply"),
                ) {
                    Text("应用筛选")
                }
            }
        }
    }
}

@Composable
private fun LedgerSummaryStrip(summary: com.abacus.core.domain.LedgerStatistics) {
    val theme = LocalAbacusTheme.current
    AbacusCard(modifier = Modifier.testTag("ledger.summary.card")) {
        Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.sm)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                StatCard(
                    title = "收入",
                    value = MoneyFormat.yuan(summary.income),
                    tint = theme.income,
                    tag = "ledger.summary.income",
                    modifier = Modifier.weight(1f),
                )
                StatCard(
                    title = "净支出",
                    value = MoneyFormat.yuan(summary.expense),
                    tint = theme.expense,
                    tag = "ledger.summary.expense",
                    modifier = Modifier.weight(1f),
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                StatCard(
                    title = "净额",
                    value = MoneyFormat.yuan(summary.net),
                    tint = if (summary.net.isNegative) theme.expense else theme.income,
                    tag = "ledger.summary.net",
                    modifier = Modifier.weight(1f),
                )
                StatCard(
                    title = "本期退款到账",
                    value = MoneyFormat.yuan(summary.refundReceived),
                    tint = theme.accent,
                    tag = "ledger.summary.refundReceived",
                    modifier = Modifier.weight(1f),
                )
            }
            Text(
                text = "口径说明：净支出已将退款回溯抵扣原支出周期；退款到账单独统计，不计入收入。",
                style = theme.typography.caption,
                color = theme.tertiaryText,
            )
        }
    }
}

@Composable
private fun FilterChip(
    label: String,
    selected: Boolean,
    tag: String,
    onClick: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val shape = RoundedCornerShape(theme.radius.pill)
    Surface(
        shape = shape,
        color = if (selected) theme.accent.copy(alpha = 0.16f) else theme.elevatedSurface,
        border = BorderStroke(
            width = if (selected) 1.5.dp else 1.dp,
            color = if (selected) theme.accent else theme.divider,
        ),
        modifier = Modifier
            .clip(shape)
            .clickable(onClick = onClick)
            .testTag(tag),
    ) {
        Text(
            text = label,
            style = theme.typography.caption,
            color = if (selected) theme.accent else theme.primaryText,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun LedgerEntryCard(
    entry: LedgerEntryRow,
    onRefund: (String) -> Unit,
    onEdit: () -> Unit,
    onDelete: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val title = entry.note?.takeIf { it.isNotBlank() } ?: entry.categoryName
    val typeLabel = when (entry.type) {
        TransactionType.EXPENSE -> "支出"
        TransactionType.INCOME -> "收入"
        TransactionType.REFUND -> "退款"
    }
    val amountTint = when (entry.type) {
        TransactionType.EXPENSE -> theme.expense
        TransactionType.INCOME -> theme.income
        TransactionType.REFUND -> theme.accent
    }
    val subtitleParts = buildList {
        add(typeLabel)
        add(entry.categoryName)
        add(DateFormat.slashDate(entry.accountingDate))
        if (entry.budgetNames.isNotEmpty()) {
            add(entry.budgetNames.joinToString("、"))
        }
    }

    AbacusCard(modifier = Modifier.testTag("ledger.entry.${entry.id}")) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.Top,
        ) {
            EntryTypeBadge(type = entry.type)
            Spacer(modifier = Modifier.width(theme.spacing.md))
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = title,
                        style = theme.typography.cardTitle,
                        color = theme.primaryText,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    Spacer(modifier = Modifier.width(theme.spacing.sm))
                    Text(
                        text = MoneyFormat.signed(entry.type, entry.amount),
                        style = theme.typography.amountMedium,
                        color = amountTint,
                    )
                }

                Text(
                    text = subtitleParts.joinToString(" · "),
                    style = theme.typography.caption,
                    color = theme.secondaryText,
                )

                if (entry.type == TransactionType.REFUND && entry.originalExpenseId != null) {
                    Text(
                        text = "原支出：${entry.originalExpenseId}",
                        style = theme.typography.caption,
                        color = theme.tertiaryText,
                    )
                }

                if (entry.type == TransactionType.EXPENSE && entry.refundableAmount.isPositive) {
                    Spacer(modifier = Modifier.height(theme.spacing.xxs))
                    Text(
                        text = "已退 ${MoneyFormat.yuan(entry.refundedAmount)} · 可退 ${MoneyFormat.yuan(entry.refundableAmount)}",
                        style = theme.typography.caption,
                        color = theme.tertiaryText,
                    )
                }

                Spacer(modifier = Modifier.height(theme.spacing.xxs))
                FlowRow(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs, Alignment.End),
                    verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                ) {
                    if (entry.type == TransactionType.EXPENSE && entry.refundableAmount.isPositive) {
                        OutlinedButton(
                            onClick = { onRefund(entry.id) },
                            border = BorderStroke(1.dp, theme.accent),
                            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                            modifier = Modifier.testTag("ledger.refund.${entry.id}"),
                        ) {
                            Text(text = "退款", color = theme.accent)
                        }
                    }
                    OutlinedButton(
                        onClick = onEdit,
                        border = BorderStroke(1.dp, theme.divider),
                        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                        modifier = Modifier.testTag("ledger.edit.${entry.id}"),
                    ) {
                        Text(text = "编辑", color = theme.secondaryText)
                    }
                    OutlinedButton(
                        onClick = onDelete,
                        border = BorderStroke(1.dp, theme.expense.copy(alpha = 0.6f)),
                        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                        modifier = Modifier.testTag("ledger.delete.${entry.id}"),
                    ) {
                        Text(text = "删除", color = theme.expense)
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun LedgerEditDialog(
    sessionState: LedgerEditSession,
    model: LedgerViewModel,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val isSaving by model.isSaving.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()
    val parsedDate = LedgerDate.parseIsoOrNull(sessionState.dateText.trim())
        ?.takeIf { it.iso8601 == sessionState.dateText.trim() }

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
        onDismissRequest = { model.dismissEdit() },
        containerColor = theme.surface,
        titleContentColor = theme.primaryText,
        textContentColor = theme.secondaryText,
        title = { Text("编辑账目", style = theme.typography.sectionTitle, color = theme.primaryText) },
        text = {
            Column(
                modifier = Modifier
                    .verticalScroll(rememberScrollState())
                    .testTag("ledger.editDialog"),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                OutlinedTextField(
                    value = sessionState.amountText,
                    onValueChange = { model.updateEditAmount(it) },
                    label = { Text("金额（元）") },
                    prefix = { Text("¥ ", color = theme.secondaryText) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("ledger.edit.amount"),
                )
                OutlinedTextField(
                    value = sessionState.dateText,
                    onValueChange = { model.updateEditDate(it) },
                    label = { Text("日期（YYYY-MM-DD）") },
                    singleLine = true,
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("ledger.edit.date"),
                )
                OutlinedTextField(
                    value = sessionState.note,
                    onValueChange = { model.updateEditNote(it) },
                    label = { Text("备注") },
                    singleLine = true,
                    colors = fieldColors,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("ledger.edit.note"),
                )

                Text(text = "分类", style = theme.typography.formLabel, color = theme.secondaryText)
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                    verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                ) {
                    FilterChip(
                        label = "未分类",
                        selected = sessionState.categoryId == null,
                        tag = "ledger.edit.category.uncategorized",
                        onClick = { model.selectEditCategory(null, null) },
                    )
                    sessionState.context.categories.filter { !it.isDeleted }.forEach { cat ->
                        FilterChip(
                            label = cat.name,
                            selected = sessionState.categoryId == cat.id,
                            tag = "ledger.edit.category.${cat.id}",
                            onClick = { model.selectEditCategory(cat.id, cat.name) },
                        )
                    }
                }

                if (sessionState.entry.type == TransactionType.EXPENSE) {
                    val eligibleBudgets = sessionState.context.budgets.filter { b ->
                        b.status != BudgetStatus.DELETED && (parsedDate == null || b.contains(parsedDate))
                    }
                    Text(text = "关联预算", style = theme.typography.formLabel, color = theme.secondaryText)
                    eligibleBudgets.forEach { budget ->
                        BudgetSelectionCard(
                            name = budget.name,
                            selected = budget.id in sessionState.selectedBudgetIds,
                            tag = "ledger.edit.budget.${budget.id}",
                            onToggle = { model.toggleEditBudget(budget.id) },
                        )
                    }
                }

                if (sessionState.entry.type == TransactionType.INCOME) {
                    Text(text = "收入分配", style = theme.typography.formLabel, color = theme.secondaryText)
                    sessionState.incomeSplits.forEachIndexed { index, split ->
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(theme.radius.sm))
                                .border(1.dp, theme.divider, RoundedCornerShape(theme.radius.sm))
                                .padding(theme.spacing.xs),
                            verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                        ) {
                            FlowRow(
                                horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                                verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                            ) {
                                IncomeSplitKind.entries.forEach { kind ->
                                    FilterChip(
                                        label = kind.displayName,
                                        selected = split.kind == kind,
                                        tag = "ledger.edit.split.$index.kind.${kind.wireName}",
                                        onClick = { model.updateEditIncomeSplitKind(split.id, kind) },
                                    )
                                }
                                if (sessionState.incomeSplits.size > 1) {
                                    TextButton(onClick = { model.removeEditIncomeSplit(split.id) }) {
                                        Text("移除", color = theme.expense)
                                    }
                                }
                            }
                            if (split.kind == IncomeSplitKind.BUDGET) {
                                FlowRow(
                                    horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                                    verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                                ) {
                                    sessionState.context.budgets.filter { it.status != BudgetStatus.DELETED }.forEach { b ->
                                        FilterChip(
                                            label = b.name,
                                            selected = split.budgetId == b.id,
                                            tag = "ledger.edit.split.$index.budget.${b.id}",
                                            onClick = { model.updateEditIncomeSplitBudget(split.id, b.id) },
                                        )
                                    }
                                }
                            }
                            OutlinedTextField(
                                value = split.amountText,
                                onValueChange = { model.updateEditIncomeSplitAmount(split.id, it) },
                                label = { Text("金额") },
                                prefix = { Text("¥ ", color = theme.secondaryText) },
                                singleLine = true,
                                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                                colors = fieldColors,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .testTag("ledger.edit.split.$index.amount"),
                            )
                        }
                    }
                    OutlinedButton(
                        onClick = { model.addEditIncomeSplit() },
                        border = BorderStroke(1.dp, theme.accent),
                    ) {
                        Text("添加分配", color = theme.accent)
                    }
                }

                val previews = sessionState.context.settlementPreviews.filter { it.carriedAmount.isPositive }
                if (previews.isNotEmpty()) {
                    Text(
                        text = "若改动涉及已结转预算，可在下方填写替代回补来源（留空按原途径自动计算）：",
                        style = theme.typography.caption,
                        color = theme.secondaryText,
                    )
                    previews.forEach { preview ->
                        (preview.sameSourceCandidates + preview.alternativeSources).forEach { source ->
                            val key = model.settlementKey(source)
                            val poolName = sessionState.context.poolNames[source.poolId] ?: source.poolId
                            OutlinedTextField(
                                value = sessionState.settlementAmounts[key].orEmpty(),
                                onValueChange = { model.updateEditSettlementAmount(source, it) },
                                label = { Text("$poolName · 可用 ${MoneyFormat.yuan(source.available)}") },
                                singleLine = true,
                                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                                colors = fieldColors,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                }

                if (sessionState.context.incomeSources.isNotEmpty()) {
                    Text(
                        text = "若调减收入需从替代来源回补（留空按原批次自动回退）：",
                        style = theme.typography.caption,
                        color = theme.secondaryText,
                    )
                    sessionState.context.incomeSources.forEach { source ->
                        val poolName = sessionState.context.poolNames[source.poolId] ?: source.poolId
                        OutlinedTextField(
                            value = sessionState.incomeAmounts[source.id].orEmpty(),
                            onValueChange = { model.updateEditIncomeRecoveryAmount(source, it) },
                            label = { Text("$poolName · 可用 ${MoneyFormat.yuan(source.available)}") },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                            colors = fieldColors,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }

                if (errorMessage != null) {
                    Text(
                        text = errorMessage.orEmpty(),
                        style = theme.typography.caption,
                        color = theme.expense,
                        modifier = Modifier.testTag("ledger.edit.error"),
                    )
                }
            }
        },
        dismissButton = {
            TextButton(onClick = { model.dismissEdit() }) {
                Text("取消", color = theme.secondaryText)
            }
        },
        confirmButton = {
            Button(
                enabled = !isSaving,
                onClick = { scope.launch { model.saveEdit() } },
                colors = ButtonDefaults.buttonColors(
                    containerColor = theme.accent,
                    contentColor = theme.onAccent,
                ),
                modifier = Modifier.testTag("ledger.edit.submit"),
            ) {
                Text("保存修改")
            }
        },
    )
}

@Composable
private fun LedgerDeletePreviewDialog(
    preview: LedgerDeletePreview,
    model: LedgerViewModel,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val isSaving by model.isSaving.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()
    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedTextColor = theme.primaryText,
        unfocusedTextColor = theme.primaryText,
        focusedBorderColor = theme.focusRing,
        unfocusedBorderColor = theme.divider,
        focusedContainerColor = theme.elevatedSurface,
        unfocusedContainerColor = theme.elevatedSurface,
        cursorColor = theme.accent,
    )

    val summaryText = buildString {
        append("确定将此笔记录（${MoneyFormat.signed(preview.entry.type, preview.entry.amount)}）移入回收站吗？（保留 30 天，逾期自动彻底清理脱敏）\n")
        if (preview.prepared != null) {
            append("• 预计影响分录数：${preview.postingCount} 条。\n")
            if (preview.overdraftTotal.isPositive) {
                append("• 警告：删除后关联资金池将超支 ${MoneyFormat.yuan(preview.overdraftTotal)}。\n")
            }
        }
        if (preview.infoMessage != null) {
            append("• ${preview.infoMessage}")
        }
    }

    AlertDialog(
        onDismissRequest = { model.dismissDelete() },
        containerColor = theme.surface,
        titleContentColor = theme.primaryText,
        textContentColor = theme.secondaryText,
        title = {
            Text(
                text = "删除账目影响预览",
                style = theme.typography.sectionTitle,
                color = theme.primaryText,
            )
        },
        text = {
            Column(
                modifier = Modifier
                    .verticalScroll(rememberScrollState())
                    .testTag("ledger.deleteDialog"),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                Text(
                    text = summaryText,
                    style = theme.typography.body,
                    color = if (preview.overdraftTotal.isPositive || preview.requiresManualRecovery) theme.expense else theme.secondaryText,
                    modifier = Modifier.testTag("ledger.delete.previewText"),
                )
                if (preview.requiresManualRecovery) {
                    preview.context.incomeSources.forEach { source ->
                        val poolName = preview.context.poolNames[source.poolId] ?: source.poolId
                        OutlinedTextField(
                            value = preview.incomeAmounts[source.id].orEmpty(),
                            onValueChange = { model.updateDeleteIncomeAmount(source, it) },
                            label = { Text("$poolName · 可用 ${MoneyFormat.yuan(source.available)}") },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                            colors = fieldColors,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                    preview.context.settlementPreviews.filter { it.carriedAmount.isPositive }.forEach { sp ->
                        (sp.sameSourceCandidates + sp.alternativeSources).forEach { source ->
                            val key = model.settlementKey(source)
                            val poolName = preview.context.poolNames[source.poolId] ?: source.poolId
                            OutlinedTextField(
                                value = preview.settlementAmounts[key].orEmpty(),
                                onValueChange = { model.updateDeleteSettlementAmount(source, it) },
                                label = { Text("$poolName · 可用 ${MoneyFormat.yuan(source.available)}") },
                                singleLine = true,
                                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                                colors = fieldColors,
                                modifier = Modifier.fillMaxWidth(),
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
                onClick = { model.dismissDelete() },
                modifier = Modifier.testTag("ledger.delete.cancel"),
            ) {
                Text("取消", color = theme.secondaryText)
            }
        },
        confirmButton = {
            if (preview.requiresManualRecovery) {
                Button(
                    enabled = !isSaving,
                    onClick = { scope.launch { model.refreshDeletePreview() } },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = theme.accent,
                        contentColor = theme.onAccent,
                    ),
                    modifier = Modifier.testTag("ledger.delete.repreview"),
                ) {
                    Text("重新预览")
                }
            } else {
                Button(
                    enabled = !isSaving && preview.prepared != null,
                    onClick = { scope.launch { model.confirmDelete() } },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = theme.expense,
                        contentColor = theme.onAccent,
                    ),
                    modifier = Modifier.testTag("ledger.delete.confirm"),
                ) {
                    Text("确认移入回收站")
                }
            }
        },
    )
}
