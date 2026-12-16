package dev.clawseed.demo.ui.chat.markdown

import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.isSpecified
import androidx.compose.ui.unit.sp
import dev.clawseed.demo.ui.chat.markdown.math.MathFormula

/**
 * Render a list of [InlineNode]s as inline content.
 *
 * Without math this is a single [Text] over an [androidx.compose.ui.text.AnnotatedString],
 * preserving native selection, word wrapping, and alignment. When a formula is present the
 * inlines are split around each formula and laid out as a [FlowRow] of text and [MathFormula]
 * composables: formulas stay atomic at wrap boundaries and text runs wrap within themselves.
 */
@Composable
internal fun InlineContent(
    inlines: List<InlineNode>,
    style: TextStyle,
    modifier: Modifier = Modifier,
    textAlign: TextAlign = TextAlign.Unspecified,
    cursor: Boolean = false,
) {
    if (!inlines.containsMath()) {
        InlineText(inlines, style, modifier, textAlign, cursor)
        return
    }

    val segments = remember(inlines) { inlines.splitAroundMath() }
    val mathSize = if (style.fontSize.isSpecified) style.fontSize else 16.sp
    MathFlow(
        segments = segments,
        style = style,
        mathSize = mathSize,
        modifier = modifier,
        cursor = cursor,
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MathFlow(
    segments: List<InlineSegment>,
    style: TextStyle,
    mathSize: TextUnit,
    modifier: Modifier,
    cursor: Boolean,
) {
    FlowRow(
        modifier = modifier,
        horizontalArrangement = Arrangement.Start,
        verticalArrangement = Arrangement.Center,
        // Top-align keeps adjacent text anchored when a formula (e.g. a fraction) is tall.
        itemVerticalAlignment = Alignment.Top,
    ) {
        for (seg in segments) {
            when (seg) {
                is InlineSegment.TextRun -> {
                    val text = seg.nodes.toAnnotatedString(seg.span, style.fontSize)
                    Text(
                        text = text.flattenNewlines(),
                        style = style,
                        textAlign = TextAlign.Unspecified,
                    )
                }

                is InlineSegment.MathRun -> MathFormula(latex = seg.latex, display = false, baseSize = mathSize)
            }
        }
        if (cursor) StreamingCursor(style)
    }
}

/** The plain path: one [Text], with the blinking caret drawn after the last glyph. */
@Composable
private fun InlineText(
    inlines: List<InlineNode>,
    style: TextStyle,
    modifier: Modifier,
    textAlign: TextAlign,
    cursor: Boolean,
) {
    val text = inlines.toAnnotatedString(style.fontSize)
    if (!cursor) {
        Text(text, modifier = modifier, style = style, textAlign = textAlign)
        return
    }

    var caret by remember { mutableStateOf<Rect?>(null) }
    val color = MaterialTheme.colorScheme.primary
    val opacity by rememberInfiniteTransition(label = "streaming cursor").animateFloat(
        initialValue = 1f,
        targetValue = 0.3f,
        animationSpec = infiniteRepeatable(tween(700), RepeatMode.Reverse),
        label = "cursor opacity",
    )
    Text(
        text = text,
        style = style,
        textAlign = textAlign,
        onTextLayout = { layout ->
            caret = layout.getCursorRect(layout.layoutInput.text.length)
        },
        modifier = modifier.drawWithContent {
            drawContent()
            caret?.let { rect ->
                val stroke = 1.5.dp.toPx()
                val x = rect.left.coerceIn(0f, (size.width - stroke).coerceAtLeast(0f)) + stroke / 2
                val inset = rect.height * 0.15f
                drawLine(color, Offset(x, rect.top + inset), Offset(x, rect.bottom - inset), stroke, alpha = opacity)
            }
        },
    )
}

@Composable
private fun StreamingCursor(style: TextStyle) {
    val color = MaterialTheme.colorScheme.primary
    val opacity by rememberInfiniteTransition(label = "streaming cursor").animateFloat(
        initialValue = 1f,
        targetValue = 0.3f,
        animationSpec = infiniteRepeatable(tween(700), RepeatMode.Reverse),
        label = "cursor opacity",
    )
    Text(
        text = "▍",
        style = style.copy(color = color.copy(alpha = opacity)),
    )
}

private sealed interface InlineSegment {
    data class TextRun(val nodes: List<InlineNode>, val span: SpanStyle?) : InlineSegment
    data class MathRun(val latex: String) : InlineSegment
}

private fun List<InlineNode>.containsMath(): Boolean {
    for (n in this) {
        when (n) {
            is InlineMath -> return true
            is Emphasis -> if (n.children.containsMath()) return true
            is Strong -> if (n.children.containsMath()) return true
            is Strike -> if (n.children.containsMath()) return true
            is Link -> if (n.children.containsMath()) return true
            else -> Unit
        }
    }
    return false
}

/**
 * Split around formulas, flattening emphasis/strong/strike into an inherited [SpanStyle] so
 * a formula inside `*…*` or `**…**` still renders as math instead of raw source. Links stay
 * atomic: math inside a link falls back to the AnnotatedString path.
 */
private fun List<InlineNode>.splitAroundMath(): List<InlineSegment> {
    val out = mutableListOf<InlineSegment>()
    val run = mutableListOf<InlineNode>()
    var runSpan: SpanStyle? = null

    fun flush() {
        if (run.isNotEmpty()) {
            out += InlineSegment.TextRun(run.toList(), runSpan)
            run.clear()
            runSpan = null
        }
    }

    fun walk(nodes: List<InlineNode>, span: SpanStyle?) {
        for (n in nodes) {
            when (n) {
                is InlineMath -> {
                    flush()
                    out += InlineSegment.MathRun(n.latex)
                }

                is Emphasis -> walk(n.children, merge(span, SpanStyle(fontStyle = FontStyle.Italic)))

                is Strong -> walk(n.children, merge(span, SpanStyle(fontWeight = FontWeight.Bold)))

                is Strike -> walk(n.children, merge(span, SpanStyle(textDecoration = TextDecoration.LineThrough)))

                else -> {
                    if (runSpan != span) flush()
                    runSpan = span
                    run += n
                }
            }
        }
    }

    walk(this, null)
    flush()
    return out
}

private fun merge(outer: SpanStyle?, inner: SpanStyle): SpanStyle =
    if (outer == null) inner else outer.merge(inner)

/** A hard break inside a FlowRow item is a layout break, not a line break: flatten to a space. */
private fun androidx.compose.ui.text.AnnotatedString.flattenNewlines(): androidx.compose.ui.text.AnnotatedString =
    if ('\n' !in text) {
        this
    } else {
        androidx.compose.ui.text.AnnotatedString(text.replace('\n', ' '), spanStyles, paragraphStyles)
    }
