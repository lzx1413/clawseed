package dev.clawseed.demo.ui.theme

import androidx.compose.material3.ColorScheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance

private val DarkColors = darkColorScheme(
    primary = Color(0xFF76AFC4),
    onPrimary = Color(0xFF0D2028),
    primaryContainer = Color(0xFF23404C),
    onPrimaryContainer = Color(0xFFCAE7EF),
    inversePrimary = Color(0xFF3D7083),
    secondary = Color(0xFFB7C8CF),
    onSecondary = Color(0xFF18242C),
    secondaryContainer = Color(0xFF304149),
    onSecondaryContainer = Color(0xFFD9E9EE),
    tertiary = Color(0xFFA4C9D2),
    onTertiary = Color(0xFF17353A),
    tertiaryContainer = Color(0xFF263C41),
    onTertiaryContainer = Color(0xFFCBE6EB),
    background = Color(0xFF111315),
    onBackground = Color(0xFFE7E9ED),
    surface = Color(0xFF17191C),
    onSurface = Color(0xFFE7E9ED),
    surfaceVariant = Color(0xFF24272C),
    onSurfaceVariant = Color(0xFFB7BEC8),
    surfaceDim = Color(0xFF111315),
    surfaceBright = Color(0xFF363A40),
    surfaceContainerLowest = Color(0xFF0D0F11),
    surfaceContainerLow = Color(0xFF1B1E22),
    surfaceContainer = Color(0xFF202328),
    surfaceContainerHigh = Color(0xFF292D33),
    surfaceContainerHighest = Color(0xFF32373E),
    surfaceTint = Color.Transparent,
    inverseSurface = Color(0xFFE3E6EB),
    inverseOnSurface = Color(0xFF292D33),
    outline = Color(0xFF7B838F),
    outlineVariant = Color(0xFF3B414A),
    error = Color(0xFFF28C82),
    onError = Color(0xFF4A1713),
    errorContainer = Color(0xFF482521),
    onErrorContainer = Color(0xFFFFDAD5),
    scrim = Color.Black,
)

private val LightColors = lightColorScheme(
    primary = Color(0xFF3D7083),
    onPrimary = Color.White,
    primaryContainer = Color(0xFFD4EAF0),
    onPrimaryContainer = Color(0xFF102B35),
    inversePrimary = Color(0xFF76AFC4),
    secondary = Color(0xFF4D626B),
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFDCE8EC),
    onSecondaryContainer = Color(0xFF182A30),
    tertiary = Color(0xFF356874),
    onTertiary = Color.White,
    tertiaryContainer = Color(0xFFDCECEF),
    onTertiaryContainer = Color(0xFF1B3B41),
    background = Color(0xFFF1F4F6),
    onBackground = Color(0xFF20242A),
    surface = Color(0xFFFAFBFC),
    onSurface = Color(0xFF20242A),
    surfaceVariant = Color(0xFFEBEEF2),
    onSurfaceVariant = Color(0xFF535D6B),
    surfaceDim = Color(0xFFDCE0E6),
    surfaceBright = Color.White,
    surfaceContainerLowest = Color.White,
    surfaceContainerLow = Color(0xFFF3F5F7),
    surfaceContainer = Color(0xFFEEF0F3),
    surfaceContainerHigh = Color(0xFFE7EAEF),
    surfaceContainerHighest = Color(0xFFE0E4EA),
    surfaceTint = Color.Transparent,
    inverseSurface = Color(0xFF292D33),
    inverseOnSurface = Color(0xFFE7E9ED),
    outline = Color(0xFF727B88),
    outlineVariant = Color(0xFFCDD3DC),
    error = Color(0xFFB3261E),
    onError = Color.White,
    errorContainer = Color(0xFFFFE3DE),
    onErrorContainer = Color(0xFF681D17),
    scrim = Color.Black,
)

internal fun appColorScheme(dark: Boolean, oled: Boolean = false): ColorScheme = when {
    !dark -> LightColors
    oled -> DarkColors.copy(background = Color.Black, surface = Color.Black, surfaceDim = Color.Black)
    else -> DarkColors
}

// Success is separate from neutral selection containers and blue-gray actions.
internal val ColorScheme.success: Color
    get() = if (surface.luminance() < 0.5f) Color(0xFF8ACBA7) else Color(0xFF246B47)

// Light-only refinements. Every branch keys off surface luminance so dark renders
// exactly as before; the light canvas is lighter than dark surfaces by a wide margin.
private val ColorScheme.isLightSurface: Boolean
    get() = surface.luminance() > 0.5f

// Tonal primary actions keep the pale container but outrank selection states,
// which share that container with a softer border and regular label color.
internal val ColorScheme.primaryActionLabel: Color
    get() = if (isLightSurface) Color(0xFF24505F) else primary

internal val ColorScheme.primaryActionBorder: Color
    get() = if (isLightSurface) Color(0xFF2F5D6E) else primary

internal val ColorScheme.selectedBorder: Color
    get() = if (isLightSurface) primary.copy(alpha = 0.55f) else primary

internal val ColorScheme.userBubble: Color
    get() = if (isLightSurface) Color(0xFFC6CFDB) else surfaceContainerHigh

// Lightest resting border that still meets 3:1 against the field fill (WCAG 1.4.11).
internal val ColorScheme.inputRestingBorder: Color
    get() = if (isLightSurface) Color(0xFF858E9B) else outline

internal val ColorScheme.cardBorder: Color
    get() = outlineVariant
