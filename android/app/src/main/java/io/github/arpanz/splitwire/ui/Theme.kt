package io.github.arpanz.splitwire.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color

/*
 * Monochrome: black, greys and white. The only colours are the status lights (green = on /
 * open), so they carry meaning at a glance. Primary is the inverted ink: white buttons with
 * black text in dark mode, black with white in light mode.
 */

private val LightScheme = lightColorScheme(
    primary = Color(0xFF0A0A0B), onPrimary = Color.White,
    primaryContainer = Color(0xFFE8E8EA), onPrimaryContainer = Color(0xFF0A0A0B),
    secondary = Color(0xFF52525B), onSecondary = Color.White,
    secondaryContainer = Color(0xFFE8E8EA), onSecondaryContainer = Color(0xFF0A0A0B),
    tertiary = Color(0xFF52525B), onTertiary = Color.White,
    tertiaryContainer = Color(0xFFE8E8EA), onTertiaryContainer = Color(0xFF0A0A0B),
    error = Color(0xFFDC2626), onError = Color.White,
    errorContainer = Color(0xFFFEE2E2), onErrorContainer = Color(0xFF450A0A),
    background = Color(0xFFF2F2F3), onBackground = Color(0xFF0A0A0B),
    surface = Color(0xFFF2F2F3), onSurface = Color(0xFF0A0A0B),
    surfaceVariant = Color(0xFFE4E4E7), onSurfaceVariant = Color(0xFF6B6B73),
    outline = Color(0xFFA1A1AA), outlineVariant = Color(0xFFE2E2E5),
    inverseSurface = Color(0xFF18181B), inverseOnSurface = Color(0xFFF4F4F5), inversePrimary = Color.White,
    surfaceTint = Color.Transparent,
    surfaceContainerLowest = Color.White, surfaceContainerLow = Color.White,
    surfaceContainer = Color(0xFFF7F7F8), surfaceContainerHigh = Color(0xFFF0F0F2),
    surfaceContainerHighest = Color(0xFFE6E6E9),
    surfaceBright = Color.White, surfaceDim = Color(0xFFE4E4E7),
)

private val DarkScheme = darkColorScheme(
    primary = Color(0xFFFAFAFA), onPrimary = Color(0xFF0A0A0A),
    primaryContainer = Color(0xFF262626), onPrimaryContainer = Color(0xFFFAFAFA),
    secondary = Color(0xFFA3A3A3), onSecondary = Color(0xFF0A0A0A),
    secondaryContainer = Color(0xFF262626), onSecondaryContainer = Color(0xFFFAFAFA),
    tertiary = Color(0xFFA3A3A3), onTertiary = Color(0xFF0A0A0A),
    tertiaryContainer = Color(0xFF262626), onTertiaryContainer = Color(0xFFFAFAFA),
    error = Color(0xFFF87171), onError = Color(0xFF450A0A),
    errorContainer = Color(0xFF7F1D1D), onErrorContainer = Color(0xFFFEE2E2),
    background = Color(0xFF050505), onBackground = Color(0xFFFAFAFA),
    surface = Color(0xFF050505), onSurface = Color(0xFFFAFAFA),
    surfaceVariant = Color(0xFF262626), onSurfaceVariant = Color(0xFF9A9A9A),
    outline = Color(0xFF525252), outlineVariant = Color(0xFF222222),
    inverseSurface = Color(0xFFFAFAFA), inverseOnSurface = Color(0xFF0A0A0A), inversePrimary = Color(0xFF0A0A0A),
    surfaceTint = Color.Transparent,
    surfaceContainerLowest = Color(0xFF050505), surfaceContainerLow = Color(0xFF111111),
    surfaceContainer = Color(0xFF161616), surfaceContainerHigh = Color(0xFF1C1C1C),
    surfaceContainerHighest = Color(0xFF2A2A2A),
    surfaceBright = Color(0xFF2E2E2E), surfaceDim = Color(0xFF050505),
)

/** Traffic-light colours for site verdicts, the status orb and the switch: the only colours in the app. */
@Immutable
data class StatusColors(val good: Color, val bad: Color, val warn: Color)

private val LightStatus = StatusColors(good = Color(0xFF16A34A), bad = Color(0xFFDC2626), warn = Color(0xFFD97706))
private val DarkStatus = StatusColors(good = Color(0xFF22C55E), bad = Color(0xFFF87171), warn = Color(0xFFFBBF24))

val LocalStatusColors = staticCompositionLocalOf { LightStatus }

@Composable
fun SplitwireTheme(content: @Composable () -> Unit) {
    val dark = isSystemInDarkTheme()
    CompositionLocalProvider(LocalStatusColors provides if (dark) DarkStatus else LightStatus) {
        MaterialTheme(colorScheme = if (dark) DarkScheme else LightScheme, content = content)
    }
}
