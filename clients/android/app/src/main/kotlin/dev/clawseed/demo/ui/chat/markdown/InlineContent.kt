package dev.clawseed.demo.ui.chat.markdown

import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.unit.dp
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextAlign

/**
 * Render a list of [InlineNode]s as a single [Text] composable with [AnnotatedString].
 *
 * Simplified from Kai's version (which had math formula support with FlowRow).
 * Since ClawSeed doesn't need math rendering, this always uses the plain Text path,
 * preserving native text selection, word wrapping, and alignment.
 */
@Composable
internal fun InlineContent(
    inlines: List<InlineNode>,
    style: TextStyle,
    modifier: Modifier = Modifier,
    textAlign: TextAlign = TextAlign.Unspecified,
    cursor: Boolean = false,
) {
    val text = inlines.toAnnotatedString()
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
