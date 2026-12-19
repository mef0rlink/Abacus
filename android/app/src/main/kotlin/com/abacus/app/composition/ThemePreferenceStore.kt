package com.abacus.app.composition

import android.content.Context
import com.abacus.app.theme.ThemeId

interface ThemePreferenceStore {
    fun loadTheme(): ThemeId
    fun saveTheme(themeId: ThemeId)
}

class SharedPrefsThemePreferenceStore(
    context: Context,
) : ThemePreferenceStore {
    private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    override fun loadTheme(): ThemeId =
        ThemeId.fromWireName(prefs.getString(KEY_THEME_ID, null))

    override fun saveTheme(themeId: ThemeId) {
        prefs.edit().putString(KEY_THEME_ID, themeId.wireName).apply()
    }

    private companion object {
        const val PREFS_NAME = "abacus_ui_prefs"
        const val KEY_THEME_ID = "theme_id"
    }
}

class InMemoryThemePreferenceStore(
    initial: ThemeId = ThemeId.SYSTEM_NATIVE,
) : ThemePreferenceStore {
    private var current: ThemeId = initial

    override fun loadTheme(): ThemeId = current

    override fun saveTheme(themeId: ThemeId) {
        current = themeId
    }
}
