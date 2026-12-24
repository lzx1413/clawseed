package dev.clawseed.demo.ui.chat

import dev.clawseed.demo.data.ChatEntry
import dev.clawseed.demo.data.ToolCallInfo
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull

/** Built-in tool whose successful calls replace the conversation's todo list. */
internal const val TODO_TOOL_NAME = "todo_write"
internal const val MAX_TODO_ITEMS = 30
internal const val MAX_TODO_CONTENT_CHARS = 200

enum class TodoStatus { PENDING, IN_PROGRESS, COMPLETED }

data class TodoItem(val content: String, val status: TodoStatus)

/**
 * Presentation summary for one conversation's current todo list.
 *
 * Mirrors the dsh-Go dock: the item being worked on is the first in-progress
 * item, or the first unfinished item once nothing is marked in progress.
 */
internal data class TodoSummary(
    val items: List<TodoItem>,
    val running: Boolean,
) {
    val total: Int get() = items.size
    val completed: Int get() = items.count { it.status == TodoStatus.COMPLETED }
    val allDone: Boolean get() = items.isNotEmpty() && completed == total
    val fraction: Float get() = if (items.isEmpty()) 0f else completed.toFloat() / total

    val current: TodoItem? get() =
        items.firstOrNull { it.status == TodoStatus.IN_PROGRESS }
            ?: items.firstOrNull { it.status != TodoStatus.COMPLETED }

    val currentInProgress: Boolean
        get() = running && current?.status == TodoStatus.IN_PROGRESS
}

/**
 * Folds the current todo list from chronological chat entries.
 *
 * - Each new user message starts a turn and clears the list.
 * - A successful `todo_write` call replaces it with its complete `todos` array.
 * - Failed, incomplete, or malformed calls are ignored; empty lists clear it.
 * - Assistant replies and turn endings keep the list until the next user turn.
 *
 * [ChatEntry.TurnActivity] wraps completed-turn activity, so its nested entries
 * are visited in order while preserving user-message boundaries.
 */
internal fun foldTodos(entries: List<ChatEntry>): List<TodoItem>? {
    var current: List<TodoItem> = emptyList()

    fun applyCall(call: ToolCallInfo) {
        if (call.toolName != TODO_TOOL_NAME || call.toolSuccess != true) return
        val parsed = parseTodoArgs(call.toolArgs) ?: return
        current = parsed
    }

    fun visit(list: List<ChatEntry>) {
        for (entry in list) {
            when (entry) {
                is ChatEntry.UserMessage -> current = emptyList()
                is ChatEntry.ToolInvocations -> entry.invocations.forEach(::applyCall)
                is ChatEntry.TurnActivity -> visit(entry.activities)
                else -> Unit
            }
        }
    }

    visit(entries)
    return current.takeIf { it.isNotEmpty() }
}

private fun parseTodoArgs(raw: String): List<TodoItem>? {
    if (raw.isBlank()) return null
    val root = try {
        Json.parseToJsonElement(raw)
    } catch (_: Exception) {
        return null
    }
    val objectRoot = root as? JsonObject ?: return null
    val array = objectRoot["todos"] as? JsonArray ?: return null
    if (array.size > MAX_TODO_ITEMS) return null

    val items = ArrayList<TodoItem>(array.size)
    for (element in array) {
        val item = element as? JsonObject ?: return null
        val content = (item["content"] as? JsonPrimitive)
            ?.takeIf { it.isString }
            ?.contentOrNull
            ?.trim()
            ?: return null
        if (content.isEmpty() || content.codePointCount(0, content.length) > MAX_TODO_CONTENT_CHARS) {
            return null
        }
        val status = when ((item["status"] as? JsonPrimitive)?.takeIf { it.isString }?.contentOrNull) {
            "pending" -> TodoStatus.PENDING
            "in_progress" -> TodoStatus.IN_PROGRESS
            "completed" -> TodoStatus.COMPLETED
            else -> return null
        }
        items += TodoItem(content, status)
    }
    return items
}
