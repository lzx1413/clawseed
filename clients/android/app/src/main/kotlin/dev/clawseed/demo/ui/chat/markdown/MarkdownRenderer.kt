package dev.clawseed.demo.ui.chat.markdown

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.isSpecified
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import dev.clawseed.demo.ui.chat.components.WebDocumentCard
import dev.clawseed.demo.ui.chat.components.webDocumentKind
import dev.clawseed.demo.ui.chat.markdown.math.MathFormula
import dev.clawseed.demo.ui.chat.rememberRichMediaImageLoader
import dev.clawseed.demo.ui.theme.ClawSeedShapes

/** Assistant replies render closed ```html / ```svg fences as sandboxed previews. */
internal val LocalRenderWebDocumentBlocks = staticCompositionLocalOf { false }

/** While a reply streams, closed fences stay as source instead of creating WebViews. */
internal val LocalMarkdownStreaming = staticCompositionLocalOf { false }

internal const val MarkdownBlockGapEm = 1.15f
internal const val MarkdownListGutterEm = 1.375f
internal const val MarkdownListMarkerGapEm = 0.375f
private const val LIST_ORDERED_DIGIT_EM = 0.6f
private const val LIST_ORDERED_DOT_EM = 0.3f

internal fun markdownHeadingMetrics(level: Int): Pair<Float, Float> = when (level) {
    1 -> 20f to 1.4f
    2 -> 18f to 1.4f
    3 -> 16.5f to 1.45f
    4 -> 16f to 1.45f
    5 -> 15f to 1.45f
    else -> 15f to 1.45f
}

internal fun orderedListGutterEm(lastNumber: Int): Float {
    val digits = lastNumber.coerceAtLeast(1).toString().length
    val markerEm = digits * LIST_ORDERED_DIGIT_EM + LIST_ORDERED_DOT_EM
    return maxOf(MarkdownListGutterEm, markerEm + MarkdownListMarkerGapEm)
}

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
    renderWebBlocks: Boolean = false,
) {
    CompositionLocalProvider(
        LocalContentColor provides contentColor,
        LocalRenderWebDocumentBlocks provides renderWebBlocks,
        LocalMarkdownStreaming provides streaming,
    ) {
        Column(
            modifier,
            verticalArrangement = Arrangement.spacedBy(markdownBlockGap()),
        ) {
            document.blocks.forEachIndexed { index, block ->
                BlockRenderer(block, streaming && index == document.blocks.lastIndex)
            }
        }
    }
}

@Composable
private fun bodyTextStyle(): TextStyle = MaterialTheme.typography.bodyLarge

@Composable
private fun markdownBlockGap(): Dp {
    val density = LocalDensity.current
    val fontSize = MaterialTheme.typography.bodyLarge.fontSize
    return with(density) {
        (if (fontSize.isSpecified) fontSize else 16.sp).toDp() * MarkdownBlockGapEm
    }
}

@Composable
private fun headingStyle(level: Int): TextStyle {
    val (sizeSp, lineHeightFactor) = markdownHeadingMetrics(level)
    return bodyTextStyle().copy(
        fontSize = sizeSp.sp,
        lineHeight = (sizeSp * lineHeightFactor).sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.sp,
    )
}

@Composable
private fun BlockRenderer(block: BlockNode, cursor: Boolean) {
    when (block) {
        is Heading -> HeadingBlock(block, cursor)

        is Paragraph -> ParagraphBlock(block, cursor)

        is CodeFence -> {
            if (block.code.isNotBlank() || !block.language.isNullOrBlank()) {
                val webKind = webDocumentKind(block.language)
                if (webKind != null && block.closed && LocalRenderWebDocumentBlocks.current &&
                    !LocalMarkdownStreaming.current && block.code.isNotBlank()
                ) {
                    WebDocumentCard(
                        kind = webKind,
                        content = block.code,
                        modifier = Modifier.padding(vertical = 4.dp),
                    )
                } else {
                    CodeFenceBlock(
                        language = block.language,
                        code = block.code,
                        streaming = cursor,
                    )
                }
            }
        }

        is Visualization -> VisualizationBlock(visualization = block)

        is DisplayMath -> DisplayMathBlock(block)

        is Blockquote -> BlockquoteBlock(block, cursor)

        is BulletList -> BulletListBlock(block, cursor)

        is OrderedList -> OrderedListBlock(block, cursor)

        is Table -> TableBlock(block)

        HorizontalRule -> HorizontalDivider(Modifier.padding(vertical = 2.dp))
    }
}

@Composable
private fun HeadingBlock(block: Heading, cursor: Boolean) {
    InlineContent(
        inlines = block.inlines,
        cursor = cursor,
        style = headingStyle(block.level),
    )
}

@Composable
private fun ParagraphBlock(block: Paragraph, cursor: Boolean) {
    val bodyStyle = bodyTextStyle()
    if (block.inlines.none { it is Image }) {
        InlineContent(
            inlines = block.inlines,
            cursor = cursor,
            style = bodyStyle,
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

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        segments.forEachIndexed { index, segment ->
            when (segment) {
                is Image -> MarkdownImageBlock(segment)
                is List<*> -> InlineContent(
                    inlines = segment.filterIsInstance<InlineNode>(),
                    cursor = cursor && index == segments.lastIndex,
                    style = bodyStyle,
                )
            }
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
            modifier = Modifier.fillMaxWidth(),
        )
        return
    }
    val bodySize = MaterialTheme.typography.bodyLarge.fontSize
    val displaySize = if (bodySize.isSpecified) bodySize * 1.25f else 20.sp
    // Horizontal scroll instead of squishing: wide formulas get their natural width.
    val scroll = rememberScrollState()
    Box(
        modifier = Modifier.fillMaxWidth().horizontalScroll(scroll),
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
            style = bodyTextStyle(),
            modifier = Modifier.fillMaxWidth(),
        )
        return
    }
    var failed by remember(src) { mutableStateOf(false) }

    if (failed) {
        Column(
            modifier = Modifier.fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = image.alt.ifBlank { src },
                style = bodyTextStyle(),
            )
            Text(
                text = src,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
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
    Row(modifier = Modifier.fillMaxWidth().height(IntrinsicSize.Min)) {
        VerticalDivider(
            thickness = 3.dp,
            color = MaterialTheme.colorScheme.outlineVariant,
            modifier = Modifier.fillMaxHeight(),
        )
        CompositionLocalProvider(
            LocalContentColor provides MaterialTheme.colorScheme.onSurfaceVariant,
        ) {
            Column(
                modifier = Modifier.weight(1f).padding(start = 10.dp),
                verticalArrangement = Arrangement.spacedBy(markdownBlockGap()),
            ) {
                block.children.forEachIndexed { index, child ->
                    BlockRenderer(child, cursor && index == block.children.lastIndex)
                }
            }
        }
    }
}

@Composable
private fun BulletListBlock(block: BulletList, cursor: Boolean) {
    MarkdownListBlock(
        items = block.items,
        markers = List(block.items.size) { null },
        gutterEm = MarkdownListGutterEm,
        tight = block.tight,
        cursor = cursor,
    )
}

@Composable
private fun OrderedListBlock(block: OrderedList, cursor: Boolean) {
    val lastNumber = block.start + block.items.size - 1
    MarkdownListBlock(
        items = block.items,
        markers = block.items.mapIndexed { index, _ -> "${block.start + index}." },
        gutterEm = orderedListGutterEm(lastNumber),
        tight = block.tight,
        cursor = cursor,
    )
}

@Composable
private fun MarkdownListBlock(
    items: List<ListItem>,
    markers: List<String?>,
    gutterEm: Float,
    tight: Boolean,
    cursor: Boolean,
) {
    val bodyStyle = bodyTextStyle()
    val colors = MaterialTheme.colorScheme
    val density = LocalDensity.current
    val fontSize = if (bodyStyle.fontSize.isSpecified) bodyStyle.fontSize else 16.sp
    val lineHeight = if (bodyStyle.lineHeight.isSpecified) bodyStyle.lineHeight else 26.4.sp
    val em = with(density) { fontSize.toDp() }
    val gutter = em * gutterEm
    val markerGap = em * MarkdownListMarkerGapEm
    val lineHeightDp = with(density) { lineHeight.toDp() }
    val itemGap = if (tight) 2.dp else markdownBlockGap()
    val markerStyle = bodyStyle.copy(
        color = colors.onSurfaceVariant,
        fontWeight = FontWeight.Normal,
    )

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(itemGap),
    ) {
        items.forEachIndexed { index, item ->
            Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.Top) {
                val marker = markers.getOrNull(index)
                if (marker == null) {
                    Box(
                        modifier = Modifier.width(gutter).height(lineHeightDp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Box(
                            modifier = Modifier
                                .size(5.dp)
                                .clip(CircleShape)
                                .background(colors.onSurfaceVariant),
                        )
                    }
                } else {
                    Box(
                        modifier = Modifier.width(gutter).padding(end = markerGap),
                        contentAlignment = Alignment.TopEnd,
                    ) {
                        Text(
                            text = marker,
                            style = markerStyle,
                            maxLines = 1,
                            softWrap = false,
                        )
                    }
                }
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(itemGap),
                ) {
                    item.children.forEachIndexed { childIndex, child ->
                        BlockRenderer(
                            child,
                            cursor && index == items.lastIndex &&
                                childIndex == item.children.lastIndex,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun TableBlock(block: Table) {
    Box(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState())) {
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
                    bodyTextStyle().copy(fontWeight = FontWeight.Bold)
                } else {
                    bodyTextStyle()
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
