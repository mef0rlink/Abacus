package com.abacus.app.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color

@Immutable
data class AbacusThemePalette(
    val id: ThemeId,
    val isDark: Boolean,
    val background: Color,
    val surface: Color,
    val elevatedSurface: Color,
    val navigationSurface: Color,
    val navigationSelection: Color,
    val primaryText: Color,
    val secondaryText: Color,
    val tertiaryText: Color,
    val accent: Color,
    val onAccent: Color,
    val income: Color,
    val expense: Color,
    val warning: Color,
    val divider: Color,
    val focusRing: Color,
    val chartSeries: List<Color>,
    val spacing: SpacingTokens = SpacingTokens.Standard,
    val radius: RadiusTokens = RadiusTokens.Standard,
    val layout: LayoutMetrics = LayoutMetrics.Standard,
    val typography: TypographyTokens = TypographyTokens.Standard,
)

object ThemeRegistry {
    val SystemNativeLight = AbacusThemePalette(
        id = ThemeId.SYSTEM_NATIVE,
        isDark = false,
        background = Color(0xFFF5F6F8),
        surface = Color(0xFFFFFFFF),
        elevatedSurface = Color(0xFFF0F2F5),
        navigationSurface = Color(0xFFFFFFFF),
        navigationSelection = Color(0x223478F6),
        primaryText = Color(0xFF171A1F),
        secondaryText = Color(0xFF525866),
        tertiaryText = Color(0xFF6B7280),
        accent = Color(0xFF3478F6),
        onAccent = Color(0xFFFFFFFF),
        income = Color(0xFF2F8C5A),
        expense = Color(0xFFD15151),
        warning = Color(0xFFF2A33A),
        divider = Color(0xFFDCDFE5),
        focusRing = Color(0xFF3478F6),
        chartSeries = listOf(Color(0xFF82ACFF), Color(0xFF3478F6)),
    )

    val SystemNativeDark = AbacusThemePalette(
        id = ThemeId.SYSTEM_NATIVE,
        isDark = true,
        background = Color(0xFF121417),
        surface = Color(0xFF1B1F24),
        elevatedSurface = Color(0xFF242930),
        navigationSurface = Color(0xFF181B20),
        navigationSelection = Color(0x335B9BFF),
        primaryText = Color(0xFFF1F4F8),
        secondaryText = Color(0xFFB1B8C4),
        tertiaryText = Color(0xFF8B93A1),
        accent = Color(0xFF5B9BFF),
        onAccent = Color(0xFF0A192F),
        income = Color(0xFF4CC38A),
        expense = Color(0xFFF27373),
        warning = Color(0xFFF5B642),
        divider = Color(0xFF2F3640),
        focusRing = Color(0xFF5B9BFF),
        chartSeries = listOf(Color(0xFF4D7EC9), Color(0xFF5B9BFF)),
    )

    val WarmLedger = AbacusThemePalette(
        id = ThemeId.WARM_LEDGER,
        isDark = false,
        background = Color(0xFFF7F1E6),
        surface = Color(0xFFFFFAF1),
        elevatedSurface = Color(0xFFFFFDF8),
        navigationSurface = Color(0xFFEBE2D1),
        navigationSelection = Color(0xFFD2E1D3),
        primaryText = Color(0xFF2C332C),
        secondaryText = Color(0xFF5E655B),
        tertiaryText = Color(0xFF7A7E77),
        accent = Color(0xFF2E6F56),
        onAccent = Color(0xFFFFFFFF),
        income = Color(0xFF2E6F56),
        expense = Color(0xFFB4574F),
        warning = Color(0xFFC98A2E),
        divider = Color(0xFFE0D9CB),
        focusRing = Color(0xFF2E6F56),
        chartSeries = listOf(Color(0xFF6F9D79), Color(0xFF2E6F56)),
    )

    val DarkData = AbacusThemePalette(
        id = ThemeId.DARK_DATA,
        isDark = true,
        background = Color(0xFF0E141B),
        surface = Color(0xFF182332),
        elevatedSurface = Color(0xFF1F2D40),
        navigationSurface = Color(0xFF131D2A),
        navigationSelection = Color(0xFF25433F),
        primaryText = Color(0xFFEEF4F8),
        secondaryText = Color(0xFFADB5C2),
        tertiaryText = Color(0xFF9CACBF),
        accent = Color(0xFF4FD1A5),
        onAccent = Color(0xFF08241C),
        income = Color(0xFF4FD1A5),
        expense = Color(0xFFF87171),
        warning = Color(0xFFFBBF24),
        divider = Color(0xFF2E3D52),
        focusRing = Color(0xFF4FD1A5),
        chartSeries = listOf(Color(0xFF3DA885), Color(0xFF4FD1A5)),
    )

    fun palette(id: ThemeId, systemDark: Boolean): AbacusThemePalette =
        when (id) {
            ThemeId.SYSTEM_NATIVE -> if (systemDark) SystemNativeDark else SystemNativeLight
            ThemeId.WARM_LEDGER -> WarmLedger
            ThemeId.DARK_DATA -> DarkData
        }
}

val LocalAbacusTheme = staticCompositionLocalOf { ThemeRegistry.SystemNativeLight }

@Composable
fun AbacusTheme(
    themeId: ThemeId,
    motionPolicy: MotionPolicy = rememberMotionPolicy(),
    systemDarkOverride: Boolean? = null,
    content: @Composable () -> Unit,
) {
    val systemDark = systemDarkOverride ?: isSystemInDarkTheme()
    val palette = ThemeRegistry.palette(id = themeId, systemDark = systemDark)
    val colorScheme = if (palette.isDark) {
        darkColorScheme(
            primary = palette.accent,
            onPrimary = palette.onAccent,
            primaryContainer = palette.navigationSelection,
            onPrimaryContainer = palette.primaryText,
            secondary = palette.income,
            onSecondary = palette.onAccent,
            secondaryContainer = palette.elevatedSurface,
            onSecondaryContainer = palette.primaryText,
            background = palette.background,
            onBackground = palette.primaryText,
            surface = palette.surface,
            onSurface = palette.primaryText,
            surfaceVariant = palette.elevatedSurface,
            onSurfaceVariant = palette.secondaryText,
            surfaceContainerLowest = palette.background,
            surfaceContainerLow = palette.surface,
            surfaceContainer = palette.surface,
            surfaceContainerHigh = palette.elevatedSurface,
            surfaceContainerHighest = palette.elevatedSurface,
            outline = palette.divider,
            outlineVariant = palette.divider,
            error = palette.expense,
            onError = Color.White,
        )
    } else {
        lightColorScheme(
            primary = palette.accent,
            onPrimary = palette.onAccent,
            primaryContainer = palette.navigationSelection,
            onPrimaryContainer = palette.primaryText,
            secondary = palette.income,
            onSecondary = palette.onAccent,
            secondaryContainer = palette.elevatedSurface,
            onSecondaryContainer = palette.primaryText,
            background = palette.background,
            onBackground = palette.primaryText,
            surface = palette.surface,
            onSurface = palette.primaryText,
            surfaceVariant = palette.elevatedSurface,
            onSurfaceVariant = palette.secondaryText,
            surfaceContainerLowest = palette.background,
            surfaceContainerLow = palette.surface,
            surfaceContainer = palette.surface,
            surfaceContainerHigh = palette.elevatedSurface,
            surfaceContainerHighest = palette.elevatedSurface,
            outline = palette.divider,
            outlineVariant = palette.divider,
            error = palette.expense,
            onError = Color.White,
        )
    }

    val m3Typography = Typography(
        headlineMedium = palette.typography.pageTitle,
        titleMedium = palette.typography.sectionTitle,
        titleSmall = palette.typography.cardTitle,
        bodyMedium = palette.typography.body,
        bodySmall = palette.typography.caption,
        labelMedium = palette.typography.formLabel,
    )

    CompositionLocalProvider(
        LocalAbacusTheme provides palette,
        LocalMotionPolicy provides motionPolicy,
    ) {
        MaterialTheme(
            colorScheme = colorScheme,
            typography = m3Typography,
            content = content,
        )
    }
}
