package dev.clawseed.demo.ui.persona

import dev.clawseed.sdk.core.model.PersonaDetail
import dev.clawseed.sdk.core.model.ToolInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PersonaToolsTest {
    private val tools = listOf(
        ToolInfo(name = "file_read", sourceType = "builtin"),
        ToolInfo(name = "media_present", sourceType = "builtin"),
        ToolInfo(name = "app__camera", sourceType = "remote"),
        ToolInfo(name = "weather__run", sourceType = "plugin"),
    )

    @Test fun legacyEmptySelectionShowsEveryLiveTool() {
        val effective = effectiveAllowedTools(emptyList(), toolsConfigured = false, tools)
        assertEquals(tools.map { it.name }.toSet(), effective)
    }

    @Test fun configuredEmptySelectionStaysEmpty() {
        assertTrue(effectiveAllowedTools(emptyList(), toolsConfigured = true, tools).isEmpty())
    }

    @Test fun explicitSelectionIsKeptAsStored() {
        assertEquals(
            setOf("file_read", "weather__run"),
            effectiveAllowedTools(listOf("file_read", "weather__run"), toolsConfigured = true, tools),
        )
    }

    @Test fun starExpandsToEveryLiveTool() {
        assertEquals(
            tools.map { it.name }.toSet(),
            effectiveAllowedTools(listOf("*"), toolsConfigured = true, tools),
        )
    }

    @Test fun savingLegacyPersonaMaterializesInheritedTools() {
        val detail = PersonaDetail(name = "default", allowedTools = emptyList(), toolsConfigured = false)
        val before = PersonaDraft(name = "default", allowedTools = setOf("file_read", "media_present"))
        val after = before.copy(avatar = "avatar.png")

        val upsert = detail.withChanges(before, after)

        assertEquals(listOf("file_read", "media_present"), upsert.allowedTools)
    }

    @Test fun selectingEveryLiveToolSavesWildcardForFutureTools() {
        val detail = PersonaDetail(name = "default", allowedTools = emptyList(), toolsConfigured = false)
        val all = tools.map { it.name }.toSet()
        val before = PersonaDraft(name = "default", allowedTools = all)
        val after = before.copy(avatar = "avatar.png")

        val upsert = detail.withChanges(before, after, tools)

        assertEquals(listOf(ALL_TOOLS_PATTERN), upsert.allowedTools)
    }

    @Test fun partialSelectionStaysExplicitWhenSaving() {
        val detail = PersonaDetail(name = "worker", allowedTools = emptyList(), toolsConfigured = false)
        val before = PersonaDraft(name = "worker", allowedTools = setOf("file_read"))
        val after = before.copy(avatar = "avatar.png")

        val upsert = detail.withChanges(before, after, tools)

        assertEquals(listOf("file_read"), upsert.allowedTools)
    }

    @Test fun wildcardSurvivesUnrelatedEditsAndExpandsToAllTools() {
        val detail = PersonaDetail(name = "all", allowedTools = listOf(ALL_TOOLS_PATTERN), toolsConfigured = true)
        val expanded = effectiveAllowedTools(detail.allowedTools, detail.toolsConfigured, tools)
        assertEquals(tools.map { it.name }.toSet(), expanded)

        val before = PersonaDraft(name = "all", allowedTools = expanded)
        val after = before.copy(avatar = "avatar.png")

        assertEquals(listOf(ALL_TOOLS_PATTERN), detail.withChanges(before, after, tools).allowedTools)
    }

    @Test fun iterationPresetsIncludeCustomCurrentAndInheritedValues() {
        assertEquals(listOf(25, 50, 75, 100), iterationPresets(current = 25, inherited = 25))
        assertEquals(listOf(25, 40, 50, 75, 100), iterationPresets(current = 40, inherited = 25))
        assertEquals(
            listOf(25, 30, 50, 60, 75, 100),
            iterationPresets(current = 60, inherited = 30),
        )
    }

    @Test fun selectingInheritedValueClearsTheOverride() {
        assertEquals("", maxToolIterationsSelection(value = 25, inherited = 25))
        assertEquals("50", maxToolIterationsSelection(value = 50, inherited = 25))
    }

    @Test fun permissionModeDefaultsToReadonlyAndRoundTripsThroughChanges() {
        val detail = PersonaDetail(name = "worker")
        val before = PersonaDraft(name = "worker")
        assertEquals("readonly", detail.permissionMode)
        assertEquals("readonly", before.permissionMode)
        assertEquals("readonly", before.toUpsert().permissionMode)
        assertEquals(listOf("none", "readonly", "full"), PERMISSION_MODES)
        assertEquals("readonly", normalizePermissionMode("supervised"))

        val none = detail.withChanges(before, before.copy(permissionMode = "none"))
        assertEquals("none", none.permissionMode)

        val stored = PersonaDetail(name = "worker", permissionMode = "none")
        val saved = PersonaDraft(name = "worker", permissionMode = "none")
        assertEquals(
            "none",
            stored.withChanges(saved, saved.copy(avatar = "x.png")).permissionMode,
        )
        assertEquals(
            "full",
            stored.withChanges(saved, saved.copy(permissionMode = "full")).permissionMode,
        )
        assertEquals(
            "readonly",
            stored.withChanges(saved, saved.copy(permissionMode = "readonly")).permissionMode,
        )
    }

    @Test fun savingExplicitNoneKeepsTheEmptySelection() {
        val detail = PersonaDetail(name = "off", allowedTools = emptyList(), toolsConfigured = true)
        val draft = PersonaDraft(name = "off", allowedTools = emptySet())

        val upsert = detail.withChanges(draft, draft.copy(avatar = "x.png"))

        assertTrue(upsert.allowedTools.isEmpty())
    }
}
