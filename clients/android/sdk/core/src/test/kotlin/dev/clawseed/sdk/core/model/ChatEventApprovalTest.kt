package dev.clawseed.sdk.core.model

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatEventApprovalTest {
    private val json = Json { ignoreUnknownKeys = true }

    private fun parse(text: String): ChatEvent =
        ChatEvent.parse(text, json) ?: error("unparsed: $text")

    @Test
    fun parsesApprovalRequestDecisionAndPolicy() {
        val request = parse(
            """{
              "type":"approval_request",
              "request_id":"a1",
              "session_id":"s1",
              "turn_id":"t1",
              "tool_call_id":"c1",
              "tool_name":"shell",
              "arguments":{"command":"ls"},
              "seq":3
            }""",
        ) as ChatEvent.ApprovalRequested
        assertEquals("a1", request.requestId)
        assertEquals("s1", request.sessionId)
        assertEquals("t1", request.turnId)
        assertEquals("c1", request.toolCallId)
        assertEquals("shell", request.toolName)
        assertEquals(JsonPrimitive("ls"), request.args["command"])

        val decided = parse(
            """{"type":"approval_decided","request_id":"a1","turn_id":"t1","tool_call_id":"c1","decision":"allow_session","seq":4}""",
        ) as ChatEvent.ApprovalDecided
        assertEquals("allow_session", decided.decision)
        assertEquals("t1", decided.turnId)

        val policy = parse(
            """{"type":"approval_policy","auto_approve":true,"seq":5}""",
        ) as ChatEvent.ApprovalPolicy
        assertTrue(policy.autoApprove)
    }

    @Test
    fun snapshotRestoresPendingApprovalAndAutoApprove() {
        val snapshot = parse(
            """{
              "type":"session_snapshot",
              "session_id":"s1",
              "epoch":"e1",
              "seq":9,
              "state":"running",
              "turn_id":"t1",
              "approval_auto_approve":true,
              "active_turn":{
                "text":"working",
                "thinking":"",
                "timeline":[],
                "pending_question":null,
                "pending_approval":{
                  "request_id":"a2",
                  "session_id":"s1",
                  "turn_id":"t1",
                  "tool_call_id":"c2",
                  "tool_name":"file_write",
                  "arguments":{"path":"a.txt","content":"x"}
                },
                "metrics":null,
                "ui_notices":{"image_context_omitted_ids":[],"debug_prompt":null}
              }
            }""",
        ) as ChatEvent.SessionSnapshot
        assertTrue(snapshot.approvalAutoApprove)
        val active = requireNotNull(snapshot.activeTurn)
        val pending = requireNotNull(active.pendingApproval)
        assertEquals("a2", pending.requestId)
        assertEquals("file_write", pending.toolName)
        assertEquals(JsonPrimitive("a.txt"), pending.args["path"])
    }

    @Test
    fun approvalSnapshotDefaultsForOlderGateways() {
        val snapshot = parse(
            """{"type":"session_snapshot","session_id":"s1","epoch":"e1","seq":1,"state":"idle","active_turn":null}""",
        ) as ChatEvent.SessionSnapshot
        assertFalse(snapshot.approvalAutoApprove)
        assertEquals(null, snapshot.activeTurn)
    }
}
