package com.camzu.app.ui

import android.content.Context
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraManager
import android.os.Build
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.camzu.app.R
import com.camzu.app.data.SettingsStore

/** Una resolución del diseño con su etiqueta secundaria y, si aplica, una insignia. */
data class ResolutionOption(
    val width: Int,
    val height: Int,
    val note: String,
    val badge: String? = null,
    val badgeColor: Color = CamzuColors.PinkLight,
) {
    val key get() = width to height
    val label get() = "${width}×$height"
}

private val ALL_RESOLUTIONS = listOf(
    ResolutionOption(3840, 2160, "4K · 16:9", "SOLO 30 FPS", CamzuColors.Lavender),
    ResolutionOption(2560, 1440, "2K · 16:9"),
    ResolutionOption(1920, 1080, "Full HD · 16:9", "RECOMENDADO", CamzuColors.PinkLight),
    ResolutionOption(1280, 720, "HD · 16:9"),
    ResolutionOption(960, 540, "qHD · 16:9"),
    ResolutionOption(640, 480, "VGA · 4:3"),
)

private fun cameraIdFor(manager: CameraManager, front: Boolean): String? {
    val wanted = if (front) CameraCharacteristics.LENS_FACING_FRONT else CameraCharacteristics.LENS_FACING_BACK
    return try {
        manager.cameraIdList.firstOrNull {
            manager.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) == wanted
        } ?: manager.cameraIdList.firstOrNull()
    } catch (_: Exception) {
        null
    }
}

/** Resoluciones del diseño que el dispositivo realmente soporta con la lente elegida. */
fun supportedResolutionOptions(context: Context, front: Boolean): List<ResolutionOption> {
    val fallback = ALL_RESOLUTIONS.filter { it.width == 1280 }
    val manager = context.getSystemService(CameraManager::class.java) ?: return fallback
    return try {
        val id = cameraIdFor(manager, front) ?: return fallback
        val map = manager.getCameraCharacteristics(id)
            .get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
        val sizes = map?.getOutputSizes(ImageFormat.YUV_420_888)?.map { it.width to it.height }.orEmpty()
        ALL_RESOLUTIONS.filter { it.key in sizes }.ifEmpty { fallback }
    } catch (_: Exception) {
        fallback
    }
}

/** Una opción de FPS: `available` es false cuando el sensor no la admite (se muestra BLOQUEADO). */
data class FpsOption(val fps: Int, val note: String, val available: Boolean, val recommended: Boolean = false)

fun fpsOptions(context: Context, front: Boolean): List<FpsOption> {
    val ranges = try {
        val manager = context.getSystemService(CameraManager::class.java)
        val id = manager?.let { cameraIdFor(it, front) }
        if (manager != null && id != null) {
            manager.getCameraCharacteristics(id)
                .get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES)
                ?.map { it.lower to it.upper }.orEmpty()
        } else {
            emptyList()
        }
    } catch (_: Exception) {
        emptyList()
    }
    fun supports(value: Int) = ranges.isEmpty() && value == 30 || ranges.any { value in it.first..it.second }
    return listOf(
        FpsOption(24, "Estilo cine", supports(24)),
        FpsOption(30, "Equilibrado", supports(30) || ranges.isEmpty(), recommended = true),
        FpsOption(60, "Más fluido · usa más batería", supports(60)),
        FpsOption(120, "", supports(120)),
    )
}

@Composable
fun SettingsPage(
    version: String,
    controlledByPc: Boolean,
    onChanged: () -> Unit,
    onLanguageChanged: () -> Unit,
) {
    val context = androidx.compose.ui.platform.LocalContext.current

    var size by remember { mutableStateOf(SettingsStore.resolution(context)) }
    var fps by remember { mutableStateOf(SettingsStore.fps(context)) }
    var camera by remember { mutableStateOf(SettingsStore.camera(context)) }
    var language by remember { mutableStateOf(SettingsStore.language(context)) }
    var mic by remember { mutableStateOf(SettingsStore.flag(context, "mic", true)) }
    var noise by remember { mutableStateOf(SettingsStore.flag(context, "noise_reduction", true)) }
    var screenOff by remember { mutableStateOf(SettingsStore.flag(context, "screen_off", false)) }
    var thermal by remember { mutableStateOf(SettingsStore.flag(context, "thermal_downgrade", false)) }
    var sheet by remember { mutableStateOf(0) } // 0 cerrada · 1 resolución · 2 FPS

    val front = camera == "front"
    val resolutions = remember(front) { supportedResolutionOptions(context, front) }
    val fpsList = remember(front) { fpsOptions(context, front) }
    val device = Build.MODEL ?: "tu cel"

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 20.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        PixText("Ajustes", size = 34.sp, weight = FontWeight.Bold)

        SettingsCard(R.drawable.camera, 22, 18, "Video", badge = if (controlledByPc) "DESDE PC" else null) {
            PixText(
                if (controlledByPc) "Controlado desde tu PC mientras transmites" else "Opciones de tu $device",
                size = 13.sp,
                color = CamzuColors.Soft,
            )
            SettingRow("Resolución") {
                PixelSelector(
                    value = "${size.first}×${size.second}",
                    onClick = { sheet = 1 },
                    enabled = !controlledByPc,
                )
            }
            SettingRow("FPS") {
                PixelSelector(value = "$fps fps", onClick = { sheet = 2 }, enabled = !controlledByPc)
            }
            SettingRow("Lente") {
                Segmented(
                    listOf("back" to "Trasera", "front" to "Frontal"),
                    camera,
                    {
                        camera = it
                        SettingsStore.saveCamera(context, it)
                        onChanged()
                    },
                    enabled = !controlledByPc,
                )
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

        SettingsCard(R.drawable.heart, 18, 16, "Ahorro") {
            SettingRow("Pantalla apagada") {
                PixelToggle(screenOff, { screenOff = it; SettingsStore.saveFlag(context, "screen_off", it) })
            }
            SettingRow("Bajar calidad si se calienta") {
                PixelToggle(thermal, { thermal = it; SettingsStore.saveFlag(context, "thermal_downgrade", it) })
            }
        }

        AppearanceCard(context)

        SettingsCard(R.drawable.note, 22, 20, "Idioma") {
            SettingRow("Idioma de la app") {
                Segmented(listOf("es" to "ES", "en" to "EN", "pt" to "PT"), language, {
                    language = it
                    SettingsStore.saveLanguage(context, it)
                    onLanguageChanged()
                })
            }
        }

        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            PixText("Camzu para Android", size = 15.sp, color = CamzuColors.Soft)
            Chip("V$version", CamzuColors.Lavender)
        }
    }

    when (sheet) {
        1 -> OptionSheet(
            title = "Resolución",
            subtitle = "Las que admite la cámara ${if (front) "frontal" else "trasera"} de tu $device",
            onClose = { sheet = 0 },
        ) {
            resolutions.forEachIndexed { index, option ->
                if (index > 0) SheetDivider()
                SheetOption(
                    title = option.label,
                    note = option.note,
                    selected = option.key == size,
                    enabled = true,
                    badge = option.badge,
                    badgeColor = option.badgeColor,
                    onClick = {
                        size = option.key
                        SettingsStore.saveResolution(context, option.width, option.height)
                        onChanged()
                    },
                )
            }
        }
        2 -> OptionSheet(
            title = "FPS",
            subtitle = "Disponibles a ${size.first}×${size.second} en tu $device",
            onClose = { sheet = 0 },
        ) {
            fpsList.forEachIndexed { index, option ->
                if (index > 0) SheetDivider()
                SheetOption(
                    title = "${option.fps} fps",
                    note = if (option.available) option.note else "No disponible a ${size.first}×${size.second}",
                    selected = option.fps == fps,
                    enabled = option.available,
                    badge = when {
                        !option.available -> "BLOQUEADO"
                        option.recommended -> "RECOMENDADO"
                        else -> null
                    },
                    badgeColor = if (option.available) CamzuColors.PinkLight else CamzuColors.Lavender,
                    onClick = {
                        fps = option.fps
                        SettingsStore.saveFps(context, option.fps)
                        onChanged()
                    },
                )
            }
        }
    }
}

@Composable
private fun SettingsCard(
    icon: Int,
    iconWidth: Int,
    iconHeight: Int,
    title: String,
    badge: String? = null,
    content: @Composable () -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(end = 4.dp, bottom = 4.dp)
            .pixelBox(shadow = 4.dp)
            .padding(horizontal = 14.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
                Sprite(icon, iconWidth.dp, iconHeight.dp)
            }
            PixText(title, size = 22.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f))
            if (badge != null) Chip(badge, CamzuColors.Lavender, small = true)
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
        PixText(label, size = 17.sp, weight = FontWeight.Medium, modifier = Modifier.weight(1f, fill = false).padding(end = 8.dp))
        control()
    }
}

// ---------- Apariencia ----------

private data class ThemeChoice(val name: String, val swatch: Color, val swatchDark: Color)

private val THEMES = listOf(
    ThemeChoice("Teal", Color(0xFF39C5BB), Color(0xFF14867F)),
    ThemeChoice("Cherry", Color(0xFFD8405F), Color(0xFF9B2342)),
    ThemeChoice("Lemon", Color(0xFFFFD84A), Color(0xFFA8660A)),
)

@Composable
private fun AppearanceCard(context: Context) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(end = 4.dp, bottom = 4.dp)
            .pixelBox(shadow = 4.dp)
            .padding(horizontal = 14.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            // Icono de paleta: 4 cuadros de 8 dp con 2 dp de separación.
            Canvas(Modifier.size(18.dp)) {
                val cell = 8.dp.toPx()
                val gap = 2.dp.toPx()
                val sizeCell = Size(cell, cell)
                drawRect(Color(0xFF39C5BB), Offset(0f, 0f), sizeCell)
                drawRect(Color(0xFFFF9CC5), Offset(cell + gap, 0f), sizeCell)
                drawRect(Color(0xFFFFE27A), Offset(0f, cell + gap), sizeCell)
                drawRect(Color(0xFFC9B8FF), Offset(cell + gap, cell + gap), sizeCell)
            }
            PixText("Apariencia", size = 22.sp, weight = FontWeight.Bold)
        }
        PixText("Tema de color", size = 18.sp, weight = FontWeight.Medium)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            THEMES.forEachIndexed { index, theme ->
                val selected = CamzuThemeState.index == index
                Row(
                    modifier = Modifier
                        .height(42.dp)
                        .padding(end = if (selected) 3.dp else 0.dp, bottom = if (selected) 3.dp else 0.dp)
                        .pixelBox(
                            fill = if (selected) CamzuColors.PinkLight else CamzuColors.Surface,
                            shadow = if (selected) 3.dp else 0.dp,
                        )
                        .clickable { CamzuThemeState.select(context, index) }
                        .padding(horizontal = 11.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Box(
                        Modifier
                            .size(22.dp)
                            .background(theme.swatch)
                            .drawBehind {
                                drawRect(
                                    theme.swatchDark,
                                    Offset(0f, size.height - 8.dp.toPx()),
                                    Size(size.width, 8.dp.toPx()),
                                )
                            }
                            .border(2.dp, CamzuColors.Ink),
                    )
                    PixText(theme.name, size = 16.sp, weight = FontWeight.Medium)
                }
            }
        }
        PixText("La mascota se elige en la app de PC.", size = 14.sp, color = CamzuColors.Soft)
    }
}

// ---------- Hoja inferior de opciones (resolución / FPS) ----------

@Composable
private fun OptionSheet(
    title: String,
    subtitle: String,
    onClose: () -> Unit,
    options: @Composable () -> Unit,
) {
    Dialog(
        onDismissRequest = onClose,
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(CamzuColors.Night.copy(alpha = 0.78f))
                .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null, onClick = onClose),
            contentAlignment = Alignment.BottomCenter,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 600.dp)
                    // Borde verde azulado arriba y a los lados (sin borde abajo).
                    .drawBehind {
                        val t = 3.dp.toPx()
                        drawRect(CamzuColors.Surface)
                        drawRect(CamzuColors.Teal, Offset(0f, 0f), Size(size.width, t))
                        drawRect(CamzuColors.Teal, Offset(0f, 0f), Size(t, size.height))
                        drawRect(CamzuColors.Teal, Offset(size.width - t, 0f), Size(t, size.height))
                    }
                    .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null, onClick = {})
                    .padding(start = 23.dp, end = 23.dp, top = 17.dp, bottom = 20.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Box(Modifier.size(48.dp, 6.dp).background(CamzuColors.Lavender))
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    PixText(title, size = 24.sp, weight = FontWeight.Bold)
                    PixText(subtitle, size = 14.sp, color = CamzuColors.Soft)
                }
                Column(
                    modifier = Modifier
                        .weight(1f, fill = false)
                        .fillMaxWidth()
                        .border(3.dp, CamzuColors.Ink)
                        .padding(3.dp)
                        .verticalScroll(rememberScrollState()),
                ) { options() }
                PixelButton(
                    "Listo",
                    onClick = onClose,
                    fill = CamzuColors.Teal,
                    modifier = Modifier.fillMaxWidth().padding(end = 4.dp, bottom = 4.dp),
                )
            }
        }
    }
}

@Composable
private fun SheetDivider() {
    Box(Modifier.fillMaxWidth().height(2.dp).background(CamzuColors.Ink.copy(alpha = 0.15f)))
}

@Composable
private fun SheetOption(
    title: String,
    note: String,
    selected: Boolean,
    enabled: Boolean,
    badge: String?,
    badgeColor: Color,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(60.dp)
            .background(if (selected) CamzuColors.TealSoft else CamzuColors.Surface)
            .clickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        // Radio: caja de 22 con borde; seleccionado = principal + cuadrito de tinta.
        Box(
            Modifier
                .size(22.dp)
                .background(if (selected) CamzuColors.Teal else CamzuColors.Surface)
                .border(2.dp, CamzuColors.Ink),
            contentAlignment = Alignment.Center,
        ) {
            if (selected) Box(Modifier.size(8.dp).background(CamzuColors.OnPrimary))
        }
        Column(Modifier.weight(1f).alpha(if (enabled) 1f else 0.5f)) {
            PixText(title, size = 18.sp, weight = FontWeight.Bold)
            if (note.isNotEmpty()) PixText(note, size = 13.sp, color = CamzuColors.Soft)
        }
        if (badge != null) Chip(badge, badgeColor, small = true)
    }
}
