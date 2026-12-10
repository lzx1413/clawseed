package dev.clawseed.demo.ui.chat.markdown

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class BlockScannerTableTest {

    @Test
    fun tableGluedToParagraphIsParsedAsTable() {
        val blocks = BlockScanner.scan("摘要\n| 症状 | 处理 |\n|---|---|\n| 头痛 | 休息 |")
        assertEquals(2, blocks.size)
        assertTrue(blocks[0] is Paragraph)
        assertTrue(blocks[1] is Table)
        val table = blocks[1] as Table
        assertEquals(2, table.headers.size)
        assertEquals(1, table.rows.size)
    }

    @Test
    fun tableAfterBlankLineStillParses() {
        val blocks = BlockScanner.scan("摘要\n\n| a | b |\n|---|---|\n| 1 | 2 |")
        assertEquals(2, blocks.size)
        assertTrue(blocks[1] is Table)
    }

    @Test
    fun pipesInPlainParagraphStayParagraph() {
        val blocks = BlockScanner.scan("a | b 不是表格")
        assertEquals(1, blocks.size)
        assertTrue(blocks[0] is Paragraph)
    }

    @Test
    fun tableInsideFenceStaysCode() {
        val blocks = BlockScanner.scan("```\n| a | b |\n|---|---|\n```")
        assertEquals(1, blocks.size)
        assertTrue(blocks[0] is CodeFence)
    }
}
