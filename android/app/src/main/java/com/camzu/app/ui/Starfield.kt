package com.camzu.app.ui

import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import kotlin.math.sin

private data class Star(val x: Float, val offset: Float, val speed: Float, val size: Float, val color: Color)

private val stars = List(46) { index ->
    val seed = index * 2.399963f
    val fract = { value: Float -> value - kotlin.math.floor(value) }
    Star(
        x = fract(sin(seed) * 43758.5453f),
        offset = fract(sin(seed + 1.7f) * 24634.6345f),
        speed = 0.45f + fract(sin(seed + 3.1f) * 15731.743f) * 0.9f,
        size = 2f + fract(sin(seed + 5.3f) * 9327.115f) * 4f,
        color = when (index % 5) {
            0 -> CamzuColors.Teal
            1 -> CamzuColors.Pink
            2 -> CamzuColors.Yellow
            3 -> CamzuColors.Lavender
            else -> Color.White
        },
    )
}

/** Fondo "espacial": puntitos que bajan de arriba, con algunos ya repartidos.
 *
 * Con `animated = false` no se crea la transición infinita: mientras se
 * transmite no se dibuja a 60 fps (§3.2 del plan de rendimiento).
 */
@Composable
fun Starfield(modifier: Modifier = Modifier, animated: Boolean = true) {
    val progress = if (animated) {
        val transition = rememberInfiniteTransition(label = "starfield")
        val value by transition.animateFloat(
            initialValue = 0f,
            targetValue = 1f,
            animationSpec = infiniteRepeatable(tween(7000, easing = LinearEasing)),
            label = "star-progress",
        )
        value
    } else {
        0.25f
    }

    Canvas(modifier = modifier) {
        stars.forEach { star ->
            val y = ((progress * star.speed + star.offset) % 1f) * size.height
            drawCircle(
                color = star.color.copy(alpha = 0.75f),
                radius = star.size,
                center = Offset(star.x * size.width, y),
            )
        }
    }
}
