package dev.clawseed.sdk.android

import dev.clawseed.sdk.core.ClawSeedConfig
import dev.clawseed.sdk.core.ClawSeedSession
import dev.clawseed.sdk.core.ChatSyncState
import dev.clawseed.sdk.core.client.GatewayClient
import dev.clawseed.sdk.core.model.ChatEvent
import dev.clawseed.sdk.core.model.ConnectionState
import dev.clawseed.sdk.core.model.SessionInfo
import dev.clawseed.sdk.core.tool.ToolRegistry
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class ChatSessionStoreTest {
    private val json = Json { ignoreUnknownKeys = true }

    private fun parse(text: String): ChatEvent = ChatEvent.parse(text, json) ?: error("unparsed: $text")

    private suspend fun awaitCondition(timeoutMs: Long = 3_000, condition: suspend () -> Boolean) {
        withTimeout(timeoutMs) {
            while (!condition()) delay(10)
        }
    }

    @Test
    fun snapshotHydratesProjectionAndOrdersSequencedEvents() = runBlocking {
        val server = MockWebServer()
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse =
                MockResponse().setResponseCode(200).setBody("""{"messages":[],"history_version":1}""")
        }
        server.start()
        try {
        val store = ChatSessionStore(CoroutineScope(SupervisorJob() + Dispatchers.Default))
        val session = FakeSession(gatewayOverride = GatewayClient(server.url("/").toString().trimEnd('/')))
        val handle = store.attach("s1", session)
        delay(50)

        session.emit(parse("""{"type":"session_start","session_id":"s1","epoch":"e1"}"""))
        session.emit(
            parse(
                """{"type":"session_snapshot","session_id":"s1","epoch":"e1","seq":5,"state":"running","turn_id":"t1","history_version":1,"active_turn":{"text":"hello","thinking":"plan","timeline":[],"pending_question":{"request_id":"q1","session_id":"s1","turn_id":"t1","tool_call_id":"c1","type":"text","question":"Name?"},"metrics":null,"ui_notices":{"image_context_omitted_ids":[],"debug_prompt":null}}}""",
            ),
        )
        awaitCondition {
            handle.sync.value.lastSeq == 5L && handle.streamingContent.value == "hello"
        }
        assertTrue(handle.isGenerating.value)
        assertEquals("q1", handle.pendingQuestion.value?.requestId)
        assertEquals("e1", handle.sync.value.epoch)

        // Applied event advances the cursor.
        session.emit(parse("""{"type":"chunk","content":" world","seq":6,"turn_id":"t1"}"""))
        awaitCondition { handle.streamingContent.value == "hello world" }
        assertEquals(6L, handle.sync.value.lastSeq)

        // Duplicate seq is dropped.
        session.emit(parse("""{"type":"chunk","content":"!","seq":6,"turn_id":"t1"}"""))
        delay(50)
        assertEquals("hello world", handle.streamingContent.value)

        // Gap triggers an explicit resync request and is not applied.
        session.emit(parse("""{"type":"chunk","content":" skipped","seq":8,"turn_id":"t1"}"""))
        awaitCondition { handle.sync.value.needsResync }
        assertTrue(session.syncRequests > 0)
        assertTrue(session.cursorCleared > 0)
        assertEquals("hello world", handle.streamingContent.value)

        // Snapshot replaces projection and clears live turn state.
        session.emit(
            parse(
                """{"type":"session_snapshot","session_id":"s1","epoch":"e1","seq":8,"state":"idle","history_version":2,"active_turn":null}""",
            ),
        )
        awaitCondition { handle.sync.value.lastSeq == 8L && !handle.isGenerating.value }
        assertNull(handle.pendingQuestion.value)
        assertEquals("", handle.streamingContent.value)
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun doneRefreshesHistoryClearsLiveProjectionAndNotifiesOnce() = runBlocking {
        val server = MockWebServer()
        val history = """{"messages":[{"id":"1","role":"user","content":"hi","status":"complete"},{"id":"2","role":"assistant","content":"hello there","turn_id":"t1","status":"complete"}],"history_version":2}"""
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse =
                MockResponse().setResponseCode(200).setBody(history)
        }
        server.start()
        try {
            val store = ChatSessionStore(CoroutineScope(SupervisorJob() + Dispatchers.Default))
            val notifications = mutableListOf<Triple<String, String?, String?>>()
            store.listener = object : ChatSessionListener {
                override fun onTurnCompleted(sessionId: String, turnId: String?, runId: String?, response: String) {
                    notifications += Triple(sessionId, turnId, response)
                }
            }
            val gateway = GatewayClient(server.url("/").toString().trimEnd('/'))
            val session = FakeSession(gatewayOverride = gateway)
            val handle = store.attach("s1", session)
            delay(50)
            session.emit(parse("""{"type":"chunk","content":"hello there","seq":1,"turn_id":"t1"}"""))
            awaitCondition { handle.isGenerating.value }
            session.emit(parse("""{"type":"done","full_response":"hello there","seq":2,"turn_id":"t1"}"""))
            awaitCondition { notifications.size == 1 }
            awaitCondition { handle.history.value.size == 2 && handle.messages.value.isEmpty() }
            assertEquals("t1", notifications.single().second)
            assertEquals("hello there", notifications.single().third)
            assertFalse(handle.isGenerating.value)

            // Duplicate terminal event does not re-notify.
            session.emit(parse("""{"type":"done","full_response":"hello there","seq":2,"turn_id":"t1"}"""))
            delay(80)
            assertEquals(1, notifications.size)
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun snapshotIdleAfterRunningTurnNotifiesMissedCompletionOnce() = runBlocking {
        val server = MockWebServer()
        val history = """{"messages":[{"id":"1","role":"user","content":"q","status":"complete"},{"id":"2","role":"assistant","content":"finished in background","turn_id":"t2","status":"complete"}],"history_version":2}"""
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse =
                MockResponse().setResponseCode(200).setBody(history)
        }
        server.start()
        try {
            val store = ChatSessionStore(CoroutineScope(SupervisorJob() + Dispatchers.Default))
            val notifications = mutableListOf<String>()
            store.listener = object : ChatSessionListener {
                override fun onTurnCompleted(sessionId: String, turnId: String?, runId: String?, response: String) {
                    notifications += "${turnId}:$response"
                }
            }
            val session = FakeSession(gatewayOverride = GatewayClient(server.url("/").toString().trimEnd('/')))
            val handle = store.attach("s2", session)
            delay(50)
            session.emit(
                parse(
                    """{"type":"session_snapshot","session_id":"s2","epoch":"e2","seq":1,"state":"running","turn_id":"t2","history_version":1,"active_turn":{"text":"partial","thinking":"","timeline":[],"pending_question":null,"metrics":null,"ui_notices":{"image_context_omitted_ids":[],"debug_prompt":null}}}""",
                ),
            )
            awaitCondition { handle.isGenerating.value }
            session.emit(
                parse(
                    """{"type":"session_snapshot","session_id":"s2","epoch":"e2","seq":3,"state":"idle","history_version":2,"active_turn":null}""",
                ),
            )
            awaitCondition { notifications.isNotEmpty() }
            assertEquals(listOf("t2:finished in background"), notifications)
            assertFalse(handle.isGenerating.value)

            // Another idle snapshot does not duplicate the notification.
            session.emit(
                parse(
                    """{"type":"session_snapshot","session_id":"s2","epoch":"e2","seq":4,"state":"idle","history_version":2,"active_turn":null}""",
                ),
            )
            delay(80)
            assertEquals(1, notifications.size)
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun answerQuestionUsesPendingStateFromSnapshot() = runBlocking {
        val store = ChatSessionStore(CoroutineScope(SupervisorJob() + Dispatchers.Default))
        val session = FakeSession()
        val handle = store.attach("s3", session)
        delay(50)
        session.emit(
            parse(
                """{"type":"session_snapshot","session_id":"s3","epoch":"e3","seq":2,"state":"running","turn_id":"t3","active_turn":{"text":"","thinking":"","timeline":[],"pending_question":{"request_id":"q3","session_id":"s3","turn_id":"t3","tool_call_id":"c3","type":"text","question":"Q?"},"metrics":null,"ui_notices":{"image_context_omitted_ids":[],"debug_prompt":null}}}""",
            ),
        )
        awaitCondition { handle.pendingQuestion.value?.requestId == "q3" }
        assertTrue(handle.answerQuestion("accepted", kotlinx.serialization.json.JsonPrimitive("Ada")))
        assertEquals("q3", session.answeredRequestId)
        assertEquals("accepted", session.answeredStatus)
        assertTrue(handle.questionSubmitting.value)
        session.emit(
            parse(
                """{"type":"ask_user_acknowledged","request_id":"q3","turn_id":"t3","status":"accepted","error":null,"seq":3}""",
            ),
        )
        awaitCondition { handle.pendingQuestion.value == null && !handle.questionSubmitting.value }
    }

    @Test
    fun approvalStateRestoresFromSnapshotAndAnswersThroughHandle() = runBlocking {
        val store = ChatSessionStore(CoroutineScope(SupervisorJob() + Dispatchers.Default))
        val session = FakeSession()
        val handle = store.attach("s4", session)
        delay(50)
        session.emit(
            parse(
                """{"type":"session_snapshot","session_id":"s4","epoch":"e4","seq":2,"state":"running","turn_id":"t4","approval_auto_approve":true,"active_turn":{"text":"","thinking":"","timeline":[],"pending_question":null,"pending_approval":{"request_id":"a4","session_id":"s4","turn_id":"t4","tool_call_id":"c4","tool_name":"shell","arguments":{"command":"ls"}},"metrics":null,"ui_notices":{"image_context_omitted_ids":[],"debug_prompt":null}}}""",
            ),
        )
        awaitCondition { handle.pendingApproval.value?.requestId == "a4" }
        assertTrue(handle.approvalAutoApprove.value)
        assertTrue(handle.respondApproval("allow_once"))
        assertEquals("a4", session.approvedRequestId)
        assertEquals("allow_once", session.approvedDecision)
        assertTrue(handle.setApprovalAutoApprove(false))
        assertEquals(false, session.approvalAutoApprove)
        assertFalse(handle.approvalAutoApprove.value)

        session.emit(parse("""{"type":"approval_decided","request_id":"a4","turn_id":"t4","tool_call_id":"c4","decision":"allow_once","seq":3}"""))
        awaitCondition { handle.pendingApproval.value == null }
    }

    @Test
    fun sessionManagerDerivesGenerationStateFromStore() = runBlocking {
        val store = ChatSessionStore(CoroutineScope(SupervisorJob() + Dispatchers.Default))
        val session = FakeSession()
        val manager = SessionManager(
            ClawSeedConfig("http://localhost"),
            sessionFactory = { session },
            scope = CoroutineScope(SupervisorJob() + Dispatchers.Default),
            chatStoreProvider = { store },
        )
        manager.connect("s1")
        delay(50)
        val sent = store.sendMessage("s1", session, "hello")
        assertTrue(sent)
        assertEquals(1, manager.generatingSessionCount.value)
        assertTrue("s1" in manager.generatingSessionIds.value)

        session.emit(parse("""{"type":"done","full_response":"hi","seq":1,"turn_id":"t1"}"""))
        awaitCondition { manager.generatingSessionCount.value == 0 }
        assertTrue(manager.generatingSessionIds.value.isEmpty())
    }

    private class FakeSession(
        private val gatewayOverride: GatewayClient? = null,
    ) : ClawSeedSession {
        val eventsFlow = MutableSharedFlow<ChatEvent>(replay = 64, extraBufferCapacity = 128)
        override val connectionState = MutableStateFlow(ConnectionState.CONNECTED)
        override val sessionInfo = MutableStateFlow<SessionInfo?>(
            SessionInfo(sessionId = "s1", name = "Test", resumed = true, messageCount = 0),
        )
        override val pendingQuestion = MutableStateFlow<ChatEvent.AskUserRequested?>(null)
        override val snapshot = MutableStateFlow<ChatEvent.SessionSnapshot?>(null)
        override val syncState = MutableStateFlow(ChatSyncState())
        override val events: SharedFlow<ChatEvent> = eventsFlow
        override val tools = ToolRegistry()
        override val gateway: GatewayClient = gatewayOverride ?: GatewayClient("http://127.0.0.1:1")
        var syncRequests = 0
        var cursorCleared = 0
        var answeredRequestId: String? = null
        var answeredStatus: String? = null
        var approvedRequestId: String? = null
        var approvedDecision: String? = null
        var approvalAutoApprove: Boolean? = null

        fun emit(event: ChatEvent) {
            check(eventsFlow.tryEmit(event))
        }

        override suspend fun connect(sessionId: String?, persona: String?) = Unit
        override suspend fun disconnect() {
            connectionState.value = ConnectionState.DISCONNECTED
        }
        override fun sendMessage(content: String, debug: Boolean) = Unit
        override fun sendMessage(content: String, debug: Boolean, mediaIds: List<String>) = Unit
        override fun sendMessageWithRunId(content: String, runId: String, debug: Boolean) = Unit
        override fun regenerate(debug: Boolean) = Unit
        override suspend fun abort() = Unit
        override fun answerQuestion(request: ChatEvent.AskUserRequested, status: String, answer: JsonElement?) {
            answeredRequestId = request.requestId
            answeredStatus = status
        }
        override fun respondApproval(request: ChatEvent.ApprovalRequested, decision: String) {
            approvedRequestId = request.requestId
            approvedDecision = decision
        }
        override fun setApprovalAutoApprove(enabled: Boolean) {
            approvalAutoApprove = enabled
        }
        override fun updateSyncCursor(epoch: String?, lastSeq: Long?) {}
        override fun clearSyncCursor() {
            cursorCleared++
        }
        override fun requestSync() {
            syncRequests++
        }
        override fun close() = Unit
    }
}
