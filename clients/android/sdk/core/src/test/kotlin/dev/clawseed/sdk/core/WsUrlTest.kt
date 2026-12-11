package dev.clawseed.sdk.core

import kotlin.test.Test
import kotlin.test.assertEquals

class WsUrlTest {

    @Test
    fun convertsHttpSchemesToWebSocket() {
        assertEquals(
            "ws://127.0.0.1:3000/ws/chat",
            DefaultClawSeedSession.buildWsUrl("http://127.0.0.1:3000"),
        )
        assertEquals(
            "wss://gateway.example.com/ws/chat",
            DefaultClawSeedSession.buildWsUrl("https://gateway.example.com"),
        )
        assertEquals(
            "ws://127.0.0.1:3000/ws/chat",
            DefaultClawSeedSession.buildWsUrl("http://127.0.0.1:3000/"),
        )
        assertEquals(
            "ws://127.0.0.1:3000/ws/chat",
            DefaultClawSeedSession.buildWsUrl("127.0.0.1:3000"),
        )
    }

    @Test
    fun appendsWorkspaceIdAsEncodedQueryParameter() {
        assertEquals(
            "ws://127.0.0.1:3000/ws/chat?workspace_id=ws_abc",
            DefaultClawSeedSession.buildWsUrl("http://127.0.0.1:3000", mapOf("workspace_id" to "ws_abc")),
        )
        assertEquals(
            "ws://host/ws/chat?workspace_id=ws+a%2Fb",
            DefaultClawSeedSession.buildWsUrl("http://host", mapOf("workspace_id" to "ws a/b")),
        )
    }

    @Test
    fun keepsLegacyUrlsUnchangedWithoutExtraQuery() {
        assertEquals(
            "ws://host/ws/chat",
            DefaultClawSeedSession.buildWsUrl("http://host", emptyMap()),
        )
    }

    @Test
    fun usesAmpersandWhenBaseUrlAlreadyHasQuery() {
        assertEquals(
            "ws://host/ws/chat?token=t&workspace_id=ws_1",
            DefaultClawSeedSession.buildWsUrl("http://host?token=t", mapOf("workspace_id" to "ws_1")),
        )
    }
}