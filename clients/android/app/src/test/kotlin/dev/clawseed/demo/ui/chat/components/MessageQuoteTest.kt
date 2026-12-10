package dev.clawseed.demo.ui.chat.components

import org.junit.Assert.assertEquals
import org.junit.Test

class MessageQuoteTest {

    @Test
    fun quoteStartsAnEmptyDraft() {
        assertEquals("> hello\n\n", appendQuote("", "hello"))
    }

    @Test
    fun quoteIsAppendedAfterExistingText() {
        assertEquals("my question\n\n> hello\n\n", appendQuote("my question", "hello"))
    }

    @Test
    fun everyQuotedLineGetsAMarker() {
        assertEquals("> one\n> two\n\n", appendQuote("", "one\ntwo"))
    }

    @Test
    fun blankQuoteLeavesTheDraftAlone() {
        assertEquals("draft", appendQuote("draft", "   \n"))
    }
}
