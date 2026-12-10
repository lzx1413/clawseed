package dev.clawseed.demo.ui.chat

import dev.clawseed.demo.data.ChatEntry
import dev.clawseed.sdk.core.model.ResponseMetrics
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ChatUsageTest {

    private fun assistant(
        id: String,
        metrics: ResponseMetrics? = null,
        estimatedTokens: Int? = null,
    ) = ChatEntry.AssistantMessage(
        id = id,
        timestamp = 0L,
        content = "",
        metrics = metrics,
        estimatedTokens = estimatedTokens,
    )

    @Test
    fun aggregatesProviderMetricsAcrossTurns() {
        val usage = chatUsage(
            listOf(
                ChatEntry.UserMessage("u1", 0L, "hi"),
                assistant(
                    "a1",
                    ResponseMetrics(
                        inputTokens = 10_000,
                        outputTokens = 200,
                        cachedInputTokens = 6_000,
                        outputTokensPerSecond = 100.0,
                    ),
                ),
                ChatEntry.UserMessage("u2", 1L, "again"),
                assistant(
                    "a2",
                    ResponseMetrics(
                        inputTokens = 20_000,
                        outputTokens = 400,
                        cachedInputTokens = 15_000,
                        outputTokensPerSecond = 50.0,
                    ),
                ),
            ),
            contextWindowTokens = 100_000,
        )!!

        assertEquals(20_000L, usage.contextTokens)
        assertEquals(0.2f, usage.contextFraction!!, 1e-6f)
        assertEquals(30_000L, usage.cumulativeInput)
        assertEquals(600L, usage.cumulativeOutput)
        assertEquals(21_000L, usage.cachedInput)
        assertEquals(0.7, usage.cacheHitRate!!, 1e-9)
        // Output / summed decoding time: 600 / (200/100 + 400/50) = 60.
        assertEquals(60.0, usage.outputTokensPerSecond!!, 1e-9)
        assertEquals(2, usage.turns)
    }

    @Test
    fun estimatedPromptTokensDoNotStandInForProviderUsage() {
        val usage = chatUsage(
            listOf(assistant("a1", estimatedTokens = 5_000)),
            contextWindowTokens = 100_000,
        )!!

        assertNull(usage.contextTokens)
        assertNull(usage.contextFraction)
        assertEquals(0, usage.turns)
    }

    @Test
    fun metricsWithoutTokenCountsLeaveFieldsUnavailable() {
        val usage = chatUsage(
            listOf(assistant("a1", ResponseMetrics(elapsedMs = 1_200))),
            contextWindowTokens = 512_000,
        )!!

        assertEquals(1, usage.turns)
        assertNull(usage.contextTokens)
        assertNull(usage.contextFraction)
        assertNull(usage.cumulativeInput)
        assertNull(usage.cumulativeOutput)
        assertNull(usage.cachedInput)
        assertNull(usage.cacheHitRate)
        assertNull(usage.outputTokensPerSecond)
    }

    @Test
    fun missingWindowStillReportsConversationTotalsButNoFraction() {
        val usage = chatUsage(
            listOf(
                assistant(
                    "a1",
                    ResponseMetrics(inputTokens = 1_000, outputTokens = 50),
                ),
            ),
            contextWindowTokens = null,
        )!!

        assertEquals(1_000L, usage.cumulativeInput)
        assertNull(usage.contextFraction)
    }

    @Test
    fun emptySessionHasNothingToShow() {
        assertNull(chatUsage(emptyList(), contextWindowTokens = null))
    }

    @Test
    fun formatTokenCountUsesKAndM() {
        assertEquals("999", formatTokenCount(999))
        assertEquals("1.2K", formatTokenCount(1_234))
        assertEquals("8.4K", formatTokenCount(8_400))
        assertEquals("43K", formatTokenCount(43_000))
        assertEquals("500K", formatTokenCount(500_000))
        assertEquals("1.05M", formatTokenCount(1_050_000))
        assertEquals("1M", formatTokenCount(999_960))
    }

    @Test
    fun formatPercentShowsSubOnePercent() {
        assertEquals("0%", formatPercent(0f))
        assertEquals("<1%", formatPercent(0.004f))
        assertEquals("13%", formatPercent(0.126f))
    }

    @Test
    fun formatSpeedUsesOneDecimalBelowTen() {
        assertEquals("8.5", formatSpeed(8.54))
        assertEquals("117", formatSpeed(117.2))
        assertNull(formatSpeed(null))
    }
}
