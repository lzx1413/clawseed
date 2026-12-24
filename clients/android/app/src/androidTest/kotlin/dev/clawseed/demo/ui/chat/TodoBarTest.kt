package dev.clawseed.demo.ui.chat

import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.test.assertDoesNotExist
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertTextEquals
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.chat.components.TodoBar
import dev.clawseed.demo.ui.theme.ClawSeedTheme
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class TodoBarTest {
    @get:Rule
    val compose = createComposeRule()

    private fun string(id: Int, vararg args: Any): String =
        InstrumentationRegistry.getInstrumentation().targetContext.getString(id, *args)

    private fun summary(count: String, label: String): String =
        string(R.string.chat_todo_summary, count, label)

    private fun itemLabel(status: Int, content: String): String =
        string(R.string.chat_todo_item, string(status), content)

    @Test
    fun todoBarUpdatesAndExpandsInPlace() {
        val todos = mutableStateOf(
            listOf(
                TodoItem("read code", TodoStatus.COMPLETED),
                TodoItem("write implementation", TodoStatus.IN_PROGRESS),
                TodoItem("run tests", TodoStatus.PENDING),
            ),
        )
        val running = mutableStateOf(true)
        compose.setContent {
            ClawSeedTheme {
                TodoBar(
                    todos = todos.value,
                    running = running.value,
                    sessionId = "session-1",
                )
            }
        }

        compose.onNodeWithTag("todo_bar_label")
            .assertTextEquals(summary("1/3", string(R.string.chat_todo_current, "write implementation")))
        compose.onNodeWithContentDescription(
            itemLabel(R.string.chat_todo_pending, "run tests"),
        ).assertDoesNotExist()

        compose.onNodeWithTag("todo_bar_toggle").performClick()
        compose.onNodeWithContentDescription(
            itemLabel(R.string.chat_todo_completed, "read code"),
        ).assertIsDisplayed()
        compose.onNodeWithContentDescription(
            itemLabel(R.string.chat_todo_in_progress, "write implementation"),
        ).assertIsDisplayed()
        compose.onNodeWithContentDescription(
            itemLabel(R.string.chat_todo_pending, "run tests"),
        ).assertIsDisplayed()

        compose.runOnIdle { running.value = false }
        compose.onNodeWithTag("todo_bar_label")
            .assertTextEquals(summary("1/3", string(R.string.chat_todo_next, "write implementation")))

        compose.runOnIdle {
            todos.value = listOf(
                TodoItem("read code", TodoStatus.COMPLETED),
                TodoItem("write implementation", TodoStatus.COMPLETED),
                TodoItem("run tests", TodoStatus.COMPLETED),
            )
        }
        compose.onNodeWithTag("todo_bar_label")
            .assertTextEquals(summary("3/3", string(R.string.chat_todo_all_done)))
    }
}
