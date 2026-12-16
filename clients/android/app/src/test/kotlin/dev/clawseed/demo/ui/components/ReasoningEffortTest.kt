package dev.clawseed.demo.ui.components

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ReasoningEffortTest {
    @Test
    fun levelsFollowModelAndProtocolCapabilities() {
        assertEquals(listOf("auto", "none", "low", "medium", "high"), reasoningLevels("claude-sonnet-4"))
        assertEquals(listOf("auto", "none", "low", "medium", "high"), reasoningLevels("custom-model", "anthropic"))
        assertEquals(listOf("auto", "none", "low", "medium", "high"), reasoningLevels("gemini-2.5-pro"))
        assertEquals(listOf("auto", "minimal", "low", "medium", "high"), reasoningLevels("gemini-3-pro"))
        assertEquals(listOf("auto", "none", "minimal", "low", "medium", "high"), reasoningLevels("gpt-5.2"))
        assertEquals(listOf("auto", "none", "low", "high", "max"), reasoningLevels("deepseek-reasoner"))
        assertEquals(listOf("auto", "none", "enabled"), reasoningLevels("MiniMax-M2.7"))
        assertEquals(listOf("auto", "low", "medium", "high", "xhigh", "max"), reasoningLevels("MiniMax-M4"))
        assertTrue(reasoningLevels("llama-3.3-70b").isEmpty())
        assertFalse(reasoningLevels("claude-sonnet-4").contains("xhigh"))
    }

    @Test
    fun clampsAliasesAndUnsupportedValuesToSupportedLevels() {
        assertEquals("low", normalizeReasoningEffort("claude-sonnet-4", "minimal"))
        assertEquals("high", normalizeReasoningEffort("claude-sonnet-4", "xhigh"))
        assertEquals("none", normalizeReasoningEffort("claude-sonnet-4", "disabled"))
        assertEquals("minimal", normalizeReasoningEffort("gemini-3-pro", "none"))
        assertEquals("low", normalizeReasoningEffort("deepseek-reasoner", "minimal"))
        assertEquals("high", normalizeReasoningEffort("deepseek-reasoner", "xhigh"))
        assertEquals("high", normalizeReasoningEffort("gpt-5.2", "xhigh"))
        assertEquals("enabled", normalizeReasoningEffort("MiniMax-M2.7", "high"))
        assertEquals("none", normalizeReasoningEffort("MiniMax-M2.7", "off"))
        assertEquals("auto", normalizeReasoningEffort("llama-3.3-70b", "high"))
        assertEquals("medium", normalizeReasoningEffort("custom-model", "balanced"))
        assertEquals("auto", normalizeReasoningEffort("custom-model", "unknown-level"))
    }
}
