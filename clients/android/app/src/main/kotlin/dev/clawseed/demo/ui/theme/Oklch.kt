package dev.clawseed.demo.ui.theme

import androidx.compose.ui.graphics.Color
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.pow
import kotlin.math.sin

/**
 * OKLCH, a perceptual color space with three useful knobs: [lightness] stays
 * put while hue rotates, so recoloring a palette does not move contrast.
 *
 * Derived palettes go through this class instead of trusting hand-picked RGB
 * values: every role keeps the default palette's lightness and only its hue
 * and chroma change. Colors outside the sRGB gamut lose chroma until they fit,
 * never lightness.
 */
internal data class Oklch(
    val lightness: Float,
    val chroma: Float,
    val hue: Float,
) {
    /** sRGB color for this value, reducing chroma until it fits the gamut. */
    fun toColor(): Color {
        var candidate = chroma.toDouble().coerceIn(0.0, 0.4)
        val radians = Math.toRadians(normalizeHue(hue).toDouble())
        val cosHue = cos(radians)
        val sinHue = sin(radians)
        while (candidate > 0.0005) {
            val rgb = linearRgb(lightness.toDouble(), candidate * cosHue, candidate * sinHue)
            if (rgb.all { it >= -0.0001 && it <= 1.0001 }) {
                return Color(encode(rgb[0]), encode(rgb[1]), encode(rgb[2]))
            }
            candidate -= 0.0005
        }
        val gray = encode(linearRgb(lightness.toDouble(), 0.0, 0.0)[1])
        return Color(gray, gray, gray)
    }

    companion object {
        fun from(color: Color): Oklch {
            val r = decode(color.red)
            val g = decode(color.green)
            val b = decode(color.blue)
            val l = 0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b
            val m = 0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b
            val s = 0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b
            val lRoot = Math.cbrt(l)
            val mRoot = Math.cbrt(m)
            val sRoot = Math.cbrt(s)
            val lightness = 0.2104542553 * lRoot + 0.7936177850 * mRoot - 0.0040720468 * sRoot
            val a = 1.9779984951 * lRoot - 2.4285922050 * mRoot + 0.4505937099 * sRoot
            val bAxis = 0.0259040371 * lRoot + 0.7827717662 * mRoot - 0.8086757660 * sRoot
            val hue = Math.toDegrees(atan2(bAxis, a))
            return Oklch(lightness.toFloat(), hypot(a, bAxis).toFloat(), normalizeHue(hue.toFloat()))
        }

        private fun normalizeHue(hue: Float): Float {
            val wrapped = hue % 360f
            return if (wrapped < 0f) wrapped + 360f else wrapped
        }

        private fun linearRgb(lightness: Double, a: Double, b: Double): DoubleArray {
            val lRoot = lightness + 0.3963377774 * a + 0.2158037573 * b
            val mRoot = lightness - 0.1055613458 * a - 0.0638541728 * b
            val sRoot = lightness - 0.0894841775 * a - 1.2914855480 * b
            val l = lRoot * lRoot * lRoot
            val m = mRoot * mRoot * mRoot
            val s = sRoot * sRoot * sRoot
            return doubleArrayOf(
                4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
                -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
                -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
            )
        }

        /** sRGB transfer function: linear light to an 0–1 channel value. */
        private fun encode(linear: Double): Float {
            val encoded = if (linear <= 0.0031308) 12.92 * linear
            else 1.055 * linear.pow(1.0 / 2.4) - 0.055
            return encoded.coerceIn(0.0, 1.0).toFloat()
        }

        /** sRGB transfer function: an 0–1 channel value to linear light. */
        private fun decode(channel: Float): Double {
            val value = channel.toDouble()
            return if (value <= 0.04045) value / 12.92 else ((value + 0.055) / 1.055).pow(2.4)
        }
    }
}

internal fun Color.oklch(): Oklch = Oklch.from(this)
