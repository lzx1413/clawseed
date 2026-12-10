package dev.clawseed.demo.ui.chat.components

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import dev.clawseed.demo.data.DiffLineKind
import dev.clawseed.demo.data.FileChange
import dev.clawseed.demo.data.ToolCallInfo
import dev.clawseed.demo.data.ToolDiff
import dev.clawseed.demo.data.ToolKind
import dev.clawseed.demo.data.diffOf
import dev.clawseed.demo.data.parseToolArgs
import dev.clawseed.demo.data.toolDiffOf
import dev.clawseed.demo.data.toolKindOf
import dev.clawseed.demo.ui.chat.markdown.codeHighlightColors
import dev.clawseed.demo.ui.chat.markdown.highlightCode
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import dev.clawseed.demo.ui.theme.success
import kotlinx.serialization.json.Json

internal fun languageForPath(path: String?): String? {
    val name = path?.substringAfterLast('/')?.substringAfterLast('\\') ?: return null
    return when (name.substringAfterLast('.', "").lowercase()) {
        "kt", "kts" -> "kotlin"
        "java" -> "java"
        "py" -> "python"
        "js", "mjs", "cjs" -> "javascript"
        "ts", "tsx" -> "typescript"
        "jsx" -> "javascript"
        "go" -> "go"
        "rs" -> "rust"
        "sh", "bash", "zsh" -> "bash"
        "json" -> "json"
        "yml", "yaml" -> "yaml"
        "toml" -> "toml"
        "md" -> "markdown"
        "xml", "html", "htm", "svg" -> "xml"
        "css" -> "css"
        "scss" -> "scss"
        "sql" -> "sql"
        "c", "h" -> "c"
        "cpp", "cc", "cxx", "hpp" -> "cpp"
        "swift" -> "swift"
        "rb" -> "ruby"
        "php" -> "php"
        "lua" -> "lua"
        "dart" -> "dart"
        "dockerfile" -> "dockerfile"
        else -> null
    }
}

/**
 * The tool-specific part of a call's detail: command + terminal-coloured output, a read file
 * with line numbers, an edit as a diff, or a write as highlighted content. Unknown tools keep
 * the generic parameters/result view.
 */
@Composable
internal fun ToolDetailContent(call: ToolCallInfo) {
    val args = remember(call.toolArgs) { parseToolArgs(call.toolArgs) }
    val mono = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace)
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        when (toolKindOf(call)) {
            ToolKind.Command -> {
                args.command?.takeIf { it.isNotBlank() }?.let { command ->
                    DetailSection(stringResource(R.string.msg_command)) {
                        Text("$ $command", style = mono, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
                ResultSection(call, mono)
            }

            ToolKind.Read -> {
                PathSection(args.path)
                ResultSection(
                    call = call,
                    mono = mono,
                    lineNumbers = true,
                    language = languageForPath(args.path),
                )
            }

            ToolKind.Edit -> {
                PathSection(args.path)
                val diff = remember(call.toolArgs) { toolDiffOf(call) }
                if (call.toolSuccess != false && diff != null) DiffSection(diff)
                if (call.toolSuccess == false) ResultSection(call, mono)
            }

            ToolKind.Write -> {
                PathSection(args.path)
                val content = args.content
                if (call.toolSuccess == false) {
                    ResultSection(call, mono)
                } else if (!content.isNullOrEmpty()) {
                    DetailSection(stringResource(R.string.msg_content)) {
                        CodeLines(content, languageForPath(args.path))
                    }
                }
            }

            ToolKind.Search -> {
                val target = args.pattern ?: args.query ?: args.url
                if (!target.isNullOrBlank()) {
                    DetailSection(stringResource(R.string.msg_parameters)) {
                        Text(target, style = mono, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
                ResultSection(call, mono)
            }

            ToolKind.Other -> {
                if (call.toolArgs.isNotBlank() && call.toolArgs.trim() != "{}") {
                    DetailSection(stringResource(R.string.msg_parameters)) {
                        Text(formatJson(call.toolArgs), style = mono, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
                ResultSection(call, mono)
            }
        }
    }
}

@Composable
private fun PathSection(path: String?) {
    if (path.isNullOrBlank()) return
    DetailSection(stringResource(R.string.msg_file)) {
        SelectionContainer {
            Text(
                text = path,
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun ResultSection(
    call: ToolCallInfo,
    mono: TextStyle,
    lineNumbers: Boolean = false,
    language: String? = null,
) {
    val result = call.toolResult?.takeIf { it.isNotBlank() } ?: return
    val failed = call.toolSuccess == false
    DetailSection(stringResource(R.string.msg_result)) {
        if (lineNumbers && !failed) {
            CodeLines(result, language)
        } else {
            AnsiOutput(result, mono, error = failed)
        }
    }
}

@Composable
private fun DetailSection(title: String, content: @Composable () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        content()
    }
}

/** Terminal output: SGR colours are honoured; overlong output shows its head and tail. */
@Composable
private fun AnsiOutput(text: String, mono: TextStyle, error: Boolean) {
    val scheme = MaterialTheme.colorScheme
    val allLines = remember(text) { text.split('\n') }
    var expanded by remember(text) { mutableStateOf(false) }
    val hidden = allLines.size - HEAD_LINES - TAIL_LINES
    val truncated = hidden > 0 && !expanded

    val annotated: (String) -> AnnotatedString = remember(scheme, error) {
        { chunk ->
            if (error) AnnotatedString(stripAnsi(chunk))
            else ansiAnnotatedString(chunk, scheme)
        }
    }

    Column {
        if (truncated) {
            CodeTextBlock(annotated(allLines.take(HEAD_LINES).joinToString("\n")), mono, error)
            TextButton(onClick = { expanded = true }) {
                Text(stringResource(R.string.msg_show_all_lines, allLines.size))
            }
            CodeTextBlock(annotated(allLines.takeLast(TAIL_LINES).joinToString("\n")), mono, error)
        } else {
            CodeTextBlock(annotated(text), mono, error)
        }
    }
}

@Composable
private fun CodeTextBlock(text: AnnotatedString, mono: TextStyle, error: Boolean) {
    SelectionContainer {
        Text(
            text = text,
            style = mono,
            color = if (error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** File contents with line numbers; overlong files show their head and tail. */
@Composable
private fun CodeLines(code: String, language: String?) {
    val lines = remember(code) { code.trimEnd('\n').split('\n') }
    var expanded by remember(code) { mutableStateOf(false) }
    val hidden = lines.size - HEAD_LINES - TAIL_LINES
    if (hidden > 0 && !expanded) {
        Column {
            CodeText(lines.take(HEAD_LINES), firstLine = 1, language = language)
            TextButton(onClick = { expanded = true }) {
                Text(stringResource(R.string.msg_show_all_lines, lines.size))
            }
            CodeText(
                lines = lines.takeLast(TAIL_LINES),
                firstLine = lines.size - TAIL_LINES + 1,
                language = language,
            )
        }
    } else {
        CodeText(lines, firstLine = 1, language = language)
    }
}

@Composable
private fun CodeText(lines: List<String>, firstLine: Int, language: String?) {
    if (lines.isEmpty()) return
    val scheme = MaterialTheme.colorScheme
    val colors = remember(scheme) { codeHighlightColors(scheme) }
    val code = remember(lines) { lines.joinToString("\n") }
    val highlighted = remember(code, language, colors) { highlightCode(code, language, colors) }
    val lastNumber = firstLine + lines.size - 1
    val gutterWidth = lastNumber.toString().length
    val gutter = remember(lines, firstLine, gutterWidth) {
        buildString {
            for (i in lines.indices) {
                if (i > 0) append('\n')
                append((firstLine + i).toString().padStart(gutterWidth))
            }
        }
    }
    val mono = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace)
    SelectionContainer {
        Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState())) {
            Text(
                text = gutter,
                style = mono,
                color = scheme.onSurfaceVariant.copy(alpha = 0.6f),
                textAlign = TextAlign.End,
            )
            Spacer(Modifier.width(10.dp))
            Text(text = highlighted, style = mono, color = scheme.onSurfaceVariant)
        }
    }
}

/** `+N −M` in the tool row's trailing slot. */
@Composable
internal fun ToolDiffCounts(diff: ToolDiff) = ToolDiffCounts(diff.added, diff.removed)

@Composable
private fun ToolDiffCounts(added: Int, removed: Int) {
    val scheme = MaterialTheme.colorScheme
    val mono = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace)
    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        if (added > 0 || removed == 0) {
            Text("+$added", style = mono, color = scheme.success)
        }
        if (removed > 0) {
            Text("−$removed", style = mono, color = scheme.error)
        }
    }
}

@Composable
private fun DiffSection(diff: ToolDiff) {
    DetailSection(stringResource(R.string.msg_changes)) {
        ToolDiffCounts(diff)
        DiffBlock(diff)
    }
}

/** Red removed / green added rows; long diffs stop at [MAX_DIFF_LINES] with a count. */
@Composable
private fun DiffBlock(diff: ToolDiff) {
    val scheme = MaterialTheme.colorScheme
    val mono = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace)
    Column(
        Modifier
            .fillMaxWidth()
            .clip(ClawSeedShapes.Content)
            .background(scheme.surfaceVariant.copy(alpha = 0.35f))
            .padding(vertical = 4.dp),
    ) {
        for (line in diff.lines.take(MAX_DIFF_LINES)) {
            val added = line.kind == DiffLineKind.Added
            val fill = if (added) scheme.success.copy(alpha = 0.12f) else scheme.error.copy(alpha = 0.12f)
            val ink = if (added) scheme.success else scheme.error
            Row(
                Modifier
                    .fillMaxWidth()
                    .background(fill)
                    .padding(horizontal = 8.dp),
            ) {
                Text(
                    text = if (added) "+" else "−",
                    style = mono,
                    color = ink,
                )
                Spacer(Modifier.width(6.dp))
                SelectionContainer {
                    Text(
                        text = line.text,
                        style = mono,
                        color = scheme.onSurface,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }
        if (diff.lines.size > MAX_DIFF_LINES) {
            Text(
                text = stringResource(R.string.msg_more_lines, diff.lines.size - MAX_DIFF_LINES),
                style = MaterialTheme.typography.labelSmall,
                color = scheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
            )
        }
    }
}

/**
 * The files a completed turn changed, after its process fold: one row per file with `+N −M`;
 * a tap shows the edits (and any `file_write` content) inline.
 */
@Composable
internal fun ChangedFilesCard(files: List<FileChange>, modifier: Modifier = Modifier) {
    if (files.isEmpty()) return
    val scheme = MaterialTheme.colorScheme
    Column(
        modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 4.dp)
            .clip(ClawSeedShapes.Content)
            .background(scheme.surfaceVariant.copy(alpha = 0.35f)),
    ) {
        Row(
            Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = if (files.size == 1) {
                    stringResource(R.string.msg_file_changed)
                } else {
                    stringResource(R.string.msg_files_changed, files.size)
                },
                style = MaterialTheme.typography.labelLarge,
                color = scheme.onSurface,
                modifier = Modifier.weight(1f),
            )
            ToolDiffCounts(files.sumOf { it.added }, files.sumOf { it.removed })
        }
        HorizontalDivider(color = scheme.outlineVariant.copy(alpha = 0.5f))
        for (file in files) {
            ChangedFileRow(file)
        }
    }
}

@Composable
private fun ChangedFileRow(file: FileChange) {
    var expanded by remember(file.path) { mutableStateOf(false) }
    val scheme = MaterialTheme.colorScheme
    val mono = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace)
    Column {
        Row(
            Modifier
                .fillMaxWidth()
                .clickable { expanded = !expanded }
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = file.path,
                style = mono,
                color = scheme.onSurfaceVariant,
                maxLines = 1,
                modifier = Modifier.weight(1f),
            )
            Spacer(Modifier.width(8.dp))
            ToolDiffCounts(file.added, file.removed)
        }
        AnimatedVisibility(visible = expanded) {
            Column(
                Modifier.padding(start = 12.dp, end = 12.dp, bottom = 8.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                for (edit in file.edits) {
                    DiffBlock(diffOf(edit.oldText, edit.newText))
                }
                file.writtenContent?.takeIf { it.isNotEmpty() }?.let { content ->
                    CodeLines(content, languageForPath(file.path))
                }
            }
        }
    }
}

/** Line rows the collapsed view keeps at each end; a tap shows the whole output. */
private const val HEAD_LINES = 120
private const val TAIL_LINES = 40
private const val MAX_DIFF_LINES = 300

private val prettyJson = Json { prettyPrint = true }

/** Same formatter the generic tool view uses for a JSON argument string. */
private fun formatJson(json: String): String {
    return runCatching {
        prettyJson.encodeToString(
            kotlinx.serialization.json.JsonElement.serializer(),
            Json.parseToJsonElement(json),
        )
    }.getOrDefault(json)
}
