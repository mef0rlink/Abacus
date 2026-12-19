package com.abacus.app.features.trash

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
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import com.abacus.app.R
import com.abacus.app.components.AbacusCard
import com.abacus.app.components.DateFormat
import com.abacus.app.components.EmptyStateView
import com.abacus.app.components.ErrorStateView
import com.abacus.app.components.LoadingStateView
import com.abacus.app.components.LockedStateView
import com.abacus.app.components.MoneyFormat
import com.abacus.app.theme.LocalAbacusTheme
import com.abacus.core.application.TrashItemRow
import com.abacus.core.application.ViewState
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.TrashMember
import kotlinx.coroutines.launch

@Composable
fun TrashScreen(
    model: TrashViewModel,
    modifier: Modifier = Modifier,
) {
    val state by model.state.collectAsState()
    val restorePreview by model.restorePreview.collectAsState()
    val purgeCandidate by model.purgeCandidate.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()
    val scope = rememberCoroutineScope()

    when (val current = state) {
        ViewState.Locked -> LockedStateView(
            message = "解锁后可查看回收站",
            tag = "trash.locked",
            modifier = modifier,
        )
        ViewState.Loading -> LoadingStateView(modifier = modifier)
        ViewState.Empty -> EmptyStateView(
            title = "回收站为空",
            message = "已删除的账目、预算或分类会在这里保留 30 天，逾期自动彻底清理脱敏。",
            iconRes = R.drawable.ic_nav_trash,
            tag = "trash.empty",
            modifier = modifier,
        )
        is ViewState.Error -> ErrorStateView(
            error = current.error,
            onRetry = { scope.launch { model.load() } },
            modifier = modifier,
        )
        is ViewState.Content -> TrashContent(
            items = current.data,
            errorMessage = errorMessage,
            model = model,
            modifier = modifier,
        )
    }

    restorePreview?.let { preview ->
        TrashRestorePreviewDialog(
            preview = preview,
            model = model,
        )
    }

    purgeCandidate?.let { target ->
        TrashPurgeDialog(
            item = target,
            model = model,
        )
    }
}

@Composable
private fun TrashContent(
    items: List<TrashItemRow>,
    errorMessage: String?,
    model: TrashViewModel,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()

    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(theme.background)
            .testTag("trash.content"),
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
                Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.xs)) {
                    Text(
                        text = "回收站",
                        style = theme.typography.pageTitle,
                        color = theme.primaryText,
                        modifier = Modifier.semantics { heading() },
                    )
                    Text(
                        text = "共 ${items.size} 项 · 删除后保留 30 天，到期或手动清理将脱敏不可恢复",
                        style = theme.typography.caption,
                        color = theme.secondaryText,
                    )
                }
            }

            if (errorMessage != null) {
                item(key = "errorBanner") {
                    Text(
                        text = errorMessage,
                        style = theme.typography.caption,
                        color = theme.expense,
                        modifier = Modifier.testTag("trash.error"),
                    )
                }
            }

            items(items, key = { it.id }) { item ->
                TrashItemCard(
                    item = item,
                    remainingDays = model.remainingDays(item),
                    onRestore = { scope.launch { model.startRestore(item) } },
                    onPurge = { model.requestPurge(item) },
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun TrashItemCard(
    item: TrashItemRow,
    remainingDays: Long,
    onRestore: () -> Unit,
    onPurge: () -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val kindLabel = when (item.primary.kind) {
        TrashMember.Kind.TRANSACTION -> "账目"
        TrashMember.Kind.BUDGET -> "预算"
        TrashMember.Kind.CATEGORY -> "分类"
    }
    val deletedDate = LedgerDate.fromInstant(item.group.deletedAt)
    val purgeDate = LedgerDate.fromInstant(item.group.purgeAfter)
    val memberNote = if (item.group.members.size > 1) {
        " · 含 ${item.group.members.size} 条关联记录（同步恢复/清理）"
    } else {
        ""
    }

    AbacusCard(modifier = Modifier.testTag("trash.row.${item.primary.id}")) {
        Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.xs)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = item.title,
                    style = theme.typography.sectionTitle,
                    color = theme.primaryText,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = kindLabel,
                    style = theme.typography.caption,
                    color = theme.accent,
                )
            }
            Text(
                text = "删除于 ${DateFormat.slashDate(deletedDate)} · 将于 ${DateFormat.slashDate(purgeDate)} 清理（剩余 $remainingDays 天）$memberNote",
                style = theme.typography.caption,
                color = theme.secondaryText,
                modifier = Modifier.testTag("trash.ttl.${item.primary.id}"),
            )
            Spacer(modifier = Modifier.height(theme.spacing.xs))
            FlowRow(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs, Alignment.End),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
            ) {
                OutlinedButton(
                    onClick = onRestore,
                    border = BorderStroke(1.dp, theme.accent),
                    modifier = Modifier.testTag("trash.restore.${item.primary.id}"),
                ) {
                    Text("恢复", color = theme.accent)
                }
                OutlinedButton(
                    onClick = onPurge,
                    border = BorderStroke(1.dp, theme.expense.copy(alpha = 0.65f)),
                    modifier = Modifier.testTag("trash.purge.${item.primary.id}"),
                ) {
                    Text("彻底清理", color = theme.expense)
                }
            }
        }
    }
}

@Composable
private fun TrashRestorePreviewDialog(
    preview: TrashRestorePreview,
    model: TrashViewModel,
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

    val text = buildString {
        append("确定恢复「${preview.item.title}」吗？\n")
        if (preview.item.group.members.size > 1) {
            append("• 将同步恢复同组的 ${preview.item.group.members.size} 条关联记录。\n")
        }
        if (preview.prepared != null) {
            append("• 预计重放或冲正分录：${preview.postingCount} 条。\n")
            if (preview.overdraftTotal.isPositive) {
                append("• 警告：恢复后关联预算/资金池将超支 ${MoneyFormat.yuan(preview.overdraftTotal)}。\n")
            }
        }
        if (preview.infoMessage != null) {
            append("• ${preview.infoMessage}")
        }
    }

    AlertDialog(
        onDismissRequest = { model.dismissRestore() },
        containerColor = theme.surface,
        titleContentColor = theme.primaryText,
        textContentColor = theme.secondaryText,
        title = {
            Text("恢复影响预览", style = theme.typography.sectionTitle, color = theme.primaryText)
        },
        text = {
            Column(
                modifier = Modifier
                    .verticalScroll(rememberScrollState())
                    .testTag("trash.restoreDialog"),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
            ) {
                Text(
                    text = text,
                    style = theme.typography.body,
                    color = if (preview.overdraftTotal.isPositive || preview.requiresManualRecovery) theme.expense else theme.secondaryText,
                )
                if (preview.requiresManualRecovery) {
                    preview.context.settlementPreviews.filter { it.carriedAmount.isPositive }.forEach { sp ->
                        (sp.sameSourceCandidates + sp.alternativeSources).forEach { source ->
                            val key = model.settlementKey(source)
                            val poolName = preview.context.poolNames[source.poolId] ?: source.poolId
                            OutlinedTextField(
                                value = preview.settlementAmounts[key].orEmpty(),
                                onValueChange = { model.updateRestoreSettlementAmount(source, it) },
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
                onClick = { model.dismissRestore() },
                modifier = Modifier.testTag("trash.restore.cancel"),
            ) {
                Text("取消", color = theme.secondaryText)
            }
        },
        confirmButton = {
            if (preview.requiresManualRecovery) {
                Button(
                    enabled = !isSaving,
                    onClick = { scope.launch { model.refreshRestorePreview() } },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = theme.accent,
                        contentColor = theme.onAccent,
                    ),
                    modifier = Modifier.testTag("trash.restore.repreview"),
                ) {
                    Text("重新预览")
                }
            } else {
                Button(
                    enabled = !isSaving && preview.prepared != null,
                    onClick = { scope.launch { model.confirmRestore() } },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = theme.accent,
                        contentColor = theme.onAccent,
                    ),
                    modifier = Modifier.testTag("trash.restore.confirm"),
                ) {
                    Text("确认恢复")
                }
            }
        },
    )
}

@Composable
private fun TrashPurgeDialog(
    item: TrashItemRow,
    model: TrashViewModel,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val isSaving by model.isSaving.collectAsState()

    AlertDialog(
        onDismissRequest = { model.dismissPurge() },
        containerColor = theme.surface,
        titleContentColor = theme.primaryText,
        textContentColor = theme.secondaryText,
        title = {
            Text("彻底清理不可恢复", style = theme.typography.sectionTitle, color = theme.primaryText)
        },
        text = {
            Text(
                text = "确定永久清理「${item.title}」吗？\n清理后将无法恢复，备注、名称和图标会被脱敏擦除，仅保留用于历史账目平衡的最小金额与资金凭证。",
                style = theme.typography.body,
                color = theme.expense,
                modifier = Modifier.testTag("trash.purge.warningText"),
            )
        },
        dismissButton = {
            TextButton(
                onClick = { model.dismissPurge() },
                modifier = Modifier.testTag("trash.purge.cancel"),
            ) {
                Text("取消", color = theme.secondaryText)
            }
        },
        confirmButton = {
            Button(
                enabled = !isSaving,
                onClick = { scope.launch { model.confirmPurge() } },
                colors = ButtonDefaults.buttonColors(
                    containerColor = theme.expense,
                    contentColor = theme.onAccent,
                ),
                modifier = Modifier.testTag("trash.purge.confirm"),
            ) {
                Text("确认彻底清理")
            }
        },
    )
}
