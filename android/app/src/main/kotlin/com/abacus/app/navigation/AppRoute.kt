package com.abacus.app.navigation

import androidx.annotation.DrawableRes
import com.abacus.app.R

/**
 * Stable primary & secondary routes for Abacus.
 * P3 implements Overview, Ledger, Budgets, Categories and light placeholders for P4-P7 destinations.
 */
enum class AppRoute(
    val id: String,
    val title: String,
    @param:DrawableRes val iconRes: Int,
    val isPrimaryTab: Boolean,
) {
    OVERVIEW("overview", "总览", R.drawable.ic_nav_overview, isPrimaryTab = true),
    LEDGER("ledger", "账目流水", R.drawable.ic_nav_ledger, isPrimaryTab = true),
    BUDGETS("budgets", "预算", R.drawable.ic_nav_budgets, isPrimaryTab = true),
    STATISTICS("statistics", "统计", R.drawable.ic_nav_statistics, isPrimaryTab = true),
    CATEGORIES("categories", "分类", R.drawable.ic_nav_categories, isPrimaryTab = false),
    SAVINGS("savings", "储蓄", R.drawable.ic_nav_savings, isPrimaryTab = false),
    RECURRING("recurring", "周期支出", R.drawable.ic_nav_recurring, isPrimaryTab = false),
    TRASH("trash", "最近删除", R.drawable.ic_nav_trash, isPrimaryTab = false),
    SETTINGS("settings", "设置", R.drawable.ic_nav_settings, isPrimaryTab = false),
    ;

    companion object {
        val primaryTabs: List<AppRoute> = entries.filter { it.isPrimaryTab }
        val drawerRoutes: List<AppRoute> = entries.filter { !it.isPrimaryTab }
    }
}
