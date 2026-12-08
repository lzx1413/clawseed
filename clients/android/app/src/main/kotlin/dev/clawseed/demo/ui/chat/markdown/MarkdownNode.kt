package dev.clawseed.demo.ui.chat.markdown

import androidx.compose.runtime.Immutable

@Immutable
data class MarkdownDocument(val blocks: List<BlockNode>)

@Immutable
sealed interface BlockNode

@Immutable
data class Heading(val level: Int, val inlines: List<InlineNode>) : BlockNode

@Immutable
data class Paragraph(val inlines: List<InlineNode>) : BlockNode

@Immutable
data class CodeFence(
    val language: String?,
    val code: String,
    val closed: Boolean,
) : BlockNode

/** A validated chart payload emitted in a fenced ```visualize block. */
@Immutable
data class Visualization(
    val config: VisualizationConfig?,
    val raw: String,
    val closed: Boolean,
) : BlockNode

@Immutable
data class VisualizationConfig(
    val type: String,
    val title: String?,
    val labels: List<String>,
    val datasets: List<VisualizationDataset>,
    val charts: List<VisualizationChart> = emptyList(),
)

@Immutable
data class VisualizationChart(
    val type: String,
    val title: String?,
    val labels: List<String>,
    val datasets: List<VisualizationDataset>,
)

@Immutable
data class VisualizationDataset(
    val label: String,
    val data: List<Double>,
    val color: String?,
)

/**
 * A `$$…$$` / `\[…\]` display formula. [closed] is false while a streaming reply has not
 * emitted the closing delimiter yet; the renderer then shows the source instead of trying
 * to typeset a half-written formula.
 */
@Immutable
data class DisplayMath(
    val latex: String,
    val closed: Boolean = true,
) : BlockNode

@Immutable
data class Blockquote(val children: List<BlockNode>) : BlockNode

@Immutable
data class BulletList(val items: List<ListItem>, val tight: Boolean) : BlockNode

@Immutable
data class OrderedList(
    val start: Int,
    val items: List<ListItem>,
    val tight: Boolean,
) : BlockNode

@Immutable
data class ListItem(val children: List<BlockNode>)

@Immutable
data class Table(
    val headers: List<List<InlineNode>>,
    val alignments: List<ColumnAlign>,
    val rows: List<List<List<InlineNode>>>,
) : BlockNode

enum class ColumnAlign { LEFT, CENTER, RIGHT, NONE }

@Immutable
data object HorizontalRule : BlockNode

// ─── Inline nodes ───

@Immutable
sealed interface InlineNode

@Immutable
data class Text(val value: String) : InlineNode

@Immutable
data class Emphasis(val children: List<InlineNode>) : InlineNode

@Immutable
data class Strong(val children: List<InlineNode>) : InlineNode

@Immutable
data class Strike(val children: List<InlineNode>) : InlineNode

@Immutable
data class InlineCode(val code: String) : InlineNode

/** A `$…$` / `\(…\)` (and, as a fallback, `$$…$$`) inline formula. */
@Immutable
data class InlineMath(val latex: String) : InlineNode

@Immutable
data class Link(val href: String, val children: List<InlineNode>) : InlineNode

@Immutable
data class Image(val src: String, val alt: String) : InlineNode

@Immutable
data object LineBreak : InlineNode
