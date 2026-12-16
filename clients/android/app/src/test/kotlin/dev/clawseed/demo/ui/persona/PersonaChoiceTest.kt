package dev.clawseed.demo.ui.persona

import dev.clawseed.demo.ui.settings.groupBySource
import dev.clawseed.sdk.core.model.ProviderInfo
import dev.clawseed.sdk.core.model.ToolInfo
import dev.clawseed.sdk.core.model.PersonaDetail
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PersonaChoiceTest {
    @Test fun newPersonaSelectsAllBuiltinsOnly() {
        val tools = listOf(
            ToolInfo("builtin"), ToolInfo("disabled", enabled = false),
            ToolInfo("legacy", sourceType = ""), ToolInfo("plugin", sourceType = "plugin"),
            ToolInfo("local", sourceType = "remote"), ToolInfo("app__tool", sourceType = "remote"),
            ToolInfo("server", sourceType = "mcp"), ToolInfo("unknown", sourceType = "other"),
        )
        assertEquals(setOf("builtin", "disabled", "legacy"), defaultAllowedTools(tools))
        assertEquals(
            listOf(listOf("plugin"), listOf("builtin", "disabled", "legacy"), listOf("local"),
                listOf("app__tool"), listOf("server"), listOf("unknown")),
            tools.groupBySource().values.map { group -> group.map { it.name } },
        )
    }

    @Test fun togglingThinkingPreservesInheritedModelAndLegacyIdentity() {
        val stored = PersonaDetail(name = "reviewer", identity = JsonPrimitive("legacy"),
            allowedTools = listOf("*"), toolsConfigured = true,
            deniedTools = listOf("shell"), memoryNamespace = "shared-team")
        val displayed = PersonaDraft(name = stored.name, model = "default-model", provider = "default",
            systemPrompt = "legacy", allowedTools = setOf("read"), memoryMode = "isolated")
        val edited = stored.withChanges(displayed, displayed.copy(thinkingEnabled = true))

        assertEquals(true, edited.thinkingEnabled)
        assertNull(edited.provider)
        assertNull(edited.model)
        assertNull(edited.systemPrompt)
        assertEquals(stored.identity, edited.identity)
        assertEquals(stored.memoryNamespace, edited.memoryNamespace)
        assertEquals(stored.allowedTools, edited.allowedTools)
        assertEquals(stored.deniedTools, edited.deniedTools)
    }

    @Test fun inheritedControlsFollowProfileAndRemainUnsetWhenRenaming() {
        val provider = ProviderInfo(id = "p", model = "m", reasoningEffort = "high", vision = "disabled")
        val draft = PersonaDraft(name = "existing", model = "m", provider = "p")
        val detail = PersonaDetail(name = draft.name)
        assertEquals("high", effectiveEffort(draft.reasoningEffort, draft.thinkingEnabled, provider))
        assertEquals("low", effectiveEffort(null, null, provider.copy(reasoningEffort = "low")))
        assertEquals("disabled", inheritedVision(provider, draft.model))
        assertEquals("auto", inheritedVision(provider, "different-model"))
        val renamed = detail.withChanges(draft, draft.copy(name = "renamed"))
        assertNull(renamed.reasoningEffort)
        assertNull(renamed.thinkingEnabled)
        assertNull(renamed.vision)
        assertNull(detail.withChanges(draft, draft.copy(vision = "enabled")).reasoningEffort)
        assertNull(detail.withChanges(draft, draft.copy(reasoningEffort = "none")).vision)
        assertNull(draft.toUpsert().vision)
    }

    @Test fun clearingAllToolsPersistsAnEmptySelection() {
        val stored = PersonaDetail(name = "reviewer", allowedTools = listOf("read"))
        val before = PersonaDraft(name = stored.name, allowedTools = setOf("read"))
        assertEquals(emptyList<String>(), stored.withChanges(before, before.copy(allowedTools = emptySet())).allowedTools)
    }

    @Test fun toolIterationsOverrideRoundTripsAndUnrelatedEditsPreserveIt() {
        val stored = PersonaDetail(name = "worker", maxToolIterations = 40)
        val before = PersonaDraft(name = stored.name, maxToolIterations = "40")

        // Unrelated edits keep the stored cap; explicit edits and clearing win.
        assertEquals(40, stored.withChanges(before, before.copy(avatar = "x")).maxToolIterations)
        assertEquals(60, stored.withChanges(before, before.copy(maxToolIterations = "60")).maxToolIterations)
        assertNull(stored.withChanges(before, before.copy(maxToolIterations = "")).maxToolIterations)

        // Draft text maps to the upsert payload; blank inherits (null).
        assertEquals(40, before.toUpsert().maxToolIterations)
        assertNull(PersonaDraft(name = "n").toUpsert().maxToolIterations)

        // The provider-defaults view never pins a value on unrelated edits.
        val defaults = PersonaDetail(name = "default", usesProviderDefaults = true)
        val blank = PersonaDraft(name = "default")
        assertNull(defaults.withChanges(blank, blank.copy(avatar = "y")).maxToolIterations)
    }

    @Test fun inheritedProviderAndModelResolveToActiveChannel() {
        val providers = listOf(
            ProviderInfo(id = "other", name = "Other", model = "other-model"),
            ProviderInfo(id = "opencode-go", name = "OpenCode Go", model = "deepseek-v4.1-flash", active = true),
        )
        val detail = PersonaDetail(name = "default")
        assertEquals("opencode-go", detail.effectiveProvider(providers)?.id)
        assertEquals("OpenCode Go", detail.effectiveProviderLabel(providers))
        assertEquals("deepseek-v4.1-flash", detail.effectiveModel(providers))

        val pinned = detail.copy(provider = "other", model = "pinned-model")
        assertEquals("other", pinned.effectiveProvider(providers)?.id)
        assertEquals("Other", pinned.effectiveProviderLabel(providers))
        assertEquals("pinned-model", pinned.effectiveModel(providers))

        val pinnedProvider = detail.copy(provider = "other")
        assertEquals("other-model", pinnedProvider.effectiveModel(providers))

        val unknown = detail.copy(provider = "missing")
        assertEquals("opencode-go", unknown.effectiveProvider(providers)?.id)
        assertEquals("deepseek-v4.1-flash", unknown.effectiveModel(providers))
    }

    @Test fun autoSavedChoicesDoNotRequireTheSaveButton() {
        val saved = PersonaDraft(
            originalName = "worker", name = "worker", systemPrompt = "soul",
            model = "m1", maxToolIterations = "50", allowedTools = setOf("shell"),
        )
        assertFalse(saved.copy(maxToolIterations = "75").needsSaveComparedTo(saved))
        assertFalse(saved.copy(vision = "enabled", reasoningEffort = "high").needsSaveComparedTo(saved))
        assertFalse(saved.copy(provider = "p2", allowedTools = setOf("read")).needsSaveComparedTo(saved))

        assertTrue(saved.copy(systemPrompt = "new soul").needsSaveComparedTo(saved))
        assertTrue(saved.copy(model = "typed-model").needsSaveComparedTo(saved))
        assertTrue(saved.copy(name = "renamed").needsSaveComparedTo(saved))
        assertTrue(PersonaDraft(name = "new").needsSaveComparedTo(saved))
    }
}
