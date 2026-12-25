package dev.clawseed.demo.ui.chat.components

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.material3.MaterialTheme
import dev.clawseed.demo.ui.chat.markdown.MarkdownContent
import dev.clawseed.demo.ui.chat.markdown.StreamingMarkdownRepair
import dev.clawseed.demo.ui.chat.markdown.chatMarkdownCache
import dev.clawseed.demo.ui.chat.markdown.MarkdownDocument
import dev.clawseed.demo.ui.chat.markdown.Paragraph
import dev.clawseed.demo.ui.chat.markdown.Text
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.flow.conflate

/**
 * Public API for rendering markdown content in chat messages.
 *
 * Thin wrapper that delegates parsing and rendering to the [markdown] package.
 * The [contentColor] parameter allows callers (e.g. ThinkingCard) to override
 * the default onSurface color.
 */
@Composable
fun MarkdownContent(
    content: String,
    modifier: Modifier = Modifier,
    contentColor: Color = MaterialTheme.colorScheme.onSurface,
    cacheDocument: Boolean = true,
    streaming: Boolean = false,
    renderWebBlocks: Boolean = false,
) {
    // A streaming snapshot is never a cache entry: every delta is a new string and
    // would push finished documents out of the LRU.
    val cacheable = cacheDocument && !streaming
    val cached = remember(content, cacheable) {
        if (cacheable) chatMarkdownCache.get(content) else null
    }
    // One repair per row: appended text reuses the scan of its finished lines.
    val repair = remember { StreamingMarkdownRepair() }
    val latestContent by rememberUpdatedState(content)
    val parsed by produceState(cached, cacheable, streaming) {
        // Keep one parser per row. If parsing is slower than the stream, consume
        // the latest snapshot next instead of accumulating cancelled CPU work.
        snapshotFlow { latestContent }.conflate().collect { text ->
            value = withContext(Dispatchers.Default) {
                val source = if (streaming) repair.repair(text) else text
                (if (cacheable) chatMarkdownCache.get(source) else null)
                    ?: chatMarkdownCache.parse(source, cacheable)
            }
        }
    }
    // Keep the previous formatted stream while its next snapshot is parsed.
    // A new row can show its text immediately, without parsing on the UI thread.
    val document = cached ?: parsed ?: remember(content) {
        MarkdownDocument(listOf(Paragraph(listOf(Text(content)))))
    }
    MarkdownContent(
        document = document,
        modifier = modifier,
        contentColor = contentColor,
        streaming = streaming,
        renderWebBlocks = renderWebBlocks,
    )
}
