package dev.koine.android.data.storage

import android.content.Context

/**
 * Local UI preferences stored on the device.
 * Intentionally separate from session storage so preferences survive app restarts and logout.
 */
class AppSettingsStore(context: Context) {
    private val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    fun loadShowOfflineAgents(): Boolean = prefs.getBoolean(KEY_SHOW_OFFLINE_AGENTS, false)

    fun saveShowOfflineAgents(show: Boolean) {
        prefs.edit().putBoolean(KEY_SHOW_OFFLINE_AGENTS, show).apply()
    }

    companion object {
        private const val PREFS_NAME = "koine_app_settings"
        private const val KEY_SHOW_OFFLINE_AGENTS = "show_offline_agents"
    }
}
