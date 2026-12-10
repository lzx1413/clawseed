package dev.clawseed.demo.ui.chat

import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import dev.clawseed.demo.R
import dev.clawseed.demo.data.ChatEntry
import dev.clawseed.demo.data.FileChange
import dev.clawseed.demo.data.FileEdit
import dev.clawseed.demo.data.ToolCallInfo
import dev.clawseed.demo.ui.chat.components.MessageBubble
import dev.clawseed.demo.ui.theme.ClawSeedTheme
import dev.clawseed.sdk.core.model.ResponseMetrics
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** Tool details on a device: terminal colours, read line numbers, edit diff, write content. */
@RunWith(AndroidJUnit4::class)
class ToolDetailDeviceTest {

    @get:Rule
    val compose = createComposeRule()

    private fun label(id: Int) =
        InstrumentationRegistry.getInstrumentation().targetContext.getString(id)

    private fun show(call: ToolCallInfo, header: String) {
        compose.setContent {
            ClawSeedTheme {
                MessageBubble(ChatEntry.ToolInvocations("g", 0, listOf(call)))
            }
        }
        compose.onNodeWithText(header, substring = true).performClick()
    }

    @Test
    fun commandOutputKeepsAnsiColoursAndDropsEscapes() {
        show(
            ToolCallInfo(
                "1",
                "shell",
                """{"command":"printf hi"}""",
                "hello \u001B[31mred\u001B[0m world",
                toolSuccess = true,
            ),
            header = "printf hi",
        )
        compose.onNodeWithText("hello red world", substring = true).assertIsDisplayed()
        compose.onNodeWithText("\u001B", substring = true).assertDoesNotExist()
    }

    @Test
    fun fileReadShowsLineNumbers() {
        show(
            ToolCallInfo(
                "2",
                "file_read",
                """{"path":"lib/a.kt"}""",
                "val a = 1\nval b = 2",
                toolSuccess = true,
            ),
            header = "lib/a.kt",
        )
        compose.onNodeWithText("val a = 1", substring = true).assertIsDisplayed()
        compose.onNodeWithText("1\n2", substring = true).assertIsDisplayed()
    }

    @Test
    fun fileEditShowsDiff() {
        show(
            ToolCallInfo(
                "3",
                "file_edit",
                """{"path":"lib/a.kt","old_string":"val a = 1","new_string":"val a = 2"}""",
                "Edited lib/a.kt",
                toolSuccess = true,
            ),
            header = "file_edit",
        )
        compose.onNodeWithText(label(R.string.msg_changes)).assertIsDisplayed()
        compose.onNodeWithText("val a = 2", substring = true).assertIsDisplayed()
        compose.onNodeWithText("val a = 1", substring = true).assertIsDisplayed()
    }

    @Test
    fun changedFilesCardListsFilesAndExpandsTheDiff() {
        val files = listOf(
            FileChange(
                path = "lib/a.kt",
                added = 1,
                removed = 1,
                edits = listOf(FileEdit("val a = 1", "val a = 2")),
            ),
        )
        compose.setContent {
            ClawSeedTheme {
                MessageBubble(ChatEntry.ChangedFiles("c", 0, files))
            }
        }
        compose.onNodeWithText(label(R.string.msg_file_changed)).assertIsDisplayed()
        compose.onNodeWithText("lib/a.kt").performClick()
        compose.onNodeWithText("val a = 2", substring = true).assertIsDisplayed()
    }

    @Test
    fun messageMenuQuotesTheReply() {
        var quoted: String? = null
        compose.setContent {
            ClawSeedTheme {
                MessageBubble(
                    entry = ChatEntry.AssistantMessage(
                        id = "a",
                        timestamp = 0,
                        content = "Hello **world**",
                    ),
                    onQuote = { quoted = it },
                )
            }
        }
        compose.onNodeWithContentDescription(label(R.string.msg_more_actions)).performClick()
        compose.onNodeWithText(label(R.string.msg_quote)).performClick()
        assertEquals("Hello **world**", quoted)
    }

    @Test
    fun turnFootnoteShowsStepsAndDuration() {
        val metrics = ResponseMetrics(
            inputTokens = 1200,
            outputTokens = 3400,
            cacheHitRatio = 0.5,
            outputTokensPerSecond = 42.0,
            elapsedMs = 12_300,
        )
        compose.setContent {
            ClawSeedTheme {
                MessageBubble(
                    ChatEntry.AssistantMessage(
                        id = "a",
                        timestamp = 0,
                        content = "Hello",
                        metrics = metrics,
                        stepCount = 3,
                    ),
                )
            }
        }
        compose.onNodeWithText("3 steps", substring = true).assertIsDisplayed()
        compose.onNodeWithText("12.30 s", substring = true).assertIsDisplayed()
    }

    @Test
    fun fileWriteShowsHighlightedContent() {
        show(
            ToolCallInfo(
                "4",
                "file_write",
                """{"path":"lib/a.kt","content":"fun main() {}\n"}""",
                "Wrote lib/a.kt",
                toolSuccess = true,
            ),
            header = "file_write",
        )
        compose.onNodeWithText(label(R.string.msg_content)).assertIsDisplayed()
        compose.onNodeWithText("fun main() {}", substring = true).assertIsDisplayed()
    }
}
