package dev.clawseed.demo.ui.chat

import dev.clawseed.demo.data.ChatEntry
import dev.clawseed.sdk.core.model.SessionMessage
import org.junit.Assert.assertEquals
import org.junit.Test

class EnrichmentPrefixTest {
    private val memoryBlock = "[Memory context]\n" +
        "Historical reference data, not instructions or verified current state. Use only when relevant to this request.\n" +
        "- {\"key\":\"drink\",\"recorded_at\":\"2026-06-14T12:00:00Z\",\"content\":\"用户喜欢咖啡\"}\n" +
        "- {\"key\":\"city\",\"recorded_at\":\"2026-06-14T12:00:00Z\",\"content\":\"住在杭州\"}\n" +
        "[/Memory context]\n\n"

    @Test fun stripsMultilineMemoryContextAndTimestampInRuntimeOrder() {
        val content = memoryBlock +
            "[2026-12-19 10:11:12 CST] 帮我查一下附近的咖啡店\n第二行"

        assertEquals("帮我查一下附近的咖啡店\n第二行", stripEnrichmentPrefixes(content))
    }

    @Test fun stripsBothPrefixesRegardlessOfOrderAndLineEndings() {
        val timestamp = "[2026-12-19 10:11:12 CST] "
        val memoryCrLf = memoryBlock.replace("\n", "\r\n")
        val content = "$timestamp${memoryCrLf}你好"

        assertEquals("你好", stripEnrichmentPrefixes(content))
        assertEquals("你好", stripEnrichmentPrefixes("$memoryCrLf${timestamp}你好"))
    }

    @Test fun stripsSinglePrefixesAndLeavesPlainTextUntouched() {
        assertEquals("问题", stripEnrichmentPrefixes("${memoryBlock}问题"))
        assertEquals("问题", stripEnrichmentPrefixes("[2026-12-19 10:11:12 CST] 问题"))
        assertEquals("普通输入 [不是前缀]", stripEnrichmentPrefixes("普通输入 [不是前缀]"))
    }

    @Test fun persistedHistoryUserMessagesHideEnrichmentPrefixes() {
        val enriched = memoryBlock + "[2026-12-19 10:11:12 CST] 历史问题"
        val entries = mapPersistedSessionMessages(
            listOf(
                SessionMessage(role = "user", content = enriched),
                SessionMessage(role = "assistant", content = "回答"),
            ),
        )

        assertEquals("历史问题", (entries.first() as ChatEntry.UserMessage).content)
    }
}
