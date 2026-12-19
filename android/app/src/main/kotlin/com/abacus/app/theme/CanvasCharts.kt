package com.abacus.app.theme

import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.abacus.core.application.DailyExpense
import com.abacus.core.domain.CategoryExpenseTotal
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import com.abacus.core.domain.MonthlySavingsPoint

/**
 * Pure Compose Canvas 7-day expense bar chart (zero third-party chart libraries).
 */
@Composable
fun SevenDayExpenseChart(
    points: List<DailyExpense>,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val motion = LocalMotionPolicy.current

    val maxCents = (points.maxOfOrNull { it.amount.cents } ?: 0L).coerceAtLeast(1L)
    val totalAmount = Money.sum(points.map { it.amount })
    val todayDate = points.lastOrNull()?.date
    val barColor = theme.chartSeries.firstOrNull() ?: theme.accent
    val todayColor = theme.accent
    val baselineColor = theme.divider.copy(alpha = 0.7f)
    val zeroBarColor = theme.divider.copy(alpha = 0.45f)

    val animatedProgress by animateFloatAsState(
        targetValue = 1f,
        animationSpec = tween(
            durationMillis = motion.updateDurationMs,
            easing = FastOutSlowInEasing,
        ),
        label = "sevenDayChartProgress",
    )

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("overview.chart")
            .semantics(mergeDescendants = true) {
                contentDescription = "近 7 日支出合计 ¥${totalAmount.decimalString}"
            },
    ) {
        Canvas(
            modifier = Modifier
                .fillMaxWidth()
                .height(theme.layout.chartHeight - 24.dp),
        ) {
            val count = points.size
            if (count == 0) return@Canvas

            val baselineY = size.height - 2.dp.toPx()
            drawLine(
                color = baselineColor,
                start = Offset(0f, baselineY),
                end = Offset(size.width, baselineY),
                strokeWidth = 1.dp.toPx(),
            )

            val slotWidth = size.width / count.toFloat()
            val barWidth = (slotWidth * 0.56f).coerceIn(10.dp.toPx(), 34.dp.toPx())
            val maxBarHeight = (baselineY - 6.dp.toPx()).coerceAtLeast(12.dp.toPx())
            val minPositiveHeight = 8.dp.toPx()
            val zeroHeight = 4.dp.toPx()
            val corner = CornerRadius(6.dp.toPx(), 6.dp.toPx())

            points.forEachIndexed { index, point ->
                val x = slotWidth * index + (slotWidth - barWidth) / 2f
                val isPositive = point.amount.isPositive
                val targetHeight = if (!isPositive) {
                    zeroHeight
                } else {
                    val ratio = point.amount.cents.toFloat() / maxCents.toFloat()
                    (maxBarHeight * ratio).coerceAtLeast(minPositiveHeight)
                }
                val h = targetHeight * animatedProgress
                val top = (baselineY - h).coerceAtLeast(0f)
                val fillColor = when {
                    !isPositive -> zeroBarColor
                    point.date == todayDate -> todayColor
                    else -> barColor
                }
                drawRoundRect(
                    color = fillColor,
                    topLeft = Offset(x, top),
                    size = Size(barWidth, h),
                    cornerRadius = corner,
                )
            }
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(top = theme.spacing.xs),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            points.forEach { point ->
                val isToday = point.date == todayDate
                Text(
                    text = shortDayLabel(date = point.date, isToday = isToday),
                    style = theme.typography.caption.copy(fontSize = 11.sp),
                    color = if (isToday) theme.accent else theme.tertiaryText,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.weight(1f),
                    maxLines = 1,
                )
            }
        }
    }
}

private fun shortDayLabel(date: LedgerDate, isToday: Boolean): String {
    if (isToday) return "今天"
    val weekdays = arrayOf("一", "二", "三", "四", "五", "六", "日")
    return "周${weekdays[date.mondayBasedWeekdayIndex]}"
}

/**
 * Pure Compose Canvas daily net-expense bar chart for arbitrary statistics periods.
 */
@Composable
fun DailyExpenseTrendChart(
    points: List<DailyExpense>,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val motion = LocalMotionPolicy.current
    val maxCents = (points.maxOfOrNull { it.amount.cents } ?: 0L).coerceAtLeast(1L)
    val totalAmount = Money.sum(points.map { it.amount })
    val barColor = theme.chartSeries.firstOrNull() ?: theme.accent
    val highlightColor = theme.accent
    val baselineColor = theme.divider.copy(alpha = 0.75f)
    val zeroBarColor = theme.divider.copy(alpha = 0.35f)

    val animatedProgress by animateFloatAsState(
        targetValue = 1f,
        animationSpec = tween(durationMillis = motion.updateDurationMs, easing = FastOutSlowInEasing),
        label = "dailyTrendProgress",
    )

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("statistics.chart.dailyExpense")
            .semantics(mergeDescendants = true) {
                contentDescription = "按日净支出趋势 合计 ¥${totalAmount.decimalString}"
            },
    ) {
        if (points.isEmpty()) {
            Text(
                text = "当前周期暂无按日趋势数据",
                style = theme.typography.caption,
                color = theme.tertiaryText,
            )
            return@Column
        }
        Canvas(
            modifier = Modifier
                .fillMaxWidth()
                .height(theme.layout.chartHeight - 24.dp),
        ) {
            val count = points.size
            val baselineY = size.height - 2.dp.toPx()
            drawLine(
                color = baselineColor,
                start = Offset(0f, baselineY),
                end = Offset(size.width, baselineY),
                strokeWidth = 1.dp.toPx(),
            )
            val slotWidth = size.width / count.toFloat()
            val barWidth = (slotWidth * 0.62f).coerceIn(2.dp.toPx(), 28.dp.toPx())
            val maxBarHeight = (baselineY - 6.dp.toPx()).coerceAtLeast(12.dp.toPx())
            val corner = CornerRadius(4.dp.toPx(), 4.dp.toPx())

            points.forEachIndexed { index, point ->
                val x = slotWidth * index + (slotWidth - barWidth) / 2f
                val isPositive = point.amount.isPositive
                val targetHeight = if (!isPositive) {
                    2.dp.toPx()
                } else {
                    val ratio = point.amount.cents.toFloat() / maxCents.toFloat()
                    (maxBarHeight * ratio).coerceAtLeast(6.dp.toPx())
                }
                val h = targetHeight * animatedProgress
                val top = (baselineY - h).coerceAtLeast(0f)
                val color = when {
                    !isPositive -> zeroBarColor
                    point.amount.cents == maxCents -> highlightColor
                    else -> barColor
                }
                drawRoundRect(
                    color = color,
                    topLeft = Offset(x, top),
                    size = Size(barWidth, h),
                    cornerRadius = corner,
                )
            }
        }
        val first = points.first().date
        val middle = points[points.size / 2].date
        val last = points.last().date
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(top = theme.spacing.xs),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = first.iso8601.substring(5),
                style = theme.typography.caption.copy(fontSize = 11.sp),
                color = theme.tertiaryText,
            )
            if (points.size >= 3) {
                Text(
                    text = middle.iso8601.substring(5),
                    style = theme.typography.caption.copy(fontSize = 11.sp),
                    color = theme.tertiaryText,
                )
            }
            if (points.size >= 2) {
                Text(
                    text = last.iso8601.substring(5),
                    style = theme.typography.caption.copy(fontSize = 11.sp),
                    color = theme.tertiaryText,
                )
            }
        }
    }
}

/**
 * Pure Compose Canvas category expense breakdown bars (always includes "未分类" when present).
 */
@Composable
fun CategoryBreakdownChart(
    items: List<CategoryExpenseTotal>,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val motion = LocalMotionPolicy.current
    val palette = listOf(theme.accent, theme.expense, theme.income, theme.warning) + theme.chartSeries
    val maxCents = (items.maxOfOrNull { it.amount.cents } ?: 0L).coerceAtLeast(1L)
    val totalCents = items.sumOf { it.amount.cents }.coerceAtLeast(1L)
    val trackColor = theme.divider.copy(alpha = 0.35f)

    val animatedProgress by animateFloatAsState(
        targetValue = 1f,
        animationSpec = tween(durationMillis = motion.updateDurationMs, easing = FastOutSlowInEasing),
        label = "categoryBreakdownProgress",
    )

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("statistics.chart.categoryBreakdown"),
        verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
    ) {
        if (items.isEmpty()) {
            Text(
                text = "当前周期暂无分类支出数据",
                style = theme.typography.caption,
                color = theme.tertiaryText,
            )
            return@Column
        }
        items.forEachIndexed { index, item ->
            val color = palette[index % palette.size]
            val ratio = (item.amount.cents.toFloat() / maxCents.toFloat()).coerceIn(0f, 1f)
            val percent = ((item.amount.cents * 100L) / totalCents).toInt()
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("statistics.category.${item.id}"),
                verticalArrangement = Arrangement.spacedBy(theme.spacing.xs),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Row(
                        modifier = Modifier.weight(1f),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Canvas(modifier = Modifier.size(8.dp)) {
                            drawCircle(color = color)
                        }
                        Spacer(modifier = Modifier.width(theme.spacing.xs))
                        Text(
                            text = item.name,
                            style = theme.typography.body,
                            color = theme.primaryText,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    Text(
                        text = "¥${item.amount.decimalString} ($percent%)",
                        style = theme.typography.caption,
                        color = theme.secondaryText,
                    )
                }
                Canvas(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(10.dp),
                ) {
                    val radius = CornerRadius(5.dp.toPx(), 5.dp.toPx())
                    drawRoundRect(
                        color = trackColor,
                        topLeft = Offset.Zero,
                        size = size,
                        cornerRadius = radius,
                    )
                    val barW = (size.width * ratio * animatedProgress).coerceAtLeast(
                        if (item.amount.isPositive) 4.dp.toPx() else 0f,
                    )
                    if (barW > 0f) {
                        drawRoundRect(
                            color = color,
                            topLeft = Offset.Zero,
                            size = Size(barW, size.height),
                            cornerRadius = radius,
                        )
                    }
                }
            }
        }
    }
}

/**
 * Pure Compose Canvas monthly savings ending-balance trend chart.
 */
@Composable
fun MonthlySavingsTrendChart(
    points: List<MonthlySavingsPoint>,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val motion = LocalMotionPolicy.current
    val lineColor = theme.income
    val dotColor = theme.accent
    val baselineColor = theme.divider.copy(alpha = 0.75f)
    val animatedProgress by animateFloatAsState(
        targetValue = 1f,
        animationSpec = tween(durationMillis = motion.updateDurationMs, easing = FastOutSlowInEasing),
        label = "monthlySavingsProgress",
    )

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("statistics.chart.monthlySavings"),
        verticalArrangement = Arrangement.spacedBy(theme.spacing.sm),
    ) {
        if (points.isEmpty()) {
            Text(
                text = "当前周期暂无月度储蓄趋势数据",
                style = theme.typography.caption,
                color = theme.tertiaryText,
            )
            return@Column
        }
        val minVal = points.minOf { it.endingBalance.cents }.coerceAtMost(0L)
        val maxVal = points.maxOf { it.endingBalance.cents }.coerceAtLeast(minVal + 1L)
        val span = (maxVal - minVal).coerceAtLeast(1L).toFloat()

        Canvas(
            modifier = Modifier
                .fillMaxWidth()
                .height(theme.layout.chartHeight - 36.dp),
        ) {
            val padX = 12.dp.toPx()
            val padY = 12.dp.toPx()
            val usableW = (size.width - padX * 2f).coerceAtLeast(1f)
            val usableH = (size.height - padY * 2f).coerceAtLeast(1f)

            drawLine(
                color = baselineColor,
                start = Offset(0f, size.height - 2.dp.toPx()),
                end = Offset(size.width, size.height - 2.dp.toPx()),
                strokeWidth = 1.dp.toPx(),
            )

            val coords = points.mapIndexed { index, pt ->
                val x = if (points.size == 1) {
                    size.width / 2f
                } else {
                    padX + usableW * (index.toFloat() / (points.size - 1).toFloat())
                }
                val norm = ((pt.endingBalance.cents - minVal).toFloat() / span).coerceIn(0f, 1f)
                val y = padY + usableH * (1f - norm * animatedProgress)
                Offset(x, y)
            }

            for (i in 0 until coords.size - 1) {
                drawLine(
                    color = lineColor,
                    start = coords[i],
                    end = coords[i + 1],
                    strokeWidth = 2.5.dp.toPx(),
                    cap = StrokeCap.Round,
                )
            }
            coords.forEach { center ->
                drawCircle(color = dotColor, radius = 4.dp.toPx(), center = center)
            }
        }

        points.forEach { point ->
            val ym = "${point.month.year}-${point.month.month.toString().padStart(2, '0')}"
            val sign = if (point.change.isNegative) "-" else "+"
            val absChange = if (point.change.isNegative) point.change.negatedExact() else point.change
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("statistics.savings.$ym"),
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(text = ym, style = theme.typography.caption, color = theme.secondaryText)
                Text(
                    text = "月末 ¥${point.endingBalance.decimalString}（变动 $sign¥${absChange.decimalString}）",
                    style = theme.typography.caption,
                    color = if (point.change.isNegative) theme.expense else theme.income,
                )
            }
        }
    }
}
