package com.abacus.app.theme

/**
 * Three switchable appearances sharing a single UI tree and layout tokens.
 */
enum class ThemeId(
    val wireName: String,
    val displayName: String,
    val subtitle: String,
) {
    SYSTEM_NATIVE(
        wireName = "systemNative",
        displayName = "系统原生简洁",
        subtitle = "清爽、中性 · 跟随系统浅色/深色",
    ),
    WARM_LEDGER(
        wireName = "warmLedger",
        displayName = "温暖记账本",
        subtitle = "米白、绿色 · 柔和个人化",
    ),
    DARK_DATA(
        wireName = "darkData",
        displayName = "深色数据面板",
        subtitle = "深色、高对比 · 夜间清晰",
    ),
    ;

    companion object {
        fun fromWireName(value: String?): ThemeId =
            entries.firstOrNull { it.wireName == value } ?: SYSTEM_NATIVE
    }
}
