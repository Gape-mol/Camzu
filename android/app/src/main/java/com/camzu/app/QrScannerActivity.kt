package com.camzu.app

import android.content.Context
import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.Image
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import com.camzu.app.data.SettingsStore
import com.camzu.app.ui.CamzuColors
import com.camzu.app.ui.CamzuTheme
import com.camzu.app.ui.Starfield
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
    preview: @Composable (Modifier) -> Unit,
) {
    var showManual by remember { mutableStateOf(false) }
    var code by remember { mutableStateOf("") }

    Box(modifier = Modifier.fillMaxSize()) {
        preview(Modifier.fillMaxSize())
        Starfield(Modifier.fillMaxSize())

        Column(modifier = Modifier.fillMaxSize().padding(20.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    "Escanear el QR",
                    style = MaterialTheme.typography.headlineSmall.copy(color = Color.White),
                )
                Spacer(Modifier.weight(1f))
                PixelButton("CANCELAR", CamzuColors.PinkLight, onClick = { onCancel() })
            }
            Text(
                "Apunta al código que aparece en tu PC",
                style = MaterialTheme.typography.bodyLarge.copy(color = CamzuColors.Teal),
                modifier = Modifier.padding(top = 6.dp),
            )

            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f)
                    .drawBehind {
                        val teal = CamzuColors.Teal
                        val w = size.width
                        val h = size.height
                        val inset = 40f
                        val len = 60f
                        listOf(
                            Offset(inset, inset) to Offset(inset + len, inset),
                            Offset(inset, inset) to Offset(inset, inset + len),
                            Offset(w - inset, inset) to Offset(w - inset - len, inset),
                            Offset(w - inset, inset) to Offset(w - inset, inset + len),
                            Offset(inset, h - inset) to Offset(inset + len, h - inset),
                            Offset(inset, h - inset) to Offset(inset, h - inset - len),
                            Offset(w - inset, h - inset) to Offset(w - inset - len, h - inset),
                            Offset(w - inset, h - inset) to Offset(w - inset, h - inset - len),
                        ).forEach { (a, b) -> drawLine(teal, a, b, 8f) }
                        drawLine(CamzuColors.Pink, Offset(inset, h / 2), Offset(w - inset, h / 2), 6f)
                    },
            )

            Row(verticalAlignment = Alignment.CenterVertically) {
                Image(
                    painter = painterResource(R.drawable.mochi_happy),
                    contentDescription = "Mochi",
                    modifier = Modifier.size(72.dp),
                )
                Text(
                    stringResource(R.string.qr_prompt),
                    color = Color.White,
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier
                        .background(CamzuColors.Surface)
                        .border(3.dp, CamzuColors.Ink)
                        .padding(10.dp)
                        .weight(1f),
                )
                PixelButton("LINTERNA", CamzuColors.Yellow, onClick = {}) {
                    // Linterna: se conectará en el siguiente hito.
                }
            }
            Spacer(Modifier.height(10.dp))
            PixelButton("Ingresar código a mano", CamzuColors.Surface, onClick = { showManual = true })
        }

        if (showManual) {
            AlertDialog(
                onDismissRequest = { showManual = false },
                containerColor = CamzuColors.Surface,
                title = { Text("Ingresar código", style = MaterialTheme.typography.titleMedium) },
                text = {
                    OutlinedTextField(
                        value = code,
                        onValueChange = { code = it },
                        label = { Text("camzu://pair?...") },
                        singleLine = true,
                    )
                },
                confirmButton = {
                    Button(onClick = {
                        showManual = false
                        onManual(code.trim())
                    }) { Text("Aceptar") }
                },
                dismissButton = {
                    Button(onClick = { showManual = false }) { Text("Cancelar") }
                },
            )
        }
    }
}

@Composable
private fun PixelButton(
    text: String,
    container: Color,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    content: (@Composable () -> Unit)? = null,
) {
    Button(
        onClick = onClick,
        modifier = modifier,
        shape = RoundedCornerShape(0.dp),
        colors = ButtonDefaults.buttonColors(containerColor = container, contentColor = CamzuColors.Ink),
        border = androidx.compose.foundation.BorderStroke(3.dp, CamzuColors.Ink),
    ) {
        if (content != null) content() else Text(text, style = MaterialTheme.typography.labelLarge)
    }
}
