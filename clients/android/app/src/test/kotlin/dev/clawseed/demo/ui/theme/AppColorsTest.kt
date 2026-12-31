package dev.clawseed.demo.ui.theme

import androidx.compose.material3.ColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.luminance
import dev.clawseed.demo.ui.persona.personaInitialColor
import dev.clawseed.demo.ui.persona.readablePersonaColor
import kotlin.math.abs
import org.junit.Assert.*
import org.junit.Test

class AppColorsTest {
    private data class Case(val accent: AppAccent, val scheme: ColorScheme)

    private val cases = AppAccent.presets.flatMap { accent ->
        listOf(
            Case(accent, appColorScheme(false, accent = accent)),
            Case(accent, appColorScheme(true, accent = accent)),
            Case(accent, appColorScheme(true, true, accent)),
        )
    }
    private val schemes = cases.map { it.scheme }

    private fun contrast(foreground: Color, background: Color): Float {
        val a = foreground.compositeOver(background).luminance()
        val b = background.luminance()
        return (maxOf(a, b) + 0.05f) / (minOf(a, b) + 0.05f)
    }

    @Test fun bodyAndSecondaryTextRemainReadableOnEveryNeutralSurface() {
        cases.forEach { (accent, scheme) ->
            val surfaces = listOf(scheme.background, scheme.surface, scheme.surfaceVariant,
                scheme.surfaceContainerLow, scheme.surfaceContainer, scheme.surfaceContainerHigh,
                scheme.surfaceContainerHighest)
            for (surface in surfaces) {
                assertTrue("Body text on $surface (${accent.id})", contrast(scheme.onSurface, surface) >= 4.5f)
                assertTrue("Secondary text on $surface (${accent.id})", contrast(scheme.onSurfaceVariant, surface) >= 4.5f)
            }
        }
    }

    @Test fun actionsSelectionsAndStatusContainersHaveReadableText() {
        cases.forEach { (accent, scheme) ->
            val pairs = listOf(
                scheme.onPrimary to scheme.primary,
                scheme.onPrimaryContainer to scheme.primaryContainer,
                scheme.onSecondaryContainer to scheme.secondaryContainer,
                scheme.onTertiaryContainer to scheme.tertiaryContainer,
                scheme.onErrorContainer to scheme.errorContainer,
                scheme.inverseOnSurface to scheme.inverseSurface,
            )
            pairs.forEach { (text, surface) ->
                assertTrue("${accent.id}: $text on $surface", contrast(text, surface) >= 4.5f)
            }
        }
    }

    @Test fun successAndErrorAreReadableAndDistinctFromSelection() {
        cases.forEach { (accent, scheme) ->
            assertNotEquals(scheme.primary, scheme.success)
            assertNotEquals(scheme.error, scheme.success)
            for (background in listOf(scheme.surface, scheme.surfaceVariant, scheme.surfaceContainerHigh)) {
                assertTrue("${accent.id} success", contrast(scheme.success, background) >= 4.5f)
                assertTrue("${accent.id} error", contrast(scheme.error, background) >= 4.5f)
            }
        }
    }

    @Test fun oledChangesTheCanvasWithoutLosingReadableSurfaceLayers() {
        val dark = appColorScheme(true)
        val oled = appColorScheme(true, true)
        assertEquals(Color.Black, oled.background)
        assertEquals(Color.Black, oled.surface)
        assertNotEquals(Color.Black, oled.surfaceContainerLow)
        assertEquals(dark.onSurfaceVariant, oled.onSurfaceVariant)
        assertEquals(dark.primary, oled.primary)
        assertEquals(appColorScheme(false), appColorScheme(false, true))
        // Every accent keeps the canvas truly black on OLED.
        AppAccent.presets.forEach { accent ->
            val scheme = appColorScheme(true, true, accent)
            assertEquals(Color.Black, scheme.background)
            assertEquals(Color.Black, scheme.surface)
            assertEquals(Color.Black, scheme.surfaceDim)
        }
    }

    @Test fun inputOutlinesRemainVisibleAgainstTheComposer() {
        cases.forEach { (accent, scheme) ->
            assertTrue("${accent.id} outline", contrast(scheme.outline, scheme.surfaceContainerLow) >= 3f)
            assertTrue("${accent.id} primary", contrast(scheme.primary, scheme.surfaceContainerLow) >= 3f)
        }
    }

    @Test fun compositedMaterialsAndInputStatesRemainReadable() {
        cases.forEach { (accent, scheme) ->
            dev.clawseed.demo.ui.components.GlassLevel.entries.forEach { level ->
                val surface = dev.clawseed.demo.ui.components.glassFill(scheme, level).compositeOver(scheme.background)
                assertTrue("Body on $level (${accent.id})", contrast(scheme.onSurface, surface) >= 4.5f)
                assertTrue("Secondary on $level (${accent.id})", contrast(scheme.onSurfaceVariant, surface) >= 4.5f)
            }
            listOf(scheme.outline, scheme.primary, scheme.error).forEach { boundary ->
                assertTrue("Input state border (${accent.id})", contrast(boundary, scheme.surfaceContainerLow) >= 3f)
            }
            assertTrue(contrast(scheme.error, scheme.surfaceContainerLow) >= 4.5f)
        }
    }

    @Test fun lightRefinementsMeetContrastTargetsAndDarkTokensStayIdentical() {
        val light = appColorScheme(false)
        val mist = clawSeedColors(light, AppAccent.Mist)
        assertEquals(Color(0xFF24505F), mist.primaryActionLabel)
        assertEquals(Color(0xFF2F5D6E), mist.primaryActionBorder)
        assertEquals(Color(0xFFC6CFDB), mist.userBubble)
        assertEquals(Color(0xFF858E9B), mist.inputRestingBorder)
        assertEquals(light.primary.copy(alpha = 0.55f), light.selectedBorder)
        assertEquals(light.outlineVariant, light.cardBorder)

        cases.forEach { (accent, scheme) ->
            val claw = clawSeedColors(scheme, accent)
            if (scheme.surface.luminance() > 0.5f) {
                assertTrue("${accent.id} primary action label", contrast(claw.primaryActionLabel, scheme.primaryContainer) >= 4.5f)
                assertTrue("${accent.id} primary action border", contrast(claw.primaryActionBorder, scheme.primaryContainer) >= 4.5f)
                assertTrue("${accent.id} user bubble on canvas", contrast(claw.userBubble, scheme.surface) >= 1.4f)
                assertTrue("${accent.id} resting input border", contrast(claw.inputRestingBorder, scheme.surfaceContainerLow) >= 3f)
            } else {
                // Dark and OLED keep the original tokens on every accent.
                assertEquals(scheme.primary, claw.primaryActionLabel)
                assertEquals(scheme.primary, claw.primaryActionBorder)
                assertEquals(scheme.surfaceContainerHigh, claw.userBubble)
                assertEquals(scheme.outline, claw.inputRestingBorder)
                assertEquals(scheme.primary, scheme.selectedBorder)
                assertEquals(scheme.outlineVariant, scheme.cardBorder)
            }
        }
    }

    @Test fun personaLabelsAdaptEvenForBlackWhiteAndSaturatedCustomColors() {
        val accents = listOf(Color.Black, Color.White, Color.Red, Color.Blue, Color.Green,
            Color.Yellow, Color(0xFF7C3AED), Color(0xFFDB2777), Color(0xFFCA8A04))
        for (scheme in schemes) for (accent in accents) {
            val background = accent.copy(alpha = 0.12f).compositeOver(scheme.surfaceContainerLow)
            assertTrue(contrast(readablePersonaColor(accent, background), background) >= 4.5f)
            assertTrue(contrast(personaInitialColor(accent), accent) >= 4.5f)
        }
    }

    @Test fun defaultAccentLeavesEverySchemeUntouched() {
        listOf(appColorScheme(false), appColorScheme(true), appColorScheme(true, true)).forEach { scheme ->
            // ColorScheme has no structural equality; the default accent must return
            // the very same instance, which is what keeps the shipped palette intact.
            assertSame(scheme, AppAccent.Mist.applyTo(scheme))
        }
    }

    @Test fun everyPresetIsDistinctAndKeepsTheDefaultLuminance() {
        val light = appColorScheme(false)
        assertEquals(AppAccent.presets.size, AppAccent.presets.map { it.swatch }.distinct().size)
        AppAccent.presets.forEach { accent ->
            val scheme = appColorScheme(false, accent = accent)
            if (accent == AppAccent.Mist) {
                assertEquals(light.primary, scheme.primary)
            } else {
                assertNotEquals(light.primary, scheme.primary)
                // Contrast ratios come from luminance alone; the derived roles must
                // stay as bright as the defaults they replace.
                // 8-bit sRGB channels make very light colors land a step or two off.
                assertEquals("${accent.id} primary luminance", light.primary.luminance(), scheme.primary.luminance(), 0.004f)
                assertEquals("${accent.id} surface luminance", light.surface.luminance(), scheme.surface.luminance(), 0.01f)
                assertTrue("${accent.id} white label", contrast(scheme.onPrimary, scheme.primary) >= 4.5f)
            }
        }
    }

    @Test fun accentSwatchesOnlyTintNeutralsSlightly() {
        val light = appColorScheme(false)
        AppAccent.presets.forEach { accent ->
            val scheme = appColorScheme(false, accent = accent)
            val neutralShift = abs(scheme.surfaceVariant.oklch().chroma - light.surfaceVariant.oklch().chroma)
            assertTrue("${accent.id} neutral chroma", neutralShift <= 0.012f)
        }
    }

    @Test fun customAccentsKeepContrastAcrossTheHueWheel() {
        for (hue in 0 until 360 step 15) {
            val accent = AppAccent.custom(hue.toFloat())
            listOf(appColorScheme(false, accent = accent), appColorScheme(true, accent = accent)).forEach { scheme ->
                assertTrue("hue $hue primary label", contrast(scheme.onPrimary, scheme.primary) >= 4.5f)
                assertTrue("hue $hue body", contrast(scheme.onSurface, scheme.surface) >= 4.5f)
                assertTrue("hue $hue secondary", contrast(scheme.onSurfaceVariant, scheme.surfaceContainerHigh) >= 4.5f)
            }
        }
    }

    @Test fun themeTransitionInterpolatesSchemesAndEndpoints() {
        val light = appColorScheme(false)
        val dark = appColorScheme(true)
        assertSame(light, lerpColorScheme(light, dark, 0f))
        assertSame(dark, lerpColorScheme(light, dark, 1f))
        val half = lerpColorScheme(light, dark, 0.5f)
        assertEquals(androidx.compose.ui.graphics.lerp(light.surface, dark.surface, 0.5f), half.surface)
        assertEquals(androidx.compose.ui.graphics.lerp(light.primary, dark.primary, 0.5f), half.primary)
        assertEquals(androidx.compose.ui.graphics.lerp(light.outlineVariant, dark.outlineVariant, 0.5f), half.outlineVariant)

        val lightRoles = clawSeedColors(light, AppAccent.Mist)
        val darkRoles = clawSeedColors(dark, AppAccent.Mist)
        assertEquals(
            androidx.compose.ui.graphics.lerp(lightRoles.userBubble, darkRoles.userBubble, 0.25f),
            lerpClawSeedColors(lightRoles, darkRoles, 0.25f).userBubble,
        )
    }

    @Test fun customAccentResolvesFromStoredHue() {
        assertEquals(AppAccent.custom(200f), AppAccent.fromId(AppAccent.CustomId, 200f))
        assertEquals(AppAccent.Mist, AppAccent.fromId("mist", 123f))
        assertEquals(AppAccent.Mist, AppAccent.fromId("unknown", 123f))
        assertEquals(360f, AppAccent.custom(400f).hue)
        assertEquals(0f, AppAccent.custom(-5f).hue)
    }
}
