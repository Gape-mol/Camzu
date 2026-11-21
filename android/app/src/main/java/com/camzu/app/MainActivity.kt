package com.camzu.app

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.util.Base64
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.Row
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.zIndex
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.camzu.app.data.Protocol
import com.camzu.app.data.SettingsStore
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import java.util.concurrent.Executors

class MainActivity : ComponentActivity() {

    override fun attachBaseContext(newBase: Context) {
        super.attachBaseContext(SettingsStore.withLocale(newBase))
    }

    override fun onResume() {
        super.onResume()
        if (SettingsStore.appliedLanguage != null && SettingsStore.appliedLanguage != SettingsStore.language(this)) {
            recreate()
        }
    }

    private val cameraGranted = mutableStateOf(false)
    // No se puede llamar a checkSelfPermission aquí: la Activity aún no tiene
    // contexto (no se ha ejecutado attachBaseContext). Se inicializa en onCreate.
    private val notificationsGranted = mutableStateOf(
        Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU,
    )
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
                        onSettings = {
                            startActivity(Intent(this, SettingsActivity::class.java))
                        },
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
    onSettings: () -> Unit,
) {
    val context = LocalContext.current
    var host by remember { mutableStateOf("") }
    var port by remember { mutableStateOf(Protocol.DEFAULT_PORT.toString()) }
    var token by remember { mutableStateOf("") }
    var streaming by remember { mutableStateOf(false) }
    val scanLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val uriText = result.data?.getStringExtra(QrScannerActivity.EXTRA_URI)
            parsePairUri(uriText)?.let { (scannedHost, scannedPort, scannedToken) ->
                host = scannedHost
                port = scannedPort.toString()
                token = scannedToken.joinToString("") { "%02x".format(it) }
            }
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
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(Color.White)
                    .zIndex(2f)
                    .padding(vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    stringResource(R.string.app_name),
                    style = MaterialTheme.typography.headlineMedium,
                    color = Color.Black,
                )
                Button(
                    onClick = onSettings,
                    colors = ButtonDefaults.buttonColors(containerColor = Color(0xFF6750A4)),
                ) {
                    Text(stringResource(R.string.settings), color = Color.White)
                }
            }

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
                        Text(stringResource(R.string.camera_permission))
                        Button(onClick = onRequestPermission) { Text(stringResource(R.string.grant_permission)) }
                    }
                }
            }

            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        stringResource(if (streaming) R.string.stream_active else R.string.preview_local),
                        style = MaterialTheme.typography.titleMedium,
                    )
                    Button(
                        onClick = {
                            scanLauncher.launch(Intent(context, QrScannerActivity::class.java))
                        },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(stringResource(R.string.scan_qr))
                    }
                    OutlinedTextField(
                        value = host,
                        onValueChange = { host = it },
                        label = { Text(stringResource(R.string.ip_pc)) },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = port,
                        onValueChange = { port = it },
                        label = { Text(stringResource(R.string.port)) },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = token,
                        onValueChange = { token = it },
                        label = { Text(stringResource(R.string.token_hex)) },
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
                        Text(stringResource(if (streaming) R.string.stop_stream else R.string.start_stream))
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
    val cameraHolder = remember { mutableStateOf<androidx.camera.core.Camera?>(null) }
    val previewView = remember {
        PreviewView(context).apply {
            implementationMode = PreviewView.ImplementationMode.COMPATIBLE
            scaleType = PreviewView.ScaleType.FILL_CENTER
            setOnTouchListener { view, event ->
                if (event.action == android.view.MotionEvent.ACTION_UP) {
                    val point = meteringPointFactory.createPoint(event.x, event.y)
                    cameraHolder.value?.cameraControl?.startFocusAndMetering(
                        androidx.camera.core.FocusMeteringAction.Builder(point).build(),
                    )
                    FocusController.focus(event.x / view.width, event.y / view.height)
                    view.performClick()
                }
                false
            }
        }
    }

    AndroidView(factory = { previewView }, modifier = modifier)

    DisposableEffect(lifecycleOwner) {
        val providerFuture = ProcessCameraProvider.getInstance(context)
        var cameraProvider: ProcessCameraProvider? = null
        providerFuture.addListener(
            {
                cameraProvider = providerFuture.get()
                val (width, height) = SettingsStore.resolution(context)
                val selector = if (SettingsStore.camera(context) == "front") {
                    CameraSelector.DEFAULT_FRONT_CAMERA
                } else {
                    CameraSelector.DEFAULT_BACK_CAMERA
                }
                val preview = Preview.Builder()
                    .setTargetRotation(previewView.display.rotation)
                    .build()
                    .also { useCase -> useCase.setSurfaceProvider(previewView.surfaceProvider) }
                val analysis = ImageAnalysis.Builder()
                    .setTargetResolution(android.util.Size(width, height))
                    .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                    .build()
                    .also { useCase -> useCase.setAnalyzer(executor) { image -> image.close() } }

                cameraProvider?.unbindAll()
                cameraHolder.value = cameraProvider?.bindToLifecycle(
                    lifecycleOwner,
                    selector,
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
