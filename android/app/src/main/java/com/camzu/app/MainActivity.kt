package com.camzu.app

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.BatteryManager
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
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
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
import com.camzu.app.ui.Chip
import com.camzu.app.ui.NavEntry
import com.camzu.app.ui.PixText
import com.camzu.app.ui.PixelButton
import com.camzu.app.ui.PixelNavBar
import com.camzu.app.ui.PixelToggle
import com.camzu.app.ui.SettingsPage
import com.camzu.app.ui.SilkText
import com.camzu.app.ui.Sprite
import com.camzu.app.ui.Starfield
import com.camzu.app.ui.pixelBox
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
                        appVersion = appVersion(),
                        context = this,
                    )
                }
            }
        }
    }

    private fun appVersion(): String = try {
        @Suppress("DEPRECATION")
        packageManager.getPackageInfo(packageName, 0).versionName ?: "—"
    } catch (_: PackageManager.NameNotFoundException) {
        "—"
    }
}

private const val PAGE_HOME = 0
private const val PAGE_CAMERA = 1
private const val PAGE_SETTINGS = 2

@Composable
private fun CamzuApp(
    cameraGranted: Boolean,
    onRequestPermission: () -> Unit,
    appVersion: String,
    context: Context,
) {
    var page by remember { mutableStateOf(PAGE_HOME) }
    var host by remember { mutableStateOf("") }
    var port by remember { mutableStateOf(Protocol.DEFAULT_PORT.toString()) }
    var token by remember { mutableStateOf("") }
    var streaming by remember { mutableStateOf(false) }
    // Se incrementa al cambiar ajustes para reenlazar la vista previa de la cámara.
    var settingsVersion by remember { mutableStateOf(0) }
    var pendingUsb by remember { mutableStateOf(false) }

    fun startStream(hostValue: String, portValue: Int, tokenValue: ByteArray) {
        StreamService.start(context, hostValue.trim(), portValue, tokenValue)
        streaming = true
        page = PAGE_CAMERA
    }

    val scanLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val uriText = result.data?.getStringExtra(QrScannerActivity.EXTRA_URI)
            parsePairUri(uriText)?.let { (h, p, t) ->
                // Por USB el PC se alcanza a través de `adb reverse`, es decir, localhost.
                host = if (pendingUsb) "127.0.0.1" else h
                port = p.toString()
                token = t.joinToString("") { "%02x".format(it) }
                if (cameraGranted) startStream(host, p, t)
            }
        }
    }

    val parsedPort = port.toIntOrNull()
    val parsedToken = remember(token) { parseHexToken(token) }
    val canStream = cameraGranted && host.isNotBlank() && parsedPort != null && parsedToken != null

    Column(modifier = Modifier.fillMaxSize().background(CamzuColors.App).systemBarsPadding()) {
        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            when (page) {
                PAGE_HOME -> HomePage(
                    cameraGranted = cameraGranted,
                    streaming = streaming,
                    onRequestPermission = onRequestPermission,
                    onScan = {
                        pendingUsb = false
                        scanLauncher.launch(Intent(context, QrScannerActivity::class.java))
                    },
                    onScanUsb = {
                        pendingUsb = true
                        scanLauncher.launch(Intent(context, QrScannerActivity::class.java))
                    },
                )
                PAGE_CAMERA -> CameraPage(
                    cameraGranted = cameraGranted,
                    streaming = streaming,
                    canStream = canStream,
                    settingsVersion = settingsVersion,
                    onStop = {
                        StreamService.stop(context)
                        streaming = false
                    },
                    onStart = {
                        val bytes = parsedToken
                        val number = parsedPort
                        if (bytes != null && number != null) startStream(host, number, bytes)
                    },
                    onOpenSettings = { page = PAGE_SETTINGS },
                )
                else -> SettingsPage(
                    version = appVersion,
                    onChanged = { settingsVersion++ },
                    onLanguageChanged = { (context as? Activity)?.recreate() },
                )
            }
        }
        PixelNavBar(
            items = listOf(
                NavEntry(R.drawable.paw, 33.dp, "INICIO", page == PAGE_HOME),
                NavEntry(R.drawable.camera, 33.dp, "CÁMARA", page == PAGE_CAMERA),
                NavEntry(R.drawable.gear, 27.dp, "AJUSTES", page == PAGE_SETTINGS),
            ),
            onSelect = { page = it },
        )
    }
}

@Composable
private fun HomePage(
    cameraGranted: Boolean,
    streaming: Boolean,
    onRequestPermission: () -> Unit,
    onScan: () -> Unit,
    onScanUsb: () -> Unit,
) {
    Column(
        modifier = Modifier.fillMaxSize().padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            PixText("Camzu", size = 32.sp, weight = FontWeight.Bold, color = CamzuColors.TealDark)
            Spacer(Modifier.weight(1f))
            Chip(
                if (streaming) "CONECTADO" else "DESCONECTADO",
                if (streaming) CamzuColors.Teal else CamzuColors.Lavender,
            )
        }

        Box(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .padding(end = 6.dp, bottom = 6.dp)
                .pixelBox(shadow = 6.dp),
        ) {
            Sprite(R.drawable.heart, 36.dp, 32.dp, Modifier.align(Alignment.TopStart).padding(12.dp))
            Sprite(R.drawable.note, 36.dp, 32.dp, Modifier.align(Alignment.TopEnd).padding(12.dp))
            Column(
                modifier = Modifier.fillMaxSize().padding(horizontal = 20.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                Box {
                    Sprite(
                        if (streaming) R.drawable.mochi_happy else R.drawable.mochi_sleepy,
                        208.dp,
                        135.dp,
                    )
                    Sprite(R.drawable.star, 28.dp, 24.dp, Modifier.align(Alignment.CenterEnd))
                }
                Spacer(Modifier.height(20.dp))
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(CamzuColors.TealSoft)
                        .border(3.dp, CamzuColors.Ink)
                        .padding(vertical = 12.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    PixText("¡Hola! Conéctame a tu PC", size = 18.sp, weight = FontWeight.Medium)
                }
                Spacer(Modifier.height(14.dp))
                PixText(
                    "Usa tu cel como webcam y micrófono",
                    size = 14.sp,
                    color = CamzuColors.Soft,
                    align = TextAlign.Center,
                )
            }
        }

        if (!cameraGranted) {
            PixelButton(
                "Conceder permiso",
                onClick = onRequestPermission,
                fill = CamzuColors.Yellow,
                modifier = Modifier.fillMaxWidth().padding(end = 4.dp),
            )
        }
        PixelButton("Escanear QR", onClick = onScan, fill = CamzuColors.Teal, modifier = Modifier.fillMaxWidth().padding(end = 4.dp))
        PixelButton(
            "Conectar por USB",
            onClick = onScanUsb,
            fill = CamzuColors.Surface,
            modifier = Modifier.fillMaxWidth().padding(end = 4.dp),
        )

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(end = 4.dp, bottom = 4.dp)
                .pixelBox(fill = CamzuColors.PinkLight, shadow = 4.dp)
                .padding(horizontal = 16.dp, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Sprite(R.drawable.wifi, 24.dp, 21.dp)
            PixText("Usa la misma red WiFi que tu PC", size = 14.sp)
        }
    }
}

@Composable
private fun CameraPage(
    cameraGranted: Boolean,
    streaming: Boolean,
    canStream: Boolean,
    settingsVersion: Int,
    onStop: () -> Unit,
    onStart: () -> Unit,
    onOpenSettings: () -> Unit,
) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val executor = remember { Executors.newSingleThreadExecutor() }
    val cameraHolder = remember { mutableStateOf<androidx.camera.core.Camera?>(null) }
    var zoomIndex by remember { mutableStateOf(0) }
    var torchOn by remember { mutableStateOf(false) }
    var micOn by remember { mutableStateOf(SettingsStore.flag(context, "mic", true)) }
    val battery = remember(streaming) { batteryHearts(context) }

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

    // Mientras se transmite, la cámara es del servicio: aquí solo hay vista previa local si no se transmite.
    val localPreview = cameraGranted && !streaming
    DisposableEffect(lifecycleOwner, localPreview, settingsVersion) {
        var provider: ProcessCameraProvider? = null
        val future = ProcessCameraProvider.getInstance(context)
        if (localPreview) {
            future.addListener(
                {
                    try {
                        provider = future.get()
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
                        provider?.unbindAll()
                        cameraHolder.value = provider?.bindToLifecycle(lifecycleOwner, selector, preview, analysis)
                        zoomIndex = 0
                        torchOn = false
                    } catch (_: Exception) {
                    }
                },
                ContextCompat.getMainExecutor(context),
            )
        }
        onDispose {
            if (localPreview) {
                try {
                    provider?.unbindAll()
                } catch (_: Exception) {
                }
            }
            cameraHolder.value = null
        }
    }

    val (resW, resH) = SettingsStore.resolution(context)
    val fps = SettingsStore.fps(context)

    Column(
        modifier = Modifier.fillMaxSize().background(CamzuColors.Night).padding(horizontal = 20.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Chip(if (streaming) "EN VIVO" else "LISTO", CamzuColors.PinkLight)
            Chip("— MS", CamzuColors.Teal)
            Chip("${if (resH >= 1080) "1080P" else "${resH}P"}·$fps", CamzuColors.Yellow)
        }

        Box(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .background(CamzuColors.Night)
                .border(4.dp, CamzuColors.Teal),
        ) {
            if (localPreview) AndroidView(factory = { previewView }, modifier = Modifier.fillMaxSize().padding(4.dp))
            if (!localPreview) {
                Starfield(Modifier.fillMaxSize(), animated = !streaming)
                Column(
                    modifier = Modifier.align(Alignment.Center),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Sprite(R.drawable.mochi_idle, 208.dp, 135.dp)
                    PixText(
                        if (streaming) "Tu cámara está en el aire" else "Toca Iniciar para transmitir",
                        size = 16.sp,
                        color = CamzuColors.Surface,
                        modifier = Modifier.padding(top = 16.dp),
                        align = TextAlign.Center,
                    )
                }
            }

            Column(
                modifier = Modifier.align(Alignment.TopEnd).padding(top = 14.dp, end = 12.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                SideButton(onClick = {
                    zoomIndex = (zoomIndex + 1) % 3
                    cameraHolder.value?.cameraControl?.setZoomRatio(listOf(1f, 2f, 3f)[zoomIndex])
                }) { SilkText("${zoomIndex + 1}X", size = 12.sp, bold = true) }
                SideButton(onClick = {
                    torchOn = !torchOn
                    cameraHolder.value?.cameraControl?.enableTorch(torchOn)
                }) { Sprite(R.drawable.bolt, 21.dp, 27.dp) }
                SideButton(onClick = onOpenSettings) { Sprite(R.drawable.tune, 24.dp, 21.dp) }
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth().padding(end = 4.dp, bottom = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            PixelButton(
                text = if (streaming) "Detener" else "Iniciar",
                onClick = if (streaming) onStop else onStart,
                fill = if (streaming) CamzuColors.Pink else CamzuColors.Teal,
                enabled = streaming || canStream,
                modifier = Modifier.weight(1f),
                height = 55.dp,
            )
            Row(
                modifier = Modifier
                    .height(55.dp)
                    .width(111.dp)
                    .pixelBox(shadow = 4.dp)
                    .padding(horizontal = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Sprite(R.drawable.mic, 15.dp, 24.dp)
                PixelToggle(micOn, { micOn = it; SettingsStore.saveFlag(context, "mic", it) }, Modifier.width(56.dp))
            }
        }

        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            repeat(5) { index ->
                Sprite(
                    if (index < battery) R.drawable.heart else R.drawable.empty_heart,
                    22.dp,
                    19.dp,
                )
            }
            PixText(
                "Puedes apagar la pantalla, sigue transmitiendo",
                size = 13.sp,
                color = CamzuColors.TealSoft,
                modifier = Modifier.padding(start = 8.dp),
            )
        }
    }
}

@Composable
private fun SideButton(onClick: () -> Unit, content: @Composable () -> Unit) {
    Box(
        modifier = Modifier
            .size(40.dp)
            .background(CamzuColors.Surface)
            .border(3.dp, CamzuColors.Ink)
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) { content() }
}

/** Nivel de batería del teléfono en corazones (0..5). */
private fun batteryHearts(context: Context): Int {
    val manager = context.getSystemService(Context.BATTERY_SERVICE) as? BatteryManager ?: return 5
    val level = manager.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY)
    return if (level in 0..100) ((level + 19) / 20).coerceIn(0, 5) else 5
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
