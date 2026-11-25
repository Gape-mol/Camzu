package com.camzu.app.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp
import com.camzu.app.R

object CamzuColors {
    val Ink = Color(0xFF1F2B3D)
    val App = Color(0xFFDDF6F2)
    val Surface = Color(0xFFFFFFFF)
    val Teal = Color(0xFF39C5BB)
    val TealDark = Color(0xFF14867F)
    val Pink = Color(0xFFFF5E81)
    val PinkLight = Color(0xFFFFD3E6)
    val Yellow = Color(0xFFFFD84D)
    val Lavender = Color(0xFFC9B8FF)
    val Night = Color(0xFF1E2939)
    val Soft = Color(0xFF4E6B7A)
    val TealSoft = Color(0xFFC3EDE7)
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
            onPrimary = CamzuColors.Ink,
            secondary = CamzuColors.Lavender,
            background = CamzuColors.App,
            surface = CamzuColors.Surface,
            onSurface = CamzuColors.Ink,
        ),
        typography = CamzuTypography,
        content = content,
    )
}
