package dev.clawseed.demo.ui.chat.components

import androidx.compose.material3.ColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withStyle
import dev.clawseed.demo.ui.theme.success

/**
 * A terminal colour, as written by a shell command: one of the 256 indexed colours, or a
 * 24-bit RGB value (`38;2;r;g;b`).
 */
internal sealed interface AnsiColor {
    data class Indexed(val index: Int) : AnsiColor
    data class Rgb(val red: Int, val green: Int, val blue: Int) : AnsiColor
}

/** A run of terminal output with the style in effect at that point. */
internal data class AnsiSpan(
    val text: String,
    val foreground: AnsiColor? = null,
    val background: AnsiColor? = null,
    val bold: Boolean = false,
    val italic: Boolean = false,
    val underline: Boolean = false,
    val dim: Boolean = false,
)

/** [text] with every CSI / OSC escape removed. */
internal fun stripAnsi(text: String): String = parseAnsi(text).joinToString("") { it.text }

/**
 * Parses SGR sequences into styled runs. Other CSI sequences (cursor movement, erasing) and
 * OSC sequences (titles, hyperlinks) are dropped: the chat shows the final text, not a
 * terminal's screen. A trailing, unfinished escape is dropped instead of shown as garbage.
 */
internal fun parseAnsi(text: String): List<AnsiSpan> {
    val normalized = normalizeCarriageReturns(text)
    val spans = mutableListOf<AnsiSpan>()
    val state = AnsiState()
    val run = StringBuilder()

    fun flush() {
        if (run.isEmpty()) return
        spans += state.toSpan(run.toString())
        run.clear()
    }

    var i = 0
    while (i < normalized.length) {
        val c = normalized[i]
        if (c != ESCAPE) {
            run.append(c)
            i++
            continue
        }
        val next = normalized.getOrNull(i + 1)
        when (next) {
            '[' -> {
                var end = i + 2
                while (end < normalized.length && normalized[end] !in '@'..'~') end++
                if (end >= normalized.length) {
                    // Incomplete sequence: the rest is not text.
                    i = normalized.length
                    continue
                }
                if (normalized[end] == 'm') {
                    flush()
                    state.applySgr(normalized.substring(i + 2, end))
                }
                i = end + 1
            }

            ']' -> {
                var end = i + 2
                while (end < normalized.length) {
                    if (normalized[end] == '\u0007') {
                        end++
                        break
                    }
                    if (normalized[end] == ESCAPE && normalized.getOrNull(end + 1) == '\\') {
                        end += 2
                        break
                    }
                    end++
                }
                i = end
            }

            else -> {
                run.append(c)
                i++
            }
        }
    }
    flush()
    return spans
}

/** Carriage returns overwrite a terminal line; a chat shows the last state of each line. */
private fun normalizeCarriageReturns(text: String): String {
    if ('\r' !in text) return text
    return text.split('\n').joinToString("\n") { line -> line.substringAfterLast('\r') }
}

/** [text] as styled spans, mapping terminal colours onto the chat theme. */
internal fun ansiAnnotatedString(text: String, scheme: ColorScheme): AnnotatedString =
    buildAnnotatedString {
        for (span in parseAnsi(text)) {
            val foreground = span.foreground?.let { ansiColor(it, scheme) } ?: scheme.onSurfaceVariant
            val style = SpanStyle(
                color = if (span.dim) foreground.copy(alpha = 0.65f) else foreground,
                background = span.background?.let { ansiColor(it, scheme) } ?: Color.Unspecified,
                fontWeight = if (span.bold) FontWeight.Bold else null,
                fontStyle = if (span.italic) FontStyle.Italic else null,
                textDecoration = if (span.underline) TextDecoration.Underline else null,
            )
            withStyle(style) { append(span.text) }
        }
    }

private class AnsiState {
    var foreground: AnsiColor? = null
    var background: AnsiColor? = null
    var bold = false
    var italic = false
    var underline = false
    var dim = false

    fun reset() {
        foreground = null
        background = null
        bold = false
        italic = false
        underline = false
        dim = false
    }

    fun toSpan(text: String) = AnsiSpan(
        text = text,
        foreground = foreground,
        background = background,
        bold = bold,
        italic = italic,
        underline = underline,
        dim = dim,
    )

    fun applySgr(params: String) {
        if (params.isEmpty()) {
            reset()
            return
        }
        val parts = params.split(';').map { it.toIntOrNull()?.coerceIn(0, 255) ?: 0 }
        var i = 0
        while (i < parts.size) {
            when (val code = parts[i]) {
                0 -> reset()
                1 -> bold = true
                2 -> dim = true
                3 -> italic = true
                4 -> underline = true
                22 -> {
                    bold = false
                    dim = false
                }
                23 -> italic = false
                24 -> underline = false
                in 30..37 -> foreground = AnsiColor.Indexed(code - 30)
                in 90..97 -> foreground = AnsiColor.Indexed(code - 90 + 8)
                39 -> foreground = null
                in 40..47 -> background = AnsiColor.Indexed(code - 40)
                in 100..107 -> background = AnsiColor.Indexed(code - 100 + 8)
                49 -> background = null
                38, 48 -> {
                    val (color, consumed) = extendedColor(parts, i)
                    if (color != null) {
                        if (code == 38) foreground = color else background = color
                    }
                    i += consumed
                }
            }
            i++
        }
    }
}

/** Reads `5;n` or `2;r;g;b` after a `38` / `48`; returns the colour and how many extra
 * params it consumed (not counting the `38`/`48` itself). */
private fun extendedColor(parts: List<Int>, start: Int): Pair<AnsiColor?, Int> {
    if (start + 1 >= parts.size) return null to 1
    return when (parts[start + 1]) {
        5 -> if (start + 2 < parts.size) {
            AnsiColor.Indexed(parts[start + 2].coerceIn(0, 255)) to 2
        } else {
            null to 1
        }

        2 -> if (start + 4 < parts.size) {
            AnsiColor.Rgb(
                parts[start + 2].coerceIn(0, 255),
                parts[start + 3].coerceIn(0, 255),
                parts[start + 4].coerceIn(0, 255),
            ) to 4
        } else {
            null to 1
        }

        else -> null to 1
    }
}

private fun ansiColor(color: AnsiColor, scheme: ColorScheme): Color = when (color) {
    is AnsiColor.Rgb -> Color(color.red, color.green, color.blue)
    is AnsiColor.Indexed -> indexedColor(color.index, scheme)
}

private fun indexedColor(index: Int, scheme: ColorScheme): Color {
    if (index < 16) {
        val base = when (index % 8) {
            0 -> if (scheme.surface.luminance() < 0.5f) scheme.outline else Color(0xFF303030)
            1 -> scheme.error
            2 -> scheme.success
            3 -> Color(0xFFB58900)
            4 -> scheme.primary
            5 -> Color(0xFF9C5BB5)
            6 -> scheme.tertiary
            else -> scheme.onSurface
        }
        if (index < 8) return base
        // Bright variants: lean towards white on dark surfaces and black on light ones.
        val target = if (scheme.surface.luminance() < 0.5f) Color.White else Color.Black
        return lerp(base, target, 0.28f)
    }
    if (index < 232) {
        val n = index - 16
        fun level(v: Int) = if (v == 0) 0 else 55 + v * 40
        return Color(level(n / 36), level((n % 36) / 6), level(n % 6))
    }
    val gray = 8 + (index - 232) * 10
    return Color(gray, gray, gray)
}

private fun lerp(from: Color, to: Color, fraction: Float): Color = Color(
    red = from.red + (to.red - from.red) * fraction,
    green = from.green + (to.green - from.green) * fraction,
    blue = from.blue + (to.blue - from.blue) * fraction,
    alpha = from.alpha + (to.alpha - from.alpha) * fraction,
)

private const val ESCAPE = '\u001B'
