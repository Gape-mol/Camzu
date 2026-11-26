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
            if (manager.getComponentEnabledSetting(component) != desired) {
                manager.setComponentEnabledSetting(
                    component,
                    desired,
                    PackageManager.DONT_KILL_APP,
                )
            }
        }
    }
}
