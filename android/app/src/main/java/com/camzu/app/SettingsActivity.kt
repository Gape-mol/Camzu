package com.camzu.app

import android.content.Context
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import com.camzu.app.data.SettingsStore
import com.camzu.app.ui.CamzuTheme

class SettingsActivity : ComponentActivity() {

    override fun attachBaseContext(newBase: Context) {
        super.attachBaseContext(SettingsStore.withLocale(newBase))
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val (initialWidth, initialHeight) = SettingsStore.resolution(this)
        val initialFps = SettingsStore.fps(this)
        val initialCamera = SettingsStore.camera(this)
        val initialLanguage = SettingsStore.language(this)
        val sizes = supportedResolutions(this)
        val fpsValues = supportedFps(this)

        setContent {
            CamzuTheme {
                Surface(modifier = Modifier.fillMaxSize(), color = com.camzu.app.ui.CamzuColors.App) {
                    SettingsScreen(
                        sizes = sizes,
                        fpsValues = fpsValues,
                        currentSize = initialWidth to initialHeight,
                        currentFps = initialFps,
                        currentCamera = initialCamera,
                        currentLanguage = initialLanguage,
                        version = appVersion(),
                        onSave = { w, h, fps, camera, language ->
                            SettingsStore.saveResolution(this, w, h)
                            SettingsStore.saveFps(this, fps)
                            SettingsStore.saveCamera(this, camera)
                            SettingsStore.saveLanguage(this, language)
                            finish()
                        },
                        onBack = { finish() },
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

    private fun supportedResolutions(context: Context): List<Pair<Int, Int>> {
        val manager = context.getSystemService(CameraManager::class.java) ?: return defaults
        val id = manager.cameraIdList.firstOrNull() ?: return defaults
        val characteristics = manager.getCameraCharacteristics(id)
        val map = characteristics.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
        val values = map?.getOutputSizes(ImageFormat.YUV_420_888)
            ?.map { it.width to it.height }
            ?.filter { (w, h) -> w >= 640 && h >= 480 }
            ?.distinct()
            ?.sortedBy { (w, h) -> w * h }
        return if (values.isNullOrEmpty()) defaults else values
    }

    private fun supportedFps(context: Context): List<Int> {
        val manager = context.getSystemService(CameraManager::class.java) ?: return listOf(30)
        val id = manager.cameraIdList.firstOrNull() ?: return listOf(30)
        val characteristics = manager.getCameraCharacteristics(id)
        val ranges = characteristics.get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES)
            ?.map { it.upper }
            ?.filter { it >= 15 }
            ?.distinct()
            ?.sorted()
        return if (ranges.isNullOrEmpty()) listOf(30) else ranges
    }

    private companion object {
        val defaults = listOf(640 to 480, 1280 to 720, 1920 to 1080)
    }
}

@Composable
private fun SettingsScreen(
    sizes: List<Pair<Int, Int>>,
    fpsValues: List<Int>,
    currentSize: Pair<Int, Int>,
    currentFps: Int,
    currentCamera: String,
    currentLanguage: String,
    version: String,
    onSave: (Int, Int, Int, String, String) -> Unit,
    onBack: () -> Unit,
) {
    var size by remember { mutableStateOf(currentSize) }
    var fps by remember { mutableStateOf(currentFps) }
    var camera by remember { mutableStateOf(currentCamera) }
    var language by remember { mutableStateOf(currentLanguage) }

    Scaffold { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(16.dp)
                .verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Text(stringResource(R.string.settings), style = MaterialTheme.typography.headlineMedium)

            SectionTitle(stringResource(R.string.resolution))
            if (sizes.size <= 6) {
                sizes.forEach { option ->
                    ChoiceButton(
                        text = "${option.first}×${option.second}",
                        selected = option == size,
                        onClick = { size = option },
                    )
                }
            } else {
                Text("${size.first}×${size.second}", style = MaterialTheme.typography.bodyLarge)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(onClick = {
                        val index = sizes.indexOf(size)
                        if (index > 0) size = sizes[index - 1]
                    }) { Text("−") }
                    Button(onClick = {
                        val index = sizes.indexOf(size)
                        if (index < sizes.size - 1) size = sizes[index + 1]
                    }) { Text("+") }
                }
            }

            SectionTitle(stringResource(R.string.fps))
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                fpsValues.forEach { value ->
                    ChoiceButton(
                        text = "$value",
                        selected = value == fps,
                        onClick = { fps = value },
                    )
                }
            }

            SectionTitle(stringResource(R.string.camera))
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                ChoiceButton(
                    text = stringResource(R.string.camera_back),
                    selected = camera == "back",
                    onClick = { camera = "back" },
                )
                ChoiceButton(
                    text = stringResource(R.string.camera_front),
                    selected = camera == "front",
                    onClick = { camera = "front" },
                )
            }

            SectionTitle(stringResource(R.string.language))
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf("es" to "Español", "en" to "English", "pt" to "Português").forEach { (code, label) ->
                    ChoiceButton(
                        text = label,
                        selected = language == code,
                        onClick = { language = code },
                    )
                }
            }

            SectionTitle(stringResource(R.string.app_info))
            Text(stringResource(R.string.app_description), style = MaterialTheme.typography.bodyMedium)
            Text("${stringResource(R.string.version)}: $version", style = MaterialTheme.typography.bodySmall)
            Text(stringResource(R.string.focus_hint), style = MaterialTheme.typography.bodySmall)

            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Button(onClick = onBack, modifier = Modifier.weight(1f)) {
                    Text(stringResource(R.string.back))
                }
                Button(
                    onClick = { onSave(size.first, size.second, fps, camera, language) },
                    modifier = Modifier.weight(1f),
                ) {
                    Text(stringResource(R.string.saved))
                }
            }
        }
    }
}

@Composable
private fun SectionTitle(text: String) {
    Text(text, style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(top = 4.dp))
}

@Composable
private fun ChoiceButton(text: String, selected: Boolean, onClick: () -> Unit) {
    Button(
        onClick = onClick,
        colors = if (selected) {
            ButtonDefaults.buttonColors()
        } else {
            ButtonDefaults.buttonColors(
                containerColor = MaterialTheme.colorScheme.surfaceVariant,
                contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        },
    ) {
        Text(text)
    }
}
