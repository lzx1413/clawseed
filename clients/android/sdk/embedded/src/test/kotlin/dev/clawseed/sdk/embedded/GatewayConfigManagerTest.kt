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
}
