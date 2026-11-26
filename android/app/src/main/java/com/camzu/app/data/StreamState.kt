package com.camzu.app.data

import androidx.compose.runtime.MutableState
import androidx.compose.runtime.State
import androidx.compose.runtime.mutableStateOf

/**
 * Estado de la transmisión compartido entre `StreamService` y la UI.
 * El servicio es un componente independiente y no tiene binder, así que este
 * singleton es el canal para que `MainActivity` refleje el cierre ordenado (o
 * por error) sin consultar al servicio.
 */
object StreamState {
    private var _streaming: MutableState<Boolean> = mutableStateOf(false)
    private var _disconnectedByPeer: MutableState<Boolean> = mutableStateOf(false)

    val streaming: State<Boolean> get() = _streaming
    val disconnectedByPeer: State<Boolean> get() = _disconnectedByPeer

    fun onStart() {
        _streaming.value = true
        _disconnectedByPeer.value = false
    }

    fun onStop(byPeer: Boolean = false) {
        _streaming.value = false
        _disconnectedByPeer.value = byPeer
    }
}
