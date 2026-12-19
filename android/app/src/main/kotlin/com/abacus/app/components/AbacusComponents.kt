package com.abacus.app.components

import androidx.annotation.DrawableRes
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextFieldColors
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.toggleableState
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.abacus.app.R
import com.abacus.app.theme.LocalAbacusTheme
import com.abacus.app.theme.LocalMotionPolicy
import com.abacus.core.application.LedgerUserError
import com.abacus.core.domain.LedgerDate
import com.abacus.core.domain.Money
import com.abacus.core.domain.TransactionType
import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime

object MoneyFormat {
    fun yuan(amount: Money): String {
        val raw = amount.decimalString
        return if (raw.startsWith("-")) "-¥${raw.removePrefix("-")}" else "¥$raw"
    }

    fun signed(type: TransactionType, amount: Money): String =
        when (type) {
            TransactionType.EXPENSE -> "-¥${amount.decimalString}"
            TransactionType.INCOME, TransactionType.REFUND -> "+¥${amount.decimalString}"
        }
}

object DateFormat {
    fun greeting(instant: Instant, zoneId: ZoneId = ZoneId.systemDefault()): String {
        val hour = ZonedDateTime.ofInstant(instant, zoneId).hour
        return when {
            hour < 6 -> "夜深了"
            hour < 12 -> "早上好"
            hour < 14 -> "中午好"
            hour < 18 -> "下午好"
            else -> "晚上好"
        }
    }

    fun fullChinese(date: LedgerDate): String {
        val weekdays = arrayOf("周一", "周二", "周三", "周四", "周五", "周六", "周日")
        val weekday = weekdays[date.mondayBasedWeekdayIndex]
        return "${date.year}年${date.month}月${date.day}日 $weekday"
    }

    fun slashDate(date: LedgerDate): String =
        "${date.year}/${date.month.toString().padStart(2, '0')}/${date.day.toString().padStart(2, '0')}"

    fun compact(date: LedgerDate): String =
        "${date.month.toString().padStart(2, '0')}-${date.day.toString().padStart(2, '0')}"
}

@Composable
fun AbacusCard(
    modifier: Modifier = Modifier,
    contentPadding: Dp? = null,
    onClick: (() -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val theme = LocalAbacusTheme.current
    val shape = RoundedCornerShape(theme.radius.lg)
    val baseModifier = modifier
        .fillMaxWidth()
        .clip(shape)
        .let { m -> if (onClick != null) m.clickable(onClick = onClick) else m }

    Surface(
        modifier = baseModifier,
        shape = shape,
        color = theme.surface,
        border = BorderStroke(1.dp, theme.divider.copy(alpha = 0.55f)),
        shadowElevation = 2.dp,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(contentPadding ?: theme.layout.cardPadding),
            content = content,
        )
    }
}

@Composable
fun SectionCard(
    title: String,
    modifier: Modifier = Modifier,
    trailing: (@Composable () -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val theme = LocalAbacusTheme.current
    AbacusCard(modifier = modifier) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = title,
                style = theme.typography.sectionTitle,
                color = theme.primaryText,
                modifier = Modifier.semantics { heading() },
            )
            if (trailing != null) {
                trailing()
            }
        }
        Spacer(modifier = Modifier.height(theme.spacing.md))
        content()
    }
}

@Composable
fun abacusTextFieldColors(): TextFieldColors {
    val theme = LocalAbacusTheme.current
    return OutlinedTextFieldDefaults.colors(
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
}

@Composable
fun StatCard(
    title: String,
    value: String,
    caption: String? = null,
    tint: Color? = null,
    tag: String? = null,
    onClick: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    AbacusCard(
        modifier = modifier
            .let { if (tag != null) it.testTag(tag) else it }
            .semantics(mergeDescendants = true) {
                contentDescription = "$title $value"
            },
        contentPadding = theme.spacing.md,
        onClick = onClick,
    ) {
        Text(
            text = title,
            style = theme.typography.caption,
            color = theme.secondaryText,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Spacer(modifier = Modifier.height(theme.spacing.xs))
        Text(
            text = value,
            style = theme.typography.amountMedium,
            color = tint ?: theme.primaryText,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (caption != null) {
            Spacer(modifier = Modifier.height(theme.spacing.xxs))
            Text(
                text = caption,
                style = theme.typography.caption,
                color = theme.tertiaryText,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
fun BudgetProgressBar(
    remaining: Money,
    issued: Money,
    isOverBudget: Boolean,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val fraction = when {
        isOverBudget -> 1f
        !issued.isPositive || !remaining.isPositive -> 0f
        else -> (remaining.cents.toFloat() / issued.cents.toFloat()).coerceIn(0f, 1f)
    }

    Box(
        modifier = modifier
            .fillMaxWidth()
            .height(theme.layout.progressBarHeight)
            .clip(RoundedCornerShape(theme.radius.pill))
            .background(theme.divider.copy(alpha = 0.45f)),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth(fraction = fraction)
                .height(theme.layout.progressBarHeight)
                .clip(RoundedCornerShape(theme.radius.pill))
                .background(if (isOverBudget) theme.expense else theme.accent),
        )
    }
}

/**
 * IMP-003: High-contrast budget selection card with checkbox icon, tinted background,
 * bold border, and explicit "已关联" / "未关联" label.
 */
@Composable
fun BudgetSelectionCard(
    name: String,
    selected: Boolean,
    onToggle: () -> Unit,
    tag: String? = null,
    subtitle: String? = null,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val motion = LocalMotionPolicy.current
    val shape = RoundedCornerShape(theme.radius.sm)
    val stateText = if (selected) "已关联" else "未关联"

    val bgColor by animateColorAsState(
        targetValue = if (selected) theme.accent.copy(alpha = 0.16f) else theme.elevatedSurface,
        animationSpec = tween(durationMillis = motion.updateDurationMs),
        label = "budgetSelectionBg",
    )
    val borderColor by animateColorAsState(
        targetValue = if (selected) theme.accent else theme.divider,
        animationSpec = tween(durationMillis = motion.updateDurationMs),
        label = "budgetSelectionBorder",
    )

    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = theme.layout.minTouchTarget)
            .clip(shape)
            .background(bgColor)
            .border(
                width = if (selected) 2.dp else 1.dp,
                color = borderColor,
                shape = shape,
            )
            .clickable(onClick = onToggle)
            .padding(horizontal = theme.spacing.md, vertical = theme.spacing.sm)
            .let { if (tag != null) it.testTag(tag) else it }
            .semantics(mergeDescendants = true) {
                role = Role.Checkbox
                toggleableState = if (selected) ToggleableState.On else ToggleableState.Off
                stateDescription = stateText
                contentDescription = "$name $stateText"
            },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            painter = painterResource(
                id = if (selected) R.drawable.ic_check_box else R.drawable.ic_check_box_outline,
            ),
            contentDescription = null,
            tint = if (selected) theme.accent else theme.secondaryText,
            modifier = Modifier.size(20.dp),
        )
        Spacer(modifier = Modifier.width(theme.spacing.sm))
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = name,
                style = theme.typography.body,
                color = theme.primaryText,
            )
            if (subtitle != null) {
                Text(
                    text = subtitle,
                    style = theme.typography.caption,
                    color = theme.secondaryText,
                )
            }
        }
        Spacer(modifier = Modifier.width(theme.spacing.sm))
        Text(
            text = stateText,
            style = theme.typography.caption,
            color = if (selected) theme.accent else theme.secondaryText,
        )
    }
}

@Composable
fun EntryTypeBadge(
    type: TransactionType,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    val (iconRes, tint) = when (type) {
        TransactionType.EXPENSE -> R.drawable.ic_arrow_expense to theme.expense
        TransactionType.INCOME -> R.drawable.ic_arrow_income to theme.income
        TransactionType.REFUND -> R.drawable.ic_arrow_refund to theme.accent
    }
    Box(
        modifier = modifier
            .size(32.dp)
            .clip(CircleShape)
            .background(tint.copy(alpha = 0.14f)),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            painter = painterResource(id = iconRes),
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(16.dp),
        )
    }
}

@Composable
fun LoadingStateView(
    message: String = "加载中…",
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    Box(
        modifier = modifier
            .fillMaxSize()
            .background(theme.background)
            .testTag("state.loading"),
        contentAlignment = Alignment.Center,
    ) {
        Column(horizontalAlignment = Alignment.CenterHorizontally) {
            CircularProgressIndicator(color = theme.accent)
            Spacer(modifier = Modifier.height(theme.spacing.md))
            Text(
                text = message,
                style = theme.typography.body,
                color = theme.secondaryText,
            )
        }
    }
}

@Composable
fun LockedStateView(
    message: String = "解锁后可查看账本内容",
    tag: String = "state.locked",
    modifier: Modifier = Modifier,
) {
    EmptyStateView(
        title = "账本已锁定",
        message = message,
        iconRes = R.drawable.ic_lock,
        tag = tag,
        modifier = modifier,
    )
}

@Composable
fun EmptyStateView(
    title: String,
    message: String,
    @DrawableRes iconRes: Int = R.drawable.ic_nav_overview,
    actionLabel: String? = null,
    actionTag: String? = null,
    onAction: (() -> Unit)? = null,
    tag: String = "state.empty",
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    Box(
        modifier = modifier
            .fillMaxSize()
            .background(theme.background)
            .padding(theme.layout.pagePadding)
            .testTag(tag),
        contentAlignment = Alignment.Center,
    ) {
        AbacusCard(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.fillMaxWidth(),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Icon(
                    painter = painterResource(id = iconRes),
                    contentDescription = null,
                    tint = theme.accent,
                    modifier = Modifier.size(36.dp),
                )
                Spacer(modifier = Modifier.height(theme.spacing.md))
                Text(
                    text = title,
                    style = theme.typography.sectionTitle,
                    color = theme.primaryText,
                    modifier = Modifier.semantics { heading() },
                )
                Spacer(modifier = Modifier.height(theme.spacing.xs))
                Text(
                    text = message,
                    style = theme.typography.body,
                    color = theme.secondaryText,
                )
                if (actionLabel != null && onAction != null) {
                    Spacer(modifier = Modifier.height(theme.spacing.md))
                    Button(
                        onClick = onAction,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = theme.accent,
                            contentColor = theme.onAccent,
                        ),
                        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 10.dp),
                        modifier = if (actionTag != null) Modifier.testTag(actionTag) else Modifier,
                    ) {
                        Text(text = actionLabel)
                    }
                }
            }
        }
    }
}

@Composable
fun ErrorStateView(
    error: LedgerUserError,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val theme = LocalAbacusTheme.current
    Box(
        modifier = modifier
            .fillMaxSize()
            .background(theme.background)
            .padding(theme.layout.pagePadding)
            .testTag("state.error"),
        contentAlignment = Alignment.Center,
    ) {
        AbacusCard {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    painter = painterResource(id = R.drawable.ic_warning),
                    contentDescription = null,
                    tint = theme.expense,
                    modifier = Modifier.size(24.dp),
                )
                Spacer(modifier = Modifier.width(theme.spacing.sm))
                Text(
                    text = "读取失败",
                    style = theme.typography.sectionTitle,
                    color = theme.primaryText,
                )
            }
            Spacer(modifier = Modifier.height(theme.spacing.sm))
            Text(
                text = error.message,
                style = theme.typography.body,
                color = theme.secondaryText,
            )
            Spacer(modifier = Modifier.height(theme.spacing.md))
            Button(
                onClick = onRetry,
                colors = ButtonDefaults.buttonColors(
                    containerColor = theme.accent,
                    contentColor = theme.onAccent,
                ),
            ) {
                Text(text = "重试")
            }
        }
    }
}
