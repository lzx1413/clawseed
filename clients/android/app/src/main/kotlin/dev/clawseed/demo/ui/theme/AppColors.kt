package dev.clawseed.demo.ui.theme

import androidx.compose.material3.ColorScheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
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

internal fun appColorScheme(
    dark: Boolean,
    oled: Boolean = false,
    accent: AppAccent = AppAccent.Mist,
): ColorScheme {
    val base = when {
        !dark -> LightColors
        oled -> DarkColors.copy(background = Color.Black, surface = Color.Black, surfaceDim = Color.Black)
        else -> DarkColors
    }
    return accent.applyTo(base)
}

/**
 * Roles M3's [ColorScheme] has no slot for. They depend on the accent, so they
 * live beside the scheme instead of being derived from it alone; [ClawSeedTheme]
 * provides them through [LocalClawSeedColors].
 */
@Immutable
data class ClawSeedColors(
    val primaryActionLabel: Color,
    val primaryActionBorder: Color,
    val userBubble: Color,
    val inputRestingBorder: Color,
)

internal val LocalClawSeedColors = staticCompositionLocalOf<ClawSeedColors> {
    error("ClawSeedColors is only available inside ClawSeedTheme")
}

internal fun clawSeedColors(scheme: ColorScheme, accent: AppAccent): ClawSeedColors {
    if (scheme.surface.luminance() < 0.5f) {
        return ClawSeedColors(scheme.primary, scheme.primary, scheme.surfaceContainerHigh, scheme.outline)
    }
    return ClawSeedColors(
        primaryActionLabel = accent.accentTint(LightPrimaryActionLabel),
        primaryActionBorder = accent.accentTint(LightPrimaryActionBorder),
        userBubble = accent.neutralTint(LightUserBubble),
        inputRestingBorder = accent.neutralTint(LightInputRestingBorder),
    )
}

/** Blends two theme schemes for the short light/dark/accent transition. */
internal fun lerpColorScheme(from: ColorScheme, to: ColorScheme, fraction: Float): ColorScheme {
    if (fraction <= 0f) return from
    if (fraction >= 1f) return to
    fun blend(a: Color, b: Color): Color = androidx.compose.ui.graphics.lerp(a, b, fraction)
    return from.copy(
        primary = blend(from.primary, to.primary),
        onPrimary = blend(from.onPrimary, to.onPrimary),
        primaryContainer = blend(from.primaryContainer, to.primaryContainer),
        onPrimaryContainer = blend(from.onPrimaryContainer, to.onPrimaryContainer),
        inversePrimary = blend(from.inversePrimary, to.inversePrimary),
        secondary = blend(from.secondary, to.secondary),
        onSecondary = blend(from.onSecondary, to.onSecondary),
        secondaryContainer = blend(from.secondaryContainer, to.secondaryContainer),
        onSecondaryContainer = blend(from.onSecondaryContainer, to.onSecondaryContainer),
        tertiary = blend(from.tertiary, to.tertiary),
        onTertiary = blend(from.onTertiary, to.onTertiary),
        tertiaryContainer = blend(from.tertiaryContainer, to.tertiaryContainer),
        onTertiaryContainer = blend(from.onTertiaryContainer, to.onTertiaryContainer),
        background = blend(from.background, to.background),
        onBackground = blend(from.onBackground, to.onBackground),
        surface = blend(from.surface, to.surface),
        onSurface = blend(from.onSurface, to.onSurface),
        surfaceVariant = blend(from.surfaceVariant, to.surfaceVariant),
        onSurfaceVariant = blend(from.onSurfaceVariant, to.onSurfaceVariant),
        surfaceTint = blend(from.surfaceTint, to.surfaceTint),
        inverseSurface = blend(from.inverseSurface, to.inverseSurface),
        inverseOnSurface = blend(from.inverseOnSurface, to.inverseOnSurface),
        error = blend(from.error, to.error),
        onError = blend(from.onError, to.onError),
        errorContainer = blend(from.errorContainer, to.errorContainer),
        onErrorContainer = blend(from.onErrorContainer, to.onErrorContainer),
        outline = blend(from.outline, to.outline),
        outlineVariant = blend(from.outlineVariant, to.outlineVariant),
        scrim = blend(from.scrim, to.scrim),
        surfaceBright = blend(from.surfaceBright, to.surfaceBright),
        surfaceDim = blend(from.surfaceDim, to.surfaceDim),
        surfaceContainer = blend(from.surfaceContainer, to.surfaceContainer),
        surfaceContainerHigh = blend(from.surfaceContainerHigh, to.surfaceContainerHigh),
        surfaceContainerHighest = blend(from.surfaceContainerHighest, to.surfaceContainerHighest),
        surfaceContainerLow = blend(from.surfaceContainerLow, to.surfaceContainerLow),
        surfaceContainerLowest = blend(from.surfaceContainerLowest, to.surfaceContainerLowest),
    )
}

internal fun lerpClawSeedColors(from: ClawSeedColors, to: ClawSeedColors, fraction: Float): ClawSeedColors {
    if (fraction <= 0f) return from
    if (fraction >= 1f) return to
    fun blend(a: Color, b: Color): Color = androidx.compose.ui.graphics.lerp(a, b, fraction)
    return ClawSeedColors(
        primaryActionLabel = blend(from.primaryActionLabel, to.primaryActionLabel),
        primaryActionBorder = blend(from.primaryActionBorder, to.primaryActionBorder),
        userBubble = blend(from.userBubble, to.userBubble),
        inputRestingBorder = blend(from.inputRestingBorder, to.inputRestingBorder),
    )
}

private val LightPrimaryActionLabel = Color(0xFF24505F)
private val LightPrimaryActionBorder = Color(0xFF2F5D6E)
private val LightUserBubble = Color(0xFFC6CFDB)
private val LightInputRestingBorder = Color(0xFF858E9B)

// Success is separate from neutral selection containers and blue-gray actions.
internal val ColorScheme.success: Color
    get() = if (surface.luminance() < 0.5f) Color(0xFF8ACBA7) else Color(0xFF246B47)

// Light-only refinements. Every branch keys off surface luminance so dark renders
// exactly as before; the light canvas is lighter than dark surfaces by a wide margin.
private val ColorScheme.isLightSurface: Boolean
    get() = surface.luminance() > 0.5f

// Selection states share the primary container with a softer border.
internal val ColorScheme.selectedBorder: Color
    get() = if (isLightSurface) primary.copy(alpha = 0.55f) else primary

internal val ColorScheme.cardBorder: Color
    get() = outlineVariant
