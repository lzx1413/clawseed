package dev.clawseed.demo.ui.chat.markdown

/**
 * Repairs the unfinished tail of a reply that is still streaming in, so Markdown never
 * flickers through wrong layouts: only the last block is touched, and only in ways the
 * finished text will agree with. Ported from dsh-Go's `stream_repair.dart`.
 *
 *  - `**bold`, `*italic`, `~~strike`, `` `code `` are closed for the parser, so the text is
 *    styled from its first letter instead of showing the markers and restyling later.
 *  - `[label](https://exa` renders as the link it is becoming; a half-written image is held
 *    back whole.
 *  - A table shows once its delimiter row is complete, never as a paragraph of pipes first.
 *  - A lone `#`, list marker, `---` / `===` underline, `<tag` or the opening line of a fence
 *    still typing its language is held back for a moment.
 *
 * Display maths is already handled by [BlockScanner] (`closed = false` shows its source).
 */
internal object MarkdownStreamRepair {

    /** [text] (a reply still arriving) with its unfinished tail repaired. */
    fun repair(text: String): String {
        if (text.isEmpty()) return text
        return repairWithScan(text, BlockScan.of(text))
    }

    /**
     * Retains the scan of complete lines while text is appended. The unfinished last line
     * is always rescanned: appending to a fence closer can turn it back into ordinary code.
     *
     * Input must already be prepared Markdown. If the text is replaced or truncated, the
     * prefix no longer matches and the whole scan starts again.
     */
    internal fun repairWithScan(text: String, scan: BlockScan): String {
        val opener = scan.openFenceLineStart
        if (opener != null) {
            // Inside an open fence the code streams as itself, except the opening line
            // while its info string is still being typed.
            val newline = text.indexOf('\n', opener)
            return if (newline == -1) text.substring(0, opener).trimEnd() else text
        }
        val start = scan.lastBlockStart.coerceAtMost(text.length)
        val originalTail = text.substring(start)
        var tail = originalTail
        val table = unfinishedTableAt(tail)
        if (table != -1) tail = tail.substring(0, table).trimEnd()
        tail = dropPartialLastLine(tail)
        tail = repairInline(tail)
        if (tail.isBlank()) return text.substring(0, start).trimEnd()
        if (tail == originalTail) return text
        return text.replaceRange(start, text.length, tail)
    }

    // =========================================================================================
    // Block scan
    // =========================================================================================

    /** Where the last block starts and whether the text ends inside a fence. */
    internal class BlockScan private constructor() {
        var lastBlockStart = 0
        private var openFenceLine: Int? = null
        private var fenceChar: Char? = null
        private var fenceLength = 0

        val openFenceLineStart: Int? get() = if (fenceChar == null) null else openFenceLine

        fun copy(): BlockScan {
            val copy = BlockScan()
            copy.lastBlockStart = lastBlockStart
            copy.openFenceLine = openFenceLine
            copy.fenceChar = fenceChar
            copy.fenceLength = fenceLength
            return copy
        }

        fun addLine(line: String, offset: Int) {
            val fence = FENCE.find(line)
            val open = fenceChar
            if (open != null) {
                val close = FENCE_CLOSE.find(line)
                if (close != null) {
                    val run = close.groupValues[1]
                    if (run[0] == open && run.length >= fenceLength) {
                        fenceChar = null
                        lastBlockStart = offset + line.length + 1
                    }
                }
            } else if (fence != null) {
                val run = fence.groupValues[1]
                fenceChar = run[0]
                fenceLength = run.length
                openFenceLine = offset
            } else if (line.isBlank() || !NON_QUOTE_TEXT.containsMatchIn(line)) {
                lastBlockStart = offset + line.length + 1
            }
        }

        companion object {
            fun empty(): BlockScan = BlockScan()

            fun of(text: String): BlockScan {
                val scan = BlockScan()
                val lines = text.split('\n').toMutableList()
                // "abc\n" is one line, not a line and a blank one.
                if (lines.size > 1 && lines.last().isEmpty()) lines.removeAt(lines.lastIndex)
                var offset = 0
                for (line in lines) {
                    scan.addLine(line, offset)
                    offset += line.length + 1
                }
                if (scan.lastBlockStart > text.length) scan.lastBlockStart = text.length
                return scan
            }
        }
    }

    // =========================================================================================
    // Unfinished table
    // =========================================================================================

    /**
     * Where a table at the end of [tail] starts when its delimiter row is not complete yet
     * (-1 when there is none): its header row would otherwise show as a paragraph of pipes
     * and then jump into a grid.
     */
    private fun unfinishedTableAt(tail: String): Int {
        if ('|' !in tail) return -1
        val lines = tail.replace(TRAILING_NEWLINES, "").split('\n')
        if (lines.isEmpty()) return -1
        var first = lines.size
        while (first > 0 && TABLE_ROW.containsMatchIn(lines[first - 1])) first--
        // The delimiter row itself may be what is still arriving (`|---|--`).
        if (first == lines.size && first > 0 && DELIMITER_START.containsMatchIn(lines.last())) {
            first--
            while (first > 0 && TABLE_ROW.containsMatchIn(lines[first - 1])) first--
        }
        if (first >= lines.size || !TABLE_ROW.containsMatchIn(lines[first])) return -1
        var offset = 0
        for (i in 0 until first) offset += lines[i].length + 1
        if (first + 1 >= lines.size) return offset
        val header = tableCells(lines[first])
        val delimiter = tableCells(lines[first + 1])
        if (delimiter.size < header.size || delimiter.any { !DELIMITER_CELL.matches(it) }) return offset
        return -1
    }

    private fun tableCells(row: String): List<String> {
        var t = row.trim().replaceFirst(QUOTE_PREFIX, "").trim()
        if (t.startsWith("|")) t = t.substring(1)
        if (t.endsWith("|") && !t.endsWith("\\|")) t = t.substring(0, t.length - 1)
        if (t.isBlank()) return emptyList()
        return t.split(UNESCAPED_PIPE)
    }

    /** Lines that are only the start of a construct: a heading or list marker with no text
     * yet, a setext / rule underline still growing, a bare quote marker, or the first
     * backticks of a fence. */
    private fun dropPartialLastLine(tail: String): String {
        val cut = tail.lastIndexOf('\n')
        val last = tail.substring(cut + 1)
        if (last.isEmpty() || !PARTIAL_LINE.matches(last)) return tail
        return if (cut == -1) "" else tail.substring(0, cut)
    }

    // =========================================================================================
    // Inline repair
    // =========================================================================================

    private class Opener(val marker: String, val at: Int)

    /** What a scan of the last block found still open. */
    private class InlineScan(val text: String) {
        private val n = text.length
        private val trimmedEnd = text.trimEnd().length
        val openers = mutableListOf<Opener>()
        var openCode: Int? = null
        var codeRun = 0
        var openLinkTarget: Int? = null
        var openImage: Int? = null

        /** A marker run at the very end that neither opened nor closed anything. */
        private var dangling: Int? = null

        init {
            scan()
        }

        private fun scan() {
            val brackets = ArrayDeque<Int>()
            var i = 0
            while (i < n) {
                val c = text[i]
                if (c == '\\' && i + 1 < n) {
                    val next = text[i + 1]
                    // Maths is opaque: its `_` and `*` are not emphasis.
                    if (next == '(' || next == '[') {
                        val closer = if (next == '(') "\\)" else "\\]"
                        val close = text.indexOf(closer, i + 2)
                        if (close == -1) break
                        i = close + 2
                        continue
                    }
                    i += 2
                    continue
                }
                if (c == '`') {
                    var run = 0
                    while (i + run < n && text[i + run] == '`') run++
                    val close = closingRun(text, i + run, run)
                    if (close == -1) {
                        openCode = i
                        codeRun = run
                        break
                    }
                    i = close + run
                    continue
                }
                if (c == '*' || c == '_' || c == '~') {
                    i = delimiterRun(i, c)
                    continue
                }
                if (c == '[') {
                    brackets.addLast(i)
                } else if (c == ']' && brackets.isNotEmpty()) {
                    val label = brackets.removeLast()
                    if (i + 1 < n && text[i + 1] == '(') {
                        val close = LINK_TARGET_END.find(text, i + 2)?.range?.first ?: -1
                        if (close == -1 || text[close] == '\n') {
                            if (label > 0 && text[label - 1] == '!') {
                                openImage = label - 1
                            } else {
                                openLinkTarget = i + 1
                            }
                            break
                        }
                        i = close + 1
                        continue
                    }
                }
                i++
            }
            // An image label still being typed (`![al`).
            for (b in brackets) {
                if (b > 0 && text[b - 1] == '!') {
                    openImage = openImage?.let { minOf(it, b - 1) } ?: (b - 1)
                }
            }
        }

        private fun delimiterRun(i: Int, c: Char): Int {
            var run = 0
            while (i + run < n && text[i + run] == c) run++
            val before = if (i == 0) '\n' else text[i - 1]
            val after = if (i + run < n) text[i + run] else '\n'
            val leftFlanking = !isSpace(after) && (!isPunct(after) || isSpace(before) || isPunct(before))
            val rightFlanking = !isSpace(before) && (!isPunct(before) || isSpace(after) || isPunct(after))
            var canOpen = leftFlanking
            var canClose = rightFlanking
            if (c == '_') {
                // `snake_case` is not emphasis.
                canOpen = leftFlanking && (!rightFlanking || isPunct(before))
                canClose = rightFlanking && (!leftFlanking || isPunct(after))
            }
            val markers: List<String> = when {
                c == '~' && run == 2 -> listOf("~~")
                c == '~' -> emptyList()
                run == 1 -> listOf("$c")
                run == 2 -> listOf("$c$c")
                run == 3 -> listOf("$c$c", "$c")
                else -> emptyList()
            }
            var used = false
            for (marker in markers) {
                val open = if (canClose) openers.indexOfLast { it.marker == marker } else -1
                if (open != -1) {
                    while (openers.size > open) openers.removeAt(openers.lastIndex)
                    used = true
                } else if (canOpen) {
                    val at = i + if (marker.length < run && marker.length == 1) run - 1 else 0
                    openers.add(Opener(marker, at))
                    used = true
                }
            }
            if (!used && i + run >= trimmedEnd) dangling = i
            return i + run
        }

        /** Where the block has to be cut: a half-written image, a half-written HTML tag,
         * or a marker (code or emphasis) with nothing after it yet. */
        val cut: Int
            get() {
                var at = text.length
                dangling?.let { if (it < at) at = it }
                openImage?.let { if (it < at) at = it }
                openCode?.let { code ->
                    if (code < at && text.substring(code + codeRun).isBlank()) at = code
                }
                val scanned = openCode ?: openLinkTarget ?: at
                val limit = if (scanned < at) scanned else at
                val tag = TAG.find(text.substring(0, limit))
                if (tag != null && tag.range.first < at) at = tag.range.first
                for (opener in openers) {
                    val from = opener.at + opener.marker.length
                    if (opener.at < at && from <= at && text.substring(from, at).isBlank()) {
                        at = opener.at
                        break
                    }
                }
                return at
            }
    }

    /** Closes what the last block left open: emphasis, a code span, a link destination;
     * holds back a half-written image or HTML tag. */
    private fun repairInline(tail: String): String {
        if (!INLINE_REPAIR_MARKER.containsMatchIn(tail)) return tail
        var text = tail
        var scan = InlineScan(text)
        // Each cut can expose another unfinished marker (`**a *` → `**a`).
        for (guard in 0 until 8) {
            val cut = scan.cut
            if (cut >= text.length) break
            text = text.substring(0, cut).trimEnd()
            scan = InlineScan(text)
        }
        scan.openLinkTarget?.let { link ->
            // The label renders as the link it is becoming; `#` opens nothing.
            text = text.substring(0, link) + "(#)"
        }
        val code = scan.openCode
        if (code == null && scan.openers.isEmpty()) return text
        val out = StringBuilder(text.trimEnd())
        if (code != null) repeat(scan.codeRun) { out.append('`') }
        for (opener in scan.openers.asReversed()) out.append(opener.marker)
        return out.toString()
    }

    private fun closingRun(text: String, from: Int, run: Int): Int {
        var k = from
        while (true) {
            val close = text.indexOf('`', k)
            if (close == -1) return -1
            var len = 0
            while (close + len < text.length && text[close + len] == '`') len++
            if (len == run) return close
            k = close + len
        }
    }

    private fun isSpace(c: Char): Boolean =
        c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == ' ' || c == '　'

    private fun isPunct(c: Char): Boolean {
        val unit = c.code
        if (unit < 0x80) return c in ASCII_PUNCTUATION
        // CJK and full-width punctuation count, so `**「重点」**` still pairs.
        return unit in 0x3000..0x303F || unit in 0xFF00..0xFF65 || unit == 0x2014 || unit == 0x2026
    }

    private const val ASCII_PUNCTUATION = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~"

    private val NON_QUOTE_TEXT = Regex("[^\\s>]")
    private val FENCE = Regex("""^[ \t]*(?:>[ \t]?)*[ \t]*(`{3,}|~{3,})(?!.*`)""")
    private val FENCE_CLOSE = Regex("""^[ \t]*(?:>[ \t]?)*[ \t]*(`{3,}|~{3,})[ \t]*$""")

    private val TABLE_ROW = Regex("""^[ \t]*(?:>[ \t]?)*[ \t]*\|""")
    private val DELIMITER_START = Regex("""^[ \t]*(?:>[ \t]?)*[ \t]*:?-""")
    private val DELIMITER_CELL = Regex("""^\s*:?-+:?\s*$""")
    private val TRAILING_NEWLINES = Regex("\\n+$")
    private val QUOTE_PREFIX = Regex("""^(?:>[ \t]?)*""")
    private val UNESCAPED_PIPE = Regex("""(?<!\\)\|""")

    private val PARTIAL_LINE = Regex(
        """^[ \t]*(?:>[ \t]?)*[ \t]*(?:#{1,6}|[-*+]|\d{1,9}[.)]|=+|-{2}|_{1,2}|\*{2}|`{1,2}|~{1,2}|>|${'$'}{1,2})?[ \t]*$""",
    )

    private val INLINE_REPAIR_MARKER = Regex("[`*_~\\[<]")
    private val LINK_TARGET_END = Regex("[)\\n]")
    private val TAG = Regex("<[A-Za-z/!][^<>\\n]*$")
}

/**
 * The same repair as [MarkdownStreamRepair.repair], reusing the scan of complete lines while
 * text is appended. Keep one per streaming body: the unfinished last line is always rescanned,
 * while everything before it is final.
 */
internal class StreamingMarkdownRepair {
    private var previous = ""
    private var offset = 0
    private var prefix = MarkdownStreamRepair.BlockScan.empty()

    fun repair(text: String): String {
        if (!text.startsWith(previous)) {
            offset = 0
            prefix = MarkdownStreamRepair.BlockScan.empty()
        }
        previous = text
        if (text.isEmpty()) return text
        while (true) {
            val end = text.indexOf('\n', offset)
            if (end == -1) break
            prefix.addLine(text.substring(offset, end), offset)
            offset = end + 1
        }
        val scan = prefix.copy()
        if (offset < text.length) scan.addLine(text.substring(offset), offset)
        if (scan.lastBlockStart > text.length) scan.lastBlockStart = text.length
        return MarkdownStreamRepair.repairWithScan(text, scan)
    }
}
