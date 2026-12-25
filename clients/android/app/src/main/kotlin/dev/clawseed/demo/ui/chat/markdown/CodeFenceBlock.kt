package dev.clawseed.demo.ui.chat.markdown

import dev.clawseed.demo.ui.components.ClawSeedIconButton
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/** While code streams, it is highlighted again at most this often. */
private const val HIGHLIGHT_INTERVAL_MS = 250L

@Composable
internal fun CodeFenceBlock(
    language: String?,
    code: String,
    modifier: Modifier = Modifier,
    streaming: Boolean = false,
    showHeader: Boolean = true,
) {
    val colorScheme = MaterialTheme.colorScheme
    val highlightColors = remember(colorScheme) { codeHighlightColors(colorScheme) }
    val highlighted = highlightedCode(code, language, highlightColors, streaming)
    val clipboard = LocalClipboardManager.current

    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = ClawSeedShapes.Content,
        color = colorScheme.surfaceVariant,
        contentColor = colorScheme.onSurfaceVariant,
    ) {
        Column {
            if (showHeader) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                    modifier = Modifier.fillMaxWidth().padding(start = 12.dp, end = 4.dp),
                ) {
                    Text(
                        text = language?.takeIf { it.isNotBlank() } ?: "",
                        style = MaterialTheme.typography.labelSmall,
                    )
                    ClawSeedIconButton(
                        onClick = { clipboard.setText(AnnotatedString(code)) },
                        modifier = Modifier.size(48.dp),
                    ) {
                        Icon(
                            imageVector = CopyIcon,
                            contentDescription = stringResource(R.string.common_copy),
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
                HorizontalDivider(color = colorScheme.outline.copy(alpha = 0.2f))
            }
            val scroll = rememberScrollState()
            Box(Modifier.horizontalScroll(scroll).padding(12.dp)) {
                Text(
                    text = highlighted,
                    fontFamily = FontFamily.Monospace,
                    style = MaterialTheme.typography.bodyMedium,
                )
            }
        }
    }
}

/**
 * The highlighted span for [code]. A finished block is highlighted at once. While it streams,
 * the last highlight is reused and only the text appended since then is drawn plain, until
 * the next [HIGHLIGHT_INTERVAL_MS] tick highlights the latest code on a background thread.
 */
@Composable
private fun highlightedCode(
    code: String,
    language: String?,
    colors: HighlightColors,
    streaming: Boolean,
): AnnotatedString {
    if (!streaming) {
        return remember(code, language, colors) { highlightCode(code, language, colors) }
    }
    val latest by rememberUpdatedState(code)
    var base by remember { mutableStateOf(highlightCode(code, language, colors)) }
    var baseCode by remember { mutableStateOf(code) }

    LaunchedEffect(language, colors) {
        while (true) {
            delay(HIGHLIGHT_INTERVAL_MS)
            val text = latest
            if (text == baseCode) continue
            val span = withContext(Dispatchers.Default) { highlightCode(text, language, colors) }
            base = span
            baseCode = text
        }
    }

    return remember(code, base, baseCode) {
        when {
            code == baseCode -> base
            code.startsWith(baseCode) -> buildAnnotatedString {
                append(base)
                append(code.substring(baseCode.length))
            }
            // The text was replaced rather than extended: plain until the next tick.
            else -> AnnotatedString(code)
        }
    }
}

private val CopyIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "ContentCopy",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        path(fill = SolidColor(Color.Black)) {
            moveTo(16f, 1f)
            horizontalLineTo(4f)
            curveTo(2.9f, 1f, 2f, 1.9f, 2f, 3f)
            verticalLineTo(17f)
            horizontalLineTo(4f)
            verticalLineTo(3f)
            horizontalLineTo(16f)
            close()
            moveTo(19f, 5f)
            horizontalLineTo(8f)
            curveTo(6.9f, 5f, 6f, 5.9f, 6f, 7f)
            verticalLineTo(21f)
            curveTo(6f, 22.1f, 6.9f, 23f, 8f, 23f)
            horizontalLineTo(19f)
            curveTo(20.1f, 23f, 21f, 22.1f, 21f, 21f)
            verticalLineTo(7f)
            curveTo(21f, 5.9f, 20.1f, 5f, 19f, 5f)
            close()
            moveTo(19f, 21f)
            horizontalLineTo(8f)
            verticalLineTo(7f)
            horizontalLineTo(19f)
            verticalLineTo(21f)
            close()
        }
    }.build()
}
