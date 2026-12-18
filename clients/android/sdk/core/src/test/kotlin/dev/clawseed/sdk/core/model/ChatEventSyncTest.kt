package dev.clawseed.sdk.core.model

import kotlinx.serialization.json.Json
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertIs
import kotlin.test.assertNotNull
import kotlin.test.assertNull

class ChatEventSyncTest {
    private val json = Json { ignoreUnknownKeys = true }

    @Test
    fun chunksCarrySequenceAndTurnId() {
        val event = ChatEvent.parse(
            """{"type":"chunk","content":"hi","seq":7,"turn_id":"turn-1"}""",
            json,
        )
        assertIs<ChatEvent.TextChunk>(event)
        assertEquals(7L, event.seq)
        assertEquals("turn-1", event.turnId)
    }

    @Test
    fun parsesSessionSnapshotWithActiveTurnAndPendingQuestion() {
        val event = ChatEvent.parse(
            """
            {
              "type":"session_snapshot",
              "session_id":"s1",
              "epoch":"e1",
              "seq":128,
              "state":"running",
              "turn_id":"t1",
              "run_id":"r1",
              "turn_started_at":"2026-12-18T10:00:00Z",
              "history_version":41,
              "active_turn":{
                "text":"working",
                "thinking":"plan",
                "timeline":[
                  {"kind":"thinking","content":"plan"},
                  {"kind":"tool_call","id":"c1","name":"shell","args":{}}
                ],
                "pending_question":{
                  "request_id":"q1","session_id":"s1","turn_id":"t1","tool_call_id":"c1",
                  "type":"text","question":"Name?"
                },
                "metrics":null,
                "ui_notices":{"image_context_omitted_ids":["med_1"],"debug_prompt":{"type":"debug_prompt","messages":"[]","estimated_tokens":10}}
              }
            }
            """.trimIndent(),
            json,
        )
        val snapshot = assertIs<ChatEvent.SessionSnapshot>(event)
        assertEquals("s1", snapshot.sessionId)
        assertEquals("e1", snapshot.epoch)
        assertEquals(128L, snapshot.seq)
        assertEquals("running", snapshot.state)
        assertEquals("t1", snapshot.turnId)
        assertEquals(41L, snapshot.historyVersion)
        val active = assertNotNull(snapshot.activeTurn)
        assertEquals("working", active.text)
        assertEquals("plan", active.thinking)
        assertEquals(2, active.timeline.size)
        assertEquals("q1", active.pendingQuestion?.requestId)
        assertEquals("text", active.pendingQuestion?.kind)
        assertEquals(listOf("med_1"), active.imageContextOmittedIds)
        assertEquals(10, active.debugPrompt?.estimatedTokens)
    }

    @Test
    fun parsesSyncControlFrames() {
        val chunk = assertIs<ChatEvent.SessionSnapshotChunk>(
            ChatEvent.parse(
                """{"type":"session_snapshot_chunk","session_id":"s1","epoch":"e1","seq":4,"snapshot_id":"snap","chunk_index":1,"chunk_count":2,"chunk":"{}"}""",
                json,
            ),
        )
        assertEquals(4L, chunk.seq)
        assertEquals("snap", chunk.snapshotId)
        assertEquals(1, chunk.chunkIndex)

        val resumed = assertIs<ChatEvent.SessionResumed>(
            ChatEvent.parse(
                """{"type":"session_resumed","session_id":"s1","epoch":"e1","from_seq":3,"to_seq":9}""",
                json,
            ),
        )
        assertEquals(3L, resumed.fromSeq)
        assertEquals(9L, resumed.toSeq)

        val resync = assertIs<ChatEvent.ResyncRequired>(
            ChatEvent.parse(
                """{"type":"resync_required","session_id":"s1","epoch":"e1","reason":"buffer_overflow"}""",
                json,
            ),
        )
        assertEquals("buffer_overflow", resync.reason)

        val started = assertIs<ChatEvent.SessionStarted>(
            ChatEvent.parse("""{"type":"session_start","session_id":"s1","epoch":"e9"}""", json),
        )
        assertEquals("e9", started.epoch)
    }

    @Test
    fun parsesAskUserAcknowledgedAndTransportNotice() {
        val ack = assertIs<ChatEvent.AskUserAcknowledged>(
            ChatEvent.parse(
                """{"type":"ask_user_acknowledged","request_id":"q1","turn_id":"t1","status":"accepted","error":null}""",
                json,
            ),
        )
        assertEquals("accepted", ack.status)
        assertEquals("t1", ack.turnId)
        assertNull(ack.error)

        val notice = assertIs<ChatEvent.TransportNotice>(
            ChatEvent.parse("""{"type":"transport_notice","message":"x"}""", json),
        )
        assertEquals("x", notice.message)
        // Unknown frame type still yields null.
        assertNull(ChatEvent.parse("""{"type":"future_extension"}""", json))
    }
}
