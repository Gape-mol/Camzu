package com.camzu.app.ui

import androidx.annotation.DrawableRes
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.res.imageResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

// Kit visual de Camzu (mismas medidas que el Figma): bordes de 3dp/2dp en tinta y sombras duras.

/** Caja pixel-art: sombra dura desplazada + relleno + borde interior. */
fun Modifier.pixelBox(
    fill: Color = CamzuColors.Surface,
    borderWidth: Dp = 3.dp,
    borderColor: Color = CamzuColors.Ink,
    shadow: Dp = 4.dp,
): Modifier = this
    .drawBehind {
        if (shadow > 0.dp) {
            val offset = shadow.toPx()
            drawRect(CamzuColors.Ink, topLeft = Offset(offset, offset), size = size)
        }
    }
    .background(fill)
    .border(borderWidth, borderColor)

@Composable
fun PixText(
    text: String,
    size: TextUnit,
    modifier: Modifier = Modifier,
    weight: FontWeight = FontWeight.Normal,
    color: Color = CamzuColors.Ink,
    align: TextAlign? = null,
) {
    androidx.compose.material3.Text(
        text,
        modifier = modifier,
        color = color,
        textAlign = align,
        style = TextStyle(fontFamily = Pixelify, fontWeight = weight, fontSize = size),
    )
}

@Composable
fun SilkText(
    text: String,
    modifier: Modifier = Modifier,
    size: TextUnit = 12.sp,
    bold: Boolean = false,
    color: Color = CamzuColors.Ink,
    align: TextAlign? = null,
) {
    androidx.compose.material3.Text(
        text.uppercase(),
        modifier = modifier,
        color = color,
        textAlign = align,
        style = TextStyle(
            fontFamily = Silkscreen,
            fontWeight = if (bold) FontWeight.Bold else FontWeight.Normal,
            fontSize = size,
        ),
    )
}

/** Sprite pixel-art: se escala sin suavizado para mantener los píxeles nítidos. */
@Composable
fun Sprite(
    @DrawableRes res: Int,
    width: Dp,
    height: Dp,
    modifier: Modifier = Modifier,
    tint: Color? = null,
) {
    Image(
        bitmap = ImageBitmap.imageResource(res),
        contentDescription = null,
        modifier = modifier.size(width, height),
        filterQuality = FilterQuality.None,
        colorFilter = tint?.let { ColorFilter.tint(it) },
    )
}

@Composable
fun Chip(text: String, fill: Color, modifier: Modifier = Modifier) {
    Box(
        modifier = modifier
            .height(31.dp)
            .background(fill)
            .border(2.dp, CamzuColors.Ink)
            .padding(horizontal = 12.dp),
        contentAlignment = Alignment.Center,
    ) {
        SilkText(text, size = 12.sp)
    }
}

@Composable
fun PixelButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    fill: Color = CamzuColors.Teal,
    enabled: Boolean = true,
    height: Dp = 54.dp,
    textSize: TextUnit = 20.sp,
) {
    val source = remember { MutableInteractionSource() }
    val pressed by source.collectIsPressedAsState()
    val shadow = 4.dp
    Box(
        modifier = modifier
            .height(height)
            .offset(if (pressed) shadow else 0.dp, if (pressed) shadow else 0.dp)
            .pixelBox(fill = if (enabled) fill else CamzuColors.TealSoft, shadow = if (pressed) 0.dp else shadow)
            .clickable(interactionSource = source, indication = null, enabled = enabled, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        PixText(
            text,
            size = textSize,
            weight = FontWeight.Bold,
            color = if (enabled) CamzuColors.Ink else CamzuColors.Soft,
        )
    }
}

/** Botón pequeño tipo chip (CANCELAR, LINTERNA…). */
@Composable
fun ChipButton(text: String, fill: Color, onClick: () -> Unit, modifier: Modifier = Modifier) {
    Box(
        modifier = modifier
            .height(31.dp)
            .background(fill)
            .border(2.dp, CamzuColors.Ink)
            .clickable(onClick = onClick)
            .padding(horizontal = 12.dp),
        contentAlignment = Alignment.Center,
    ) {
        SilkText(text, size = 12.sp)
    }
}

/** Interruptor pixel: 56x28, perilla blanca de 16 con borde de 2. */
@Composable
fun PixelToggle(checked: Boolean, onCheckedChange: (Boolean) -> Unit, modifier: Modifier = Modifier) {
    Box(
        modifier = modifier
            .size(56.dp, 28.dp)
            .background(if (checked) CamzuColors.Teal else CamzuColors.TealSoft)
            .border(3.dp, CamzuColors.Ink)
            .clickable { onCheckedChange(!checked) },
    ) {
        Box(
            Modifier
                .offset(x = if (checked) 34.dp else 6.dp, y = 6.dp)
                .size(16.dp)
                .background(CamzuColors.Surface)
                .border(2.dp, CamzuColors.Ink),
        )
    }
}

/** Selector segmentado: la opción activa va en verde azulado. */
@Composable
fun <T> Segmented(
    options: List<Pair<T, String>>,
    selected: T,
    onSelect: (T) -> Unit,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier = modifier
            .background(CamzuColors.Surface)
            .border(3.dp, CamzuColors.Ink)
            .padding(3.dp),
        horizontalArrangement = Arrangement.Start,
    ) {
        options.forEach { (value, label) ->
            Box(
                modifier = Modifier
                    .height(32.dp)
                    .background(if (value == selected) CamzuColors.Teal else CamzuColors.Surface)
                    .clickable { onSelect(value) }
                    .padding(horizontal = 14.dp),
                contentAlignment = Alignment.Center,
            ) {
                PixText(label, size = 16.sp, weight = FontWeight.Bold)
            }
        }
    }
}

data class NavEntry(@DrawableRes val icon: Int, val iconWidth: Dp, val label: String, val active: Boolean)

/** Barra de navegación inferior: línea de tinta arriba, pestaña activa en rosa claro. */
@Composable
fun PixelNavBar(
    items: List<NavEntry>,
    onSelect: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier = modifier
            .background(CamzuColors.Surface)
            .drawBehind { drawRect(CamzuColors.Ink, size = androidx.compose.ui.geometry.Size(size.width, 3.dp.toPx())) }
            .padding(top = 3.dp),
    ) {
        items.forEachIndexed { index, (icon, iconWidth, label, active) ->
            Box(
                modifier = Modifier
                    .weight(1f)
                    .height(72.dp)
                    .background(if (active) CamzuColors.PinkLight else CamzuColors.Surface)
                    .clickable { onSelect(index) },
                contentAlignment = Alignment.Center,
            ) {
                androidx.compose.foundation.layout.Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    Sprite(icon, iconWidth, 27.dp)
                    SilkText(label, size = 9.sp, bold = true, modifier = Modifier.padding(top = 6.dp))
                }
            }
        }
    }
}
