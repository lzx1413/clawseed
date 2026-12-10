package dev.clawseed.demo.data

import dev.clawseed.sdk.core.model.ToolPresentation
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ToolGroupsTest {

    private fun call(
        name: String,
        id: String = name,
        running: Boolean = false,
        presentation: ToolPresentation? = null,
    ) = ToolCallInfo(
        toolCallId = id,
        toolName = name,
        toolArgs = "{}",
        running = running,
        presentation = presentation,
    )

    @Test
    fun twoCallsDoNotFold() {
        assertFalse(toolCallsGroupable(listOf(call("shell"), call("file_read"))))
    }

    @Test
    fun threePlainCallsFold() {
        assertTrue(
            toolCallsGroupable(listOf(call("shell"), call("file_read"), call("file_edit"))),
        )
    }

    @Test
    fun aRichPresentationKeepsTheBatchOutOfTheGroup() {
        val rich = call("shell", presentation = ToolPresentation(version = 1, blocks = emptyList()))
        assertFalse(toolCallsGroupable(listOf(call("shell"), call("file_read"), rich)))
    }

    @Test
    fun countsKindsInDisplayOrder() {
        val counts = toolGroupCounts(
            listOf(
                call("file_read", id = "r1"),
                call("shell", id = "s1"),
                call("shell", id = "s2"),
                call("file_edit", id = "e1"),
                call("some_plugin_tool", id = "p1"),
            ),
        )
        assertEquals(
            listOf(
                ToolGroupCount(ToolGroupPhrase.Command, 2),
                ToolGroupCount(ToolGroupPhrase.Read, 1),
                ToolGroupCount(ToolGroupPhrase.Edit, 1),
                ToolGroupCount(ToolGroupPhrase.Other, 1),
            ),
            counts,
        )
    }

    @Test
    fun oneKindFoldsIntoASinglePhrase() {
        val counts = toolGroupCounts(
            listOf(call("shell", id = "s1"), call("shell", id = "s2"), call("shell", id = "s3")),
        )
        assertEquals(listOf(ToolGroupCount(ToolGroupPhrase.Command, 3)), counts)
    }

    @Test
    fun onlyRunningCallsStayUnderTheFoldedSummary() {
        val running = call("shell", id = "s1", running = true)
        val calls = listOf(running, call("file_read", id = "r1"), call("file_edit", id = "e1"))
        assertEquals(listOf(running), toolGroupLiveCalls(calls))
    }
}
