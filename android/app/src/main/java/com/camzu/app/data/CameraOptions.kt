package com.camzu.app.data

import android.content.Context
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCharacteristics
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraManager
import android.util.Size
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
        ResolutionOption(3840, 2160, "4K · 16:9"),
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

    fun supportsFps(context: Context, front: Boolean, width: Int, height: Int, fps: Int): Boolean =
        fpsOptions(context, front, width, height).any { it.fps == fps && it.available }

    private fun characteristics(context: Context, front: Boolean): CameraCharacteristics? = try {
        val manager = context.getSystemService(CameraManager::class.java)
        val id = manager?.let { cameraIdFor(it, front) }
        if (manager != null && id != null) manager.getCameraCharacteristics(id) else null
    } catch (_: Exception) {
        null
    }

    /**
     * Máximo de fps que la lente puede dar con esa resolución. Se combinan dos
     * fuentes: el rango de AE (que a veces anuncia 120 solo para el modo de alta
     * velocidad) y la duración mínima de frame de ESA resolución en el
     * StreamConfigurationMap, que es la que de verdad limita la sesión normal.
     */
    fun maxFps(context: Context, front: Boolean, width: Int, height: Int): Int {
        val ch = characteristics(context, front) ?: return 30
        val aeMax = ch.get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES)
            ?.maxOfOrNull { it.upper } ?: 30
        val map = ch.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP) ?: return minOf(aeMax, 30)
        val size = Size(width, height)
        val durationNs = try {
            map.getOutputMinFrameDuration(SurfaceTexture::class.java, size)
        } catch (_: Exception) {
            0L
        }
        val sizeMax = if (durationNs > 0) (1_000_000_000.0 / durationNs + 0.5).toInt() else 30
        return minOf(aeMax, sizeMax).coerceAtLeast(1)
    }

    /** Resoluciones del diseño que el dispositivo realmente soporta con la lente elegida. */
    fun supportedResolutionOptions(context: Context, front: Boolean): List<ResolutionOption> {
        val fallback = allResolutions.filter { it.width == 1280 }
        val ch = characteristics(context, front) ?: return fallback
        return try {
            val map = ch.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
            // La vista previa/encoder usa superficies PRIVATE (SurfaceTexture), no YUV.
            val sizes = (map?.getOutputSizes(SurfaceTexture::class.java)?.asList().orEmpty())
                .ifEmpty { map?.getOutputSizes(ImageFormat.YUV_420_888)?.asList().orEmpty() }
                .map { it.width to it.height }
            allResolutions.filter { it.key in sizes }
                .map {
                    if (maxFps(context, front, it.width, it.height) <= 30 && it.width >= 2560) {
                        it.copy(badge = "SOLO 30 FPS", badgeColor = CamzuColors.Lavender)
                    } else {
                        it
                    }
                }
                .ifEmpty { fallback }
        } catch (_: Exception) {
            fallback
        }
    }

    /** FPS disponibles para esa lente Y esa resolución (no todas admiten 60/120). */
    fun fpsOptions(context: Context, front: Boolean, width: Int, height: Int): List<FpsOption> {
        val ch = characteristics(context, front)
        val ranges = ch?.get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES)
            ?.map { it.lower to it.upper }
            .orEmpty()
        val max = maxFps(context, front, width, height)
        fun supports(value: Int) = value <= max &&
            (ranges.isEmpty() && value == 30 || ranges.any { value in it.first..it.second })
        return listOf(
            FpsOption(24, "Estilo cine", supports(24)),
            FpsOption(30, "Equilibrado", supports(30) || ranges.isEmpty(), recommended = true),
            FpsOption(60, "Más fluido · usa más batería", supports(60)),
            FpsOption(120, "", supports(120)),
        )
    }

    /** Ajusta resolución/fps a lo que admite la lente (al cambiar de lente o validar). */
    fun clamp(context: Context, front: Boolean, width: Int, height: Int, fps: Int): Triple<Int, Int, Int> {
        val resolutions = supportedResolutionOptions(context, front)
        val res = resolutions.firstOrNull { it.width == width && it.height == height }
            ?: resolutions.firstOrNull { it.width == 1280 }
            ?: resolutions.first()
        val options = fpsOptions(context, front, res.width, res.height).filter { it.available }
        val chosen = options.firstOrNull { it.fps == fps }?.fps
            ?: options.lastOrNull { it.fps <= fps }?.fps
            ?: options.firstOrNull()?.fps
            ?: 30
        return Triple(res.width, res.height, chosen)
    }
}
