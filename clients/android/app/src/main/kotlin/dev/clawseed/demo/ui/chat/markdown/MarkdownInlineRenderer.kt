package dev.clawseed.demo.ui.chat.markdown

import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.isSpecified
import androidx.compose.ui.unit.sp

@Composable
internal fun List<InlineNode>.toAnnotatedString(
    baseFontSize: TextUnit = TextUnit.Unspecified,
): AnnotatedString {
    val colors = MaterialTheme.colorScheme
    return remember(this, colors, baseFontSize) {
        buildAnnotatedString { appendInlines(this@toAnnotatedString, colors, baseFontSize) }
    }
}

/**
 * Same as [toAnnotatedString], with [span] applied over the whole run. Used by the math layout
 * when emphasis/strong/strike were flattened away around an inline formula.
 */
@Composable
internal fun List<InlineNode>.toAnnotatedString(
    span: SpanStyle?,
    baseFontSize: TextUnit,
): AnnotatedString {
    if (span == null) return toAnnotatedString(baseFontSize)
    val colors = MaterialTheme.colorScheme
    return remember(this, colors, span, baseFontSize) {
        buildAnnotatedString {
            withStyle(span) { appendInlines(this@toAnnotatedString, colors, baseFontSize) }
        }
    }
}

private fun AnnotatedString.Builder.appendInlines(
    nodes: List<InlineNode>,
    colors: ColorScheme,
    baseFontSize: TextUnit,
) {
    for (n in nodes) appendInline(n, colors, baseFontSize)
}

private fun AnnotatedString.Builder.appendInline(
    node: InlineNode,
    colors: ColorScheme,
    baseFontSize: TextUnit,
) {
    when (node) {
        is Text -> append(node.value)

        is Strong -> withStyle(SpanStyle(fontWeight = FontWeight.Bold)) {
            appendInlines(node.children, colors, baseFontSize)
        }

        is Emphasis -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
            appendInlines(node.children, colors, baseFontSize)
        }

        is Strike -> withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) {
            appendInlines(node.children, colors, baseFontSize)
        }

        is InlineCode -> withStyle(
            SpanStyle(
                fontFamily = FontFamily.Monospace,
                fontSize = if (baseFontSize.isSpecified) baseFontSize * 0.875f else 14.sp,
                background = colors.surfaceContainerHigh,
            ),
        ) {
            append(node.code)
        }

        is Link -> withLink(
            LinkAnnotation.Url(
                url = node.href,
                styles = TextLinkStyles(
                    style = SpanStyle(
                        color = colors.primary,
                        textDecoration = TextDecoration.Underline,
                    ),
                ),
            ),
        ) {
            appendInlines(node.children, colors, baseFontSize)
        }

        is Image -> append(node.alt)

        // Fallback path: if math reaches the AnnotatedString builder it means the caller
        // didn't use [InlineContent]. Emit the raw LaTeX so nothing is lost.
        is InlineMath -> withStyle(SpanStyle(fontFamily = FontFamily.Monospace)) {
            append(node.latex)
        }

        LineBreak -> append('\n')
    }
}
