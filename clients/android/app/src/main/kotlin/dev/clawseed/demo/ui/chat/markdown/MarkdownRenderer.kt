package dev.clawseed.demo.ui.chat.markdown

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.isSpecified
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import dev.clawseed.demo.ui.chat.markdown.math.MathFormula
import dev.clawseed.demo.ui.chat.rememberRichMediaImageLoader
import dev.clawseed.demo.ui.theme.ClawSeedShapes

/**
 * Render a parsed [MarkdownDocument] as a Compose layout. Each block becomes one child of the
 * outer [Column]; inline content is rendered as [androidx.compose.ui.text.AnnotatedString].
 */
@Composable
fun MarkdownContent(
    document: MarkdownDocument,
    modifier: Modifier = Modifier,
    contentColor: Color = MaterialTheme.colorScheme.onSurface,
    streaming: Boolean = false,
) {
    CompositionLocalProvider(LocalContentColor provides contentColor) {
        Column(modifier) {
            document.blocks.forEachIndexed { index, block ->
                BlockRenderer(block, streaming && index == document.blocks.lastIndex)
            }
        }
    }
}

@Composable
private fun BlockRenderer(block: BlockNode, cursor: Boolean) {
    when (block) {
        is Heading -> HeadingBlock(block, cursor)

        is Paragraph -> ParagraphBlock(block, cursor)

        is CodeFence -> {
            if (block.code.isNotBlank() || !block.language.isNullOrBlank()) {
                CodeFenceBlock(
                    language = block.language,
                    code = block.code,
                    modifier = Modifier.padding(vertical = 4.dp),
                    streaming = cursor,
                )
            }
        }

        is Visualization -> VisualizationBlock(
            visualization = block,
            modifier = Modifier.padding(vertical = 4.dp),
        )

        is DisplayMath -> DisplayMathBlock(block)

        is Blockquote -> BlockquoteBlock(block, cursor)

        is BulletList -> BulletListBlock(block, cursor)

        is OrderedList -> OrderedListBlock(block, cursor)

        is Table -> TableBlock(block)

        HorizontalRule -> HorizontalDivider(Modifier.padding(vertical = 8.dp))
    }
}

@Composable
private fun HeadingBlock(block: Heading, cursor: Boolean) {
    val typography = MaterialTheme.typography
    val style = when (block.level) {
        1 -> typography.headlineSmall
        2 -> typography.titleLarge
        3 -> typography.titleMedium
        4 -> typography.titleSmall
        5 -> typography.bodyLarge.copy(fontWeight = FontWeight.Bold)
        else -> typography.bodyMedium.copy(fontWeight = FontWeight.Bold)
    }
    InlineContent(
        inlines = block.inlines,
        cursor = cursor,
        style = style,
        modifier = Modifier.padding(vertical = 4.dp),
    )
}

@Composable
private fun ParagraphBlock(block: Paragraph, cursor: Boolean) {
    if (block.inlines.none { it is Image }) {
        InlineContent(
            inlines = block.inlines,
            cursor = cursor,
            style = MaterialTheme.typography.bodyLarge,
            modifier = Modifier.padding(vertical = 2.dp),
        )
        return
    }

    val segments = mutableListOf<Any>()
    var textRun = mutableListOf<InlineNode>()
    fun flushTextRun() {
        if (textRun.hasVisibleContent()) {
            segments.add(textRun.toList())
        }
        textRun = mutableListOf()
    }

    for (inline in block.inlines) {
        if (inline is Image) {
            flushTextRun()
            segments.add(inline)
        } else {
            textRun.add(inline)
        }
    }
    flushTextRun()

    segments.forEachIndexed { index, segment ->
        when (segment) {
            is Image -> MarkdownImageBlock(segment)
            is List<*> -> InlineContent(
                inlines = segment.filterIsInstance<InlineNode>(),
                cursor = cursor && index == segments.lastIndex,
                style = MaterialTheme.typography.bodyLarge,
                modifier = Modifier.padding(vertical = 2.dp),
            )
        }
    }
}

@Composable
private fun DisplayMathBlock(block: DisplayMath) {
    // A formula still streaming in: show its source, muted, until the closer arrives.
    if (!block.closed) {
        Text(
            text = block.latex,
            style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
        )
        return
    }
    val bodySize = MaterialTheme.typography.bodyLarge.fontSize
    val displaySize = if (bodySize.isSpecified) bodySize * 1.25f else 20.sp
    // Horizontal scroll instead of squishing: wide formulas get their natural width.
    val scroll = rememberScrollState()
    Box(
        modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp).horizontalScroll(scroll),
        contentAlignment = Alignment.Center,
    ) {
        MathFormula(latex = block.latex, display = true, baseSize = displaySize)
    }
}

@Composable
private fun MarkdownImageBlock(image: Image) {
    val src = image.src.takeIf { it.startsWith("https://") }
    if (src == null) {
        Text(
            text = image.alt,
            style = MaterialTheme.typography.bodyLarge,
            modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
        )
        return
    }
    var failed by remember(src) { mutableStateOf(false) }

    if (failed) {
        Text(
            text = image.alt.ifBlank { src },
            style = MaterialTheme.typography.bodyLarge,
            modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
        )
        Text(
            text = src,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.fillMaxWidth().padding(bottom = 4.dp),
        )
        return
    }

    AsyncImage(
        model = src,
        imageLoader = rememberRichMediaImageLoader(),
        contentDescription = image.alt.takeIf { it.isNotBlank() },
        contentScale = ContentScale.Crop,
        onError = { failed = true },
        onSuccess = { failed = false },
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 120.dp, max = 260.dp)
            .padding(vertical = 4.dp)
            .clip(ClawSeedShapes.Content),
    )
}

private fun List<InlineNode>.hasVisibleContent(): Boolean {
    return any { inline ->
        when (inline) {
            is Text -> inline.value.isNotBlank()
            LineBreak -> false
            else -> true
        }
    }
}

@Composable
private fun BlockquoteBlock(block: Blockquote, cursor: Boolean) {
    Row(modifier = Modifier.padding(vertical = 4.dp).height(IntrinsicSize.Min)) {
        VerticalDivider(
            thickness = 3.dp,
            color = MaterialTheme.colorScheme.outline,
            modifier = Modifier.fillMaxHeight(),
        )
        Column(Modifier.padding(start = 8.dp)) {
            block.children.forEachIndexed { index, child ->
                BlockRenderer(child, cursor && index == block.children.lastIndex)
            }
        }
    }
}

@Composable
private fun BulletListBlock(block: BulletList, cursor: Boolean) {
    Column(modifier = Modifier.padding(vertical = 2.dp)) {
        block.items.forEachIndexed { index, item ->
            ListItemRow("•", 16.dp, item, cursor && index == block.items.lastIndex)
        }
    }
}

@Composable
private fun OrderedListBlock(block: OrderedList, cursor: Boolean) {
    Column(modifier = Modifier.padding(vertical = 2.dp)) {
        block.items.forEachIndexed { index, item ->
            ListItemRow("${block.start + index}.", 24.dp, item, cursor && index == block.items.lastIndex)
        }
    }
}

@Composable
private fun ListItemRow(
    marker: String,
    markerWidth: androidx.compose.ui.unit.Dp,
    item: ListItem,
    cursor: Boolean,
) {
    Row {
        Text(
            text = marker,
            style = MaterialTheme.typography.bodyLarge,
            modifier = Modifier.width(markerWidth).padding(end = 4.dp),
        )
        Column(Modifier.fillMaxWidth()) {
            item.children.forEachIndexed { index, child ->
                BlockRenderer(child, cursor && index == item.children.lastIndex)
            }
        }
    }
}

@Composable
private fun TableBlock(block: Table) {
    Box(Modifier.fillMaxWidth().padding(vertical = 4.dp).horizontalScroll(rememberScrollState())) {
        Column {
            if (block.headers.any { it.isNotEmpty() }) {
                TableRow(block.headers, block.alignments, isHeader = true)
                HorizontalDivider()
            }
            for (row in block.rows) {
                TableRow(row, block.alignments, isHeader = false)
            }
        }
    }
}

@Composable
private fun TableRow(
    cells: List<List<InlineNode>>,
    alignments: List<ColumnAlign>,
    isHeader: Boolean,
) {
    Row {
        cells.forEachIndexed { index, cell ->
            InlineContent(
                inlines = cell,
                style = if (isHeader) {
                    MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Bold)
                } else {
                    MaterialTheme.typography.bodyLarge
                },
                textAlign = alignTextFor(alignments.getOrNull(index)),
                modifier = Modifier.width(TABLE_CELL_WIDTH).padding(4.dp),
            )
        }
    }
}

private val TABLE_CELL_WIDTH = 128.dp

private fun alignTextFor(align: ColumnAlign?): TextAlign = when (align) {
    ColumnAlign.LEFT -> TextAlign.Start
    ColumnAlign.CENTER -> TextAlign.Center
    ColumnAlign.RIGHT -> TextAlign.End
    else -> TextAlign.Unspecified
}
