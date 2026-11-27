package com.camzu.app.data

import android.content.Context
import java.util.Locale

/** Preferencias persistentes de la app y aplicación del idioma elegido. */
object SettingsStore {
    private const val PREFS = "camzu_settings"
    private const val RESOLUTION = "resolution"
    private const val FPS = "fps"
    private const val CAMERA = "camera"
    private const val BITRATE = "bitrate"
    private const val LANGUAGE = "language"
    private const val THEME = "theme"

    @Volatile
    var appliedLanguage: String? = null

    private fun prefs(context: Context) =
        context.getApplicationContext().getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    fun resolution(context: Context): Pair<Int, Int> {
        val value = prefs(context).getString(RESOLUTION, "1280x720") ?: "1280x720"
        val parts = value.split('x')
        return if (parts.size == 2) {
            val w = parts[0].toIntOrNull() ?: 1280
            val h = parts[1].toIntOrNull() ?: 720
            w to h
        } else {
            1280 to 720
        }
    }

    fun saveResolution(context: Context, width: Int, height: Int) {
        prefs(context).edit().putString(RESOLUTION, "${width}x${height}").apply()
    }

    fun fps(context: Context): Int = prefs(context).getInt(FPS, 30)

    fun saveFps(context: Context, fps: Int) {
        prefs(context).edit().putInt(FPS, fps).apply()
    }

    fun camera(context: Context): String = prefs(context).getString(CAMERA, "back") ?: "back"

    fun saveCamera(context: Context, value: String) {
        prefs(context).edit().putString(CAMERA, value).apply()
    }

    /** 0 = automático (lo decide el encoder); el resto es bitrate objetivo en bps. */
    fun bitrate(context: Context): Int = prefs(context).getInt(BITRATE, 0)

    fun saveBitrate(context: Context, value: Int) {
        prefs(context).edit().putInt(BITRATE, value).apply()
    }

    fun flag(context: Context, key: String, default: Boolean): Boolean =
        prefs(context).getBoolean(key, default)

    fun saveFlag(context: Context, key: String, value: Boolean) {
        prefs(context).edit().putBoolean(key, value).apply()
    }

    fun language(context: Context): String = prefs(context).getString(LANGUAGE, "es") ?: "es"

    fun saveLanguage(context: Context, value: String) {
        prefs(context).edit().putString(LANGUAGE, value).apply()
    }

    /** Tema de color: 0 Teal · 1 Cherry · 2 Lemon. */
    fun theme(context: Context): Int = prefs(context).getInt(THEME, 0)

    fun saveTheme(context: Context, value: Int) {
        prefs(context).edit().putInt(THEME, value).apply()
    }

    /** Devuelve un contexto con el locale elegido por el usuario. */
    fun withLocale(context: Context): Context {
        val language = language(context)
        appliedLanguage = language
        val locale = Locale(language)
        Locale.setDefault(locale)
        val configuration = context.resources.configuration
        configuration.setLocale(locale)
        return context.createConfigurationContext(configuration)
    }
}
