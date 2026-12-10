package dev.clawseed.demo.ui.chat

import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import dev.clawseed.demo.R
import dev.clawseed.demo.data.ChatEntry
import dev.clawseed.demo.data.ToolCallInfo
import dev.clawseed.demo.ui.chat.components.MessageBubble
import dev.clawseed.demo.ui.theme.ClawSeedTheme
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** A batch of three or more tool calls folds into one summary row. */
@RunWith(AndroidJUnit4::class)
class ToolGroupDeviceTest {

    @get:Rule
    val compose = createComposeRule()

    private fun plural(id: Int, count: Int): String =
        InstrumentationRegistry.getInstrumentation().targetContext.resources
            .getQuantityString(id, count, count)

    private fun show(calls: List<ToolCallInfo>) {
        compose.setContent {
            ClawSeedTheme {
                MessageBubble(ChatEntry.ToolInvocations("g", 0, calls))
            }
        }
    }

    @Test
    fun threeCallsFoldIntoOneSummaryAndKeepTheRunningOneVisible() {
        show(
            listOf(
                ToolCallInfo("1", "shell", """{"command":"ls"}""", "out", toolSuccess = true),
                ToolCallInfo("2", "file_read", """{"path":"a.kt"}""", "val a = 1", toolSuccess = true),
                ToolCallInfo("3", "file_read", """{"path":"b.kt"}""", null, running = true),
            ),
        )
        val command = plural(R.plurals.msg_group_command, 1)
        compose.onNodeWithText(command, substring = true).assertIsDisplayed()
        compose.onNodeWithText(plural(R.plurals.msg_group_read, 2), substring = true)
            .assertIsDisplayed()
        // The running call stays outside the fold.
        compose.onNodeWithText("b.kt", substring = true).assertIsDisplayed()
        // Finished calls stay folded until the summary is tapped.
        compose.onNodeWithText("a.kt", substring = true).assertDoesNotExist()
        compose.onNodeWithText(command, substring = true).performClick()
        compose.onNodeWithText("a.kt", substring = true).assertIsDisplayed()
    }

    @Test
    fun twoCallsKeepTheExistingCard() {
        show(
            listOf(
                ToolCallInfo("1", "file_read", """{"path":"a.kt"}""", "val a = 1", toolSuccess = true),
                ToolCallInfo("2", "file_read", """{"path":"b.kt"}""", "val b = 2", toolSuccess = true),
            ),
        )
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        compose.onNodeWithText(context.getString(R.string.msg_tool_calls, 2), substring = true)
            .assertIsDisplayed()
        compose.onNodeWithText(plural(R.plurals.msg_group_read, 2), substring = true)
            .assertDoesNotExist()
    }
}
