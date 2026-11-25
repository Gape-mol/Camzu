package com.camzu.app

import android.content.Context
import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import com.camzu.app.data.SettingsStore
import com.camzu.app.ui.CamzuColors
import com.camzu.app.ui.CamzuTheme
import com.camzu.app.ui.ChipButton
import com.camzu.app.ui.PixText
import com.camzu.app.ui.PixelButton
import com.camzu.app.ui.Pixelify
import com.camzu.app.ui.Sprite
import com.camzu.app.ui.Starfield
import com.camzu.app.ui.pixelBox
import com.google.zxing.BarcodeFormat
import com.journeyapps.barcodescanner.BarcodeView
import com.journeyapps.barcodescanner.DefaultDecoderFactory

/** Escáner propio con estética pixel: vertical, esquinas y línea rosa. */
class QrScannerActivity : ComponentActivity() {

    private lateinit var barcodeView: BarcodeView

    override fun attachBaseContext(newBase: Context) {
        super.attachBaseContext(SettingsStore.withLocale(newBase))
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        barcodeView = BarcodeView(this).apply {
            decoderFactory = DefaultDecoderFactory(listOf(BarcodeFormat.QR_CODE))
            decodeSingle { result ->
                val text = result?.text
                if (!text.isNullOrBlank()) returnResult(text)
            }
        }

        setContent {
            CamzuTheme {
                Surface(modifier = Modifier.fillMaxSize(), color = CamzuColors.Night) {
                    ScannerScreen(
                        onCancel = { finish() },
                        onManual = { code -> returnResult(code) },
                        onTorch = { on -> barcodeView.setTorch(on) },
                        preview = { modifier -> AndroidView(factory = { barcodeView }, modifier = modifier) },
                    )
                }
            }
        }
    }

    private fun returnResult(value: String) {
        setResult(RESULT_OK, Intent().putExtra(EXTRA_URI, value))
        finish()
    }

    override fun onResume() {
        super.onResume()
        barcodeView.resume()
    }

    override fun onPause() {
        barcodeView.pause()
        super.onPause()
    }

    companion object {
        const val EXTRA_URI = "pair_uri"
    }
}

@Composable
private fun ScannerScreen(
    onCancel: () -> Unit,
    onManual: (String) -> Unit,
    onTorch: (Boolean) -> Unit,
    preview: @Composable (Modifier) -> Unit,
) {
    var showManual by remember { mutableStateOf(false) }
    var code by remember { mutableStateOf("") }
    var torch by remember { mutableStateOf(false) }

    val scan = rememberInfiniteTransition(label = "scan-line")
    val linePosition by scan.animateFloat(
        initialValue = 0.12f,
        targetValue = 0.88f,
        animationSpec = infiniteRepeatable(tween(1800, easing = LinearEasing), RepeatMode.Reverse),
        label = "scan-position",
    )

    Box(modifier = Modifier.fillMaxSize()) {
        preview(Modifier.fillMaxSize())
        // Velo oscuro para que el texto y el marco se lean sobre la cámara.
        Box(Modifier.fillMaxSize().background(CamzuColors.Night.copy(alpha = 0.55f)))
        Starfield(Modifier.fillMaxSize())

        Column(modifier = Modifier.fillMaxSize().systemBarsPadding().padding(20.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                PixText("Escanea el QR", size = 26.sp, weight = FontWeight.Bold, color = CamzuColors.Surface)
                Spacer(Modifier.weight(1f))
                ChipButton("CANCELAR", CamzuColors.PinkLight, onClick = onCancel)
            }
            PixText(
                "Apunta al código que aparece en tu PC",
                size = 16.sp,
                color = CamzuColors.Teal,
                modifier = Modifier.padding(top = 8.dp),
            )

            // Marco de escaneo: esquinas verde azulado y línea rosa que sube y baja.
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f)
                    .drawBehind {
                        val frame = minOf(size.width, size.height, 270.dp.toPx())
                        val left = (size.width - frame) / 2f
                        val top = (size.height - frame) / 2f
                        val right = left + frame
                        val bottom = top + frame
                        val len = 44.dp.toPx()
                        val thick = 6.dp.toPx()
                        val teal = CamzuColors.Teal
                        fun bar(x: Float, y: Float, w: Float, h: Float) =
                            drawRect(teal, Offset(x, y), androidx.compose.ui.geometry.Size(w, h))
                        // arriba-izquierda
                        bar(left, top, len, thick); bar(left, top, thick, len)
                        // arriba-derecha
                        bar(right - len, top, len, thick); bar(right - thick, top, thick, len)
                        // abajo-izquierda
                        bar(left, bottom - thick, len, thick); bar(left, bottom - len, thick, len)
                        // abajo-derecha
                        bar(right - len, bottom - thick, len, thick); bar(right - thick, bottom - len, thick, len)
                        val y = top + frame * linePosition
                        drawRect(
                            CamzuColors.Pink,
                            Offset(left + 8.dp.toPx(), y - 3.dp.toPx()),
                            androidx.compose.ui.geometry.Size(frame - 16.dp.toPx(), 6.dp.toPx()),
                        )
                    },
            )

            Row(verticalAlignment = Alignment.CenterVertically) {
                Sprite(R.drawable.mochi_happy, 88.dp, 57.dp)
                Box(
                    modifier = Modifier
                        .padding(start = 10.dp)
                        .background(CamzuColors.Surface)
                        .border(3.dp, CamzuColors.Ink)
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                ) { PixText("¡Casi!", size = 16.sp, weight = FontWeight.Medium) }
                Spacer(Modifier.weight(1f))
                ChipButton("LINTERNA", CamzuColors.Yellow, onClick = {
                    torch = !torch
                    onTorch(torch)
                })
            }
            Spacer(Modifier.height(14.dp))
            PixelButton(
                "Ingresar código a mano",
                onClick = { showManual = true },
                fill = CamzuColors.Surface,
                modifier = Modifier.fillMaxWidth(),
                textSize = 18.sp,
            )
        }

        if (showManual) {
            Dialog(onDismissRequest = { showManual = false }) {
                Column(
                    modifier = Modifier
                        .padding(end = 6.dp, bottom = 6.dp)
                        .pixelBox(shadow = 6.dp)
                        .padding(20.dp),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    PixText("Ingresar código", size = 22.sp, weight = FontWeight.Bold)
                    PixText("Pega el enlace camzu://pair?… de tu PC", size = 14.sp, color = CamzuColors.Soft)
                    BasicTextField(
                        value = code,
                        onValueChange = { code = it },
                        singleLine = true,
                        textStyle = TextStyle(fontFamily = Pixelify, fontSize = 16.sp, color = CamzuColors.Ink),
                        cursorBrush = SolidColor(CamzuColors.Ink),
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(CamzuColors.TealSoft)
                            .border(2.dp, CamzuColors.Ink)
                            .padding(12.dp),
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        PixelButton(
                            "Cancelar",
                            onClick = { showManual = false },
                            fill = CamzuColors.Surface,
                            modifier = Modifier.weight(1f),
                            height = 48.dp,
                            textSize = 16.sp,
                        )
                        PixelButton(
                            "Aceptar",
                            onClick = {
                                showManual = false
                                onManual(code.trim())
                            },
                            fill = CamzuColors.Teal,
                            modifier = Modifier.weight(1f),
                            height = 48.dp,
                            textSize = 16.sp,
                        )
                    }
                }
            }
        }
    }
}
