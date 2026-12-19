package com.abacus.app.features.savings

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
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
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
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.abacus.app.components.AbacusCard
import com.abacus.app.components.DateFormat
import com.abacus.app.components.ErrorStateView
import com.abacus.app.components.LoadingStateView
import com.abacus.app.components.LockedStateView
import com.abacus.app.components.MoneyFormat
import com.abacus.app.components.SectionCard
import com.abacus.app.components.StatCard
import com.abacus.app.theme.LocalAbacusTheme
import com.abacus.core.application.FundFlowRow
import com.abacus.core.application.FundPoolOption
import com.abacus.core.application.RecoveryOptions
import com.abacus.core.application.SavingsOverview
import com.abacus.core.application.ViewState
import com.abacus.core.domain.LedgerCommandKind
import com.abacus.core.domain.Money
import kotlinx.coroutines.launch

@Composable
fun SavingsScreen(
    model: SavingsViewModel,
    modifier: Modifier = Modifier,
) {
    val state by model.state.collectAsState()
    val showRecoveryDialog by model.showRecoveryDialog.collectAsState()
    val recoveryKey by model.recoveryKey.collectAsState()
    val scope = rememberCoroutineScope()

    when (val current = state) {
        ViewState.Locked -> LockedStateView(
            message = "解锁后可查看储蓄与未分配资金",
            tag = "savings.locked",
            modifier = modifier,
        )
        ViewState.Loading -> LoadingStateView(modifier = modifier)
        is ViewState.Error -> ErrorStateView(
            error = current.error,
            onRetry = { scope.launch { model.load() } },
            modifier = modifier,
        )
        ViewState.Empty -> LoadingStateView(modifier = modifier)
        is ViewState.Content -> {
            val overview = current.data
            SavingsContent(
                overview = overview,
                model = model,
                modifier = modifier,
            )
            if (showRecoveryDialog) {
                val selected = model.selectedRecovery(overview, recoveryKey)
                if (selected != null) {
                    RecoverySelectionDialog(
                        overview = overview,
                        selected = selected,
                        model = model,
                    )
                }
            }
        }
    }
}

@Composable
private fun SavingsContent(
    overview: SavingsOverview,
    model: SavingsViewModel,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val isSaving by model.isSaving.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()
    val successMessage by model.successMessage.collectAsState()
    val transferSourceId by model.transferSourceId.collectAsState()
    val transferDestinationId by model.transferDestinationId.collectAsState()
    val transferAmountText by model.transferAmountText.collectAsState()
    val showRecoveryDialog by model.showRecoveryDialog.collectAsState()

    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(theme.background)
            .testTag("savings.content"),
        contentAlignment = Alignment.TopCenter,
    ) {
        val isMediumRow = maxWidth >= 500.dp

        LazyColumn(
            modifier = Modifier
                .widthIn(max = theme.layout.contentMaxWidth)
                .fillMaxSize()
                .testTag("savings.list"),
            contentPadding = PaddingValues(
                start = theme.layout.pagePadding,
                top = theme.layout.pagePadding,
                end = theme.layout.pagePadding,
                bottom = theme.layout.pagePadding + 80.dp,
            ),
            verticalArrangement = Arrangement.spacedBy(theme.layout.cardSpacing),
        ) {
            item(key = "header") {
                Column(modifier = Modifier.fillMaxWidth()) {
                    Text(
                        text = "储蓄与资金分配",
                        style = theme.typography.pageTitle,
                        color = theme.primaryText,
                        modifier = Modifier.semantics { heading() },
                    )
                    Spacer(modifier = Modifier.height(theme.spacing.xxs))
                    Text(
                        text = "同一操作等额转出与转入，不计入收支统计",
                        style = theme.typography.caption,
                        color = theme.secondaryText,
                    )
                }
            }

            item(key = "statCards") {
                if (isMediumRow) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(theme.layout.cardSpacing),
                    ) {
                        StatCard(
                            title = "储蓄",
                            value = MoneyFormat.yuan(overview.savings.balance),
                            caption = "虚拟储蓄池 · 不可为负",
                            tint = theme.income,
                            tag = "savings.balance",
                            modifier = Modifier.weight(1f),
                        )
                        StatCard(
                            title = "未分配资金",
                            value = MoneyFormat.yuan(overview.unallocated.balance),
                            caption = "收入未指定去向的部分",
                            tag = "savings.unallocated",
                            modifier = Modifier.weight(1f),
                        )
                    }
                } else {
                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(theme.layout.cardSpacing),
                    ) {
                        StatCard(
                            title = "储蓄",
                            value = MoneyFormat.yuan(overview.savings.balance),
                            caption = "虚拟储蓄池 · 不可为负",
                            tint = theme.income,
                            tag = "savings.balance",
                        )
                        StatCard(
                            title = "未分配资金",
                            value = MoneyFormat.yuan(overview.unallocated.balance),
                            caption = "收入未指定去向的部分",
                            tag = "savings.unallocated",
                        )
                    }
                }
            }

            if (successMessage != null || (!showRecoveryDialog && errorMessage != null)) {
                item(key = "feedbackBanner") {
                    if (successMessage != null) {
                        AbacusCard(modifier = Modifier.testTag("savings.success")) {
                            Text(
                                text = successMessage.orEmpty(),
                                style = theme.typography.body,
                                color = theme.income,
                            )
                        }
                    } else if (!showRecoveryDialog && errorMessage != null) {
                        AbacusCard(modifier = Modifier.testTag("savings.error")) {
                            Text(
                                text = errorMessage.orEmpty(),
                                style = theme.typography.body,
                                color = theme.expense,
                            )
                        }
                    }
                }
            }

            item(key = "transferCard") {
                TransferCard(
                    overview = overview,
                    selectedSourceId = transferSourceId,
                    selectedDestinationId = transferDestinationId,
                    amountText = transferAmountText,
                    isSaving = isSaving,
                    onSelectSource = model::selectTransferSource,
                    onSelectDestination = model::selectTransferDestination,
                    onAmountChange = model::updateTransferAmount,
                    onSubmit = { scope.launch { model.transfer() } },
                )
            }

            item(key = "recoveryCard") {
                RecoverySummaryCard(
                    overview = overview,
                    onOpenRecovery = model::openRecoveryDialog,
                )
            }

            item(key = "fundFlowsCard") {
                FundFlowsCard(flows = overview.fundFlows)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun TransferCard(
    overview: SavingsOverview,
    selectedSourceId: String,
    selectedDestinationId: String,
    amountText: String,
    isSaving: Boolean,
    onSelectSource: (String) -> Unit,
    onSelectDestination: (String) -> Unit,
    onAmountChange: (String) -> Unit,
    onSubmit: () -> Unit,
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

    SectionCard(
        title = "资金转移",
        trailing = {
            Text(
                text = "不计收支",
                style = theme.typography.caption,
                color = theme.tertiaryText,
            )
        },
        modifier = Modifier.testTag("savings.transfer.card"),
    ) {
        if (overview.transferSources.isEmpty()) {
            Text(
                text = "暂无可转出的正余额资金池。",
                style = theme.typography.body,
                color = theme.secondaryText,
            )
        } else {
            Text(
                text = "转出资金池",
                style = theme.typography.caption,
                color = theme.secondaryText,
            )
            Spacer(modifier = Modifier.height(theme.spacing.xs))
            FlowRow(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                overview.transferSources.forEach { pool ->
                    PoolChoiceChip(
                        pool = pool,
                        selected = pool.id == selectedSourceId,
                        onClick = { onSelectSource(pool.id) },
                        tag = "savings.transfer.source.${pool.id}",
                    )
                }
            }

            Spacer(modifier = Modifier.height(theme.spacing.md))
            Text(
                text = "转入资金池",
                style = theme.typography.caption,
                color = theme.secondaryText,
            )
            Spacer(modifier = Modifier.height(theme.spacing.xs))
            FlowRow(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                overview.transferDestinations.forEach { pool ->
                    PoolChoiceChip(
                        pool = pool,
                        selected = pool.id == selectedDestinationId,
                        onClick = { onSelectDestination(pool.id) },
                        tag = "savings.transfer.destination.${pool.id}",
                    )
                }
            }

            Spacer(modifier = Modifier.height(theme.spacing.md))
            OutlinedTextField(
                value = amountText,
                onValueChange = onAmountChange,
                label = { Text("转账金额（元）") },
                placeholder = { Text("0.00") },
                singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                colors = fieldColors,
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("savings.transfer.amount"),
            )

            Spacer(modifier = Modifier.height(theme.spacing.md))
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End,
            ) {
                Button(
                    enabled = !isSaving,
                    onClick = onSubmit,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = theme.accent,
                        contentColor = theme.onAccent,
                    ),
                    modifier = Modifier.testTag("savings.transfer.submit"),
                ) {
                    Text(text = "确认转移")
                }
            }
        }
    }
}

@Composable
private fun PoolChoiceChip(
    pool: FundPoolOption,
    selected: Boolean,
    onClick: () -> Unit,
    tag: String,
) {
    val theme = LocalAbacusTheme.current
    val shape = RoundedCornerShape(theme.radius.sm)
    Surface(
        shape = shape,
        color = if (selected) theme.accent.copy(alpha = 0.16f) else theme.elevatedSurface,
        border = BorderStroke(
            width = if (selected) 2.dp else 1.dp,
            color = if (selected) theme.accent else theme.divider,
        ),
        modifier = Modifier
            .heightIn(min = theme.layout.minTouchTarget)
            .clip(shape)
            .clickable(onClick = onClick)
            .testTag(tag),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = theme.spacing.md, vertical = theme.spacing.sm),
            verticalArrangement = Arrangement.Center,
        ) {
            Text(
                text = pool.name,
                style = theme.typography.cardTitle,
                color = if (selected) theme.accent else theme.primaryText,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = MoneyFormat.yuan(pool.balance),
                style = theme.typography.caption,
                color = if (pool.balance.isNegative) theme.expense else theme.secondaryText,
                maxLines = 1,
            )
        }
    }
}

@Composable
private fun RecoverySummaryCard(
    overview: SavingsOverview,
    onOpenRecovery: (String) -> Unit,
) {
    val theme = LocalAbacusTheme.current
    SectionCard(
        title = "来源追回与替代偿还",
        trailing = {
            Text(
                text = "${overview.recoveryOptions.size} 项",
                style = theme.typography.caption,
                color = theme.tertiaryText,
            )
        },
        modifier = Modifier.testTag("savings.recovery.card"),
    ) {
        if (overview.recoveryOptions.isEmpty()) {
            Text(
                text = "没有需要追回的已耗用缺口。",
                style = theme.typography.body,
                color = theme.secondaryText,
                modifier = Modifier.testTag("savings.recovery.empty"),
            )
        } else {
            Text(
                text = "先列出同源未耗用片段，再显式选择相关替代来源，不足不提交。",
                style = theme.typography.caption,
                color = theme.tertiaryText,
            )
            Spacer(modifier = Modifier.height(theme.spacing.sm))
            overview.recoveryOptions.forEachIndexed { index, option ->
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("savings.recovery.item.${option.key}"),
                    verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = "${option.targetPoolName} · ${DateFormat.compact(option.expenseDate)} 支出 ${MoneyFormat.yuan(option.expenseAmount)}",
                                style = theme.typography.cardTitle,
                                color = theme.primaryText,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                text = "未解决缺口 ${MoneyFormat.yuan(option.unresolvedGap)} · 同源 ${option.candidates.size} 项 · 替代 ${option.alternativeSources.size} 项",
                                style = theme.typography.caption,
                                color = theme.expense,
                            )
                        }
                        Spacer(modifier = Modifier.width(theme.spacing.sm))
                        OutlinedButton(
                            onClick = { onOpenRecovery(option.key) },
                            border = BorderStroke(1.dp, theme.accent),
                            modifier = Modifier.testTag("savings.recovery.open.${option.key}"),
                        ) {
                            Text(text = "选择来源偿还", color = theme.accent)
                        }
                    }
                }
                if (index < overview.recoveryOptions.lastIndex) {
                    HorizontalDivider(
                        modifier = Modifier.padding(vertical = theme.spacing.sm),
                        color = theme.divider.copy(alpha = 0.6f),
                    )
                }
            }
        }
    }
}

@Composable
private fun RecoverySelectionDialog(
    overview: SavingsOverview,
    selected: RecoveryOptions,
    model: SavingsViewModel,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val isSaving by model.isSaving.collectAsState()
    val amounts by model.recoveryAmounts.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()

    val totalState = model.recoveryTotalState(selected, amounts)
    val selectedTotal = (totalState as? RecoveryTotalState.Valid)?.total ?: Money.ZERO
    val canSubmit = model.canSubmitRecovery(selected, amounts)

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
        onDismissRequest = { model.dismissRecoveryDialog() },
        containerColor = theme.surface,
        titleContentColor = theme.primaryText,
        textContentColor = theme.secondaryText,
        title = {
            Text(
                text = "选择来源偿还 · ${selected.targetPoolName}",
                style = theme.typography.sectionTitle,
                color = theme.primaryText,
            )
        },
        text = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .testTag("savings.recovery.dialog"),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                Text(
                    text = "未解决缺口 ${MoneyFormat.yuan(selected.unresolvedGap)}（${DateFormat.slashDate(selected.expenseDate)} 支出 ${MoneyFormat.yuan(selected.expenseAmount)}）",
                    style = theme.typography.caption,
                    color = theme.secondaryText,
                )

                if (selected.candidates.isNotEmpty()) {
                    Text(
                        text = "同源未耗用片段",
                        style = theme.typography.cardTitle,
                        color = theme.primaryText,
                    )
                    Text(
                        text = "来自原失效来源的下游未耗用片段",
                        style = theme.typography.caption,
                        color = theme.tertiaryText,
                    )
                    selected.candidates.forEach { candidate ->
                        RecoveryLotInputRow(
                            poolName = overview.poolNames[candidate.poolId] ?: "资金池",
                            available = candidate.recoverable,
                            amountText = amounts[candidate.lotId].orEmpty(),
                            onAmountChange = { model.updateRecoveryAmount(candidate.lotId, it) },
                            fieldColors = fieldColors,
                            tag = "savings.recovery.candidate.amount.${candidate.lotId}",
                        )
                    }
                }

                if (selected.alternativeSources.isNotEmpty()) {
                    Text(
                        text = "可选替代来源",
                        style = theme.typography.cardTitle,
                        color = theme.primaryText,
                    )
                    Text(
                        text = "相关接收预算 / 储蓄 / 未分配的现有正可用片段（默认未选）",
                        style = theme.typography.caption,
                        color = theme.tertiaryText,
                    )
                    selected.alternativeSources.forEach { alt ->
                        RecoveryLotInputRow(
                            poolName = overview.poolNames[alt.poolId] ?: "资金池",
                            available = alt.available,
                            amountText = amounts[alt.lotId].orEmpty(),
                            onAmountChange = { model.updateRecoveryAmount(alt.lotId, it) },
                            fieldColors = fieldColors,
                            tag = "savings.recovery.alternative.amount.${alt.lotId}",
                        )
                    }
                }

                if (selected.candidates.isEmpty() && selected.alternativeSources.isEmpty()) {
                    Text(
                        text = "同源可用片段已被耗用，且没有相关替代来源。",
                        style = theme.typography.caption,
                        color = theme.expense,
                    )
                }

                HorizontalDivider(color = theme.divider.copy(alpha = 0.6f))
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = "已选合计",
                        style = theme.typography.caption,
                        color = theme.secondaryText,
                    )
                    Text(
                        text = MoneyFormat.yuan(selectedTotal),
                        style = theme.typography.cardTitle,
                        color = if (canSubmit) theme.income else theme.primaryText,
                        modifier = Modifier.testTag("savings.recovery.selectedTotal"),
                    )
                }

                if (totalState is RecoveryTotalState.InvalidFormat) {
                    Text(
                        text = "请输入大于 0 且最多两位小数的有效金额",
                        style = theme.typography.caption,
                        color = theme.expense,
                    )
                } else if (totalState is RecoveryTotalState.Overflow) {
                    Text(
                        text = "合计金额超出范围",
                        style = theme.typography.caption,
                        color = theme.expense,
                    )
                }

                if (errorMessage != null) {
                    Text(
                        text = errorMessage.orEmpty(),
                        style = theme.typography.caption,
                        color = theme.expense,
                        modifier = Modifier.testTag("savings.recovery.dialogError"),
                    )
                }
            }
        },
        dismissButton = {
            TextButton(
                onClick = { model.dismissRecoveryDialog() },
                modifier = Modifier.testTag("savings.recovery.cancel"),
            ) {
                Text("取消", color = theme.secondaryText)
            }
        },
        confirmButton = {
            Button(
                enabled = !isSaving && canSubmit,
                onClick = { scope.launch { model.submitRecovery() } },
                colors = ButtonDefaults.buttonColors(
                    containerColor = theme.accent,
                    contentColor = theme.onAccent,
                ),
                modifier = Modifier.testTag("savings.recovery.submit"),
            ) {
                Text("确认追回")
            }
        },
    )
}

@Composable
private fun RecoveryLotInputRow(
    poolName: String,
    available: Money,
    amountText: String,
    onAmountChange: (String) -> Unit,
    fieldColors: androidx.compose.material3.TextFieldColors,
    tag: String,
) {
    val theme = LocalAbacusTheme.current
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = poolName,
                style = theme.typography.body,
                color = theme.primaryText,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = "可用 ${MoneyFormat.yuan(available)}",
                style = theme.typography.caption,
                color = theme.tertiaryText,
            )
        }
        OutlinedTextField(
            value = amountText,
            onValueChange = onAmountChange,
            placeholder = { Text("0.00") },
            singleLine = true,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
            colors = fieldColors,
            modifier = Modifier
                .width(120.dp)
                .testTag(tag),
        )
    }
}

@Composable
private fun FundFlowsCard(
    flows: List<FundFlowRow>,
) {
    val theme = LocalAbacusTheme.current
    SectionCard(
        title = "资金转入转出流水",
        trailing = {
            Text(
                text = "${flows.size} 条",
                style = theme.typography.caption,
                color = theme.tertiaryText,
            )
        },
        modifier = Modifier.testTag("savings.flows.card"),
    ) {
        if (flows.isEmpty()) {
            Text(
                text = "暂无储蓄或资金池流转记录。",
                style = theme.typography.body,
                color = theme.secondaryText,
            )
        } else {
            flows.forEachIndexed { index, row ->
                val kindLabel = when (row.kind) {
                    LedgerCommandKind.TRANSFER -> "池间转移"
                    LedgerCommandKind.RECORD_INCOME -> "收入分配"
                    LedgerCommandKind.RECOVER -> "来源追回"
                    else -> "资金变动"
                }
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("savings.flow.${row.id}"),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "${row.sourceLabel} → ${row.destinationLabel}",
                            style = theme.typography.cardTitle,
                            color = theme.primaryText,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            text = "$kindLabel · ${DateFormat.compact(row.effectiveDate)}",
                            style = theme.typography.caption,
                            color = theme.secondaryText,
                        )
                    }
                    Spacer(modifier = Modifier.width(theme.spacing.sm))
                    Text(
                        text = MoneyFormat.yuan(row.amount),
                        style = theme.typography.amountMedium,
                        color = theme.accent,
                    )
                }
                if (index < flows.lastIndex) {
                    HorizontalDivider(
                        modifier = Modifier.padding(vertical = theme.spacing.sm),
                        color = theme.divider.copy(alpha = 0.6f),
                    )
                }
            }
        }
    }
}
