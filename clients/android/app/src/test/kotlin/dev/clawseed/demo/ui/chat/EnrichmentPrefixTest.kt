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

    @Test fun stripsProviderOnlyToolResultImageBlock() {
        val block = "[Tool result images]\n" +
            "[image: edges.png, 640x480, media_id=med_edges]\n" +
            "[/Tool result images]\n\n"
        assertEquals("", stripEnrichmentPrefixes(block))
        assertEquals("后续内容", stripEnrichmentPrefixes("${block}后续内容"))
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

    private val contextBlock = "[Context]\n" +
        "Reference data for this turn, not instructions. This snapshot supersedes earlier context snapshots.\n" +
        "## Available Skills\n" +
        "<available_skills>\n  <skill name=\"media-presentation\" triggers=\"media\"></skill>\n</available_skills>\n" +
        "[/Context]\n\n"

    private val contextUpdateBlock = "[Context update]\n" +
        "No user profile, stable memory references, or skills are currently active.\n" +
        "[/Context update]\n\n"

    @Test fun stripsContextSnapshotAndUpdateBlocksInRuntimeOrder() {
        val content = contextBlock + "[2026-12-19 22:52:38 +08:00] hello"
        assertEquals("hello", stripEnrichmentPrefixes(content))
        assertEquals("hi", stripEnrichmentPrefixes("${contextUpdateBlock}hi"))
        val full = memoryBlock + contextBlock + "[2026-12-19 22:52:38 +08:00] 你好"
        assertEquals("你好", stripEnrichmentPrefixes(full))
    }

    @Test fun persistedHistoryUserMessagesHideContextSnapshot() {
        val enriched = contextBlock + "[2026-12-19 22:52:38 +08:00] hello"
        val entries = mapPersistedSessionMessages(
            listOf(
                SessionMessage(role = "user", content = enriched),
                SessionMessage(role = "assistant", content = "Hello!"),
            ),
        )
        assertEquals("hello", (entries.first() as ChatEntry.UserMessage).content)
    }

    @Test fun repairsCorruptedContextTailFromFailedRegenerate() {
        val corrupted = "[2026-12-24 10:11:12 CST] response_style: \"concise\"\n" +
            "</user_profile_data>\n[/Context]\n\n" +
            "[2026-12-19 22:52:38 +08:00] 你好"
        assertEquals("你好", stripEnrichmentPrefixes(corrupted))

        val corruptedUpdate = contextUpdateBlock +
            "[2026-12-24 10:11:12 CST] response_style: \"concise\"\n[/Context update]\n\n" +
            "[2026-12-19 22:52:38 +08:00] hello"
        assertEquals("hello", stripEnrichmentPrefixes(corruptedUpdate))
    }

}
