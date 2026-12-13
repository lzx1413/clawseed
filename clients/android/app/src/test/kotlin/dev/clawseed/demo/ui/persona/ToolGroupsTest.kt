package dev.clawseed.demo.ui.persona

import dev.clawseed.sdk.core.model.PersonaInfo
import dev.clawseed.sdk.core.model.ToolInfo
import org.junit.Assert.*
import org.junit.Test

class ToolGroupsTest {
    @Test fun categorizesKnownToolsAndPreservesUnknownTools() {
        val names = listOf("app__camera", "file_read", "web_search", "memory_recall", "cron_list", "new_extension")
        val groups = groupToolNames(names)
        assertEquals(listOf("app__camera"), groups[ToolGroup.DEVICE])
        assertEquals(listOf("file_read"), groups[ToolGroup.FILES])
        assertEquals(listOf("web_search"), groups[ToolGroup.NETWORK])
        assertEquals(listOf("memory_recall"), groups[ToolGroup.MEMORY])
        assertEquals(listOf("cron_list"), groups[ToolGroup.TASKS])
        assertEquals(listOf("new_extension"), groups[ToolGroup.OTHER])
        assertEquals(names.toSet(), groups.values.flatten().toSet())
    }

    @Test fun groupsAreStableAndDeduplicatedWithoutMutatingTheInput() {
        val names = listOf("file_write", "file_read", "file_read")
        assertEquals(listOf("file_read", "file_write"), groupToolNames(names)[ToolGroup.FILES])
        assertEquals(3, names.size)
        assertTrue(groupToolNames(emptyList()).isEmpty())
    }

    @Test fun liveToolNamesDropsSelectionsMissingFromTheCatalog() {
        val tools = listOf(ToolInfo(name = "file_read"), ToolInfo(name = "web_search"))
        val stored = listOf("file_read", "edge_detect__run", "web_search", "image_grayscale__convert")
        assertEquals(listOf("file_read", "web_search"), liveToolNames(stored, tools))
    }

    @Test fun liveToolNamesExpandsWildcardToTheLiveCatalog() {
        val tools = listOf(ToolInfo(name = "file_read"), ToolInfo(name = "web_search"))
        assertEquals(listOf("file_read", "web_search"), liveToolNames(listOf("*"), tools))
    }

    @Test fun liveToolNamesKeepsStoredSelectionWhenTheCatalogIsUnavailable() {
        val stored = listOf("file_read", "edge_detect__run")
        assertEquals(stored, liveToolNames(stored, emptyList()))
        assertTrue(liveToolNames(emptyList(), listOf(ToolInfo(name = "file_read"))).isEmpty())
    }

    @Test fun personaSummaryCountsOnlyToolsStillInTheCatalog() {
        val tools = listOf(ToolInfo(name = "file_read"), ToolInfo(name = "web_search"))
        val persona = PersonaInfo(
            name = "default",
            allowedTools = listOf("file_read", "web_search", "edge_detect__run"),
        )
        assertEquals("allowed 2 tools", personaSummary(persona, tools))
        assertEquals("allowed 3 tools", personaSummary(persona))
    }
}
