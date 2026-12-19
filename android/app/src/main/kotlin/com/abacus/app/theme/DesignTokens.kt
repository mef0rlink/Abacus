package com.abacus.app.theme

import androidx.compose.runtime.Immutable
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Immutable
data class SpacingTokens(
    val xxs: Dp = 2.dp,
    val xs: Dp = 4.dp,
    val sm: Dp = 8.dp,
    val md: Dp = 12.dp,
    val lg: Dp = 16.dp,
    val xl: Dp = 24.dp,
    val xxl: Dp = 32.dp,
) {
    companion object {
        val Standard = SpacingTokens()
    }
}

@Immutable
data class RadiusTokens(
    val sm: Dp = 8.dp,
    val md: Dp = 12.dp,
    val lg: Dp = 16.dp,
    val pill: Dp = 999.dp,
) {
    companion object {
        val Standard = RadiusTokens()
    }
}

@Immutable
data class LayoutMetrics(
    val compactBreakpoint: Dp = 600.dp,
    val contentMaxWidth: Dp = 900.dp,
    val pagePadding: Dp = 16.dp,
    val cardPadding: Dp = 16.dp,
    val cardSpacing: Dp = 12.dp,
    val chartHeight: Dp = 164.dp,
    val progressBarHeight: Dp = 8.dp,
    val minTouchTarget: Dp = 44.dp,
) {
    companion object {
        val Standard = LayoutMetrics()
    }
}

/**
 * Shared typography scale across all three themes so switching theme never alters layout metrics.
 */
@Immutable
data class TypographyTokens(
    val pageTitle: TextStyle = TextStyle(
        fontSize = 24.sp,
        lineHeight = 30.sp,
        fontWeight = FontWeight.Bold,
    ),
    val pageSubtitle: TextStyle = TextStyle(
        fontSize = 13.sp,
        lineHeight = 18.sp,
    ),
    val sectionTitle: TextStyle = TextStyle(
        fontSize = 16.sp,
        lineHeight = 22.sp,
        fontWeight = FontWeight.SemiBold,
    ),
    val cardTitle: TextStyle = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.SemiBold,
    ),
    val body: TextStyle = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
    ),
    val caption: TextStyle = TextStyle(
        fontSize = 12.sp,
        lineHeight = 16.sp,
    ),
    val amountLarge: TextStyle = TextStyle(
        fontSize = 26.sp,
        lineHeight = 32.sp,
        fontWeight = FontWeight.Bold,
        fontFeatureSettings = "tnum",
    ),
    val amountMedium: TextStyle = TextStyle(
        fontSize = 18.sp,
        lineHeight = 24.sp,
        fontWeight = FontWeight.SemiBold,
        fontFeatureSettings = "tnum",
    ),
    val formLabel: TextStyle = TextStyle(
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.Medium,
    ),
    val formField: TextStyle = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
    ),
) {
    companion object {
        val Standard = TypographyTokens()
    }
}
