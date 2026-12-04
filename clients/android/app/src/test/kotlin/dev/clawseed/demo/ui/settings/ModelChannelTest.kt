package dev.clawseed.demo.ui.settings

import org.junit.Assert.assertEquals
import org.junit.Test

class ModelChannelTest {
    @Test fun legacyAndCustomChannelsRetainTheirOwnIdentities() {
        val channels = modelChannels("""
            [providers.models.deepseek]
            model = "shared"
            base_url = "https://example.test/v1"
            [providers.models."custom:https://example.test/v1"]
            name = "Second account"
            model = "shared"
            base_url = "https://example.test/v1"
            wire_api = "responses"
        """.trimIndent()).associateBy { it.id }
        assertEquals("", channels.getValue("deepseek").protocol)
        assertEquals("Second account", channels.getValue("custom:https://example.test/v1").name)
        assertEquals("responses", channels.getValue("custom:https://example.test/v1").protocol)
    }
}
