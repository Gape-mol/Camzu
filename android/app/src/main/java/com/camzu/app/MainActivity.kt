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
import android.util.Log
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
import androidx.compose.foundation.Canvas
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
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.foundation.layout.offset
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
import com.camzu.app.data.StreamState
import com.camzu.app.ui.CamzuColors
import com.camzu.app.ui.CamzuTheme
import com.camzu.app.ui.CamzuThemeState
import com.camzu.app.ui.StepNumber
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
        CamzuThemeState.load(this)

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

private const val TAG = "CamzuMain"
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
    // Lo escribe StreamService: el servicio no tiene binder ni broadcast propio.
    val streaming by StreamState.streaming
    // Se incrementa al cambiar ajustes para reenlazar la vista previa de la cámara.
    var settingsVersion by remember { mutableStateOf(0) }
    var pendingUsb by remember { mutableStateOf(false) }
    // Pantalla «Conectar por USB» (instrucciones + ilustración) dentro de Inicio.
    var usbMode by remember { mutableStateOf(false) }

    fun startStream(hostValue: String, portValue: Int, tokenValue: ByteArray) {
        StreamService.start(context, hostValue.trim(), portValue, tokenValue)
        StreamState.onStart()
        page = PAGE_CAMERA
    }

    val scanLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.StartActivityForResult(),
    ) { result ->
        val uriText = result.data?.getStringExtra(QrScannerActivity.EXTRA_URI)
        Log.i(TAG, "QR result=${result.resultCode} uri=${uriText?.take(48)}")
        if (result.resultCode == Activity.RESULT_OK) {
            parsePairUri(uriText)?.let { (h, p, t) ->
                Log.i(TAG, "QR parseado: host=$h port=$p")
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
        if (StreamState.disconnectedByPeer.value) {
            PixText(
                "El PC se ha desconectado · escanea el QR para volver a conectar",
                size = 13.sp,
                color = CamzuColors.Ink,
                modifier = Modifier
                    .fillMaxWidth()
                    .background(CamzuColors.PinkLight)
                    .padding(horizontal = 20.dp, vertical = 8.dp),
            )
        }
        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            when (page) {
                PAGE_HOME -> if (usbMode) {
                    UsbPage(
                        streaming = streaming,
                        onScan = {
                            pendingUsb = true
                            scanLauncher.launch(Intent(context, QrScannerActivity::class.java))
                        },
                        onUseWifi = {
                            usbMode = false
                            pendingUsb = false
                        },
                    )
                } else {
                    HomePage(
                        cameraGranted = cameraGranted,
                        streaming = streaming,
                        onRequestPermission = onRequestPermission,
                        onScan = {
                            pendingUsb = false
                            scanLauncher.launch(Intent(context, QrScannerActivity::class.java))
                        },
                        onScanUsb = { usbMode = true },
                    )
                }
                PAGE_CAMERA -> CameraPage(
                    cameraGranted = cameraGranted,
                    streaming = streaming,
                    canStream = canStream,
                    settingsVersion = settingsVersion,
                    onStop = {
                        StreamService.stop(context)
                        StreamState.onStop()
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
                    controlledByPc = streaming,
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

/** Icono de app del tema activo (el gato con la laptop), usado como ilustración de Inicio. */
private fun heroIcon(): Int = when (CamzuThemeState.index) {
    1 -> R.drawable.app_icon_cherry
    2 -> R.drawable.app_icon_lemon
    else -> R.drawable.app_icon_teal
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
        modifier = Modifier.fillMaxSize().padding(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 16.dp),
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
            Column(
                modifier = Modifier.fillMaxSize().padding(horizontal = 20.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                Sprite(heroIcon(), 160.dp, 160.dp)
                Spacer(Modifier.height(12.dp))
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 12.dp)
                        .background(CamzuColors.App)
                        .border(3.dp, CamzuColors.Ink)
                        .padding(vertical = 12.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    PixText(
                        if (streaming) "¡Conectado a tu PC!" else "¡Hola! Conéctame a tu PC",
                        size = 20.sp,
                        weight = FontWeight.Medium,
                    )
                }
                Spacer(Modifier.height(12.dp))
                PixText(
                    "Usa tu cel como webcam y micrófono",
                    size = 16.sp,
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
            Sprite(R.drawable.wifi, 27.dp, 24.dp)
            PixText("Usa la misma red WiFi que tu PC", size = 16.sp, weight = FontWeight.Medium)
        }
    }
}

/** Dibuja una caja con borde interior (mismo criterio que los bordes del Figma). */
private fun DrawScope.pixelRect(
    x: Float, y: Float, w: Float, h: Float,
    fill: Color, border: Color = Color.Unspecified, borderWidth: Float = 0f,
) {
    if (borderWidth > 0f) {
        drawRect(border, Offset(x, y), Size(w, h))
        drawRect(fill, Offset(x + borderWidth, y + borderWidth), Size(w - 2 * borderWidth, h - 2 * borderWidth))
    } else {
        drawRect(fill, Offset(x, y), Size(w, h))
    }
}

/** Ilustración cel → cable → PC (302x150 dp). */
@Composable
private fun UsbIllustration() {
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .height(150.dp)
            .background(CamzuColors.TealSoft)
            .border(3.dp, CamzuColors.Ink),
    ) {
        Canvas(Modifier.fillMaxSize()) {
            val d = 1.dp.toPx()
            val ink = CamzuColors.Ink
            // Coordenadas del Figma relativas al recuadro de 302x150 (borde incluido).
            val ox = 0f
            val oy = 0f
            fun box(x: Int, y: Int, w: Int, h: Int, fill: Color, bw: Int = 0) =
                pixelRect(ox + x * d, oy + y * d, w * d, h * d, fill, ink, bw * d)
            // Teléfono
            box(28, 23, 54, 92, CamzuColors.Surface, 3)
            box(34, 35, 42, 66, CamzuColors.Teal)
            box(53, 27, 4, 4, ink)
            // Monitor
            box(177, 30, 101, 66, CamzuColors.Surface, 3)
            box(183, 36, 89, 54, CamzuColors.Night)
            box(224, 96, 8, 8, ink)
            box(212, 104, 32, 4, ink)
            // Cable en zig-zag
            val ys = intArrayOf(67, 67, 63, 63, 67, 67, 71, 71, 67, 67, 63, 63, 67, 67, 71, 71, 67, 67, 67)
            ys.forEachIndexed { index, y -> box(92 + index * 4, y, 4, 4, ink) }
            // Conectores amarillos
            box(82, 62, 10, 14, CamzuColors.Yellow, 2)
            box(167, 62, 10, 14, CamzuColors.Yellow, 2)
        }
        SilkText("TU CEL", size = 9.sp, color = CamzuColors.Soft, modifier = Modifier.offset(38.dp, 121.dp))
        SilkText("TU PC", size = 9.sp, color = CamzuColors.Soft, modifier = Modifier.offset(212.dp, 112.dp))
    }
}

@Composable
private fun UsbPage(
    streaming: Boolean,
    onScan: () -> Unit,
    onUseWifi: () -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(androidx.compose.foundation.rememberScrollState())
            .padding(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            PixText("Camzu", size = 32.sp, weight = FontWeight.Bold, color = CamzuColors.TealDark)
            Spacer(Modifier.weight(1f))
            Chip(
                if (streaming) "USB · CONECTADO" else "USB · ESPERANDO",
                if (streaming) CamzuColors.Teal else CamzuColors.Lavender,
            )
        }

        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(end = 6.dp, bottom = 6.dp)
                .pixelBox(shadow = 6.dp)
                .padding(17.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            UsbIllustration()
            PixText("Conecta el cable USB", size = 22.sp, weight = FontWeight.Bold)
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                listOf(
                    "Activa la depuración USB en tu cel",
                    "Conecta el cable y acepta el aviso",
                    "Toca «Escanear QR» y apunta al PC",
                ).forEachIndexed { index, text ->
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        StepNumber("${index + 1}", if (index == 2) CamzuColors.Danger else CamzuColors.Teal)
                        PixText(text, size = 15.sp)
                    }
                }
            }
        }

        PixelButton("Escanear QR", onClick = onScan, fill = CamzuColors.Teal, modifier = Modifier.fillMaxWidth().padding(end = 4.dp))
        PixelButton("Usar WiFi", onClick = onUseWifi, fill = CamzuColors.Surface, modifier = Modifier.fillMaxWidth().padding(end = 4.dp))

        Box(
            modifier = Modifier
                .fillMaxWidth()
                .padding(end = 4.dp, bottom = 4.dp)
                .pixelBox(fill = CamzuColors.PinkLight, shadow = 4.dp)
                .padding(horizontal = 16.dp, vertical = 12.dp),
        ) {
            PixText("Acepta «Depuración USB» en el aviso", size = 16.sp, weight = FontWeight.Medium)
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
                    Sprite(R.drawable.camera, 99.dp, 81.dp, tint = CamzuColors.Teal)
                    PixText(
                        if (streaming) "Tu cámara está en el aire" else "Toca Iniciar para transmitir",
                        size = 20.sp,
                        weight = FontWeight.Medium,
                        color = CamzuColors.Surface,
                        modifier = Modifier.padding(top = 16.dp),
                        align = TextAlign.Center,
                    )
                }
            }

            Column(
                modifier = Modifier.align(Alignment.TopEnd).padding(top = 66.dp, end = 4.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                SideButton(onClick = {
                    zoomIndex = (zoomIndex + 1) % 3
                    cameraHolder.value?.cameraControl?.setZoomRatio(listOf(1f, 2f, 3f)[zoomIndex])
                }) { SilkText("${zoomIndex + 1}X", size = 14.sp, bold = true) }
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
                fill = if (streaming) CamzuColors.Danger else CamzuColors.Teal,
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
                    18.dp,
                    16.dp,
                    Modifier.padding(end = 6.dp),
                )
            }
            PixText(
                "Puedes apagar la pantalla, sigue transmitiendo",
                size = 14.sp,
                color = CamzuColors.TealSoft,
                modifier = Modifier.padding(start = 2.dp),
            )
        }
    }
}

@Composable
private fun SideButton(onClick: () -> Unit, content: @Composable () -> Unit) {
    Box(
        modifier = Modifier
            .size(46.dp)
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
    if (uri.scheme != "camzu" || uri.host != "pair") {
        Log.i(TAG, "QR parse: scheme=${uri.scheme} host=${uri.host}")
        return null
    }
    if (uri.getQueryParameter("v") != "1") {
        Log.i(TAG, "QR parse: v=${uri.getQueryParameter("v")}")
        return null
    }
    val host = uri.getQueryParameter("host") ?: return null
    val port = uri.getQueryParameter("port")?.toIntOrNull() ?: return null
    val tokenText = uri.getQueryParameter("token") ?: return null
    Log.i(TAG, "QR parse: host=$host port=$port tokenLen=${tokenText.length}")
    // El QR del desktop usa base64url SIN padding (43 caracteres para 32 bytes).
    // Android no lo decodifica de forma fiable con NO_PADDING en decode: se
    // rellena hasta múltiplo de 4 y se usa URL_SAFE.
    val padded = tokenText + "=".repeat((4 - tokenText.length % 4) % 4)
    val bytes = runCatching {
        Base64.decode(padded, Base64.URL_SAFE or Base64.NO_WRAP)
    }.getOrNull().also {
        if (it == null) Log.i(TAG, "QR parse: base64 inválido")
    } ?: return null
    if (bytes.size != Protocol.TOKEN_LEN) {
        Log.i(TAG, "QR parse: tokenSize=${bytes.size}")
        return null
    }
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
