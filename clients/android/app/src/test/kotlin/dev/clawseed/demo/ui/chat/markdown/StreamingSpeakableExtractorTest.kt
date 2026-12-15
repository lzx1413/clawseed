package dev.clawseed.demo.ui.chat.markdown

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class StreamingSpeakableExtractorTest {

    @Test
    fun emitsSentencesAsSoonAsTheyComplete() {
        val extractor = StreamingSpeakableExtractor()
        assertTrue(extractor.append("你好").isEmpty())
        assertFalse(extractor.hasOutput)

        assertEquals(listOf("你好。"), extractor.append("。"))
        assertTrue(extractor.hasOutput)

        assertEquals(listOf("今天天气不错！"), extractor.append("今天天气不错！"))
        assertEquals(listOf("还有别的问题吗？"), extractor.append("还有别的问题吗？"))
    }

    @Test
    fun keepsDecimalNumbersTogether() {
        val extractor = StreamingSpeakableExtractor()
        val chunks = extractor.append("圆周率约为 3.14，版本号 1.2.3。") + extractor.flush()
        assertEquals(listOf("圆周率约为 3.14，版本号 1.2.3。"), chunks)
    }

    @Test
    fun dropsFencedCodeBlocksEvenWhenTheFenceIsSplitAcrossDeltas() {
        val extractor = StreamingSpeakableExtractor()
        val chunks = mutableListOf<String>()
        chunks += extractor.append("先看结论。\n``")
        chunks += extractor.append("`kotlin\nval answer = 42\n")
        chunks += extractor.append("```\n代码之后。\n")
        chunks += extractor.flush()
        assertEquals(listOf("先看结论。", "代码之后。"), chunks)
    }

    @Test
    fun dropsTableDelimiterRowsAndSpeaksCellText() {
        val extractor = StreamingSpeakableExtractor()
        val chunks = extractor.append("| 名称 | 数量 |\n|---|---|\n| 苹果 | 3 |\n") + extractor.flush()
        val spoken = chunks.joinToString(" ")
        assertTrue("table cells should be read: $spoken", spoken.contains("名称") && spoken.contains("苹果"))
        assertFalse("delimiter row should not be read: $spoken", spoken.contains("---"))
    }

    @Test
    fun splitsLongSentencesAtClauseBoundaries() {
        val extractor = StreamingSpeakableExtractor(maxChunkChars = 20)
        val text = "这是一个非常长的句子，它没有句号，所以需要按照逗号切开，方便尽早开始播报。"
        val chunks = mutableListOf<String>()
        for (i in text.indices step 3) {
            chunks += extractor.append(text.substring(i, minOf(i + 3, text.length)))
        }
        chunks += extractor.flush()
        assertTrue("expected multiple chunks: $chunks", chunks.size > 1)
        assertTrue("first chunk should fit the limit: $chunks", chunks.first().length <= 20)
        assertEquals(text.replace("。", ""), chunks.joinToString("").trimEnd('。'))
    }

    @Test
    fun flushEmitsTrailingTextWithoutTerminator() {
        val extractor = StreamingSpeakableExtractor()
        assertTrue(extractor.append("正在思考").isEmpty())
        assertEquals(listOf("正在思考"), extractor.flush())
    }

    @Test
    fun stripsInlineMarkdown() {
        val extractor = StreamingSpeakableExtractor()
        val chunks = extractor.append("**重点**是 `echo` 命令。\n") + extractor.flush()
        val spoken = chunks.joinToString(" ")
        assertTrue(spoken.contains("重点是 echo 命令"))
        assertFalse(spoken.contains("**"))
        assertFalse(spoken.contains("`"))
    }

    @Test
    fun resetStartsAFreshTurn() {
        val extractor = StreamingSpeakableExtractor()
        extractor.append("第一轮。")
        extractor.reset()
        assertFalse(extractor.hasOutput)
        assertEquals(listOf("第二轮。"), extractor.append("第二轮。"))
    }

    @Test
    fun emitsClauseBeforeSentenceEndsWhileStreaming() {
        val extractor = StreamingSpeakableExtractor()
        val sentence = "The rain keeps falling softly over the quiet street, and the lights shimmer in every puddle along the road."
        var emitted = emptyList<String>()
        for (i in sentence.indices) {
            emitted = extractor.append(sentence[i].toString())
            if (emitted.isNotEmpty()) break
        }
        assertTrue("expected early clause emission, got $emitted", emitted.isNotEmpty())
        assertTrue("clause should end before the sentence does", !emitted.first().endsWith("."))
        assertTrue("clause should be a prefix of the sentence", sentence.startsWith(emitted.first()))
    }
}
