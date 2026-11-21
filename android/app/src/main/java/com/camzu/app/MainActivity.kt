package com.camzu.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.util.Base64
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.camzu.app.data.Protocol
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import com.google.zxing.integration.android.IntentIntegrator
import com.google.zxing.integration.android.IntentResult
import java.util.concurrent.Executors

@Suppress("DEPRECATION") // IntentIntegrator usa startActivityForResult (ZXing 4.3).
class MainActivity : ComponentActivity() {

    private val cameraGranted = mutableStateOf(false)
    // No se puede llamar a checkSelfPermission aquí: la Activity aún no tiene
    // contexto (no se ha ejecutado attachBaseContext). Se inicializa en onCreate.
    private val notificationsGranted = mutableStateOf(
        Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU,
    )
    private val scanned = mutableStateOf<PairConnection?>(null)

    private val qrIntegrator by lazy {
        IntentIntegrator(this).apply {
            setDesiredBarcodeFormats(IntentIntegrator.QR_CODE)
            setPrompt("Apunta al QR que muestra Camzu en el PC")
            setBeepEnabled(false)
            setOrientationLocked(true)
        }
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        val result: IntentResult? = IntentIntegrator.parseActivityResult(requestCode, resultCode, data)
        if (result != null) {
            scanned.value = parsePairUri(result.contents)
        } else {
            @Suppress("DEPRECATION")
            super.onActivityResult(requestCode, resultCode, data)
        }
    }

    private val requestCameraPermission =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            cameraGranted.value = granted
        }

    private val requestNotificationPermission =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            notificationsGranted.value = granted
        }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        notificationsGranted.value = Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            ContextCompat.checkSelfPermission(
                this,
                Manifest.permission.POST_NOTIFICATIONS,
            ) == PackageManager.PERMISSION_GRANTED

        cameraGranted.value = ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.CAMERA,
        ) == PackageManager.PERMISSION_GRANTED

        if (!cameraGranted.value) {
            requestCameraPermission.launch(Manifest.permission.CAMERA)
        }
        if (!notificationsGranted.value) {
            requestNotificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
        }

        setContent {
            MaterialTheme {
                Surface(modifier = Modifier.fillMaxSize()) {
                    CamzuScreen(
                        cameraGranted = cameraGranted.value,
                        onRequestPermission = {
                            requestCameraPermission.launch(Manifest.permission.CAMERA)
                        },
                        scanned = scanned.value,
                        onScannedConsumed = { scanned.value = null },
                        onScan = { qrIntegrator.initiateScan() },
                    )
                }
            }
        }
    }
}

@Composable
private fun CamzuScreen(
    cameraGranted: Boolean,
    onRequestPermission: () -> Unit,
    scanned: PairConnection?,
    onScannedConsumed: () -> Unit,
    onScan: () -> Unit,
) {
    val context = LocalContext.current
    var host by remember { mutableStateOf("") }
    var port by remember { mutableStateOf(Protocol.DEFAULT_PORT.toString()) }
    var token by remember { mutableStateOf("") }
    var streaming by remember { mutableStateOf(false) }

    LaunchedEffect(scanned) {
        if (scanned != null) {
            host = scanned.host
            port = scanned.port.toString()
            token = scanned.token.joinToString("") { "%02x".format(it) }
            onScannedConsumed()
        }
    }

    val parsedPort = port.toIntOrNull()
    val parsedToken = remember(token) { parseHexToken(token) }
    val canStream = cameraGranted && host.isNotBlank() && parsedPort != null && parsedToken != null

    Scaffold { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text("Camzu", style = MaterialTheme.typography.headlineMedium)

            Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth(),
            ) {
                if (cameraGranted) {
                    CameraPreview(modifier = Modifier.fillMaxSize())
                } else {
                    Column(
                        modifier = Modifier.fillMaxSize(),
                        verticalArrangement = Arrangement.Center,
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        Text("Camzu necesita acceso a la cámara.")
                        Button(onClick = onRequestPermission) { Text("Conceder permiso") }
                    }
                }
            }

            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        if (streaming) "Transmitiendo al computador" else "Vista previa local",
                        style = MaterialTheme.typography.titleMedium,
                    )
                    Button(
                        onClick = onScan,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text("Escanear QR del PC")
                    }
                    OutlinedTextField(
                        value = host,
                        onValueChange = { host = it },
                        label = { Text("IP del PC") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = port,
                        onValueChange = { port = it },
                        label = { Text("Puerto") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = token,
                        onValueChange = { token = it },
                        label = { Text("Token (hex)") },
                        singleLine = true,
                        visualTransformation = PasswordVisualTransformation(),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Button(
                        onClick = {
                            val bytes = parsedToken
                            val portNumber = parsedPort
                            if (streaming) {
                                StreamService.stop(context)
                                streaming = false
                            } else if (bytes != null && portNumber != null) {
                                StreamService.start(context, host.trim(), portNumber, bytes)
                                streaming = true
                            }
                        },
                        enabled = streaming || canStream,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(if (streaming) "Detener transmisión" else "Iniciar transmisión")
                    }
                }
            }
        }
    }
}

@Composable
private fun CameraPreview(modifier: Modifier = Modifier) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val executor = remember { Executors.newSingleThreadExecutor() }
    val previewView = remember {
        PreviewView(context).apply {
            implementationMode = PreviewView.ImplementationMode.COMPATIBLE
            scaleType = PreviewView.ScaleType.FILL_CENTER
        }
    }

    AndroidView(factory = { previewView }, modifier = modifier)

    DisposableEffect(lifecycleOwner) {
        val providerFuture = ProcessCameraProvider.getInstance(context)
        var cameraProvider: ProcessCameraProvider? = null
        providerFuture.addListener(
            {
                cameraProvider = providerFuture.get()
                val preview = Preview.Builder().build().also { useCase ->
                    useCase.setSurfaceProvider(previewView.surfaceProvider)
                }
                // Preparado para el encoder: el análisis entrega YUV_420_888.
                val analysis = ImageAnalysis.Builder()
                    .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                    .build()
                    .also { useCase ->
                        useCase.setAnalyzer(executor) { image -> image.close() }
                    }

                cameraProvider?.unbindAll()
                cameraProvider?.bindToLifecycle(
                    lifecycleOwner,
                    CameraSelector.DEFAULT_BACK_CAMERA,
                    preview,
                    analysis,
                )
            },
            ContextCompat.getMainExecutor(context),
        )

        onDispose {
            cameraProvider?.unbindAll()
            executor.shutdown()
        }
    }
}

private data class PairConnection(val host: String, val port: Int, val token: ByteArray)

private fun parsePairUri(text: String?): PairConnection? {
    if (text.isNullOrBlank()) return null
    val uri = runCatching { Uri.parse(text) }.getOrNull() ?: return null
    if (uri.scheme != "camzu" || uri.host != "pair") return null
    if (uri.getQueryParameter("v") != "1") return null
    val host = uri.getQueryParameter("host") ?: return null
    val port = uri.getQueryParameter("port")?.toIntOrNull() ?: return null
    val tokenText = uri.getQueryParameter("token") ?: return null
    val bytes = runCatching {
        Base64.decode(tokenText, Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP)
    }.getOrNull() ?: return null
    if (bytes.size != Protocol.TOKEN_LEN) return null
    return PairConnection(host, port, bytes)
}

private fun parseHexToken(text: String): ByteArray? {
    if (text.length != Protocol.TOKEN_LEN * 2) return null
    val result = ByteArray(Protocol.TOKEN_LEN)
    for (index in result.indices) {
        val byte = text.substring(index * 2, index * 2 + 2).toIntOrNull(16) ?: return null
        result[index] = byte.toByte()
    }
    return result
}
