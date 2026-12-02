package dev.clawseed.demo.ui.chat

import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.platform.app.InstrumentationRegistry
import dev.clawseed.demo.R
import dev.clawseed.demo.data.ChatEntry
import dev.clawseed.demo.data.ToolCallInfo
import dev.clawseed.demo.ui.chat.components.MessageBubble
import dev.clawseed.demo.ui.theme.ClawSeedTheme
import org.junit.Assert.assertFalse
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test

class ActivityRowTest {
    @get:Rule val compose = createComposeRule()
    private fun label(id: Int) = InstrumentationRegistry.getInstrumentation().targetContext.getString(id)

    @Test fun thinkingPreviewStopsGrowingAndCollapsesWhenFinished() {
        val first = "first"
        val thinking = mutableStateOf(ChatEntry.Thinking("t", 0, first, active = true))
        compose.setContent { ClawSeedTheme { LazyColumn { item { MessageBubble(thinking.value) } } } }
        val initialHeight = compose.onNodeWithText(first).fetchSemanticsNode().boundsInRoot.height
        val prefix = "first\nsecond\nthird\nfourth\nfifth"
        compose.runOnIdle { thinking.value = thinking.value.copy(content = prefix) }
        val before = compose.onNodeWithText(prefix).captureToImage().asAndroidBitmap()
        val longer = "$prefix — latest"
        compose.runOnIdle { thinking.value = thinking.value.copy(content = longer + "\n\n\n") }
        val tail = compose.onNodeWithText(longer)
        assertEquals(initialHeight, tail.fetchSemanticsNode().boundsInRoot.height)
        assertFalse("Newest line must be visible inside the clipped preview",
            before.sameAs(tail.captureToImage().asAndroidBitmap()))
        compose.runOnIdle { thinking.value = thinking.value.copy(active = false) }
        compose.onNodeWithText("first").assertIsDisplayed().performClick()
        compose.onNodeWithText(label(R.string.msg_thinking_process)).performClick()
        compose.onNodeWithText("first").assertIsDisplayed()
    }

    @Test fun parallelToolsUpdateProgressAndRetainFailureDetails() {
        val a = ToolCallInfo("a", "lookup", "{}", running = true)
        val b = ToolCallInfo("b", "search", "{}", running = true)
        val tools = mutableStateOf(ChatEntry.ToolInvocations("g", 0, listOf(a, b)))
        compose.setContent { ClawSeedTheme { MessageBubble(tools.value) } }
        compose.onNodeWithText("0/2").assertIsDisplayed()
        val failed = a.copy(toolResult = "lookup failed", toolSuccess = false, running = false)
        compose.runOnIdle { tools.value = tools.value.copy(invocations = listOf(failed, b)) }
        compose.onNodeWithText("search").assertIsDisplayed()
        compose.onNodeWithText("1/2", substring = true).assertIsDisplayed()
        compose.runOnIdle {
            tools.value = tools.value.copy(invocations = listOf(failed, b.copy(toolResult = "ok", toolSuccess = true, running = false)))
        }
        compose.onNodeWithContentDescription(label(R.string.msg_tool_failed)).performClick()
        compose.onNodeWithText("lookup").performClick()
        compose.onNodeWithText("lookup failed").assertIsDisplayed()
    }
}
