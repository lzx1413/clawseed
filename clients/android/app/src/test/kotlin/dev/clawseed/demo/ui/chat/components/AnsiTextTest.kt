package dev.clawseed.demo.ui.chat.components

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class AnsiTextTest {

    @Test
    fun stripsSgrAndOtherEscapes() {
        assertEquals("red plain", stripAnsi("\u001B[31mred\u001B[0m plain"))
        assertEquals(
            "link",
            stripAnsi("\u001B]8;;https://example.com\u0007link\u001B]8;;\u0007"),
        )
    }

    @Test
    fun parsesColourAndStyleRuns() {
        val spans = parseAnsi("\u001B[1;32mbold green\u001B[0m plain")
        assertEquals(2, spans.size)
        assertTrue(spans[0].bold)
        assertEquals(AnsiColor.Indexed(2), spans[0].foreground)
        assertEquals("bold green", spans[0].text)
        assertEquals(null, spans[1].foreground)
        assertEquals(" plain", spans[1].text)
    }

    @Test
    fun parses256AndRgbColours() {
        assertEquals(
            AnsiColor.Indexed(196),
            parseAnsi("\u001B[38;5;196mX").single().foreground,
        )
        assertEquals(
            AnsiColor.Rgb(1, 2, 3),
            parseAnsi("\u001B[38;2;1;2;3mX").single().foreground,
        )
    }

    @Test
    fun carriageReturnKeepsTheLastStateOfEachLine() {
        val spans = parseAnsi("10%\r50%\r100%")
        assertEquals(listOf("100%"), spans.map { it.text })
    }

    @Test
    fun incompleteEscapeIsNotShown() {
        assertEquals(listOf("abc"), parseAnsi("abc\u001B[31").map { it.text })
        assertEquals("abc", stripAnsi("abc\u001B[31"))
    }

    @Test
    fun dimAndUnderlineAreCarriedSeparately() {
        val span = parseAnsi("\u001B[2;4mX").single()
        assertTrue(span.dim)
        assertTrue(span.underline)
    }
}
