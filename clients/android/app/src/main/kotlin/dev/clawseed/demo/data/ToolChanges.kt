package dev.clawseed.demo.data

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull

internal enum class ToolKind { Command, Read, Edit, Write, Search, Other }

/** Arguments the built-in tools read; all optional so unknown plugins still render. */
internal data class ToolArgs(
    val path: String? = null,
    val command: String? = null,
    val oldString: String? = null,
    val newString: String? = null,
    val content: String? = null,
    val pattern: String? = null,
    val query: String? = null,
    val url: String? = null,
)

internal fun parseToolArgs(raw: String): ToolArgs {
    val obj = runCatching { Json.parseToJsonElement(raw) as? JsonObject }.getOrNull() ?: return ToolArgs()
    return ToolArgs(
        path = obj.string("path"),
        command = obj.string("command"),
        oldString = obj.string("old_string"),
        newString = obj.string("new_string"),
        content = obj.string("content"),
        pattern = obj.string("pattern"),
        query = obj.string("query"),
        url = obj.string("url"),
    )
}

private fun JsonObject.string(key: String): String? =
    (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.contentOrNull

internal fun toolKindOf(call: ToolCallInfo): ToolKind = when (call.toolName) {
    "shell", "bash", "shell_exec", "background_run", "linux_exec", "git_operations" -> ToolKind.Command
    "file_read", "pdf_read" -> ToolKind.Read
    "file_edit" -> ToolKind.Edit
    "file_write" -> ToolKind.Write
    "content_search", "glob_search", "web_search_tool", "web_fetch" -> ToolKind.Search
    else -> ToolKind.Other
}

internal enum class DiffLineKind { Added, Removed }

internal data class DiffLine(val kind: DiffLineKind, val text: String)

internal data class ToolDiff(val added: Int, val removed: Int, val lines: List<DiffLine>)

/** A line-level diff of a `file_edit`, or the content a `file_write` added. */
internal fun toolDiffOf(call: ToolCallInfo): ToolDiff? {
    val args = parseToolArgs(call.toolArgs)
    return when (toolKindOf(call)) {
        ToolKind.Edit -> {
            val old = args.oldString ?: return null
            val new = args.newString ?: return null
            diffOf(old, new)
        }

        ToolKind.Write -> {
            val content = args.content ?: return null
            val lines = content.trimEnd('\n').split('\n')
            ToolDiff(added = lines.size, removed = 0, lines = lines.map { DiffLine(DiffLineKind.Added, it) })
        }

        else -> null
    }
}

internal fun diffOf(old: String, new: String): ToolDiff {
    val oldLines = old.split('\n')
    val newLines = new.split('\n')
    if (oldLines.size.toLong() * newLines.size > 400_000L) {
        return ToolDiff(
            added = newLines.size,
            removed = oldLines.size,
            lines = oldLines.map { DiffLine(DiffLineKind.Removed, it) } +
                newLines.map { DiffLine(DiffLineKind.Added, it) },
        )
    }
    val rows = oldLines.size
    val columns = newLines.size
    val lcs = Array(rows + 1) { IntArray(columns + 1) }
    for (i in rows - 1 downTo 0) {
        for (j in columns - 1 downTo 0) {
            lcs[i][j] = if (oldLines[i] == newLines[j]) {
                lcs[i + 1][j + 1] + 1
            } else {
                maxOf(lcs[i + 1][j], lcs[i][j + 1])
            }
        }
    }
    val lines = mutableListOf<DiffLine>()
    var added = 0
    var removed = 0
    var i = 0
    var j = 0
    while (i < rows && j < columns) {
        when {
            oldLines[i] == newLines[j] -> {
                i++
                j++
            }

            lcs[i + 1][j] >= lcs[i][j + 1] -> {
                lines += DiffLine(DiffLineKind.Removed, oldLines[i++])
                removed++
            }

            else -> {
                lines += DiffLine(DiffLineKind.Added, newLines[j++])
                added++
            }
        }
    }
    while (i < rows) {
        lines += DiffLine(DiffLineKind.Removed, oldLines[i++])
        removed++
    }
    while (j < columns) {
        lines += DiffLine(DiffLineKind.Added, newLines[j++])
        added++
    }
    return ToolDiff(added, removed, lines)
}

/** One edit applied to a file in a turn. */
data class FileEdit(val oldText: String, val newText: String)

/**
 * A file a completed turn changed: its counts, the edits that produced them, and the content
 * of the last `file_write` (if any). Built from tool arguments, so it needs no extra metadata.
 */
data class FileChange(
    val path: String,
    val added: Int,
    val removed: Int,
    val edits: List<FileEdit> = emptyList(),
    val writtenContent: String? = null,
)

/** Files changed by [calls], in first-touched order; failed calls are ignored. */
internal fun fileChangesOf(calls: List<ToolCallInfo>): List<FileChange> {
    val byPath = LinkedHashMap<String, MutableChange>()
    for (call in calls) {
        if (call.toolSuccess == false) continue
        val args = parseToolArgs(call.toolArgs)
        val path = args.path ?: continue
        when (toolKindOf(call)) {
            ToolKind.Edit -> {
                val old = args.oldString ?: continue
                val new = args.newString ?: continue
                val diff = diffOf(old, new)
                byPath.getOrPut(path) { MutableChange(path) }.apply {
                    added += diff.added
                    removed += diff.removed
                    edits += FileEdit(old, new)
                }
            }

            ToolKind.Write -> {
                val content = args.content ?: continue
                val lines = content.trimEnd('\n').split('\n').size
                byPath.getOrPut(path) { MutableChange(path) }.apply {
                    added += lines
                    writtenContent = content
                }
            }

            else -> Unit
        }
    }
    return byPath.values.map { change ->
        FileChange(change.path, change.added, change.removed, change.edits, change.writtenContent)
    }
}

private class MutableChange(val path: String) {
    var added = 0
    var removed = 0
    val edits = mutableListOf<FileEdit>()
    var writtenContent: String? = null
}
