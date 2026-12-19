package com.abacus.data.platform

import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager

/**
 * Applies the theme-linked launcher icon by toggling three `<activity-alias>` entries.
 *
 * The desired theme is persisted immediately; the (potentially launcher-disruptive) component
 * switch is applied when the app moves to the background. The target alias is always enabled
 * before the others are disabled so the app never momentarily lacks a launcher entry.
 */
class AppIconSwitcher(
    context: Context,
    private val aliasByTheme: Map<String, String> = DEFAULT_ALIASES,
    private val defaultTheme: String = DEFAULT_THEME,
) {
    private val appContext: Context = context.applicationContext
    private val packageManager: PackageManager = appContext.packageManager
    private val prefs = appContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    fun setDesiredTheme(themeWireName: String) {
        val theme = if (themeWireName in aliasByTheme) themeWireName else defaultTheme
        prefs.edit().putString(KEY_DESIRED, theme).apply()
    }

    fun desiredTheme(): String = prefs.getString(KEY_DESIRED, null)?.takeIf { it in aliasByTheme } ?: defaultTheme

    /** Returns the single enabled alias' theme, or null if zero / more than one alias are enabled. */
    fun activeAliasTheme(): String? {
        val enabled = aliasByTheme.keys.filter(::isAliasEnabled)
        return enabled.singleOrNull()
    }

    fun enabledThemes(): List<String> = aliasByTheme.keys.filter(::isAliasEnabled)

    fun applyPendingIfNeeded() {
        val desired = desiredTheme()
        val enabled = enabledThemes()
        if (enabled.size == 1 && enabled.first() == desired) return
        setAlias(desired, enabled = true)
        for (theme in aliasByTheme.keys) {
            if (theme != desired) setAlias(theme, enabled = false)
        }
    }

    private fun isAliasEnabled(theme: String): Boolean {
        val component = component(theme)
        return when (packageManager.getComponentEnabledSetting(component)) {
            PackageManager.COMPONENT_ENABLED_STATE_ENABLED -> true
            PackageManager.COMPONENT_ENABLED_STATE_DISABLED -> false
            else -> theme == defaultTheme // manifest default
        }
    }

    private fun setAlias(theme: String, enabled: Boolean) {
        val state = if (enabled) {
            PackageManager.COMPONENT_ENABLED_STATE_ENABLED
        } else {
            PackageManager.COMPONENT_ENABLED_STATE_DISABLED
        }
        packageManager.setComponentEnabledSetting(component(theme), state, PackageManager.DONT_KILL_APP)
    }

    private fun component(theme: String): ComponentName =
        ComponentName(appContext.packageName, aliasByTheme.getValue(theme))

    companion object {
        const val PREFS_NAME: String = "abacus_icon_prefs"
        private const val KEY_DESIRED = "desired_theme"
        const val DEFAULT_THEME: String = "systemNative"

        val DEFAULT_ALIASES: Map<String, String> = linkedMapOf(
            "systemNative" to "com.abacus.app.android.MainActivityAliasSystem",
            "warmLedger" to "com.abacus.app.android.MainActivityAliasWarm",
            "darkData" to "com.abacus.app.android.MainActivityAliasDark",
        )
    }
}
