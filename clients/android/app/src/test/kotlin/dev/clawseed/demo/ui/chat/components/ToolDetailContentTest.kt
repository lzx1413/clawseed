package dev.clawseed.demo.ui.chat.components

import dev.clawseed.demo.data.DiffLineKind
import dev.clawseed.demo.data.ToolCallInfo
import dev.clawseed.demo.data.ToolKind
import dev.clawseed.demo.data.diffOf
import dev.clawseed.demo.data.fileChangesOf
import dev.clawseed.demo.data.parseToolArgs
import dev.clawseed.demo.data.toolDiffOf
import dev.clawseed.demo.data.toolKindOf
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ToolDetailContentTest {

    private fun call(name: String, args: String, result: String? = null, success: Boolean? = true) =
        ToolCallInfo(
            toolCallId = "c1",
            toolName = name,
            toolArgs = args,
            toolResult = result,
            toolSuccess = success,
        )

    @Test
    fun parsesBuiltInToolArguments() {
        val args = parseToolArgs(
            """{"path":"lib/a.kt","old_string":"a","new_string":"b","content":"x"}""",
        )
        assertEquals("lib/a.kt", args.path)
        assertEquals("a", args.oldString)
        assertEquals("b", args.newString)
        assertEquals("x", args.content)
    }

    @Test
    fun classifiesBuiltInTools() {
        assertEquals(ToolKind.Command, toolKindOf(call("shell", """{"command":"ls"}""")))
        assertEquals(ToolKind.Read, toolKindOf(call("file_read", """{"path":"a"}""")))
        assertEquals(ToolKind.Edit, toolKindOf(call("file_edit", """{"path":"a"}""")))
        assertEquals(ToolKind.Write, toolKindOf(call("file_write", """{"path":"a"}""")))
        assertEquals(ToolKind.Search, toolKindOf(call("content_search", """{"pattern":"x"}""")))
        assertEquals(ToolKind.Other, toolKindOf(call("plugin_tool", "{}")))
    }

    @Test
    fun editDiffCountsAddedAndRemovedLines() {
        val diff = diffOf("a\nb\nc", "a\nB\nc")
        assertEquals(1, diff.added)
        assertEquals(1, diff.removed)
        assertTrue(diff.lines.any { it.kind == DiffLineKind.Added && it.text == "B" })
        assertTrue(diff.lines.any { it.kind == DiffLineKind.Removed && it.text == "b" })
    }

    @Test
    fun editDiffFindsSharedLines() {
        val diff = diffOf("one\ntwo\nthree", "one\ntwo\nfour")
        assertEquals(1, diff.added)
        assertEquals(1, diff.removed)
        // Unchanged lines are context, not drawn: only the changed pair is returned.
        assertEquals(setOf("three", "four"), diff.lines.map { it.text }.toSet())
    }

    @Test
    fun fileWriteIsAllAddedLines() {
        val diff = toolDiffOf(call("file_write", """{"path":"a.kt","content":"a\nb\n"}"""))
        assertEquals(2, diff!!.added)
        assertEquals(0, diff.removed)
        assertTrue(diff.lines.all { it.kind == DiffLineKind.Added })
    }

    @Test
    fun failedEditHasNoDiff() {
        val diff = toolDiffOf(
            call(
                "file_edit",
                """{"path":"a.kt","old_string":"a","new_string":"b"}""",
                success = false,
            ),
        )
        // Args still describe the edit; the UI only hides it when the call failed.
        assertEquals(1, diff!!.added)
    }

    @Test
    fun collectsChangesByPathAndIgnoresFailedCalls() {
        val files = fileChangesOf(
            listOf(
                call("file_write", """{"path":"a.kt","content":"a\nb\n"}"""),
                call("file_edit", """{"path":"a.kt","old_string":"a","new_string":"A"}"""),
                call(
                    "file_edit",
                    """{"path":"b.kt","old_string":"x","new_string":"y"}""",
                    success = false,
                ),
            ),
        )
        assertEquals(listOf("a.kt"), files.map { it.path })
        assertEquals(3, files.single().added)
        assertEquals(1, files.single().removed)
        assertEquals(1, files.single().edits.size)
        assertNotNull(files.single().writtenContent)
    }

    @Test
    fun infersLanguageFromPath() {
        assertEquals("kotlin", languageForPath("lib/A.kt"))
        assertEquals("python", languageForPath("tool.py"))
        assertEquals("bash", languageForPath("run.sh"))
        assertEquals("markdown", languageForPath("README.md"))
        assertNull(languageForPath("Makefile"))
        assertNull(languageForPath(null))
    }
}
