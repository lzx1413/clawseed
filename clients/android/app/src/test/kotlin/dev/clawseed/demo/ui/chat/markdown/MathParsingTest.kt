package dev.clawseed.demo.ui.chat.markdown

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Markdown-level integration: how `$`/`$$`/`\(…\)`/`\[…\]` become [InlineMath]/[DisplayMath]. */
class MathParsingTest {

    private fun inlines(text: String): List<InlineNode> {
        val para = parseMarkdown(text).blocks.single() as Paragraph
        return para.inlines
    }

    @Test
    fun inlineDollarMath() {
        val result = inlines("result is \$x^2\$ yes")
        assertEquals(3, result.size)
        assertEquals(Text("result is "), result[0])
        assertEquals(InlineMath("x^2"), result[1])
        assertEquals(Text(" yes"), result[2])
    }

    @Test
    fun inlineBackslashParenMath() {
        val result = inlines("see \\(a + b\\) here")
        assertEquals(InlineMath("a + b"), result[1])
    }

    @Test
    fun dollarFollowedByDigitIsNotMath() {
        // `$5 and $3` must stay prose — the closing `$` hugs a space / precedes a digit.
        val result = inlines("I have \$5 and \$3 left")
        assertTrue(result.none { it is InlineMath })
    }

    @Test
    fun priceRangeIsNotMath() {
        val result = inlines("it costs \$5-\$10 today")
        assertTrue(result.none { it is InlineMath })
    }

    @Test
    fun dollarWithSpaceAfterOpenerIsNotMath() {
        val result = inlines("cost \$ 5 is \$ here")
        assertTrue(result.none { it is InlineMath })
    }

    @Test
    fun doubleDollarInlineIsMath() {
        val result = inlines("math \$\$x+1\$\$ ok")
        assertEquals(InlineMath("x+1"), result[1])
    }

    @Test
    fun displayMathBlockWithDoubleDollarOnOwnLines() {
        val doc = parseMarkdown("Before\n\n\$\$\nx = \\frac{a}{b}\n\$\$\n\nAfter")
        val blocks = doc.blocks
        assertEquals(3, blocks.size)
        assertTrue(blocks[0] is Paragraph)
        assertEquals(DisplayMath("x = \\frac{a}{b}"), blocks[1])
        assertTrue(blocks[2] is Paragraph)
    }

    @Test
    fun displayMathSingleLineBlock() {
        val doc = parseMarkdown("\$\$E = mc^2\$\$")
        assertEquals(DisplayMath("E = mc^2"), doc.blocks.single())
    }

    @Test
    fun displayMathBracketForm() {
        val doc = parseMarkdown("\\[x = 1\\]")
        assertEquals(DisplayMath("x = 1"), doc.blocks.single())
    }

    @Test
    fun displayMathBracketFormMultiLine() {
        val doc = parseMarkdown("\\[\nx = 1\n\\]")
        assertEquals(DisplayMath("x = 1"), doc.blocks.single())
    }

    @Test
    fun displayMathStripsNestedBracketDelimiters() {
        // Models sometimes write `\[\n\[x = 1\]\n\]` (both delimiter styles nested).
        val doc = parseMarkdown("\$\$\n\\[x = 1\\]\n\$\$")
        assertEquals(DisplayMath("x = 1"), doc.blocks.single())
    }

    @Test
    fun displayMathStripsNestedDollarDelimiters() {
        val doc = parseMarkdown("\\[\n\$\$x = 1\$\$\n\\]")
        assertEquals(DisplayMath("x = 1"), doc.blocks.single())
    }

    @Test
    fun unclosedDisplayMathIsMarkedAndKeepsSource() {
        val doc = parseMarkdown("\$\$\nx = 1")
        val math = doc.blocks.single() as DisplayMath
        assertEquals("x = 1", math.latex)
        assertFalse(math.closed)
    }

    @Test
    fun mathInsideEmphasisDoesNotBreak() {
        // `$x$` is extracted as atomic before the `*...*` emphasis scanner runs.
        val result = inlines("*italic \$y\$*")
        val emphasis = result.single() as Emphasis
        assertTrue(emphasis.children.any { it is InlineMath })
    }

    @Test
    fun escapedDollarIsLiteral() {
        val result = inlines("price: \\\$5")
        assertTrue(result.none { it is InlineMath })
        assertEquals(Text("price: \$5"), result.single())
    }

    @Test
    fun mathWithNestedBracesAndEscapes() {
        val result = inlines("\$\\frac{1}{2}\$")
        assertEquals(InlineMath("\\frac{1}{2}"), result.single())
    }

    @Test
    fun mathInsideInlineCodeStaysLiteral() {
        val result = inlines("use `\$x\$` in code")
        assertTrue(result.none { it is InlineMath })
        assertTrue(result.any { it is InlineCode && it.code == "\$x\$" })
    }

    @Test
    fun latexCodeFenceRendersAsDisplayMath() {
        val doc = parseMarkdown("```latex\ne^{i\\pi} + 1 = 0\n```")
        assertEquals(DisplayMath("e^{i\\pi} + 1 = 0"), doc.blocks.single())
    }

    @Test
    fun texCodeFenceRendersAsDisplayMath() {
        val doc = parseMarkdown("```tex\n\\int_0^1 x\\,dx\n```")
        assertEquals(DisplayMath("\\int_0^1 x\\,dx"), doc.blocks.single())
    }

    @Test
    fun mathCodeFenceRendersAsDisplayMath() {
        val doc = parseMarkdown("```math\nx = 1\n```")
        assertEquals(DisplayMath("x = 1"), doc.blocks.single())
    }

    @Test
    fun nonMathCodeFenceStaysAsCode() {
        val doc = parseMarkdown("```kotlin\nval x = 1\n```")
        assertTrue(doc.blocks.single() is CodeFence)
    }

    @Test
    fun streamingUnclosedMathFenceIsNotTypeset() {
        val doc = parseMarkdown("```latex\ne^{i\\pi}")
        val math = doc.blocks.single() as DisplayMath
        assertFalse(math.closed)
    }
}
