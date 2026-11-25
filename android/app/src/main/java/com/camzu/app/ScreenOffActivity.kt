package com.camzu.app

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * Overlay negro para el ajuste «Pantalla apagada» (§3.1 del plan de rendimiento).
 * No usa `lockNow()`: basta con brillo 0 y una superficie negra para que en OLED
 * no se ilumine ningún píxel. El botón de encendido también apaga la pantalla y
 * el servicio sigue transmitiendo. Doble toque para volver a la app.
 */
class ScreenOffActivity : ComponentActivity() {

    private val exitReceiver = object : android.content.BroadcastReceiver() {
        override fun onReceive(context: android.content.Context, intent: Intent) {
            finish()
        }
    }

    override fun onStart() {
        super.onStart()
        androidx.core.content.ContextCompat.registerReceiver(
            this,
            exitReceiver,
            android.content.IntentFilter(ACTION_EXIT),
            androidx.core.content.ContextCompat.RECEIVER_NOT_EXPORTED,
        )
    }

    override fun onStop() {
        try {
            unregisterReceiver(exitReceiver)
        } catch (_: Exception) {
        }
        super.onStop()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.attributes = window.attributes.apply { screenBrightness = 0f }
        setContent {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(Color.Black)
                    .pointerInput(Unit) {
                        detectTapGestures(onDoubleTap = { finish() })
                    },
            ) {
                Text(
                    text = "Doble toque para volver",
                    color = Color.White.copy(alpha = 0.25f),
                    fontSize = 12.sp,
                    textAlign = TextAlign.Center,
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .padding(bottom = 32.dp),
                )
            }
        }
    }

    override fun onDestroy() {
        // Restaura el brillo del sistema; si el proceso muere, Android lo
        // restaura igualmente al destruir la ventana.
        window.attributes = window.attributes.apply { screenBrightness = -1f }
        super.onDestroy()
    }

    companion object {
        const val ACTION_EXIT = "com.camzu.app.EXIT_SCREEN_OFF"
    }
}
