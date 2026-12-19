package com.abacus.app.features.quickentry

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.abacus.app.R
import com.abacus.app.components.BudgetSelectionCard
import com.abacus.app.components.DateFormat
import com.abacus.app.components.MoneyFormat
import com.abacus.app.theme.CategoryIcons
import com.abacus.app.theme.LocalAbacusTheme
import com.abacus.core.application.IncomeSplitDraft
import com.abacus.core.application.IncomeSplitKind
import com.abacus.core.application.QuickEntryDraft
import com.abacus.core.application.QuickEntryKind
import com.abacus.core.application.QuickEntryOptions
import com.abacus.core.application.SettlementRecoveryPreview
import com.abacus.core.application.ViewState
import com.abacus.core.domain.BudgetStatus
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.SettlementSourceCandidate
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun QuickEntryBottomSheet(
    model: QuickEntryViewModel,
    onDismiss: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val initialSavedSequence = androidx.compose.runtime.remember(model) { model.savedSequence.value }
    val savedSequence by model.savedSequence.collectAsState()
    val pendingConfirmation by model.pendingConfirmation.collectAsState()

    LaunchedEffect(Unit) {
        model.loadOptions()
    }

    LaunchedEffect(savedSequence) {
        if (savedSequence > initialSavedSequence) {
            onDismiss()
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = theme.background,
        contentColor = theme.primaryText,
        scrimColor = theme.background.copy(alpha = 0.55f),
    ) {
        QuickEntryFormBody(
            model = model,
            onDismiss = onDismiss,
        )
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

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun QuickEntryFormBody(
    model: QuickEntryViewModel,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val optionsState by model.optionsState.collectAsState()
    val draft by model.draft.collectAsState()
    val dateText by model.dateText.collectAsState()
    val isSaving by model.isSaving.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()
    val settlementPreviews by model.settlementPreviews.collectAsState()
    val recoveryAmounts by model.recoveryAmounts.collectAsState()
    val recoveryPoolNames by model.recoveryPoolNames.collectAsState()

    LaunchedEffect(draft.kind, draft.budgetIds) {
        if (draft.kind == QuickEntryKind.EXPENSE) {
            model.loadRecoverySources()
        }
    }

    val parsedDate = LedgerDate.parseIsoOrNull(dateText)?.takeIf { it.iso8601 == dateText }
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

    Column(
        modifier = modifier
            .fillMaxWidth()
            .imePadding()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = theme.layout.pagePadding, vertical = theme.spacing.sm)
            .testTag("quickEntry.root"),
        verticalArrangement = Arrangement.spacedBy(theme.spacing.md),
    ) {
        // Header + Kind switcher
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = "快速记账",
                style = theme.typography.sectionTitle,
                color = theme.primaryText,
            )
            Row(
                modifier = Modifier
                    .clip(RoundedCornerShape(theme.radius.pill))
                    .background(theme.elevatedSurface)
                    .border(1.dp, theme.divider, RoundedCornerShape(theme.radius.pill))
                    .padding(2.dp),
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                QuickEntryKind.entries.forEach { kind ->
                    val selected = draft.kind == kind
                    Box(
                        modifier = Modifier
                            .clip(RoundedCornerShape(theme.radius.pill))
                            .background(if (selected) theme.accent else theme.elevatedSurface)
                            .clickable { model.selectKind(kind) }
                            .padding(horizontal = 12.dp, vertical = 6.dp)
                            .testTag("quickEntry.kind.${kind.wireName}"),
                    ) {
                        Text(
                            text = kind.displayName,
                            style = theme.typography.caption,
                            color = if (selected) theme.onAccent else theme.secondaryText,
                        )
                    }
                }
            }
        }

        // Amount input
        Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.xs)) {
            Text(
                text = "金额（元）",
                style = theme.typography.formLabel,
                color = theme.secondaryText,
            )
            OutlinedTextField(
                value = draft.amountText,
                onValueChange = { model.updateAmount(it) },
                placeholder = { Text("0.00", color = theme.tertiaryText) },
                prefix = {
                    Text(
                        text = "¥ ",
                        style = theme.typography.amountMedium,
                        color = theme.secondaryText,
                    )
                },
                textStyle = theme.typography.amountLarge.copy(color = theme.primaryText),
                singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                colors = fieldColors,
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("quickEntry.amount"),
            )
        }

        // Date input
        Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.xs)) {
            Text(
                text = "日期（YYYY-MM-DD）",
                style = theme.typography.formLabel,
                color = theme.secondaryText,
            )
            OutlinedTextField(
                value = dateText,
                onValueChange = { model.updateDateText(it) },
                placeholder = { Text("2026-09-22", color = theme.tertiaryText) },
                singleLine = true,
                isError = parsedDate == null,
                colors = fieldColors,
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("quickEntry.date"),
            )
            if (parsedDate == null) {
                Text(
                    text = "请输入有效日期，如 2026-09-22",
                    style = theme.typography.caption,
                    color = theme.expense,
                )
            }
        }

        // Options section (category + kind-specific controls)
        when (val opts = optionsState) {
            ViewState.Locked -> Text(
                text = "账本已锁定，无法加载选项",
                style = theme.typography.caption,
                color = theme.expense,
            )
            ViewState.Loading -> Row(verticalAlignment = Alignment.CenterVertically) {
                CircularProgressIndicator(
                    color = theme.accent,
                    modifier = Modifier.size(16.dp),
                    strokeWidth = 2.dp,
                )
                Spacer(modifier = Modifier.width(theme.spacing.sm))
                Text(
                    text = "正在加载分类与预算…",
                    style = theme.typography.caption,
                    color = theme.secondaryText,
                )
            }
            ViewState.Empty -> Unit
            is ViewState.Error -> Text(
                text = opts.error.message,
                style = theme.typography.caption,
                color = theme.expense,
            )
            is ViewState.Content -> {
                val options = opts.data
                if (draft.kind != QuickEntryKind.REFUND) {
                    CategorySelectorSection(
                        options = options,
                        selectedCategoryId = draft.categoryId,
                        onSelect = { id, name -> model.selectCategory(id, name) },
                    )
                }

                when (draft.kind) {
                    QuickEntryKind.EXPENSE -> ExpenseBudgetSection(
                        options = options,
                        draft = draft,
                        parsedDate = parsedDate,
                        settlementPreviews = settlementPreviews,
                        recoveryAmounts = recoveryAmounts,
                        recoveryPoolNames = recoveryPoolNames,
                        recoveryKeyOf = { model.recoveryKey(it) },
                        onUpdateRecovery = { source, text -> model.updateRecoveryAmount(source, text) },
                        onToggleBudget = { model.toggleBudget(it) },
                    )
                    QuickEntryKind.INCOME -> IncomeSplitSection(
                        options = options,
                        draft = draft,
                        model = model,
                    )
                    QuickEntryKind.REFUND -> RefundOriginalSection(
                        options = options,
                        selectedExpenseId = draft.originalExpenseId,
                        onSelectExpense = { model.selectOriginalExpense(it) },
                    )
                }
            }
        }

        // Note input
        Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.xs)) {
            Text(
                text = "备注（选填）",
                style = theme.typography.formLabel,
                color = theme.secondaryText,
            )
            OutlinedTextField(
                value = draft.note,
                onValueChange = { model.updateNote(it) },
                placeholder = { Text("输入用途或商家", color = theme.tertiaryText) },
                singleLine = true,
                colors = fieldColors,
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("quickEntry.note"),
            )
        }

        if (errorMessage != null) {
            Text(
                text = errorMessage.orEmpty(),
                style = theme.typography.caption,
                color = theme.expense,
                modifier = Modifier.testTag("quickEntry.error"),
            )
        }

        HorizontalDivider(color = theme.divider.copy(alpha = 0.6f))

        // Footer buttons
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = theme.spacing.md),
            horizontalArrangement = Arrangement.End,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OutlinedButton(
                onClick = onDismiss,
                border = BorderStroke(1.dp, theme.divider),
                modifier = Modifier.testTag("quickEntry.cancel"),
            ) {
                Text(text = "取消", color = theme.secondaryText)
            }
            Spacer(modifier = Modifier.width(theme.spacing.sm))
            Button(
                onClick = { scope.launch { model.save() } },
                enabled = !isSaving,
                colors = ButtonDefaults.buttonColors(
                    containerColor = theme.accent,
                    contentColor = theme.onAccent,
                ),
                contentPadding = PaddingValues(horizontal = 20.dp, vertical = 10.dp),
                modifier = Modifier.testTag("quickEntry.save"),
            ) {
                if (isSaving) {
                    CircularProgressIndicator(
                        color = theme.onAccent,
                        modifier = Modifier.size(16.dp),
                        strokeWidth = 2.dp,
                    )
                    Spacer(modifier = Modifier.width(theme.spacing.xs))
                }
                Text(text = "保存账目")
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun CategorySelectorSection(
    options: QuickEntryOptions,
    selectedCategoryId: String?,
    onSelect: (String?, String?) -> Unit,
) {
    val theme = LocalAbacusTheme.current
    Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.xs)) {
        Text(
            text = "分类（选填）",
            style = theme.typography.formLabel,
            color = theme.secondaryText,
        )
        FlowRow(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs),
            verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
        ) {
            CategoryChip(
                label = "未分类",
                iconRes = null,
                selected = selectedCategoryId == null,
                tag = "quickEntry.category.uncategorized",
                onClick = { onSelect(null, null) },
            )
            options.categories.forEach { category ->
                CategoryChip(
                    label = category.name,
                    iconRes = CategoryIcons.drawableFor(category.icon),
                    selected = selectedCategoryId == category.id,
                    tag = "quickEntry.category.${category.id}",
                    onClick = { onSelect(category.id, category.name) },
                )
            }
        }
    }
}

@Composable
private fun CategoryChip(
    label: String,
    iconRes: Int?,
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
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (iconRes != null) {
                Icon(
                    painter = painterResource(id = iconRes),
                    contentDescription = null,
                    tint = if (selected) theme.accent else theme.secondaryText,
                    modifier = Modifier.size(14.dp),
                )
                Spacer(modifier = Modifier.width(4.dp))
            }
            Text(
                text = label,
                style = theme.typography.caption,
                color = if (selected) theme.accent else theme.primaryText,
            )
        }
    }
}

@Composable
private fun ExpenseBudgetSection(
    options: QuickEntryOptions,
    draft: QuickEntryDraft,
    parsedDate: LedgerDate?,
    settlementPreviews: List<SettlementRecoveryPreview>,
    recoveryAmounts: Map<String, String>,
    recoveryPoolNames: Map<String, String>,
    recoveryKeyOf: (SettlementSourceCandidate) -> String,
    onUpdateRecovery: (SettlementSourceCandidate, String) -> Unit,
    onToggleBudget: (String) -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val eligible = options.budgets.filter { budget ->
        parsedDate == null || budget.contains(parsedDate)
    }
    val eligibleIds = eligible.mapTo(HashSet()) { it.id }
    val unavailableIds = draft.budgetIds.filter { it !in eligibleIds }
    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedTextColor = theme.primaryText,
        unfocusedTextColor = theme.primaryText,
        focusedBorderColor = theme.focusRing,
        unfocusedBorderColor = theme.divider,
        focusedContainerColor = theme.elevatedSurface,
        unfocusedContainerColor = theme.elevatedSurface,
        cursorColor = theme.accent,
    )

    Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.xs)) {
        Text(
            text = "关联预算（可多选，每个预算全额扣减）",
            style = theme.typography.formLabel,
            color = theme.secondaryText,
        )
        if (eligible.isEmpty()) {
            Text(
                text = "没有覆盖该日期的预算",
                style = theme.typography.caption,
                color = theme.tertiaryText,
            )
        } else {
            Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.xs)) {
                eligible.forEach { budget ->
                    val selected = budget.id in draft.budgetIds
                    val archivedTag = if (budget.status == BudgetStatus.ARCHIVED) {
                        " · 已归档结转 ${MoneyFormat.yuan(budget.carriedAmount)}"
                    } else {
                        ""
                    }
                    BudgetSelectionCard(
                        name = budget.name,
                        selected = selected,
                        subtitle = "剩余 ${MoneyFormat.yuan(budget.remaining)}$archivedTag",
                        tag = "quickEntry.budget.${budget.id}",
                        onToggle = { onToggleBudget(budget.id) },
                    )
                }
            }
        }
        val activePreviews = settlementPreviews.filter {
            it.budgetId in draft.budgetIds && it.carriedAmount.isPositive
        }
        if (activePreviews.isNotEmpty()) {
            Surface(
                shape = RoundedCornerShape(theme.radius.sm),
                color = theme.surface,
                border = BorderStroke(1.dp, theme.divider),
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("quickEntry.settlementRecovery"),
            ) {
                Column(
                    modifier = Modifier.padding(theme.spacing.sm),
                    verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                ) {
                    activePreviews.forEach { preview ->
                        Text(
                            text = "「${preview.budgetName}」已结转 ${MoneyFormat.yuan(preview.carriedAmount)}",
                            style = theme.typography.formLabel,
                            color = theme.primaryText,
                        )
                        Text(
                            text = "补记历史支出时优先按原结转去向自动回退；若原资金已使用，可在下方指定替代补回金额：",
                            style = theme.typography.caption,
                            color = theme.secondaryText,
                        )
                        val sources = preview.sameSourceCandidates + preview.alternativeSources
                        if (sources.isEmpty()) {
                            Text(
                                text = "当前无可手动指定的替代来源资金",
                                style = theme.typography.caption,
                                color = theme.tertiaryText,
                            )
                        } else {
                            sources.forEachIndexed { idx, source ->
                                val key = recoveryKeyOf(source)
                                val poolLabel = recoveryPoolNames[source.poolId] ?: source.poolId
                                val kindLabel = if (source.isAlternative) "替代来源" else "原同源资金"
                                Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                    Text(
                                        text = "$poolLabel（$kindLabel · 可用 ${MoneyFormat.yuan(source.available)}）",
                                        style = theme.typography.caption,
                                        color = theme.secondaryText,
                                    )
                                    OutlinedTextField(
                                        value = recoveryAmounts[key].orEmpty(),
                                        onValueChange = { onUpdateRecovery(source, it) },
                                        placeholder = { Text("留空则自动计算", color = theme.tertiaryText) },
                                        prefix = { Text("¥ ", color = theme.secondaryText) },
                                        singleLine = true,
                                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                                        colors = fieldColors,
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .testTag("quickEntry.recovery.${preview.budgetId}.$idx"),
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
        if (unavailableIds.isNotEmpty()) {
            Text(
                text = "所选预算已不可用或不覆盖该日期，请移除关联后再保存。",
                style = theme.typography.caption,
                color = theme.expense,
            )
            unavailableIds.forEach { id ->
                val name = options.budgets.firstOrNull { it.id == id }?.name ?: "已不可用预算"
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = name,
                        style = theme.typography.caption,
                        color = theme.primaryText,
                    )
                    TextButton(
                        onClick = { onToggleBudget(id) },
                        modifier = Modifier.testTag("quickEntry.removeUnavailableBudget.$id"),
                    ) {
                        Text(text = "移除关联", color = theme.expense)
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun IncomeSplitSection(
    options: QuickEntryOptions,
    draft: QuickEntryDraft,
    model: QuickEntryViewModel,
) {
    val theme = LocalAbacusTheme.current
    val totalText = draft.parsedAmount?.let(MoneyFormat::yuan) ?: "—"
    val splitText = draft.parsedSplitTotal?.let(MoneyFormat::yuan) ?: "—"
    val matches = draft.parsedAmount != null &&
        draft.parsedSplitTotal == draft.parsedAmount &&
        draft.parsedAmount!!.isPositive

    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedTextColor = theme.primaryText,
        unfocusedTextColor = theme.primaryText,
        focusedBorderColor = theme.focusRing,
        unfocusedBorderColor = theme.divider,
        focusedContainerColor = theme.elevatedSurface,
        unfocusedContainerColor = theme.elevatedSurface,
        cursorColor = theme.accent,
    )

    Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.sm)) {
        Text(
            text = "收入分配（合计必须等于收入额）",
            style = theme.typography.formLabel,
            color = theme.secondaryText,
        )
        draft.incomeSplits.forEachIndexed { index, split ->
            Surface(
                shape = RoundedCornerShape(theme.radius.sm),
                color = theme.surface,
                border = BorderStroke(1.dp, theme.divider),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.padding(theme.spacing.sm),
                    verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                            verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                        ) {
                            IncomeSplitKind.entries.forEach { kind ->
                                val selected = split.kind == kind
                                CategoryChip(
                                    label = kind.displayName,
                                    iconRes = null,
                                    selected = selected,
                                    tag = "quickEntry.split.$index.kind.${kind.wireName}",
                                    onClick = { model.updateIncomeSplitKind(split.id, kind) },
                                )
                            }
                        }
                        if (draft.incomeSplits.size > 1) {
                            TextButton(
                                onClick = { model.removeIncomeSplit(split.id) },
                                modifier = Modifier.testTag("quickEntry.split.$index.remove"),
                            ) {
                                Text(text = "移除", color = theme.expense)
                            }
                        }
                    }

                    if (split.kind == IncomeSplitKind.BUDGET) {
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                            verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                        ) {
                            options.budgets.forEach { budget ->
                                CategoryChip(
                                    label = budget.name,
                                    iconRes = null,
                                    selected = split.budgetId == budget.id,
                                    tag = "quickEntry.split.$index.budget.${budget.id}",
                                    onClick = { model.updateIncomeSplitBudget(split.id, budget.id) },
                                )
                            }
                        }
                    }

                    OutlinedTextField(
                        value = split.amountText,
                        onValueChange = { model.updateIncomeSplitAmount(split.id, it) },
                        placeholder = { Text("分配金额（元）", color = theme.tertiaryText) },
                        prefix = { Text("¥ ", color = theme.secondaryText) },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                        colors = fieldColors,
                        modifier = Modifier
                            .fillMaxWidth()
                            .testTag("quickEntry.split.$index.amount"),
                    )
                }
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            OutlinedButton(
                onClick = { model.addIncomeSplit() },
                border = BorderStroke(1.dp, theme.accent),
                modifier = Modifier.testTag("quickEntry.addSplit"),
            ) {
                Text(text = "添加分配", color = theme.accent)
            }
            Text(
                text = "已分配 $splitText / 收入 $totalText",
                style = theme.typography.caption,
                color = if (matches) theme.income else theme.expense,
                modifier = Modifier.testTag("quickEntry.splitSummary"),
            )
        }
    }
}

@Composable
private fun RefundOriginalSection(
    options: QuickEntryOptions,
    selectedExpenseId: String?,
    onSelectExpense: (String) -> Unit,
) {
    val theme = LocalAbacusTheme.current
    Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.xs)) {
        Text(
            text = "原支出（退款必须关联原支出）",
            style = theme.typography.formLabel,
            color = theme.secondaryText,
        )
        if (options.refundableExpenses.isEmpty()) {
            Text(
                text = "暂无可退款的原支出记录",
                style = theme.typography.caption,
                color = theme.tertiaryText,
            )
        } else {
            options.refundableExpenses.forEach { expense ->
                val selected = expense.id == selectedExpenseId
                val title = expense.note?.takeIf { it.isNotBlank() } ?: expense.categoryName
                val shape = RoundedCornerShape(theme.radius.sm)
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = theme.layout.minTouchTarget)
                        .clip(shape)
                        .background(if (selected) theme.accent.copy(alpha = 0.16f) else theme.elevatedSurface)
                        .border(
                            width = if (selected) 2.dp else 1.dp,
                            color = if (selected) theme.accent else theme.divider,
                            shape = shape,
                        )
                        .clickable { onSelectExpense(expense.id) }
                        .padding(horizontal = theme.spacing.md, vertical = theme.spacing.sm)
                        .testTag("quickEntry.originalExpense.${expense.id}"),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "${DateFormat.compact(expense.accountingDate)} · $title",
                            style = theme.typography.body,
                            color = theme.primaryText,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            text = "原支出 ${MoneyFormat.yuan(expense.amount)} · 可退 ${MoneyFormat.yuan(expense.refundable)}",
                            style = theme.typography.caption,
                            color = if (selected) theme.accent else theme.secondaryText,
                        )
                    }
                    if (selected) {
                        Text(
                            text = "已选",
                            style = theme.typography.caption,
                            color = theme.accent,
                        )
                    }
                }
            }
        }
    }
}
