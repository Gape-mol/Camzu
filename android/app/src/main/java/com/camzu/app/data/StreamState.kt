package com.camzu.app.data

import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.State
import androidx.compose.runtime.mutableStateOf

/**
 * Estado de la transmisión compartido entre `StreamService` y la UI.
 * El servicio es un componente independiente y no tiene binder, así que este
 * singleton es el canal para que `MainActivity` refleje el cierre ordenado (o
 * por error) y los ajustes que imponga el desktop.
 */
object StreamState {
    private var _streaming: MutableState<Boolean> = mutableStateOf(false)
    private var _disconnectedByPeer: MutableState<Boolean> = mutableStateOf(false)
    private var _remoteControlled: MutableState<Boolean> = mutableStateOf(false)
    private var _width: MutableState<Int> = mutableStateOf(0)
    private var _height: MutableState<Int> = mutableStateOf(0)
    private var _fps: MutableState<Int> = mutableStateOf(0)
    private var _bitrate: MutableState<Int> = mutableStateOf(0)
    private var _camera: MutableState<String> = mutableStateOf("back")

    val streaming: State<Boolean> get() = _streaming
    val disconnectedByPeer: State<Boolean> get() = _disconnectedByPeer
    val remoteControlled: State<Boolean> get() = _remoteControlled
    val width: State<Int> get() = _width
    val height: State<Int> get() = _height
    val fps: State<Int> get() = _fps
    val bitrate: State<Int> get() = _bitrate
    val camera: State<String> get() = _camera

    /** Invalida el `postDelayed` de un `onStop` anterior si arranca otro stream antes. */
    private var generation = 0

    fun onStart() {
        generation++
        _streaming.value = true
        _disconnectedByPeer.value = false
        _remoteControlled.value = false
    }

    fun onRemoteConfig(width: Int, height: Int, fps: Int, bitrate: Int, front: Boolean) {
        _width.value = width
        _height.value = height
        _fps.value = fps
        _bitrate.value = bitrate
        _camera.value = if (front) "front" else "back"
        _remoteControlled.value = true
    }

    fun onStop(byPeer: Boolean = false) {
        _disconnectedByPeer.value = byPeer
        _remoteControlled.value = false
        // El servicio libera la cámara en el hilo principal justo después de
        // avisar. Si la UI enlaza la vista previa local en el mismo instante,
        // CameraX intenta abrir una cámara que aún está ocupada y sale negra.
        val stoppedGeneration = ++generation
        Handler(Looper.getMainLooper()).postDelayed(
            {
                // Sin esta comprobación, una reconexión rápida (menos de 500 ms)
                // quedaba marcada como «no transmitiendo» aunque estuviera activa.
                if (generation == stoppedGeneration) _streaming.value = false
            },
            500,
        )
    }
}
