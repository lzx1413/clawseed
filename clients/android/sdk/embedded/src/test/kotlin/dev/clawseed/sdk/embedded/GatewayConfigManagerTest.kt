package dev.clawseed.sdk.embedded

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.tomlj.Toml

class GatewayConfigManagerTest {

    private val parsed = Toml.parse(
        GatewayConfigManager.INITIAL_CONFIG.replace("{WORKSPACE_DIR}", "/tmp/clawseed-workspace"),
    )

    @Test
    fun initialConfigParses() {
        assertFalse(parsed.errors().joinToString("\n"), parsed.hasErrors())
    }

    @Test
    fun initialConfigEnablesEveryBuiltinTool() {
        // An empty allow list allows every tool; an empty deny list withholds
        // nothing. Together they make a fresh install start with all built-in
        // tools switched on.
        assertEquals(0, parsed.getArray("agent.allowed_tools")!!.size())
        assertEquals(0, parsed.getArray("agent.denied_tools")!!.size())
        assertTrue(parsed.getBoolean("web_fetch.enabled")!!)
        assertTrue(parsed.getBoolean("http_request.enabled")!!)
        assertTrue(parsed.getBoolean("web_search.enabled")!!)
        assertEquals("bing", parsed.getString("web_search.provider"))
        assertEquals("/tmp/clawseed-workspace", parsed.getString("workspace_dir"))
    }

    @Test
    fun initialConfigDisablesSessionAutoArchive() {
        assertEquals(0L, parsed.getLong("gateway.session_auto_archive_hours"))
    }

    @Test
    fun initialConfigDisablesPhoneAccess() {
        assertFalse(parsed.getBoolean("filesystem.phone_access")!!)
        assertFalse(GatewayConfigManager.phoneAccessEnabled(GatewayConfigManager.INITIAL_CONFIG))
    }

    @Test
    fun setPhoneAccessTogglesExistingValue() {
        val enabled = GatewayConfigManager.setPhoneAccess(GatewayConfigManager.INITIAL_CONFIG, true)
        assertTrue(GatewayConfigManager.phoneAccessEnabled(enabled))
        val disabled = GatewayConfigManager.setPhoneAccess(enabled, false)
        assertFalse(GatewayConfigManager.phoneAccessEnabled(disabled))
        // Both results stay parseable TOML and keep unrelated sections intact.
        for (toml in listOf(enabled, disabled)) {
            val reparsed = Toml.parse(toml)
            assertFalse(reparsed.errors().joinToString("\n"), reparsed.hasErrors())
            assertEquals("bing", reparsed.getString("web_search.provider"))
        }
    }

    @Test
    fun setPhoneAccessAddsMissingSection() {
        val toml = "workspace_dir = \"/tmp/ws\"\n\n[gateway]\nsession_ttl_hours = 0\n"
        val patched = GatewayConfigManager.setPhoneAccess(toml, true)
        assertTrue(GatewayConfigManager.phoneAccessEnabled(patched))
        val reparsed = Toml.parse(patched)
        assertFalse(reparsed.hasErrors())
        assertTrue(reparsed.getBoolean("filesystem.phone_access")!!)
        assertEquals(0L, reparsed.getLong("gateway.session_ttl_hours"))
    }

    @Test
    fun setPhoneAccessAddsMissingKeyToExistingSection() {
        val toml = "[filesystem]\nworkspace_roots = [\"/tmp/ws\"]\n"
        val patched = GatewayConfigManager.setPhoneAccess(toml, true)
        val reparsed = Toml.parse(patched)
        assertFalse(reparsed.errors().joinToString("\n"), reparsed.hasErrors())
        assertTrue(reparsed.getBoolean("filesystem.phone_access")!!)
        assertEquals(1, reparsed.getArray("filesystem.workspace_roots")!!.size())
    }

    @Test
    fun phoneAccessEnabledDefaultsToFalseWhenAbsent() {
        assertFalse(GatewayConfigManager.phoneAccessEnabled(""))
        assertFalse(GatewayConfigManager.phoneAccessEnabled("[gateway]\nsession_ttl_hours = 0\n"))
        assertFalse(GatewayConfigManager.phoneAccessEnabled("[filesystem]\n"))
        assertTrue(GatewayConfigManager.phoneAccessEnabled("[filesystem]\nphone_access = true\n"))
        assertFalse(GatewayConfigManager.phoneAccessEnabled("[filesystem]\nphone_access = false\n"))
    }
}
