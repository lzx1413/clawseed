package dev.clawseed.demo.ui.theme

import androidx.annotation.StringRes
import androidx.compose.material3.ColorScheme
import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import dev.clawseed.demo.R

/**
 * A user-selectable accent color.
 *
 * Every accent except [Mist] is derived from the default palette instead of
 * being hand-picked: each role keeps its relative luminance and swaps in the
 * accent's hue, scaling chroma. Contrast ratios depend only on luminance, so
 * the light/dark schemes keep the ratios the default palette was tested with.
 * [Mist] is the default and leaves every scheme untouched.
 *
 * [custom] is the same derivation with a hue the user picks on a slider.
 *
 * Neutrals (surfaces, outlines) are recolored the same way but with their
 * chroma capped at [MaxNeutralChroma], so they read as tinted gray rather than
 * colored panels.
 */
@Immutable
data class AppAccent(
    val id: String,
    @StringRes val label: Int,
    val hue: Float,
    private val chromaScale: Float,
    private val neutralChromaScale: Float,
    private val isDefault: Boolean = false,
) {
    val isCustom: Boolean get() = id == CustomId

    /** The palette swatch: this accent applied to the default primary. */
    val swatch: Color by lazy {
        if (isDefault) DefaultPrimary else accentTint(DefaultPrimary)
    }

    /** This accent applied to [scheme]; the default accent returns it unchanged. */
    internal fun applyTo(scheme: ColorScheme): ColorScheme {
        if (isDefault) return scheme
        return scheme.copy(
            primary = accentTint(scheme.primary),
            onPrimary = accentTint(scheme.onPrimary),
            primaryContainer = accentTint(scheme.primaryContainer),
            onPrimaryContainer = accentTint(scheme.onPrimaryContainer),
            inversePrimary = accentTint(scheme.inversePrimary),
            secondary = accentTint(scheme.secondary),
            onSecondary = accentTint(scheme.onSecondary),
            secondaryContainer = accentTint(scheme.secondaryContainer),
            onSecondaryContainer = accentTint(scheme.onSecondaryContainer),
            tertiary = accentTint(scheme.tertiary),
            onTertiary = accentTint(scheme.onTertiary),
            tertiaryContainer = accentTint(scheme.tertiaryContainer),
            onTertiaryContainer = accentTint(scheme.onTertiaryContainer),
            background = neutralTint(scheme.background),
            onBackground = neutralTint(scheme.onBackground),
            surface = neutralTint(scheme.surface),
            onSurface = neutralTint(scheme.onSurface),
            surfaceVariant = neutralTint(scheme.surfaceVariant),
            onSurfaceVariant = neutralTint(scheme.onSurfaceVariant),
            surfaceDim = neutralTint(scheme.surfaceDim),
            surfaceBright = neutralTint(scheme.surfaceBright),
            surfaceContainerLowest = neutralTint(scheme.surfaceContainerLowest),
            surfaceContainerLow = neutralTint(scheme.surfaceContainerLow),
            surfaceContainer = neutralTint(scheme.surfaceContainer),
            surfaceContainerHigh = neutralTint(scheme.surfaceContainerHigh),
            surfaceContainerHighest = neutralTint(scheme.surfaceContainerHighest),
            inverseSurface = neutralTint(scheme.inverseSurface),
            inverseOnSurface = neutralTint(scheme.inverseOnSurface),
            outline = neutralTint(scheme.outline),
            outlineVariant = neutralTint(scheme.outlineVariant),
        )
    }

    /** A chromatic role: this accent's hue with the chroma scaled. */
    internal fun accentTint(color: Color): Color {
        if (isDefault) return color
        return recolor(color, color.oklch().chroma * chromaScale)
    }

    /** A neutral role: this accent's hue, chroma capped low. */
    internal fun neutralTint(color: Color): Color {
        if (isDefault) return color
        return recolor(color, (color.oklch().chroma * neutralChromaScale).coerceAtMost(MaxNeutralChroma))
    }

    /**
     * [color] with this accent's hue and [chroma], keeping its relative
     * luminance: OKLCH lightness moves a little when hue changes, and contrast
     * ratios are computed from luminance, so the lightness is solved back until
     * the new color is exactly as bright as the old one.
     */
    private fun recolor(color: Color, chroma: Float): Color {
        val target = color.luminance()
        val base = Oklch(color.oklch().lightness, chroma, hue)
        var low = 0f
        var high = 1f
        var result = base.toColor()
        repeat(14) {
            val mid = (low + high) / 2f
            result = base.copy(lightness = mid).toColor()
            if (result.luminance() < target) low = mid else high = mid
        }
        return result
    }

    companion object {
        const val CustomId = "custom"

        /** Chroma cap for neutral roles; above this they stop reading as gray. */
        private const val MaxNeutralChroma = 0.012f

        /** Light primary of the default palette, the reference for every preset. */
        private val DefaultPrimary = Color(0xFF3D7083)

        val Mist = AppAccent("mist", R.string.settings_accent_mist, 224f, 1f, 1f, isDefault = true)
        val Blue = AppAccent("blue", R.string.settings_accent_blue, 252f, 1.25f, 1f)
        val Violet = AppAccent("violet", R.string.settings_accent_violet, 305f, 1.2f, 1f)
        val Green = AppAccent("green", R.string.settings_accent_green, 158f, 1.15f, 1f)
        val Amber = AppAccent("amber", R.string.settings_accent_amber, 70f, 1.6f, 1f)
        val Graphite = AppAccent("graphite", R.string.settings_accent_graphite, 224f, 0.35f, 0.2f)

        /** The fixed presets, in display order. Custom always comes last. */
        val presets: List<AppAccent> = listOf(Mist, Blue, Violet, Green, Amber, Graphite)

        /** The user-picked accent: [Mist]'s colour rules with [hue] (0–360°). */
        fun custom(hue: Float): AppAccent =
            AppAccent(CustomId, R.string.settings_accent_custom, hue.coerceIn(0f, 360f), 1f, 1f)

        fun fromId(id: String?, hue: Float = Mist.hue): AppAccent =
            if (id == CustomId) custom(hue) else presets.firstOrNull { it.id == id } ?: Mist
    }
}
