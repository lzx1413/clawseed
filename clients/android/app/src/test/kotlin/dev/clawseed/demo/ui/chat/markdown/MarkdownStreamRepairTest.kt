package dev.clawseed.demo.ui.chat.markdown

import org.junit.Assert.assertEquals
import org.junit.Test

class MarkdownStreamRepairTest {

    @Test
    fun finishedTextIsUnchanged() {
        val text = "这是 **重点**，还有 `code` 和 [官网](https://example.com)。"
        assertEquals(text, MarkdownStreamRepair.repair(text))
    }

    @Test
    fun closesUnfinishedStrong() {
        assertEquals("这是 **重点**", MarkdownStreamRepair.repair("这是 **重点"))
    }

    @Test
    fun closesUnfinishedEmphasis() {
        assertEquals("这是 *重点*", MarkdownStreamRepair.repair("这是 *重点"))
    }

    @Test
    fun closesUnfinishedStrike() {
        assertEquals("这是 ~~重点~~", MarkdownStreamRepair.repair("这是 ~~重点"))
    }

    @Test
    fun closesUnfinishedCodeSpan() {
        assertEquals("运行 `flutter test`", MarkdownStreamRepair.repair("运行 `flutter test"))
    }

    @Test
    fun closesUnfinishedLinkDestination() {
        assertEquals("见 [官网](#)", MarkdownStreamRepair.repair("见 [官网](https://exa"))
    }

    @Test
    fun holdsBackHalfWrittenImage() {
        assertEquals("看图", MarkdownStreamRepair.repair("看图 ![截图](http"))
    }

    @Test
    fun holdsBackIncompleteTableDelimiter() {
        assertEquals(
            "摘要",
            MarkdownStreamRepair.repair("摘要\n| 症状 | 处理 |\n|---|"),
        )
    }

    @Test
    fun keepsCompleteTable() {
        val text = "摘要\n| 症状 | 处理 |\n|---|---|\n| 头痛 | 休息 |"
        assertEquals(text, MarkdownStreamRepair.repair(text))
    }

    @Test
    fun holdsBackPartialHeading() {
        assertEquals("", MarkdownStreamRepair.repair("## "))
    }

    @Test
    fun holdsBackPartialListMarker() {
        assertEquals("步骤", MarkdownStreamRepair.repair("步骤\n- "))
    }

    @Test
    fun holdsBackDanglingEmphasisMarkers() {
        assertEquals("这是", MarkdownStreamRepair.repair("这是 **"))
    }

    @Test
    fun holdsBackHalfWrittenHtmlTag() {
        assertEquals("正文", MarkdownStreamRepair.repair("正文 <stro"))
    }

    @Test
    fun closesCjkEmphasis() {
        assertEquals("**「重点」**", MarkdownStreamRepair.repair("**「重点」"))
    }

    @Test
    fun holdsBackFenceOpenerStillTypingItsLanguage() {
        assertEquals("", MarkdownStreamRepair.repair("```ko"))
    }

    @Test
    fun openFenceContentStreamsAsItself() {
        val text = "```kotlin\nval x = 1\n"
        assertEquals(text, MarkdownStreamRepair.repair(text))
    }

    @Test
    fun statefulRepairReusesFinishedLines() {
        val repair = StreamingMarkdownRepair()
        assertEquals("**bo**", repair.repair("**bo"))
        assertEquals("**bold**", repair.repair("**bold"))
        assertEquals("**bold** 完成", repair.repair("**bold** 完成"))
    }

    @Test
    fun statefulRepairRestartsWhenTextIsReplaced() {
        val repair = StreamingMarkdownRepair()
        assertEquals("**旧**", repair.repair("**旧"))
        assertEquals("新的 *内容*", repair.repair("新的 *内容"))
    }
}
