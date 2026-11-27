package com.camzu.app

import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager

/**
 * El icono del launcher se elige con `activity-alias`: solo uno puede estar
 * habilitado. Se usa `DONT_KILL_APP` para no matar el proceso y, con él, el
 * `StreamService` si el usuario cambia el tema mientras transmite.
 */
object LauncherIcons {
    private val aliases = arrayOf(
        "com.camzu.app.MainTeal",
        "com.camzu.app.MainCherry",
        "com.camzu.app.MainLemon",
    )

    fun apply(context: Context, themeIndex: Int) {
        val selected = themeIndex.coerceIn(aliases.indices)
        val manager = context.packageManager
        aliases.forEachIndexed { index, alias ->
            val component = ComponentName(context.packageName, alias)
            val desired = if (index == selected) {
                PackageManager.COMPONENT_ENABLED_STATE_ENABLED
            } else {
                PackageManager.COMPONENT_ENABLED_STATE_DISABLED
            }
            // `DEFAULT` no es “desactivado”: el manifiesto habilita solo Teal.
            // Comparar contra ENABLED provocaría un cambio de componente en cada
            // arranque y puede recrear MainActivity (perdiendo resultados de
            // ActivityResult como el del escáner QR).
            val state = manager.getComponentEnabledSetting(component)
            val effectivelyEnabled = state == PackageManager.COMPONENT_ENABLED_STATE_ENABLED ||
                (state == PackageManager.COMPONENT_ENABLED_STATE_DEFAULT && index == DEFAULT_ALIAS)
            val wantEnabled = desired == PackageManager.COMPONENT_ENABLED_STATE_ENABLED
            if (effectivelyEnabled != wantEnabled) {
                manager.setComponentEnabledSetting(
                    component,
                    desired,
                    PackageManager.DONT_KILL_APP,
                )
            }
        }
    }

    private const val DEFAULT_ALIAS = 0
}
