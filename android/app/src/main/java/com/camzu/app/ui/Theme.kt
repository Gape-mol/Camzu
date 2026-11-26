package com.camzu.app.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.lightColorScheme
import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp
import com.camzu.app.LauncherIcons
import com.camzu.app.R
import com.camzu.app.data.SettingsStore

/** Tema de color elegido: 0 Teal · 1 Cherry · 2 Lemon (se guarda en SettingsStore). */
object CamzuThemeState {
    var index by mutableStateOf(0)

    fun load(context: Context) {
        index = SettingsStore.theme(context).coerceIn(0, 2)
        LauncherIcons.apply(context, index)
    }

    fun select(context: Context, value: Int) {
        index = value.coerceIn(0, 2)
        SettingsStore.saveTheme(context, index)
        LauncherIcons.apply(context, index)
    }
}

object CamzuColors {
    val Ink = Color(0xFF1F2B3D)
    val Surface = Color(0xFFFFFFFF)
    val Pink = Color(0xFFFF7EB6)
    val PinkLight = Color(0xFFFFD3E6)
    val Yellow = Color(0xFFFFE27A)
    val Lavender = Color(0xFFC9B8FF)
    val Danger = Color(0xFFFF5C7A)
    val Night = Color(0xFF1E2939)
    val Soft = Color(0xFF4E6B7A)

    // Color principal y fondo según el tema (leer estos getters desde Compose recompone al cambiar de tema).
    val App: Color
        get() = when (CamzuThemeState.index) {
            1 -> Color(0xFFFDEBEF)
            2 -> Color(0xFFFFF8DC)
            else -> Color(0xFFDDF6F2)
        }
    val Teal: Color
        get() = when (CamzuThemeState.index) {
            1 -> Color(0xFFD8405F)
            2 -> Color(0xFFFFD84A)
            else -> Color(0xFF39C5BB)
        }
    val TealDark: Color
        get() = when (CamzuThemeState.index) {
            1 -> Color(0xFF9B2342)
            2 -> Color(0xFFA8660A)
            else -> Color(0xFF14867F)
        }
    val TealSoft: Color
        get() = when (CamzuThemeState.index) {
            1 -> Color(0xFFF9D6DE)
            2 -> Color(0xFFFFF1B5)
            else -> Color(0xFFC3EDE7)
        }

    /** Texto sobre elementos rellenos con el color principal (blanco en Cherry). */
    val OnPrimary: Color
        get() = if (CamzuThemeState.index == 1) Color.White else Ink
}

val Pixelify = FontFamily(Font(R.font.pixelify_sans))
val Silkscreen = FontFamily(
    Font(R.font.silkscreen_regular),
    Font(R.font.silkscreen_bold, FontWeight.Bold),
)

private val CamzuTypography = Typography(
    headlineMedium = TextStyle(fontFamily = Pixelify, fontWeight = FontWeight.Bold, fontSize = 32.sp),
    headlineSmall = TextStyle(fontFamily = Pixelify, fontWeight = FontWeight.Bold, fontSize = 26.sp),
    titleLarge = TextStyle(fontFamily = Pixelify, fontWeight = FontWeight.Bold, fontSize = 22.sp),
    titleMedium = TextStyle(fontFamily = Pixelify, fontWeight = FontWeight.SemiBold, fontSize = 18.sp),
    bodyLarge = TextStyle(fontFamily = Pixelify, fontSize = 16.sp),
    bodyMedium = TextStyle(fontFamily = Pixelify, fontSize = 14.sp),
    labelLarge = TextStyle(fontFamily = Silkscreen, fontWeight = FontWeight.Bold, fontSize = 12.sp),
)

@Composable
fun CamzuTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = lightColorScheme(
            primary = CamzuColors.Teal,
            onPrimary = CamzuColors.OnPrimary,
            secondary = CamzuColors.Lavender,
            background = CamzuColors.App,
            surface = CamzuColors.Surface,
            onSurface = CamzuColors.Ink,
        ),
        typography = CamzuTypography,
        content = content,
    )
}
