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
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.FocusMeteringAction
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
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
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.camzu.app.data.Protocol
import com.camzu.app.data.SettingsStore
import com.camzu.app.ui.CamzuColors
import com.camzu.app.ui.CamzuTheme
import com.camzu.app.ui.Starfield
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

        if (!cameraGranted.value) requestCameraPermission.launch(Manifest.permission.CAMERA)
        if (!notificationsGranted.value) requestNotificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)

        setContent {
            CamzuTheme {
                Surface(modifier = Modifier.fillMaxSize(), color = CamzuColors.App) {
                    CamzuApp(
                        cameraGranted = cameraGranted.value,
                        onRequestPermission = {
                            requestCameraPermission.launch(Manifest.permission.CAMERA)
                        },
                        onOpenSettings = {
                            startActivity(Intent(this, SettingsActivity::class.java))
                        },
                        context = this,
                    )
                }
            }
        }
    }
}

@Composable
private fun CamzuApp(
    cameraGranted: Boolean,
    onRequestPermission: () -> Unit,
    onOpenSettings: () -> Unit,
    context: Context,
) {
    var page by remember { mutableStateOf(0) }
    var host by remember { mutableStateOf("") }
    var port by remember { mutableStateOf(Protocol.DEFAULT_PORT.toString()) }
    var token by remember { mutableStateOf("") }
    var streaming by remember { mutableStateOf(false) }

    val scanLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val uriText = result.data?.getStringExtra(QrScannerActivity.EXTRA_URI)
            parsePairUri(uriText)?.let { (h, p, t) ->
                host = h
                port = p.toString()
                token = t.joinToString("") { "%02x".format(it) }
            }
        }
    }

    val parsedPort = port.toIntOrNull()
    val parsedToken = remember(token) { parseHexToken(token) }
    val canStream = cameraGranted && host.isNotBlank() && parsedPort != null && parsedToken != null

    Scaffold(
        containerColor = CamzuColors.App,
        bottomBar = {
            NavigationBar(containerColor = CamzuColors.Surface) {
                NavigationBarItem(
                    selected = page == 0,
                    onClick = { page = 0 },
                    icon = { Pictogram(R.drawable.paw) },
                    label = { Text("INICIO", style = MaterialTheme.typography.labelLarge) },
                )
                NavigationBarItem(
                    selected = page == 1,
                    onClick = { page = 1 },
                    icon = { Pictogram(R.drawable.camera) },
                    label = { Text("CÁMARA", style = MaterialTheme.typography.labelLarge) },
                )
                NavigationBarItem(
                    selected = false,
                    onClick = onOpenSettings,
                    icon = { Pictogram(R.drawable.gear) },
                    label = { Text("AJUSTES", style = MaterialTheme.typography.labelLarge) },
                )
            }
        },
    ) { padding ->
        Box(modifier = Modifier.fillMaxSize().padding(padding)) {
            when (page) {
                0 -> HomePage(
                    cameraGranted = cameraGranted,
                    onRequestPermission = onRequestPermission,
                    host = host,
                    onHostChange = { host = it },
                    port = port,
                    onPortChange = { port = it },
                    token = token,
                    onTokenChange = { token = it },
                    streaming = streaming,
                    canStream = canStream,
                    onScan = {
                        scanLauncher.launch(Intent(context, QrScannerActivity::class.java))
                    },
                    onStart = {
                        val bytes = parsedToken
                        val number = parsedPort
                        if (bytes != null && number != null) {
                            StreamService.start(context, host.trim(), number, bytes)
                            streaming = true
                            page = 1
                        }
                    },
                )
                1 -> CameraPage(
                    cameraGranted = cameraGranted,
                    streaming = streaming,
                    onStop = {
                        StreamService.stop(context)
                        streaming = false
                    },
                    onStart = {
                        val bytes = parsedToken
                        val number = parsedPort
                        if (bytes != null && number != null) {
                            StreamService.start(context, host.trim(), number, bytes)
                            streaming = true
                        }
                    },
                )
            }
        }
    }
}

@Composable
private fun Pictogram(res: Int, tint: Color = CamzuColors.Ink) {
    Image(
        painter = painterResource(res),
        contentDescription = null,
        modifier = Modifier.size(27.dp),
    )
}

@Composable
private fun HomePage(
    cameraGranted: Boolean,
    onRequestPermission: () -> Unit,
    host: String,
    onHostChange: (String) -> Unit,
    port: String,
    onPortChange: (String) -> Unit,
    token: String,
    onTokenChange: (String) -> Unit,
    streaming: Boolean,
    canStream: Boolean,
    onScan: () -> Unit,
    onStart: () -> Unit,
) {
    Column(
        modifier = Modifier.fillMaxSize().padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                "Camzu",
                style = MaterialTheme.typography.headlineMedium.copy(color = CamzuColors.TealDark),
            )
            Spacer(Modifier.weight(1f))
            StatusChip(if (streaming) "CONECTADO" else "DESCONECTADO")
        }

        PixelCard(modifier = Modifier.fillMaxWidth().weight(1f)) {
            Column(
                modifier = Modifier.fillMaxSize().padding(20.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                Image(
                    painter = painterResource(R.drawable.mochi_idle),
                    contentDescription = "Mochi",
                    modifier = Modifier.size(180.dp),
                )
                PixelBox(Modifier.fillMaxWidth()) {
                    Text(
                        "¡Hola! Conéctame a tu PC",
                        style = MaterialTheme.typography.bodyLarge,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                    )
                }
                Spacer(Modifier.height(8.dp))
                Text(
                    "Usa tu cel como webcam y micrófono",
                    style = MaterialTheme.typography.bodyMedium.copy(color = CamzuColors.Soft),
                )
            }
        }

        PixelButton("Escanear QR", primary = true, onClick = onScan)

        if (!cameraGranted) {
            PixelButton(stringResource(R.string.grant_permission), primary = false, onClick = onRequestPermission)
        } else {
            OutlinedTextField(
                value = host,
                onValueChange = onHostChange,
                label = { Text("IP del PC") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = port,
                    onValueChange = onPortChange,
                    label = { Text("Puerto") },
                    singleLine = true,
                    modifier = Modifier.weight(0.4f),
                )
                OutlinedTextField(
                    value = token,
                    onValueChange = onTokenChange,
                    label = { Text("Token (hex)") },
                    singleLine = true,
                    visualTransformation = PasswordVisualTransformation(),
                    modifier = Modifier.weight(0.6f),
                )
            }
            PixelButton("Iniciar transmisión", primary = false, enabled = canStream, onClick = onStart)
        }

        PixelBox(Modifier.fillMaxWidth().background(CamzuColors.PinkLight)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Pictogram(R.drawable.wifi)
                Text(
                    "Usa la misma red WiFi que tu PC",
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.padding(12.dp),
                )
            }
        }
    }
}

@Composable
private fun CameraPage(
    cameraGranted: Boolean,
    streaming: Boolean,
    onStop: () -> Unit,
    onStart: () -> Unit,
) {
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
                        FocusMeteringAction.Builder(point).build(),
                    )
                    FocusController.focus(event.x / view.width, event.y / view.height)
                    view.performClick()
                }
                false
            }
        }
    }

    Box(modifier = Modifier.fillMaxSize().background(CamzuColors.Night)) {
        if (cameraGranted) AndroidView(factory = { previewView }, modifier = Modifier.fillMaxSize())
        Starfield(Modifier.fillMaxSize())

        DisposableEffect(lifecycleOwner) {
            val future = ProcessCameraProvider.getInstance(context)
            future.addListener(
                {
                    try {
                        val provider = future.get()
                        val (width, height) = SettingsStore.resolution(context)
                        val selector = if (SettingsStore.camera(context) == "front") {
                            CameraSelector.DEFAULT_FRONT_CAMERA
                        } else {
                            CameraSelector.DEFAULT_BACK_CAMERA
                        }
                        val preview = Preview.Builder().build().also { it.setSurfaceProvider(previewView.surfaceProvider) }
                        val analysis = ImageAnalysis.Builder()
                            .setTargetResolution(android.util.Size(width, height))
                            .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                            .build()
                            .also { it.setAnalyzer(executor) { image -> image.close() } }
                        provider.unbindAll()
                        cameraHolder.value = provider.bindToLifecycle(lifecycleOwner, selector, preview, analysis)
                    } catch (_: Exception) {
                    }
                },
                ContextCompat.getMainExecutor(context),
            )
            onDispose {
                try {
                    ProcessCameraProvider.getInstance(context).get().unbindAll()
                } catch (_: Exception) {
                }
                executor.shutdown()
            }
        }

        Column(modifier = Modifier.fillMaxSize().padding(16.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Chip(if (streaming) "EN VIVO" else "LISTO", CamzuColors.PinkLight)
                Chip("— ms", CamzuColors.Lavender)
                Chip("1280×720 · 30", CamzuColors.Yellow)
            }
            Spacer(Modifier.weight(1f))
            if (!streaming) {
                Image(
                    painter = painterResource(R.drawable.mochi_idle),
                    contentDescription = "Mochi",
                    modifier = Modifier.align(Alignment.CenterHorizontally).size(180.dp),
                )
                Text(
                    "Tu cámara está en el aire",
                    color = Color.White,
                    style = MaterialTheme.typography.bodyLarge,
                    modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
                    textAlign = TextAlign.Center,
                )
            }
            Spacer(Modifier.weight(1f))
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                PixelButton(
                    text = if (streaming) "Detener" else "Iniciar",
                    primary = streaming,
                    container = if (streaming) CamzuColors.Pink else CamzuColors.Teal,
                    onClick = if (streaming) onStop else onStart,
                    modifier = Modifier.weight(1f),
                )
                PixelBox(Modifier.size(64.dp)) {
                    Image(
                        painter = painterResource(R.drawable.mic),
                        contentDescription = "Micrófono",
                        modifier = Modifier.align(Alignment.Center).size(28.dp),
                    )
                }
            }
            Spacer(Modifier.height(8.dp))
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                repeat(5) { Pictogram(R.drawable.heart, CamzuColors.Pink) }
                Text(
                    "Puedes apagar la pantalla, sigue transmitiendo",
                    color = Color.White,
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.padding(start = 8.dp),
                )
            }
        }
    }
}

@Composable
private fun StatusChip(text: String) {
    Box(
        modifier = Modifier
            .border(2.dp, CamzuColors.Ink)
            .background(CamzuColors.PinkLight)
            .padding(horizontal = 10.dp, vertical = 6.dp),
    ) {
        Text(text, style = MaterialTheme.typography.labelLarge)
    }
}

@Composable
private fun Chip(text: String, color: Color) {
    Box(
        modifier = Modifier
            .border(2.dp, CamzuColors.Ink)
            .background(color)
            .padding(horizontal = 10.dp, vertical = 6.dp),
    ) {
        Text(text, style = MaterialTheme.typography.labelLarge)
    }
}

@Composable
private fun PixelCard(
    modifier: Modifier = Modifier,
    content: @Composable androidx.compose.foundation.layout.BoxScope.() -> Unit,
) {
    Box(modifier = modifier) {
        Box(
            Modifier
                .matchParentSize()
                .offset(6.dp, 6.dp)
                .background(CamzuColors.Ink),
        )
        Box(
            Modifier
                .matchParentSize()
                .background(CamzuColors.Surface)
                .border(3.dp, CamzuColors.Ink),
            content = content,
        )
    }
}

@Composable
private fun PixelBox(
    modifier: Modifier = Modifier,
    content: @Composable androidx.compose.foundation.layout.BoxScope.() -> Unit,
) {
    Box(modifier.border(3.dp, CamzuColors.Ink).background(CamzuColors.Surface), content = content)
}

@Composable
private fun PixelButton(
    text: String,
    primary: Boolean,
    onClick: () -> Unit,
    enabled: Boolean = true,
    container: Color = if (primary) CamzuColors.Teal else CamzuColors.Surface,
    modifier: Modifier = Modifier,
) {
    Button(
        onClick = onClick,
        enabled = enabled,
        modifier = modifier.fillMaxWidth().shadow(4.dp, RoundedCornerShape(0.dp)).offset(y = (-1).dp),
        shape = RoundedCornerShape(0.dp),
        colors = ButtonDefaults.buttonColors(
            containerColor = container,
            contentColor = CamzuColors.Ink,
            disabledContainerColor = CamzuColors.Surface,
            disabledContentColor = CamzuColors.Soft,
        ),
        border = androidx.compose.foundation.BorderStroke(3.dp, CamzuColors.Ink),
    ) {
        Text(text, style = MaterialTheme.typography.titleMedium)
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
