package com.camzu.app.ui

import android.content.Context
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraManager
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.camzu.app.R
import com.camzu.app.data.SettingsStore

/** Resoluciones del diseño (720p / 1080p) que el dispositivo realmente soporta. */
fun supportedPresets(context: Context): List<Pair<Pair<Int, Int>, String>> {
    val all = listOf((1280 to 720) to "720p", (1920 to 1080) to "1080p")
    val manager = context.getSystemService(CameraManager::class.java) ?: return all
    return try {
        val id = manager.cameraIdList.firstOrNull() ?: return all
        val map = manager.getCameraCharacteristics(id)
            .get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
        val sizes = map?.getOutputSizes(ImageFormat.YUV_420_888)?.map { it.width to it.height }.orEmpty()
        all.filter { it.first in sizes }.ifEmpty { all.take(1) }
    } catch (_: Exception) {
        all
    }
}

/** FPS del diseño (30 / 60) que el dispositivo soporta. */
fun supportedFpsOptions(context: Context): List<Int> {
    val manager = context.getSystemService(CameraManager::class.java) ?: return listOf(30)
    return try {
        val id = manager.cameraIdList.firstOrNull() ?: return listOf(30)
        val uppers = manager.getCameraCharacteristics(id)
            .get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES)
            ?.map { it.upper }.orEmpty()
        listOf(30, 60).filter { it in uppers }.ifEmpty { listOf(30) }
    } catch (_: Exception) {
        listOf(30)
    }
}

@Composable
fun SettingsPage(version: String, onChanged: () -> Unit, onLanguageChanged: () -> Unit) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val presets = remember { supportedPresets(context) }
    val fpsOptions = remember { supportedFpsOptions(context) }

    var size by remember { mutableStateOf(SettingsStore.resolution(context)) }
    var fps by remember { mutableStateOf(SettingsStore.fps(context)) }
    var camera by remember { mutableStateOf(SettingsStore.camera(context)) }
    var language by remember { mutableStateOf(SettingsStore.language(context)) }
    var mic by remember { mutableStateOf(SettingsStore.flag(context, "mic", true)) }
    var noise by remember { mutableStateOf(SettingsStore.flag(context, "noise_reduction", true)) }
    var screenOff by remember { mutableStateOf(SettingsStore.flag(context, "screen_off", false)) }
    var thermal by remember { mutableStateOf(SettingsStore.flag(context, "thermal_downgrade", false)) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 20.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            PixText("Ajustes", size = 34.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f))
            Sprite(R.drawable.mochi_happy, 80.dp, 52.dp)
        }

        SettingsCard(R.drawable.camera, 22, 18, "Video") {
            SettingRow("Resolución") {
                Segmented(presets.map { it.first to it.second }, size, {
                    size = it
                    SettingsStore.saveResolution(context, it.first, it.second)
                    onChanged()
                })
            }
            SettingRow("FPS") {
                Segmented(fpsOptions.map { it to "$it" }, fps, {
                    fps = it
                    SettingsStore.saveFps(context, it)
                    onChanged()
                })
            }
            SettingRow("Lente") {
                Segmented(listOf("back" to "Trasera", "front" to "Frontal"), camera, {
                    camera = it
                    SettingsStore.saveCamera(context, it)
                    onChanged()
                })
            }
        }

        SettingsCard(R.drawable.mic, 14, 22, "Audio") {
            SettingRow("Micrófono") {
                PixelToggle(mic, { mic = it; SettingsStore.saveFlag(context, "mic", it) })
            }
            SettingRow("Reducir ruido") {
                PixelToggle(noise, { noise = it; SettingsStore.saveFlag(context, "noise_reduction", it) })
            }
        }

        SettingsCard(R.drawable.heart, 24, 21, "Ahorro") {
            SettingRow("Pantalla apagada") {
                PixelToggle(screenOff, { screenOff = it; SettingsStore.saveFlag(context, "screen_off", it) })
            }
            SettingRow("Bajar calidad si se calienta") {
                PixelToggle(thermal, { thermal = it; SettingsStore.saveFlag(context, "thermal_downgrade", it) })
            }
        }

        SettingsCard(R.drawable.note, 22, 20, "Idioma") {
            SettingRow("Idioma de la app") {
                Segmented(listOf("es" to "ES", "en" to "EN", "pt" to "PT"), language, {
                    language = it
                    SettingsStore.saveLanguage(context, it)
                    onLanguageChanged()
                })
            }
        }

        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
            PixText("Camzu para Android", size = 14.sp, color = CamzuColors.Soft)
            Chip("V$version", CamzuColors.Lavender)
        }
    }
}

@Composable
private fun SettingsCard(
    icon: Int,
    iconWidth: Int,
    iconHeight: Int,
    title: String,
    content: @Composable () -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .pixelBox(shadow = 4.dp)
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
                Sprite(icon, iconWidth.dp, iconHeight.dp)
            }
            PixText(title, size = 22.sp, weight = FontWeight.Bold)
        }
        content()
    }
}

@Composable
private fun SettingRow(label: String, control: @Composable () -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        PixText(label, size = 16.sp, weight = FontWeight.Medium, modifier = Modifier.weight(1f, fill = false).padding(end = 8.dp))
        control()
    }
}
