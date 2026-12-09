package dev.clawseed.demo.ui.onboarding

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class FirstRunRuntimePromptTest {

    @Test
    fun installWithoutUpdateHistoryIsFresh() {
        assertTrue(isFreshInstall(1_000L, 1_000L))
        assertTrue(isFreshInstall(0L, 5 * 60 * 1000L))
    }

    @Test
    fun installedThenUpdatedIsNotFresh() {
        assertFalse(isFreshInstall(0L, 5 * 60 * 1000L + 1L))
        assertFalse(isFreshInstall(0L, 30L * 24 * 60 * 60 * 1000L))
    }

    @Test
    fun progressFractionNeedsAPositiveTotal() {
        assertNull(runtimeProgressFraction(10L, null))
        assertNull(runtimeProgressFraction(10L, 0L))
        assertEquals(0.5f, runtimeProgressFraction(50L, 100L)!!, 0.0001f)
    }

    @Test
    fun progressFractionIsClamped() {
        assertEquals(0f, runtimeProgressFraction(-1L, 100L)!!, 0.0001f)
        assertEquals(1f, runtimeProgressFraction(150L, 100L)!!, 0.0001f)
    }
}
