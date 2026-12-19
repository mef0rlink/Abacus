package com.abacus.core.application

/**
 * Well-known fund pool identifiers shared between the application layer and SQL storage.
 */
object LedgerPoolIds {
    const val SAVINGS: String = "pool-savings"
    const val UNALLOCATED: String = "pool-unallocated"

    fun budgetPool(budgetId: String): String = "pool-budget-$budgetId"
}

/**
 * Frozen preset category descriptor matching architecture §6.1.
 */
data class PresetCategory(
    val id: String,
    val name: String,
    val icon: String,
    val order: Int,
)

/**
 * The 10 preset categories in canonical display order.
 */
object LedgerPresetCategories {
    val all: List<PresetCategory> = listOf(
        PresetCategory(id = "cat-preset-food", name = "餐饮", icon = "fork.knife", order = 0),
        PresetCategory(id = "cat-preset-transport", name = "交通", icon = "tram.fill", order = 1),
        PresetCategory(id = "cat-preset-shopping", name = "购物", icon = "bag.fill", order = 2),
        PresetCategory(id = "cat-preset-housing", name = "住房", icon = "house.fill", order = 3),
        PresetCategory(id = "cat-preset-entertainment", name = "娱乐", icon = "gamecontroller.fill", order = 4),
        PresetCategory(id = "cat-preset-medical", name = "医疗", icon = "cross.case.fill", order = 5),
        PresetCategory(id = "cat-preset-education", name = "教育", icon = "book.fill", order = 6),
        PresetCategory(id = "cat-preset-travel", name = "旅行", icon = "airplane", order = 7),
        PresetCategory(id = "cat-preset-subscription", name = "订阅", icon = "arrow.triangle.2.circlepath", order = 8),
        PresetCategory(id = "cat-preset-other", name = "其他", icon = "ellipsis.circle", order = 9),
    )

    private val orderById: Map<String, Int> = all.associate { it.id to it.order }

    fun rank(id: String): Int = orderById[id] ?: Int.MAX_VALUE
}
