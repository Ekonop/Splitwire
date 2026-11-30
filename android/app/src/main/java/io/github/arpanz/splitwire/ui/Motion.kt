package io.github.arpanz.splitwire.ui

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

/*
 * The app's motion vocabulary: everything moves on springs, nothing on fixed-length tweens
 * except continuous loops. Bouncy where something is grabbed (the switch thumb, pressed
 * cards), calm where something just appears (cards expanding).
 */

/** Bouncy: for things the finger moves. */
fun <T> bouncy() = spring<T>(dampingRatio = 0.55f, stiffness = Spring.StiffnessMediumLow)

/** Smooth: for layout and colour changes. */
fun <T> smooth() = spring<T>(dampingRatio = Spring.DampingRatioNoBouncy, stiffness = Spring.StiffnessMediumLow)

/** Shrinks a little while pressed and springs back, like a physical key. */
@Composable
fun Modifier.pressScale(interaction: MutableInteractionSource, pressed: Float = 0.97f): Modifier {
    val isPressed by interaction.collectIsPressedAsState()
    val s by animateFloatAsState(if (isPressed) pressed else 1f, bouncy(), label = "press")
    return this.graphicsLayer { scaleX = s; scaleY = s }
}

/** A card: layered grey with a hairline border. Clickable (with press scale) if [onClick] is set. */
@Composable
fun Panel(
    modifier: Modifier = Modifier,
    color: Color = MaterialTheme.colorScheme.surfaceContainerLow,
    border: Color = MaterialTheme.colorScheme.outlineVariant,
    radius: Dp = 28.dp,
    onClick: (() -> Unit)? = null,
    enabled: Boolean = true,
    content: @Composable () -> Unit,
) {
    val shape = RoundedCornerShape(radius)
    if (onClick == null) {
        Surface(modifier, shape = shape, color = color, border = BorderStroke(1.dp, border), content = content)
    } else {
        val interaction = remember { MutableInteractionSource() }
        Surface(
            onClick = onClick, enabled = enabled, interactionSource = interaction,
            modifier = modifier.pressScale(interaction, 0.98f),
            shape = shape, color = color, border = BorderStroke(1.dp, border), content = content,
        )
    }
}

/**
 * The on/off switch, larger than Material's: green track when on, the thumb slides on a
 * spring and stretches while held. [busy] shows a spinner in the thumb.
 */
@Composable
fun SpringSwitch(
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    enabled: Boolean,
    busy: Boolean,
    modifier: Modifier = Modifier,
) {
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val good = LocalStatusColors.current.good
    val c = MaterialTheme.colorScheme
    val track by animateColorAsState(if (checked) good else c.outline.copy(alpha = 0.7f), smooth(), label = "track")
    val trackWidth = 64.dp
    val thumb = 28.dp
    val pad = 4.dp
    val thumbWidth by animateDpAsState(if (pressed && enabled) thumb + 8.dp else thumb, bouncy(), label = "stretch")
    val x by animateDpAsState(if (checked) trackWidth - pad - thumbWidth else pad, bouncy(), label = "thumb")
    Box(
        modifier
            .graphicsLayer { alpha = if (enabled || busy) 1f else 0.45f }
            .size(trackWidth, thumb + pad * 2)
            .clip(CircleShape)
            .background(track)
            .clickable(interaction, indication = null, enabled = enabled, role = Role.Switch) { onCheckedChange(!checked) },
    ) {
        Box(
            Modifier
                .offset(x = x, y = pad)
                .size(thumbWidth, thumb)
                .clip(CircleShape)
                .background(Color.White),
            contentAlignment = Alignment.Center,
        ) {
            if (busy) CircularProgressIndicator(Modifier.size(14.dp), color = Color(0xFF3A3A3C), strokeWidth = 2.dp)
        }
    }
}

/**
 * The status orb: a filled disc in [tint] with an icon; while [live] a ring breathes out of
 * it, while [busy] an arc circles it.
 */
@Composable
fun StatusOrb(tint: Color, live: Boolean, busy: Boolean, size: Dp = 76.dp, content: @Composable () -> Unit) {
    val loop = rememberInfiniteTransition(label = "orb")
    val breath by loop.animateFloat(0f, 1f, infiniteRepeatable(tween(2200, easing = FastOutSlowInEasing)), label = "breath")
    val spin by loop.animateFloat(0f, 360f, infiniteRepeatable(tween(1100, easing = LinearEasing)), label = "spin")
    val ringAlpha by animateFloatAsState(if (live) 1f else 0f, smooth(), label = "ringAlpha")
    val arcAlpha by animateFloatAsState(if (busy) 1f else 0f, smooth(), label = "arcAlpha")
    Box(Modifier.size(size + 28.dp), contentAlignment = Alignment.Center) {
        Canvas(Modifier.fillMaxSize()) {
            val r = size.toPx() / 2
            if (ringAlpha > 0f) {
                drawCircle(tint.copy(alpha = 0.35f * (1f - breath) * ringAlpha), radius = r + 14.dp.toPx() * breath)
            }
            if (arcAlpha > 0f) {
                val inset = 6.dp.toPx()
                drawArc(
                    tint.copy(alpha = arcAlpha), startAngle = spin, sweepAngle = 90f, useCenter = false,
                    topLeft = Offset(center.x - r - inset, center.y - r - inset),
                    size = Size((r + inset) * 2, (r + inset) * 2),
                    style = Stroke(width = 3.dp.toPx(), cap = StrokeCap.Round),
                )
            }
        }
        Box(
            Modifier.size(size).clip(CircleShape).background(tint.copy(alpha = 0.16f)),
            contentAlignment = Alignment.Center,
        ) { content() }
    }
}

/** A small pill label, e.g. "6 / 6 open". */
@Composable
fun Chip(text: String, color: Color = MaterialTheme.colorScheme.onSurfaceVariant, background: Color = MaterialTheme.colorScheme.surfaceContainerHigh) {
    Text(
        text,
        style = MaterialTheme.typography.labelMedium,
        fontWeight = FontWeight.SemiBold,
        color = color,
        maxLines = 1,
        modifier = Modifier.clip(CircleShape).background(background).padding(horizontal = 10.dp, vertical = 4.dp),
    )
}

/** Primary (inverted: white on black, black on white) or quiet grey pill button, with press scale. */
@Composable
fun PillButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    primary: Boolean = true,
    enabled: Boolean = true,
    content: @Composable RowScope.() -> Unit,
) {
    val c = MaterialTheme.colorScheme
    val interaction = remember { MutableInteractionSource() }
    val bg = if (primary) c.primary else c.surfaceContainerHighest
    val fg = if (primary) c.onPrimary else c.onSurface
    Surface(
        onClick = onClick, enabled = enabled, interactionSource = interaction,
        shape = CircleShape, color = bg, contentColor = fg,
        modifier = modifier.pressScale(interaction, 0.95f).graphicsLayer { alpha = if (enabled) 1f else 0.4f },
    ) {
        CompositionLocalProvider(LocalContentColor provides fg) {
            Row(
                Modifier.defaultMinSize(minHeight = 44.dp).padding(PaddingValues(horizontal = 18.dp)),
                verticalAlignment = Alignment.CenterVertically,
                content = content,
            )
        }
    }
}

/** A hairline divider. */
@Composable
fun Hairline(modifier: Modifier = Modifier) =
    Box(modifier.height(1.dp).background(MaterialTheme.colorScheme.outlineVariant))

/** Rotates [content] (a chevron) by [degrees] on a bouncy spring. */
@Composable
fun SpringRotate(degrees: Float, content: @Composable () -> Unit) {
    val r by animateFloatAsState(degrees, bouncy(), label = "rotate")
    Box(Modifier.graphicsLayer { rotationZ = r }) { content() }
}

/** Fades and scales in from 0.9 on first composition, staggered by [index]. */
@Composable
fun Modifier.entrance(index: Int): Modifier {
    val started = remember { Animatable(0f) }
    LaunchedEffect(Unit) {
        delay(40L * index)
        started.animateTo(1f, spring(dampingRatio = 0.8f, stiffness = Spring.StiffnessLow))
    }
    return this.graphicsLayer {
        val t = started.value
        alpha = t
        translationY = (1f - t) * 24.dp.toPx()
        scaleX = 0.96f + 0.04f * t
        scaleY = 0.96f + 0.04f * t
    }
}
