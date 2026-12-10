package dev.clawseed.demo.ui.chat.markdown

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class CodeChunkerTest {

    @Test
    fun shortCodeIsOneChunk() {
        val code = buildString { for (i in 1..50) append("val x$i = $i\n") }
        assertEquals(listOf(code), codeChunks(code))
    }

    @Test
    fun chunksReconstructTheCode() {
        val code = buildString {
            for (i in 1..900) {
                append("line $i\n")
                if (i % 50 == 0) append("\n")
            }
        }
        val chunks = codeChunks(code)
        assertTrue(chunks.size > 1)
        assertEquals(code, chunks.joinToString(""))
    }

    @Test
    fun cutsBeforeTopLevelLineAfterBlankAtTheBoundary() {
        val code = buildString {
            for (i in 0..198) append("filler $i\n")
            append("\n")
            append("fun main() {\n")
            for (i in 0..300) append("    println($i)\n")
            append("}\n")
        }
        val chunks = codeChunks(code)
        assertEquals(2, chunks.size)
        assertTrue(chunks[0].endsWith("\n"))
        assertTrue(chunks[1].startsWith("fun main()"))
    }

    @Test
    fun doesNotCutInsideABlockComment() {
        val code = buildString {
            for (i in 0..198) append("filler $i\n")
            append("/* comment starts\n")
            for (i in 0..98) append("still inside $i\n")
            append("*/\n")
            append("\nfun main() {}\n")
        }
        val chunks = codeChunks(code)
        assertEquals(2, chunks.size)
        // The first chunk holds the whole comment; the next cut is after it closes.
        assertTrue(chunks[0].contains("/* comment starts"))
        assertTrue(chunks[0].contains("*/"))
        assertTrue(chunks[1].startsWith("fun main()"))
        assertEquals(code, chunks.joinToString(""))
    }
}
