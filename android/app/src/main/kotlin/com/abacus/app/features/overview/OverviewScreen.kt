package com.abacus.app.features.overview

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.abacus.app.R
import com.abacus.app.components.BudgetProgressBar
import com.abacus.app.components.DateFormat
import com.abacus.app.components.EmptyStateView
import com.abacus.app.components.EntryTypeBadge
import com.abacus.app.components.ErrorStateView
import com.abacus.app.components.LoadingStateView
import com.abacus.app.components.LockedStateView
import com.abacus.app.components.MoneyFormat
import com.abacus.app.components.SectionCard
import com.abacus.app.components.StatCard
import com.abacus.app.theme.LocalAbacusTheme
import com.abacus.app.theme.SevenDayExpenseChart
import com.abacus.core.application.BudgetProgress
import com.abacus.core.application.OverviewSnapshot
import com.abacus.core.application.RecentTransaction
import com.abacus.core.application.ViewState
import com.abacus.core.domain.Money
import com.abacus.core.domain.TransactionType
import kotlinx.coroutines.launch

@Composable
fun OverviewScreen(
    model: OverviewViewModel,
    onAddEntry: () -> Unit,
    onOpenSavings: () -> Unit = {},
    modifier: Modifier = Modifier,
) {
    val state by model.state.collectAsState()
    val scope = rememberCoroutineScope()

    when (val current = state) {
        ViewState.Locked -> LockedStateView(
            message = "解锁后可查看总览",
            tag = "overview.locked",
            modifier = modifier,
        )
        ViewState.Loading -> LoadingStateView(modifier = modifier)
        ViewState.Empty -> EmptyStateView(
            title = "还没有账目",
            message = "点击“记一笔”记录第一笔收支，预算与趋势会立即显示。",
            iconRes = R.drawable.ic_nav_overview,
            actionLabel = "记一笔",
            actionTag = "overview.emptyAdd",
            onAction = onAddEntry,
            tag = "overview.empty",
            modifier = modifier,
        )
        is ViewState.Error -> ErrorStateView(
            error = current.error,
            onRetry = { scope.launch { model.load() } },
            modifier = modifier,
        )
        is ViewState.Content -> OverviewContent(
            snapshot = current.data,
            greeting = DateFormat.greeting(model.currentInstant()),
            onAddEntry = onAddEntry,
            onOpenSavings = onOpenSavings,
            modifier = modifier,
        )
    }
}

@Composable
private fun OverviewContent(
    snapshot: OverviewSnapshot,
    greeting: String,
    onAddEntry: () -> Unit,
    onOpenSavings: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val sevenDayTotal = Money.sum(snapshot.last7Days.map { it.amount })

    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(theme.background)
            .testTag("overview.content"),
        contentAlignment = Alignment.TopCenter,
    ) {
        val isWideContent = maxWidth >= 720.dp
        val isMediumRow = maxWidth >= 500.dp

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
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = greeting,
                            style = theme.typography.pageTitle,
                            color = theme.primaryText,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.semantics { heading() },
                        )
                        Spacer(modifier = Modifier.height(theme.spacing.xxs))
                        Text(
                            text = DateFormat.fullChinese(snapshot.today),
                            style = theme.typography.pageSubtitle,
                            color = theme.secondaryText,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    Spacer(modifier = Modifier.width(theme.spacing.sm))
                    Button(
                        onClick = onAddEntry,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = theme.accent,
                            contentColor = theme.onAccent,
                        ),
                        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 10.dp),
                        modifier = Modifier.testTag("overview.addEntry"),
                    ) {
                        Icon(
                            painter = painterResource(id = R.drawable.ic_add),
                            contentDescription = null,
                            modifier = Modifier.size(18.dp),
                        )
                        Spacer(modifier = Modifier.width(theme.spacing.xs))
                        Text(text = "记一笔")
                    }
                }
            }

            item(key = "statCards") {
                if (isMediumRow) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(theme.layout.cardSpacing),
                    ) {
                        StatCard(
                            title = "今日支出",
                            value = MoneyFormat.yuan(snapshot.todayExpense),
                            caption = "${snapshot.todayExpenseCount} 笔",
                            tint = theme.expense,
                            tag = "overview.todayExpense",
                            modifier = Modifier.weight(1f),
                        )
                        StatCard(
                            title = "本月支出",
                            value = MoneyFormat.yuan(snapshot.monthExpense),
                            caption = "自然月",
                            tag = "overview.monthExpense",
                            modifier = Modifier.weight(1f),
                        )
                        StatCard(
                            title = "储蓄",
                            value = MoneyFormat.yuan(snapshot.savingsBalance),
                            caption = "虚拟储蓄池",
                            tint = theme.income,
                            tag = "overview.savings",
                            onClick = onOpenSavings,
                            modifier = Modifier.weight(1f),
                        )
                    }
                } else {
                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(theme.layout.cardSpacing),
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(theme.layout.cardSpacing),
                        ) {
                            StatCard(
                                title = "今日支出",
                                value = MoneyFormat.yuan(snapshot.todayExpense),
                                caption = "${snapshot.todayExpenseCount} 笔",
                                tint = theme.expense,
                                tag = "overview.todayExpense",
                                modifier = Modifier.weight(1f),
                            )
                            StatCard(
                                title = "本月支出",
                                value = MoneyFormat.yuan(snapshot.monthExpense),
                                caption = "自然月",
                                tag = "overview.monthExpense",
                                modifier = Modifier.weight(1f),
                            )
                        }
                        StatCard(
                            title = "储蓄",
                            value = MoneyFormat.yuan(snapshot.savingsBalance),
                            caption = "虚拟储蓄池",
                            tint = theme.income,
                            tag = "overview.savings",
                            onClick = onOpenSavings,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
            }

            if (isWideContent) {
                item(key = "chartAndBudgets") {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(theme.layout.cardSpacing),
                        verticalAlignment = Alignment.Top,
                    ) {
                        SevenDayChartCard(
                            snapshot = snapshot,
                            total = sevenDayTotal,
                            modifier = Modifier.weight(1f),
                        )
                        ActiveBudgetsCard(
                            budgets = snapshot.activeBudgets,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            } else {
                item(key = "sevenDayChart") {
                    SevenDayChartCard(snapshot = snapshot, total = sevenDayTotal)
                }
                item(key = "activeBudgets") {
                    ActiveBudgetsCard(budgets = snapshot.activeBudgets)
                }
            }

            item(key = "recentTransactions") {
                SectionCard(
                    title = "最近账目",
                    trailing = {
                        Text(
                            text = "${snapshot.recentTransactions.size} 条",
                            style = theme.typography.caption,
                            color = theme.secondaryText,
                        )
                    },
                ) {
                    if (snapshot.recentTransactions.isEmpty()) {
                        Text(
                            text = "暂无账目",
                            style = theme.typography.body,
                            color = theme.secondaryText,
                        )
                    } else {
                        snapshot.recentTransactions.forEachIndexed { index, entry ->
                            RecentEntryRow(entry = entry)
                            if (index < snapshot.recentTransactions.lastIndex) {
                                HorizontalDivider(
                                    modifier = Modifier.padding(vertical = theme.spacing.sm),
                                    color = theme.divider.copy(alpha = 0.6f),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SevenDayChartCard(
    snapshot: OverviewSnapshot,
    total: Money,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    SectionCard(
        title = "近 7 日支出",
        trailing = {
            Text(
                text = "合计 ${MoneyFormat.yuan(total)}",
                style = theme.typography.caption,
                color = theme.secondaryText,
                modifier = Modifier.testTag("overview.chartTotal"),
            )
        },
        modifier = modifier,
    ) {
        SevenDayExpenseChart(points = snapshot.last7Days)
    }
}

@Composable
private fun ActiveBudgetsCard(
    budgets: List<BudgetProgress>,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    SectionCard(
        title = "进行中的预算",
        trailing = {
            Text(
                text = "${budgets.size} 个",
                style = theme.typography.caption,
                color = theme.secondaryText,
            )
        },
        modifier = modifier,
    ) {
        if (budgets.isEmpty()) {
            Text(
                text = "暂无进行中的预算",
                style = theme.typography.body,
                color = theme.secondaryText,
            )
        } else {
            budgets.forEachIndexed { index, budget ->
                OverviewBudgetRow(progress = budget)
                if (index < budgets.lastIndex) {
                    Spacer(modifier = Modifier.height(theme.spacing.md))
                }
            }
        }
    }
}

@Composable
private fun OverviewBudgetRow(progress: BudgetProgress) {
    val theme = LocalAbacusTheme.current
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) {}
            .testTag("overview.budget.${progress.budgetId}"),
        verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = progress.name,
                style = theme.typography.cardTitle,
                color = theme.primaryText,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Spacer(modifier = Modifier.width(theme.spacing.sm))
            Text(
                text = if (progress.isOverBudget) {
                    "已超支 ${MoneyFormat.yuan(progress.overdraft)}"
                } else {
                    "剩余 ${MoneyFormat.yuan(progress.remaining)}"
                },
                style = theme.typography.caption,
                color = if (progress.isOverBudget) theme.expense else theme.secondaryText,
            )
        }
        BudgetProgressBar(
            remaining = progress.remaining,
            issued = progress.issued,
            isOverBudget = progress.isOverBudget,
        )
        Text(
            text = "${DateFormat.slashDate(progress.startDate)} — ${DateFormat.slashDate(progress.endDate)}",
            style = theme.typography.caption,
            color = theme.tertiaryText,
        )
    }
}

@Composable
private fun RecentEntryRow(entry: RecentTransaction) {
    val theme = LocalAbacusTheme.current
    val title = entry.note?.takeIf { it.isNotBlank() } ?: entry.categoryName
    val subtitleParts = buildList {
        add(entry.categoryName)
        if (entry.budgetNames.isNotEmpty()) {
            add(entry.budgetNames.joinToString("、"))
        }
        add(DateFormat.compact(entry.accountingDate))
    }
    val amountTint = when (entry.type) {
        TransactionType.EXPENSE -> theme.expense
        TransactionType.INCOME -> theme.income
        TransactionType.REFUND -> theme.accent
    }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .testTag("overview.recent.${entry.id}"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        EntryTypeBadge(type = entry.type)
        Spacer(modifier = Modifier.width(theme.spacing.sm))
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = title,
                style = theme.typography.cardTitle,
                color = theme.primaryText,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = subtitleParts.joinToString(" · "),
                style = theme.typography.caption,
                color = theme.secondaryText,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Spacer(modifier = Modifier.width(theme.spacing.sm))
        Text(
            text = MoneyFormat.signed(entry.type, entry.amount),
            style = theme.typography.amountMedium,
            color = amountTint,
        )
    }
}
