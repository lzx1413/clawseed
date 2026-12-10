package dev.clawseed.demo.ui.chat.markdown

import androidx.compose.material3.ColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle

/**
 * Minimal per-language syntax highlighter. Tokenizes keywords, strings, numbers, and comments
 * for a small allow-list of languages; unknown languages return plain text.
 *
 * Not semantic: regexes are line-local and can misfire on strings that contain keywords.
 * Accepted trade-off for chat-rendered code blocks.
 */
internal data class HighlightColors(
    val keyword: Color,
    val literal: Color,
    val comment: Color,
)

internal fun codeHighlightColors(scheme: ColorScheme): HighlightColors = HighlightColors(
    keyword = scheme.tertiary,
    literal = scheme.secondary,
    comment = scheme.outline,
)

private val KOTLIN_KEYWORDS = setOf(
    "fun", "val", "var", "class", "object", "interface", "sealed", "data", "open", "override",
    "private", "public", "internal", "protected", "abstract", "if", "else", "when", "for",
    "while", "do", "return", "null", "true", "false", "import", "package", "this", "super",
    "is", "as", "in", "out", "by", "typealias", "suspend", "companion", "const", "lateinit",
    "init", "try", "catch", "finally", "throw", "break", "continue", "enum",
)

private val JAVA_KEYWORDS = setOf(
    "public", "private", "protected", "static", "final", "abstract", "class", "interface",
    "extends", "implements", "new", "this", "super", "if", "else", "switch", "case", "default",
    "for", "while", "do", "return", "null", "true", "false", "void", "int", "long", "short",
    "byte", "float", "double", "char", "boolean", "try", "catch", "finally", "throw", "throws",
    "break", "continue", "import", "package", "enum", "instanceof",
)

private val PYTHON_KEYWORDS = setOf(
    "def", "class", "if", "elif", "else", "for", "while", "in", "not", "and", "or", "return",
    "yield", "import", "from", "as", "try", "except", "finally", "raise", "True", "False",
    "None", "with", "lambda", "pass", "break", "continue", "global", "nonlocal", "is", "self",
)

private val JS_KEYWORDS = setOf(
    "function", "const", "let", "var", "if", "else", "for", "while", "do", "return", "null",
    "true", "false", "class", "extends", "new", "this", "super", "import", "export", "default",
    "from", "async", "await", "try", "catch", "finally", "throw", "break", "continue", "switch",
    "case", "typeof", "instanceof", "in", "of", "delete", "void", "undefined",
)

private val BASH_KEYWORDS = setOf(
    "if", "then", "else", "elif", "fi", "for", "while", "do", "done", "case", "esac", "in",
    "function", "return", "exit", "break", "continue", "local", "export", "echo", "read", "test",
)

private val GO_KEYWORDS = setOf(
    "func", "var", "const", "type", "struct", "interface", "package", "import", "if", "else",
    "for", "range", "switch", "case", "default", "return", "nil", "true", "false", "break",
    "continue", "defer", "go", "select", "map", "chan",
)

private val RUST_KEYWORDS = setOf(
    "fn", "let", "mut", "const", "static", "struct", "enum", "impl", "trait", "pub", "mod",
    "use", "if", "else", "match", "for", "while", "loop", "return", "true", "false", "None",
    "Some", "self", "Self", "as", "in", "where", "type", "unsafe", "async", "await", "move",
    "ref", "dyn", "extern", "crate", "break", "continue",
)

private val SQL_KEYWORDS = setOf(
    "SELECT", "FROM", "WHERE", "INSERT", "INTO", "VALUES", "UPDATE", "SET", "DELETE", "CREATE",
    "TABLE", "DROP", "ALTER", "ADD", "COLUMN", "INDEX", "UNIQUE", "JOIN", "INNER", "LEFT",
    "RIGHT", "OUTER", "ON", "AS", "AND", "OR", "NOT", "NULL", "IS", "IN", "LIKE", "BETWEEN",
    "ORDER", "BY", "GROUP", "HAVING", "LIMIT", "OFFSET", "DISTINCT", "UNION", "ALL", "CASE",
    "WHEN", "THEN", "ELSE", "END", "TRUE", "FALSE", "select", "from", "where", "insert", "into",
    "values", "update", "set", "delete", "create", "table", "drop", "alter", "as", "and", "or",
    "not", "null", "is", "in", "on", "order", "by", "group", "having", "limit", "distinct",
)

private val C_KEYWORDS = setOf(
    "int", "long", "short", "char", "float", "double", "void", "unsigned", "signed", "const",
    "volatile", "static", "extern", "register", "auto", "struct", "enum", "union", "typedef",
    "if", "else", "switch", "case", "default", "for", "while", "do", "return", "break",
    "continue", "goto", "sizeof", "NULL", "true", "false", "class", "public", "private",
    "protected", "new", "delete", "template", "namespace", "using", "virtual", "override",
)

private fun buildKeywordRegex(keywords: Set<String>): Regex = Regex("\\b(${keywords.joinToString("|")})\\b")

private val KEYWORD_REGEXES: Map<String, Regex> = buildMap {
    val kotlin = buildKeywordRegex(KOTLIN_KEYWORDS)
    put("kotlin", kotlin)
    put("kt", kotlin)
    put("kts", kotlin)
    put("java", buildKeywordRegex(JAVA_KEYWORDS))
    val python = buildKeywordRegex(PYTHON_KEYWORDS)
    put("python", python)
    put("py", python)
    val js = buildKeywordRegex(JS_KEYWORDS)
    put("javascript", js)
    put("js", js)
    put("typescript", js)
    put("ts", js)
    put("jsx", js)
    put("tsx", js)
    val bash = buildKeywordRegex(BASH_KEYWORDS)
    put("bash", bash)
    put("sh", bash)
    put("shell", bash)
    put("zsh", bash)
    val go = buildKeywordRegex(GO_KEYWORDS)
    put("go", go)
    put("golang", go)
    val rust = buildKeywordRegex(RUST_KEYWORDS)
    put("rust", rust)
    put("rs", rust)
    put("sql", buildKeywordRegex(SQL_KEYWORDS))
    val c = buildKeywordRegex(C_KEYWORDS)
    put("c", c)
    put("cpp", c)
    put("c++", c)
    put("h", c)
    put("hpp", c)
}

private val STRING_REGEX = Regex("\"(?:\\\\.|[^\"\\\\])*\"|'(?:\\\\.|[^'\\\\])*'")
private val NUMBER_REGEX = Regex("\\b\\d+(?:\\.\\d+)?\\b")
private val SLASH_COMMENT_REGEX = Regex("//.*")
private val HASH_COMMENT_REGEX = Regex("#.*")
private val BLOCK_COMMENT_REGEX = Regex("/\\*[\\s\\S]*?\\*/")

private data class Span(val range: IntRange, val color: Color)

/** Above this length the block is left plain: highlighting it would block the frame. */
private const val MAX_HIGHLIGHT_CHARS = 20_000

/** Lines per highlighted chunk; chunks are cached so a streaming tail only redoes the last. */
private const val CHUNK_LINES = 200

/** A chunk never grows past this, even when no comment/string boundary was found. */
private const val CHUNK_MAX_LINES = 400

private const val CHUNK_CACHE_ENTRIES = 64

private data class ChunkKey(val code: String, val language: String, val colors: HighlightColors)

private val chunkCache = object : LinkedHashMap<ChunkKey, AnnotatedString>(16, 0.75f, true) {
    override fun removeEldestEntry(eldest: MutableMap.MutableEntry<ChunkKey, AnnotatedString>?): Boolean =
        size > CHUNK_CACHE_ENTRIES
}

/** Long code is split and cached by chunk, so appended streaming text only re-highlights the last. */
internal fun highlightCode(code: String, language: String?, colors: HighlightColors): AnnotatedString {
    if (code.length > MAX_HIGHLIGHT_CHARS) return AnnotatedString(code)
    val lang = language?.lowercase() ?: return AnnotatedString(code)
    val chunks = codeChunks(code)
    if (chunks.size == 1) return highlightChunk(chunks[0], lang, colors)
    return buildAnnotatedString {
        for (chunk in chunks) append(highlightChunk(chunk, lang, colors))
    }
}

private fun highlightChunk(code: String, language: String, colors: HighlightColors): AnnotatedString {
    val key = ChunkKey(code, language, colors)
    synchronized(chunkCache) { chunkCache[key] }?.let { return it }
    val span = highlightCodeUnchunked(code, language, colors)
    synchronized(chunkCache) { chunkCache[key] = span }
    return span
}

/**
 * Split [code] into chunks that can be highlighted on their own, concatenating back to the
 * input. A cut is made at [CHUNK_LINES] when the previous line is blank and the next starts
 * at the left margin (usually the next declaration), and never inside a block comment or a
 * multi-line string. Without such a boundary the chunk is cut at [CHUNK_MAX_LINES].
 */
internal fun codeChunks(code: String): List<String> {
    var line = 0
    var start = 0
    while (line < CHUNK_LINES) {
        val end = code.indexOf('\n', start)
        if (end < 0 || end + 1 == code.length) return listOf(code)
        start = end + 1
        line++
    }

    val lines = mutableListOf<String>()
    var at = 0
    while (at < code.length) {
        val end = code.indexOf('\n', at)
        val next = if (end < 0) code.length else end + 1
        lines.add(code.substring(at, next))
        at = next
    }

    val chunks = mutableListOf<String>()
    var chunkStart = 0
    var comments = 0
    var quote: String? = null
    for (index in lines.indices) {
        val text = lines[index]
        val count = index - chunkStart
        if (count >= CHUNK_MAX_LINES ||
            (count >= CHUNK_LINES && comments == 0 && quote == null &&
                lines[index - 1].isBlank() && TOP_LEVEL_LINE.containsMatchIn(text))
        ) {
            chunks.add(lines.subList(chunkStart, index).joinToString(""))
            chunkStart = index
        }
        // A rough scan: does a block comment or a multi-line string cross this line?
        var i = 0
        while (i < text.length) {
            val open = quote
            if (comments > 0) {
                when {
                    text.startsWith("/*", i) -> { comments++; i += 2 }
                    text.startsWith("*/", i) -> { comments--; i += 2 }
                    else -> i++
                }
            } else if (open != null) {
                when {
                    text[i] == '\\' -> i += 2
                    text.startsWith(open, i) -> { quote = null; i += open.length }
                    else -> i++
                }
            } else {
                when {
                    text.startsWith("//", i) || text[i] == '#' -> break
                    text.startsWith("/*", i) -> { comments++; i += 2 }
                    text[i] == '"' || text[i] == '\'' || text[i] == '`' -> {
                        val mark = text[i]
                        val triple = "" + mark + mark + mark
                        quote = if (text.startsWith(triple, i)) triple else "$mark"
                        i += quote!!.length
                    }
                    else -> i++
                }
            }
        }
        // A single or double quote does not cross lines (apostrophes and Rust lifetimes
        // would otherwise swallow the rest of the file).
        if (quote == "\"" || quote == "'") quote = null
    }
    chunks.add(lines.subList(chunkStart, lines.size).joinToString(""))
    return chunks
}

private val TOP_LEVEL_LINE = Regex("^[A-Za-z0-9_]")

private fun highlightCodeUnchunked(code: String, language: String, colors: HighlightColors): AnnotatedString {
    val lang = language
    val keywordRegex = KEYWORD_REGEXES[lang]
    val hasStrings = lang !in setOf("plain", "text", "")
    val hasNumbers = hasStrings && lang !in setOf("xml", "html")
    if (keywordRegex == null && !hasStrings) return AnnotatedString(code)

    val spans = mutableListOf<Span>()
    val commentRegex = when (lang) {
        "python", "py", "bash", "sh", "shell", "zsh" -> HASH_COMMENT_REGEX
        "xml", "html" -> null
        else -> SLASH_COMMENT_REGEX
    }

    commentRegex?.let { r -> r.findAll(code).forEach { spans += Span(it.range, colors.comment) } }
    BLOCK_COMMENT_REGEX.findAll(code).forEach { spans += Span(it.range, colors.comment) }
    if (hasStrings) STRING_REGEX.findAll(code).forEach { spans += Span(it.range, colors.literal) }
    if (hasNumbers) NUMBER_REGEX.findAll(code).forEach { spans += Span(it.range, colors.literal) }
    keywordRegex?.findAll(code)?.forEach { spans += Span(it.range, colors.keyword) }

    spans.sortWith(compareBy({ it.range.first }, { -(it.range.last - it.range.first) }))
    val kept = mutableListOf<Span>()
    var lastEnd = -1
    for (s in spans) {
        if (s.range.first > lastEnd) {
            kept += s
            lastEnd = s.range.last
        }
    }

    return buildAnnotatedString {
        var pos = 0
        for (s in kept) {
            if (s.range.first > pos) append(code.substring(pos, s.range.first))
            withStyle(SpanStyle(color = s.color)) {
                append(code.substring(s.range.first, s.range.last + 1))
            }
            pos = s.range.last + 1
        }
        if (pos < code.length) append(code.substring(pos))
    }
}
