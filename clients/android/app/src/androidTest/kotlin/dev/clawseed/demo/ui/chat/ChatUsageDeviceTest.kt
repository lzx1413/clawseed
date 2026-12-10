package dev.clawseed.demo.ui.chat

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.test.ext.junit.runners.AndroidJUnit4
import dev.clawseed.demo.ui.chat.components.ChatBottomBar
import dev.clawseed.demo.ui.chat.components.ChatUsageSheet
import dev.clawseed.demo.ui.chat.components.ContextUsageRing
import dev.clawseed.demo.ui.theme.ClawSeedTheme
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** Composer context ring and its usage sheet, rendered on a device. */
@RunWith(AndroidJUnit4::class)
class ChatUsageDeviceTest {

    @get:Rule
    val compose = createComposeRule()

    @Test
    fun ringShowsPercentAndOpensOnTap() {
        var opened = false
        compose.setContent {
            ClawSeedTheme {
                ContextUsageRing(fraction = 0.126f, onClick = { opened = true })
            }
        }

        compose.onNodeWithContentDescription("Context usage: 13%").assertIsDisplayed()
        compose.onNodeWithContentDescription("Context usage: 13%").performClick()
        compose.runOnIdle { assertTrue(opened) }
    }

    @Test
    fun ringGivesWayToSendButtonWhenComposerHasText() {
        var input by mutableStateOf("")
        compose.setContent {
            ClawSeedTheme {
                ChatBottomBar(
                    input = input,
                    onInputChange = { input = it },
                    onSend = {},
                    onStop = {},
                    isLoading = false,
                    canSend = true,
                    contextFraction = 0.126f,
                    onOpenContextUsage = {},
                )
            }
        }

        compose.onNodeWithContentDescription("Context usage: 13%").assertIsDisplayed()
        compose.onNodeWithContentDescription("Send").assertDoesNotExist()

        compose.runOnIdle { input = "hi" }

        compose.onNodeWithContentDescription("Send").assertIsDisplayed()
        compose.onNodeWithContentDescription("Context usage: 13%").assertDoesNotExist()
    }

    @Test
    fun sheetShowsContextAndCumulativeStats() {
        compose.setContent {
            ClawSeedTheme {
                Box(Modifier.fillMaxSize()) {
                    ChatUsageSheet(
                        usage = ChatUsage(
                            contextTokens = 61_800,
                            contextWindowTokens = 512_000,
                            cumulativeInput = 30_000,
                            cumulativeOutput = 600,
                            cachedInput = 21_000,
                            outputTokensPerSecond = 60.0,
                            turns = 2,
                        ),
                        onDismiss = {},
                    )
                }
            }
        }

        compose.onNodeWithText("Usage").assertIsDisplayed()
        compose.onNodeWithText("12%").assertIsDisplayed()
        compose.onNodeWithText("61.8K / 512K tokens").assertIsDisplayed()
        compose.onNodeWithText("30K").assertIsDisplayed()
        compose.onNodeWithText("600").assertIsDisplayed()
        compose.onNodeWithText("70%").assertIsDisplayed()
        compose.onNodeWithText("60").assertIsDisplayed()
        // The note is one Text node: "2 turns · Input includes cached tokens".
        compose.onNodeWithText("2 turns", substring = true).performScrollTo().assertIsDisplayed()
        compose.onNodeWithText("Input includes cached tokens", substring = true).assertIsDisplayed()
    }
}
