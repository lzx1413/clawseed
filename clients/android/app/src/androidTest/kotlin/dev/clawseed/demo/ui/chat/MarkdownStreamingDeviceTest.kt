package dev.clawseed.demo.ui.chat

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import dev.clawseed.demo.ui.chat.components.MarkdownContent
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Renders streaming Markdown on a device and checks the two visible guarantees the tail
 * repair adds: no literal Markdown markers while a reply arrives, and no pipes-of-text flash
 * before a table's delimiter row is complete.
 */
@RunWith(AndroidJUnit4::class)
class MarkdownStreamingDeviceTest {

    @get:Rule
    val compose = createComposeRule()

    private fun waitForText(text: String) {
        compose.waitUntil(timeoutMillis = 10_000) {
            compose.onAllNodes(hasText(text, substring = true)).fetchSemanticsNodes().isNotEmpty()
        }
    }

    private fun assertNoText(text: String) {
        val nodes = compose.onAllNodes(hasText(text, substring = true)).fetchSemanticsNodes()
        assert(nodes.isEmpty()) { "Expected no node containing '$text'" }
    }

    @Test
    fun unfinishedStrongShowsStyledTextWithoutMarkers() {
        val text = mutableStateOf("这是 **重点")
        compose.setContent {
            MaterialTheme {
                MarkdownContent(content = text.value, streaming = true, cacheDocument = false)
            }
        }

        waitForText("重点")
        assertNoText("**")
    }

    @Test
    fun unfinishedTableIsHeldUntilDelimiterCompletes() {
        val text = mutableStateOf("摘要\n| 症状 | 处理 |\n|---|")
        compose.setContent {
            MaterialTheme {
                MarkdownContent(content = text.value, streaming = true, cacheDocument = false)
            }
        }

        waitForText("摘要")
        assertNoText("症状")

        compose.runOnUiThread {
            text.value = "摘要\n| 症状 | 处理 |\n|---|---|\n| 头痛 | 休息 |"
        }
        waitForText("头痛")
        assertNoText("|---|")
    }

    @Test
    fun streamingCodeShowsNewLinesBeforeTheNextHighlight() {
        val text = mutableStateOf("```kotlin\nval x = 1\n")
        compose.setContent {
            MaterialTheme {
                MarkdownContent(content = text.value, streaming = true, cacheDocument = false)
            }
        }

        waitForText("val x = 1")

        compose.runOnUiThread {
            text.value = "```kotlin\nval x = 1\nval y = 2\n"
        }
        waitForText("val y = 2")
    }

    @Test
    fun fenceOpenerIsHeldUntilItsLanguageFinishes() {
        val text = mutableStateOf("```ko")
        compose.setContent {
            MaterialTheme {
                MarkdownContent(content = text.value, streaming = true, cacheDocument = false)
            }
        }

        assertNoText("ko")

        compose.runOnUiThread {
            text.value = "```kotlin\nval x = 1\n```"
        }
        waitForText("val x = 1")
    }
}
