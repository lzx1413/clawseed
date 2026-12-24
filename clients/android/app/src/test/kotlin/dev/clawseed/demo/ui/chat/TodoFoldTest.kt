package dev.clawseed.demo.ui.chat

import dev.clawseed.demo.data.ChatEntry
import dev.clawseed.demo.data.ToolCallInfo
import dev.clawseed.sdk.core.model.SessionMessage
import kotlinx.serialization.json.Json
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TodoFoldTest {
    private fun call(
        id: String,
        args: String,
        success: Boolean? = true,
        name: String = TODO_TOOL_NAME,
    ) = ToolCallInfo(
        toolCallId = id,
        toolName = name,
        toolArgs = args,
        toolResult = if (success != null) "ok" else null,
        toolSuccess = success,
    )

    private fun group(vararg calls: ToolCallInfo) =
        ChatEntry.ToolInvocations("tools-${calls.first().toolCallId}", 0L, calls.toList())

    private fun user(id: String = "u") = ChatEntry.UserMessage(id, 0L, "question")
    private fun assistant(id: String = "a") = ChatEntry.AssistantMessage(id, 0L, "answer")

    private val initial = """{"todos":[
        {"content":"read code","status":"completed"},
        {"content":"write implementation","status":"in_progress"},
        {"content":"run tests","status":"pending"}
    ]}"""

    @Test fun successfulWritesReplaceTheWholeList() {
        val entries = listOf(
            user(),
            group(call("c1", """{"todos":[{"content":"old","status":"pending"}]}""")),
            group(call("c2", initial)),
            assistant(),
        )

        val todos = foldTodos(entries)!!
        assertEquals(
            listOf(
                TodoItem("read code", TodoStatus.COMPLETED),
                TodoItem("write implementation", TodoStatus.IN_PROGRESS),
                TodoItem("run tests", TodoStatus.PENDING),
            ),
            todos,
        )
    }

    @Test fun newUserMessageClearsAndTurnEndKeepsTheList() {
        val firstTurn = listOf(user("u1"), group(call("c1", initial)), assistant("a1"))
        assertEquals(3, foldTodos(firstTurn)!!.size)

        val nextTurn = firstTurn + user("u2")
        assertNull(foldTodos(nextTurn))
    }

    @Test fun failedIncompleteAndMalformedCallsAreIgnored() {
        val previous = group(call("c1", initial))
        val entries = listOf(
            user(),
            previous,
            group(call("failed", """{"todos":[]}""", success = false)),
            group(call("pending", """{"todos":[]}""", success = null)),
            group(call("broken", """{"todos":"nope"}""")),
            group(call("other", """{"todos":[]}""", name = "other_tool")),
        )

        assertEquals(3, foldTodos(entries)!!.size)
    }

    @Test fun emptySuccessfulListClears() {
        val entries = listOf(
            user(),
            group(call("c1", initial)),
            group(call("c2", """{"todos":[]}""")),
        )
        assertNull(foldTodos(entries))
    }

    @Test fun nestedTurnActivityIsFoldedInOrder() {
        val entries = listOf(
            user(),
            ChatEntry.TurnActivity(
                id = "turn-activity-a",
                timestamp = 0L,
                activities = listOf(
                    ChatEntry.Thinking("t", 0L, "thinking", active = false),
                    group(call("c1", initial)),
                    group(call("c2", """{"todos":[{"content":"only item","status":"pending"}]}""")),
                ),
                toolCount = 2,
            ),
            assistant(),
        )

        val todos = foldTodos(entries)!!
        assertEquals(listOf(TodoItem("only item", TodoStatus.PENDING)), todos)
    }

    @Test fun persistedTimelineAndLiveEntriesFoldTheSame() {
        val timeline = Json.parseToJsonElement(
            """{"version":1,"events":[
                {"kind":"tool_call","id":"c1","name":"todo_write","args":$initial},
                {"kind":"tool_result","id":"c1","name":"todo_write","output":"Todo list updated (1/3).","success":true}
            ]}""",
        )
        val entries = mapPersistedSessionMessages(
            listOf(
                SessionMessage(role = "user", content = "question"),
                SessionMessage(role = "assistant", content = "answer", timeline = timeline),
            ),
        )

        assertEquals(
            listOf(
                TodoItem("read code", TodoStatus.COMPLETED),
                TodoItem("write implementation", TodoStatus.IN_PROGRESS),
                TodoItem("run tests", TodoStatus.PENDING),
            ),
            foldTodos(entries),
        )
    }

    @Test fun parsesContentLimitsByCodePoints() {
        val content = "😀".repeat(MAX_TODO_CONTENT_CHARS)
        val accepted = """{"todos":[{"content":"$content","status":"pending"}]}"""
        assertEquals(
            listOf(TodoItem(content, TodoStatus.PENDING)),
            foldTodos(listOf(user(), group(call("c1", accepted)))),
        )

        val tooLong = "😀".repeat(MAX_TODO_CONTENT_CHARS + 1)
        val rejected = """{"todos":[{"content":"$tooLong","status":"pending"}]}"""
        assertNull(foldTodos(listOf(user(), group(call("c1", rejected)))))
    }

    @Test fun rejectsOversizedInvalidAndBlankLists() {
        val tooMany = """{"todos":[${
            (0 until MAX_TODO_ITEMS + 1).joinToString(",") { """{"content":"task $it","status":"pending"}""" }
        }]}"""
        val cases = listOf(
            """{"todos":[{"content":"   ","status":"pending"}]}""",
            """{"todos":[{"content":"task","status":"done"}]}""",
            """{"todos":[{"content":42,"status":"pending"}]}""",
            """{"todos":[{"content":"task"}]}""",
            tooMany,
            "not json",
        )
        for (args in cases) {
            assertNull(foldTodos(listOf(user(), group(call("c1", args)))))
        }
    }

    @Test fun summaryCountsAndSelectsCurrentItem() {
        val items = listOf(
            TodoItem("done", TodoStatus.COMPLETED),
            TodoItem("working", TodoStatus.IN_PROGRESS),
            TodoItem("later", TodoStatus.PENDING),
        )
        val running = TodoSummary(items, running = true)
        assertEquals(3, running.total)
        assertEquals(1, running.completed)
        assertEquals(1f / 3f, running.fraction, 1e-6f)
        assertEquals("working", running.current?.content)
        assertTrue(running.currentInProgress)
        assertFalse(running.allDone)

        val waiting = TodoSummary(
            listOf(TodoItem("done", TodoStatus.COMPLETED), TodoItem("later", TodoStatus.PENDING)),
            running = false,
        )
        assertEquals("later", waiting.current?.content)
        assertFalse(waiting.currentInProgress)

        val allDone = TodoSummary(
            listOf(TodoItem("done", TodoStatus.COMPLETED)),
            running = true,
        )
        assertTrue(allDone.allDone)
        assertEquals(1f, allDone.fraction, 0f)
        assertNull(allDone.current)
    }
}
