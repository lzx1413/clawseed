package dev.clawseed.sdk.core.model

import kotlinx.serialization.json.Json
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class ChatEventSessionStartTest {

    private val json = Json { ignoreUnknownKeys = true }

    @Test
    fun parsesWorkspaceBindingFromSessionStart() {
        val event = ChatEvent.parse(
            """{"type":"session_start","session_id":"s1","name":"Chat","resumed":false,"message_count":0,
               |"workspace_id":"ws_1","workspace_title":"Main","cwd":"/data/workspace"}""".trimMargin(),
            json,
        )
        assertTrue(event is ChatEvent.SessionStarted)
        assertEquals("ws_1", event.workspaceId)
        assertEquals("Main", event.workspaceTitle)
        assertEquals("/data/workspace", event.cwd)
    }

    @Test
    fun legacySessionStartWithoutWorkspaceFieldsYieldsNulls() {
        val event = ChatEvent.parse(
            """{"type":"session_start","session_id":"s1","name":null,"resumed":true,"message_count":3}""",
            json,
        )
        assertTrue(event is ChatEvent.SessionStarted)
        assertNull(event.workspaceId)
        assertNull(event.workspaceTitle)
        assertNull(event.cwd)
        assertEquals("s1", event.sessionId)
        assertTrue(event.resumed)
    }

    @Test
    fun emptyWorkspaceStringsNormalizeToNull() {
        val event = ChatEvent.parse(
            """{"type":"session_start","session_id":"s1","resumed":false,"message_count":0,
               |"workspace_id":"","workspace_title":"","cwd":""}""".trimMargin(),
            json,
        )
        assertTrue(event is ChatEvent.SessionStarted)
        assertNull(event.workspaceId)
        assertNull(event.workspaceTitle)
        assertNull(event.cwd)
    }
}