package com.camzu.app

/** Puente entre la vista previa (UI) y la cámara del servicio de transmisión. */
object FocusController {
    private const val TAG = "CamzuFocus"

    @Volatile
    private var focusAction: ((Float, Float) -> Unit)? = null

    fun register(action: (Float, Float) -> Unit) {
        focusAction = action
    }

    fun unregister() {
        focusAction = null
    }

    /** Coordenadas normalizadas 0..1 dentro de la vista previa. */
    fun focus(normalizedX: Float, normalizedY: Float) {
        val action = focusAction
        if (action == null) {
            android.util.Log.d(TAG, "toque recibido pero la cámara del servicio no está activa")
            return
        }
        action(normalizedX.coerceIn(0f, 1f), normalizedY.coerceIn(0f, 1f))
    }
}
