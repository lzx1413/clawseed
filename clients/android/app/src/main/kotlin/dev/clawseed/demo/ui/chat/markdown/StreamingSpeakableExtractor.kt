package dev.clawseed.demo.ui.chat.markdown

/**
 * Turns a still-streaming assistant reply into speakable chunks as it arrives.
 *
 * [String.toSpeakableText] only works on a finished reply because it parses a whole
 * Markdown document. This extractor instead feeds text line by line, tracks fenced code
 * blocks (so half-written fences never leak into speech), and emits at sentence boundaries —
 * or at a clause boundary once a sentence grows past [maxChunkChars] — so speech can start
 * while the model is still generating.
 *
 * One instance handles one turn: call [append] per text delta, then [flush] once the reply
 * is complete (or aborted) and [reset] before reusing it for a new turn.
 */
class StreamingSpeakableExtractor(
    private val maxChunkChars: Int = DEFAULT_MAX_CHUNK_CHARS,
) {
    /** Speakable raw text that has arrived but not been emitted yet. */
    private val textBuffer = StringBuilder()
    /** The line currently being typed (no trailing newline yet). */
    private val lineBuffer = StringBuilder()
    /** How many characters of [lineBuffer] were already copied into [textBuffer]. */
    private var fedInLine = 0
    /** A line that may become a fence or table row is only handled once it is complete. */
    private var lineDeferred = false
    private var inFence = false
    private var emitted = false

    /** True once at least one chunk has been produced for the current turn. */
    val hasOutput: Boolean get() = emitted

    /** Feed a text delta and return every speakable chunk it completed. */
    fun append(delta: String): List<String> {
        if (delta.isEmpty()) return emptyList()
        val chunks = mutableListOf<String>()
        lineBuffer.append(delta)
        while (true) {
            val newline = lineBuffer.indexOf("\n")
            if (newline < 0) {
                feedPartialLine()
                break
            }
            val line = lineBuffer.substring(0, newline)
            lineBuffer.delete(0, newline + 1)
            completeLine(line)
            fedInLine = 0
            lineDeferred = false
        }
        drainSentences(flush = false, out = chunks)
        return chunks
    }

    /** Flush the trailing partial line/sentence once no more text will arrive. */
    fun flush(): List<String> {
        val chunks = mutableListOf<String>()
        if (lineBuffer.isNotEmpty()) {
            val line = lineBuffer.toString()
            lineBuffer.setLength(0)
            completeLine(line)
            fedInLine = 0
            lineDeferred = false
        }
        drainSentences(flush = true, out = chunks)
        return chunks
    }

    fun reset() {
        textBuffer.setLength(0)
        lineBuffer.setLength(0)
        fedInLine = 0
        lineDeferred = false
        inFence = false
        emitted = false
    }

    /**
     * Copy the growable tail of an ordinary line into [textBuffer] so a sentence that ends
     * mid-line can be spoken without waiting for a newline. Fence/table lines wait: their first
     * characters are syntax, not speech.
     */
    private fun feedPartialLine() {
        if (inFence || lineBuffer.isEmpty()) return
        if (!lineDeferred) {
            val firstContent = lineBuffer.firstOrNull { it != ' ' && it != '\t' }
            if (firstContent == null) return
            if (firstContent == '`' || firstContent == '~' || firstContent == '|') {
                lineDeferred = true
            }
        }
        if (lineDeferred) return
        if (lineBuffer.length > fedInLine) {
            textBuffer.append(lineBuffer, fedInLine, lineBuffer.length)
            fedInLine = lineBuffer.length
        }
    }

    private fun completeLine(line: String) {
        val trimmed = line.trim()
        if (isFenceMarker(trimmed)) {
            inFence = !inFence
            return
        }
        if (inFence) return
        if (trimmed.isEmpty()) {
            // A paragraph break is a natural place to end the current sentence.
            textBuffer.append('\n')
            return
        }
        if (TABLE_SEPARATOR.matches(trimmed) && '-' in trimmed) return
        // Ordinary text up to `fedInLine` is already in the buffer; append only the rest.
        val from = fedInLine.coerceIn(0, line.length)
        textBuffer.append(line, from, line.length).append('\n')
    }

    private fun drainSentences(flush: Boolean, out: MutableList<String>) {
        while (textBuffer.isNotEmpty()) {
            val end = sentenceEnd(textBuffer)
            if (end > 0) {
                emit(textBuffer.substring(0, end), out)
                textBuffer.delete(0, end)
                continue
            }
            if (textBuffer.length >= maxChunkChars) {
                val cut = clauseBreak(textBuffer, maxChunkChars)
                val take = if (cut > 0) cut else maxChunkChars
                emit(textBuffer.substring(0, take), out)
                textBuffer.delete(0, take)
                continue
            }
            if (textBuffer.length >= CLAUSE_EMIT_CHARS) {
                // A sentence that is still growing: release the text up to its latest
                // clause boundary instead of waiting for the final period.
                val cut = clauseBreak(textBuffer, textBuffer.length)
                if (cut > 0) {
                    emit(textBuffer.substring(0, cut), out)
                    textBuffer.delete(0, cut)
                    continue
                }
            }
            break
        }
        if (flush && textBuffer.isNotEmpty()) {
            val rest = textBuffer.toString()
            textBuffer.setLength(0)
            emit(rest, out)
        }
    }

    private fun emit(raw: String, out: MutableList<String>) {
        val repaired = MarkdownStreamRepair.repair(raw)
        // A table row without its delimiter row is held back by the repair; read its cells
        // rather than dropping the line.
        val source = if (repaired.isBlank() && raw.isNotBlank()) raw else repaired
        val speakable = source.toSpeakableText()
        if (speakable.isNotBlank()) {
            emitted = true
            out += speakable
        }
    }

    private fun isFenceMarker(trimmed: String): Boolean =
        trimmed.startsWith("```") || trimmed.startsWith("~~~")

    /**
     * Index just past the first sentence terminator, or -1 when the buffer holds no
     * complete sentence yet. A period only counts when followed by whitespace so
     * decimals, versions and hostnames stay in one chunk.
     */
    private fun sentenceEnd(text: CharSequence): Int {
        var i = 0
        while (i < text.length) {
            val c = text[i]
            when {
                c == '\n' -> return i + 1
                c in SENTENCE_TERMINATORS -> {
                    var end = i + 1
                    while (end < text.length && text[end] in SENTENCE_TERMINATORS) end++
                    return end
                }
                c == '.' && (i + 1 >= text.length || text[i + 1].isWhitespace()) -> {
                    val previous = if (i > 0) text[i - 1] else ' '
                    if (!previous.isDigit()) return i + 1
                }
            }
            i++
        }
        return -1
    }

    /**
     * Last clause boundary that still fits in [limit], used to shorten a long
     * sentence so its first audio segment does not wait for the final period.
     */
    private fun clauseBreak(text: CharSequence, limit: Int): Int {
        var best = -1
        val capped = minOf(limit, text.length)
        for (i in 0 until capped) {
            if (text[i] in CLAUSE_BREAKS) best = i + 1
        }
        return if (best >= limit / 3) best else -1
    }

    private companion object {
        const val DEFAULT_MAX_CHUNK_CHARS = 100
        /** Release the first clause of a long running sentence once this much has arrived. */
        const val CLAUSE_EMIT_CHARS = 48
        const val SENTENCE_TERMINATORS = "。！？；…!?;"
        const val CLAUSE_BREAKS = "，,、：: "
        val TABLE_SEPARATOR = Regex("""^\|?[\s:|-]+\|?$""")
    }
}
