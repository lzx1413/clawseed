package dev.clawseed.demo.ui.chat.markdown

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class MarkdownRendererMetricsTest {
    @Test fun headingsUseRestrainedSizesAndSemiBoldFriendlyLineHeights() {
        assertEquals(20f to 1.4f, markdownHeadingMetrics(1))
        assertEquals(18f to 1.4f, markdownHeadingMetrics(2))
        assertEquals(16.5f to 1.45f, markdownHeadingMetrics(3))
        assertEquals(16f to 1.45f, markdownHeadingMetrics(4))
        assertEquals(15f to 1.45f, markdownHeadingMetrics(5))
        assertEquals(15f to 1.45f, markdownHeadingMetrics(6))
    }

    @Test fun orderedListGutterStaysAlignedAndWidensForMultipleDigits() {
        assertEquals(MarkdownListGutterEm, orderedListGutterEm(9), 0.0001f)
        assertTrue(orderedListGutterEm(10) > MarkdownListGutterEm)
        assertTrue(orderedListGutterEm(100) > orderedListGutterEm(10))
        assertEquals(MarkdownBlockGapEm, 1.15f, 0.0001f)
    }
}
