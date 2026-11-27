package com.camzu.app.data

import android.content.Context
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraManager
import androidx.compose.ui.graphics.Color
import com.camzu.app.ui.CamzuColors

/** Opciones del diseño. Compartidas por Ajustes y por el servicio (validación remota). */
object CameraOptions {
    data class ResolutionOption(
        val width: Int,
        val height: Int,
        val note: String,
        val badge: String? = null,
        val badgeColor: Color = CamzuColors.PinkLight,
    ) {
        val key get() = width to height
        val label get() = "${width}×${height}"
    }

    data class FpsOption(
        val fps: Int,
        val note: String,
        val available: Boolean,
        val recommended: Boolean = false,
    )

    private val allResolutions = listOf(
        ResolutionOption(3840, 2160, "4K · 16:9", "SOLO 30 FPS", CamzuColors.Lavender),
        ResolutionOption(2560, 1440, "2K · 16:9"),
        ResolutionOption(1920, 1080, "Full HD · 16:9", "RECOMENDADO", CamzuColors.PinkLight),
        ResolutionOption(1280, 720, "HD · 16:9"),
        ResolutionOption(960, 540, "qHD · 16:9"),
        ResolutionOption(640, 480, "VGA · 4:3"),
    )

    private fun cameraIdFor(manager: CameraManager, front: Boolean): String? {
        val wanted = if (front) {
            CameraCharacteristics.LENS_FACING_FRONT
        } else {
            CameraCharacteristics.LENS_FACING_BACK
        }
        return try {
            manager.cameraIdList.firstOrNull {
                manager.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) == wanted
            } ?: manager.cameraIdList.firstOrNull()
        } catch (_: Exception) {
            null
        }
    }

    fun lensAvailable(context: Context, front: Boolean): Boolean {
        val manager = context.getSystemService(CameraManager::class.java) ?: return false
        val wanted = if (front) {
            CameraCharacteristics.LENS_FACING_FRONT
        } else {
            CameraCharacteristics.LENS_FACING_BACK
        }
        return try {
            manager.cameraIdList.any {
                manager.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) == wanted
            }
        } catch (_: Exception) {
            false
        }
    }

    fun supportsResolution(context: Context, front: Boolean, width: Int, height: Int): Boolean =
        supportedResolutionOptions(context, front).any { it.width == width && it.height == height }

    fun supportsFps(context: Context, front: Boolean, fps: Int): Boolean =
        fpsOptions(context, front).any { it.fps == fps && it.available }

    /** Resoluciones del diseño que el dispositivo realmente soporta con la lente elegida. */
    fun supportedResolutionOptions(context: Context, front: Boolean): List<ResolutionOption> {
        val fallback = allResolutions.filter { it.width == 1280 }
        val manager = context.getSystemService(CameraManager::class.java) ?: return fallback
        return try {
            val id = cameraIdFor(manager, front) ?: return fallback
            val map = manager.getCameraCharacteristics(id)
                .get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
            val sizes = map?.getOutputSizes(ImageFormat.YUV_420_888)
                ?.map { it.width to it.height }
                .orEmpty()
            allResolutions.filter { it.key in sizes }.ifEmpty { fallback }
        } catch (_: Exception) {
            fallback
        }
    }

    fun fpsOptions(context: Context, front: Boolean): List<FpsOption> {
        val ranges = try {
            val manager = context.getSystemService(CameraManager::class.java)
            val id = manager?.let { cameraIdFor(it, front) }
            if (manager != null && id != null) {
                manager.getCameraCharacteristics(id)
                    .get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES)
                    ?.map { it.lower to it.upper }
                    .orEmpty()
            } else {
                emptyList()
            }
        } catch (_: Exception) {
            emptyList()
        }
        fun supports(value: Int) =
            ranges.isEmpty() && value == 30 || ranges.any { value in it.first..it.second }
        return listOf(
            FpsOption(24, "Estilo cine", supports(24)),
            FpsOption(30, "Equilibrado", supports(30) || ranges.isEmpty(), recommended = true),
            FpsOption(60, "Más fluido · usa más batería", supports(60)),
            FpsOption(120, "", supports(120)),
        )
    }
}
