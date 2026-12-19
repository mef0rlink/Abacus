package com.abacus.app.features.statistics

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
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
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
import androidx.compose.ui.text.style.TextAlign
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
import com.abacus.app.theme.CategoryBreakdownChart
import com.abacus.app.theme.DailyExpenseTrendChart
import com.abacus.app.theme.LocalAbacusTheme
import com.abacus.app.theme.MonthlySavingsTrendChart
import com.abacus.core.application.ViewState
import com.abacus.core.domain.DetailedStatistics
import kotlinx.coroutines.launch

@Composable
fun StatisticsScreen(
    model: StatisticsViewModel,
    modifier: Modifier = Modifier,
) {
    val state by model.state.collectAsState()
    val filterUi by model.filterUi.collectAsState()
    val errorMessage by model.errorMessage.collectAsState()
    val scope = rememberCoroutineScope()

    when (val current = state) {
        ViewState.Locked -> LockedStateView(
            message = "解锁后可查看收支统计",
            tag = "statistics.locked",
            modifier = modifier,
        )
        ViewState.Loading -> LoadingStateView(modifier = modifier)
        is ViewState.Error -> ErrorStateView(
            error = current.error,
            onRetry = { scope.launch { model.load() } },
            modifier = modifier,
        )
        ViewState.Empty -> Unit
        is ViewState.Content -> StatisticsContent(
            stats = current.data,
            filterUi = filterUi,
            errorMessage = errorMessage,
            model = model,
            modifier = modifier,
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun StatisticsContent(
    stats: DetailedStatistics,
    filterUi: StatisticsFilterUi,
    errorMessage: String?,
    model: StatisticsViewModel,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val scope = rememberCoroutineScope()
    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedTextColor = theme.primaryText,
        unfocusedTextColor = theme.primaryText,
        focusedBorderColor = theme.focusRing,
        unfocusedBorderColor = theme.divider,
        focusedContainerColor = theme.elevatedSurface,
        unfocusedContainerColor = theme.elevatedSurface,
        cursorColor = theme.accent,
    )

    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(theme.background)
            .testTag("statistics.content"),
        contentAlignment = Alignment.TopCenter,
    ) {
        LazyColumn(
            modifier = Modifier
                .widthIn(max = theme.layout.contentMaxWidth)
                .fillMaxSize()
                .testTag("statistics.list"),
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
                        text = "收支统计",
                        style = theme.typography.pageTitle,
                        color = theme.primaryText,
                        modifier = Modifier.semantics { heading() },
                    )
                    Text(
                        text = "统计区间：${DateFormat.slashDate(stats.range.start)} — ${DateFormat.slashDate(stats.range.end)}",
                        style = theme.typography.caption,
                        color = theme.secondaryText,
                        modifier = Modifier.testTag("statistics.rangeText"),
                    )
                }
            }

            item(key = "periodCard") {
                AbacusCard(modifier = Modifier.testTag("statistics.periodCard")) {
                    Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.sm)) {
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                            verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
                        ) {
                            StatisticsPeriodKind.entries.forEach { kind ->
                                val selected = filterUi.kind == kind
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
                                        .clickable { scope.launch { model.selectKind(kind) } }
                                        .testTag("statistics.period.${kind.wireName}"),
                                ) {
                                    Text(
                                        text = kind.displayName,
                                        style = theme.typography.caption,
                                        color = if (selected) theme.accent else theme.primaryText,
                                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                                    )
                                }
                            }
                        }

                        if (filterUi.kind != StatisticsPeriodKind.CUSTOM) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                OutlinedButton(
                                    onClick = { scope.launch { model.stepPeriod(-1) } },
                                    border = BorderStroke(1.dp, theme.divider),
                                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
                                    modifier = Modifier.testTag("statistics.period.prev"),
                                ) {
                                    Text(
                                        text = "上一周期",
                                        style = theme.typography.caption,
                                        color = theme.secondaryText,
                                        maxLines = 1,
                                        softWrap = false,
                                    )
                                }
                                Text(
                                    text = filterUi.anchorDate.iso8601,
                                    style = theme.typography.body,
                                    color = theme.primaryText,
                                    maxLines = 1,
                                    softWrap = false,
                                    overflow = TextOverflow.Ellipsis,
                                    textAlign = TextAlign.Center,
                                    modifier = Modifier.weight(1f),
                                )
                                OutlinedButton(
                                    onClick = { scope.launch { model.stepPeriod(1) } },
                                    border = BorderStroke(1.dp, theme.divider),
                                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 8.dp),
                                    modifier = Modifier.testTag("statistics.period.next"),
                                ) {
                                    Text(
                                        text = "下一周期",
                                        style = theme.typography.caption,
                                        color = theme.secondaryText,
                                        maxLines = 1,
                                        softWrap = false,
                                    )
                                }
                            }
                        } else {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                            ) {
                                OutlinedTextField(
                                    value = filterUi.customStartText,
                                    onValueChange = { model.updateCustomStart(it) },
                                    label = { Text("开始日期") },
                                    singleLine = true,
                                    colors = fieldColors,
                                    modifier = Modifier
                                        .weight(1f)
                                        .testTag("statistics.custom.start"),
                                )
                                OutlinedTextField(
                                    value = filterUi.customEndText,
                                    onValueChange = { model.updateCustomEnd(it) },
                                    label = { Text("结束日期") },
                                    singleLine = true,
                                    colors = fieldColors,
                                    modifier = Modifier
                                        .weight(1f)
                                        .testTag("statistics.custom.end"),
                                )
                            }
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.End,
                            ) {
                                Button(
                                    onClick = { scope.launch { model.applyCustomRange() } },
                                    colors = ButtonDefaults.buttonColors(
                                        containerColor = theme.accent,
                                        contentColor = theme.onAccent,
                                    ),
                                    modifier = Modifier.testTag("statistics.custom.apply"),
                                ) {
                                    Text("查询区间")
                                }
                            }
                        }

                        if (errorMessage != null) {
                            Text(
                                text = errorMessage,
                                style = theme.typography.caption,
                                color = theme.expense,
                                modifier = Modifier.testTag("statistics.error"),
                            )
                        }
                    }
                }
            }

            item(key = "totals") {
                Column(verticalArrangement = Arrangement.spacedBy(theme.spacing.sm)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                    ) {
                        StatCard(
                            title = "总收入",
                            value = MoneyFormat.yuan(stats.totals.income),
                            tint = theme.income,
                            tag = "statistics.total.income",
                            modifier = Modifier.weight(1f),
                        )
                        StatCard(
                            title = "净支出",
                            value = MoneyFormat.yuan(stats.totals.expense),
                            tint = theme.expense,
                            tag = "statistics.total.expense",
                            modifier = Modifier.weight(1f),
                        )
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(theme.spacing.sm),
                    ) {
                        StatCard(
                            title = "净额",
                            value = MoneyFormat.yuan(stats.totals.net),
                            tint = if (stats.totals.net.isNegative) theme.expense else theme.income,
                            tag = "statistics.total.net",
                            modifier = Modifier.weight(1f),
                        )
                        StatCard(
                            title = "本期退款到账",
                            value = MoneyFormat.yuan(stats.totals.refundReceived),
                            tint = theme.accent,
                            tag = "statistics.total.refundReceived",
                            modifier = Modifier.weight(1f),
                        )
                    }
                    Text(
                        text = "资金池互转与预算归档不计入收支；退款回溯抵扣原支出日期，并单独展示到账额。",
                        style = theme.typography.caption,
                        color = theme.tertiaryText,
                    )
                }
            }

            item(key = "dailyChart") {
                SectionCard(title = "每日净支出趋势") {
                    DailyExpenseTrendChart(points = stats.dailyExpense)
                }
            }

            item(key = "categoryChart") {
                SectionCard(title = "分类净支出占比") {
                    CategoryBreakdownChart(items = stats.categoryExpense)
                }
            }

            item(key = "savingsChart") {
                SectionCard(title = "月度储蓄期末余额趋势") {
                    MonthlySavingsTrendChart(points = stats.monthlySavings)
                }
            }
        }
    }
}
