package dev.clawseed.sdk.core.client

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class GatewayClientModelsTest {
    @Test
    fun derivesOpenCodeGoCatalogUrlFromChatBaseUrl() {
        assertEquals(
            "https://opencode.ai/inference/go/v1/models",
            openCodeGoModelsUrl("https://opencode.ai/inference/go/openai/v1"),
        )
        assertEquals(
            "https://opencode.ai/inference/go/v1/models",
            openCodeGoModelsUrl("https://opencode.ai/inference/go/openai/v1/"),
        )
    }

    @Test
    fun leavesOtherProviderUrlsAlone() {
        assertNull(openCodeGoModelsUrl("https://api.openai.com/v1"))
        assertNull(openCodeGoModelsUrl("https://opencode.ai/zen/go/v1"))
    }
}
