package dev.clawseed.demo.ui.theme

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.unit.sp
import androidx.compose.ui.unit.dp

private val defaults = Typography()

// Even leading with no extra tracking keeps CJK body copy airy but compact,
// matching the reading rhythm of dsh-Go (bodyLarge 16/1.65).
private val ClawSeedLineHeightStyle = LineHeightStyle(
    alignment = LineHeightStyle.Alignment.Center,
    trim = LineHeightStyle.Trim.None,
)

val ClawSeedTypography = Typography(
    bodyLarge = defaults.bodyLarge.copy(
        fontFamily = FontFamily.Default,
        fontSize = 16.sp,
        lineHeight = 26.4.sp,
        letterSpacing = 0.sp,
        lineHeightStyle = ClawSeedLineHeightStyle,
    ),
    bodyMedium = defaults.bodyMedium.copy(
        fontFamily = FontFamily.Default,
        fontSize = 14.sp,
        lineHeight = 21.7.sp,
        letterSpacing = 0.sp,
        lineHeightStyle = ClawSeedLineHeightStyle,
    ),
    bodySmall = defaults.bodySmall.copy(
        fontFamily = FontFamily.Default,
        fontSize = 12.sp,
        lineHeight = 18.sp,
        letterSpacing = 0.sp,
        lineHeightStyle = ClawSeedLineHeightStyle,
    ),
)

val Typography.pageTitle: TextStyle get() = titleLarge
val Typography.sectionTitle: TextStyle get() = titleMedium
val Typography.rowTitle: TextStyle get() = bodyMedium
val Typography.supporting: TextStyle get() = bodySmall
val Typography.metadata: TextStyle get() = labelSmall

@Composable
fun ClawSeedTheme(
    dark: Boolean = false,
    oled: Boolean = false,
    accent: AppAccent = AppAccent.Mist,
    content: @Composable () -> Unit,
) {
    val targetScheme = remember(dark, oled, accent) { appColorScheme(dark, oled, accent) }
    val targetColors = remember(targetScheme, accent) { clawSeedColors(targetScheme, accent) }

    // Blending the old and new palettes keeps light/dark/accent changes from
    // flashing; interrupting a half-finished transition resumes from what is
    // currently on screen instead of jumping back to the old target.
    var fromScheme by remember { mutableStateOf(targetScheme) }
    var toScheme by remember { mutableStateOf(targetScheme) }
    var fromColors by remember { mutableStateOf(targetColors) }
    var toColors by remember { mutableStateOf(targetColors) }
    val progress = remember { Animatable(1f) }
    LaunchedEffect(targetScheme, targetColors) {
        if (targetScheme === toScheme && targetColors == toColors) return@LaunchedEffect
        val fraction = progress.value
        fromScheme = lerpColorScheme(fromScheme, toScheme, fraction)
        fromColors = lerpClawSeedColors(fromColors, toColors, fraction)
        toScheme = targetScheme
        toColors = targetColors
        progress.snapTo(0f)
        progress.animateTo(1f, tween(ClawSeedMotion.Theme, easing = ClawSeedMotion.StandardEasing))
    }
    val fraction = progress.value
    val scheme = if (fraction >= 1f) toScheme else lerpColorScheme(fromScheme, toScheme, fraction)
    val clawSeed = if (fraction >= 1f) toColors else lerpClawSeedColors(fromColors, toColors, fraction)
    CompositionLocalProvider(LocalClawSeedColors provides clawSeed) {
        // Compose animation clocks already honor the system animator duration scale.
        MaterialTheme(
            colorScheme = scheme,
            typography = ClawSeedTypography,
            shapes = Shapes(ClawSeedShapes.Compact, ClawSeedShapes.Small, ClawSeedShapes.Field,
                ClawSeedShapes.Card, ClawSeedShapes.Input),
            content = content,
        )
    }
}

/** Accent-dependent roles that [ColorScheme] cannot carry. */
val MaterialTheme.clawSeed: ClawSeedColors
    @Composable
    @ReadOnlyComposable
    get() = LocalClawSeedColors.current
