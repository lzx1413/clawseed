package dev.clawseed.sdk.core.client

import dev.clawseed.sdk.core.model.ChatEvent
import dev.clawseed.sdk.core.tool.ToolRegistry
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.take
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import java.util.concurrent.TimeUnit
import kotlin.test.assertFailsWith

class ChatClientTest {

    @Test
    fun closingClientIsTerminalAndIdempotent() = runBlocking {
        val client = ChatClient(
            url = "ws://localhost:1", authTokenProvider = { null },
            toolRegistry = ToolRegistry(), reconnectPolicy = ReconnectPolicy.None,
        )
        client.close()
        client.close()
        assertFailsWith<IllegalStateException> { client.connect() }
        Unit
    }

    @Test
    fun resolveSessionIdKeepsExistingSessionWhenReconnectOmitsId() {
        assertEquals(
            "session-1",
            ChatClient.resolveSessionId(requestedSessionId = null, currentSessionId = "session-1"),
        )
    }

    @Test
    fun resolveSessionIdPrefersExplicitSessionId() {
        assertEquals(
            "session-2",
            ChatClient.resolveSessionId(requestedSessionId = "session-2", currentSessionId = "session-1"),
        )
    }

    @Test
    fun shouldReconnectOnCloseForUnexpectedNonNormalClose() {
        assertTrue(ChatClient.shouldReconnectOnClose(code = 1001, intentionalDisconnect = false))
    }

    @Test
    fun shouldNotReconnectOnNormalOrIntentionalClose() {
        assertFalse(ChatClient.shouldReconnectOnClose(code = 1000, intentionalDisconnect = false))
        assertFalse(ChatClient.shouldReconnectOnClose(code = 1001, intentionalDisconnect = true))
    }

    @Test
    fun websocketChunksArePublishedInArrivalOrder() = runBlocking {
        val chunkCount = 1_000
        val server = MockWebServer()
        server.enqueue(
            MockResponse().withWebSocketUpgrade(object : WebSocketListener() {
                override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                    webSocket.close(code, reason)
                }

                override fun onOpen(webSocket: WebSocket, response: Response) {
                    repeat(chunkCount) { index ->
                        webSocket.send("""{"type":"chunk","content":"$index,"}""")
                    }
                }
            }),
        )
        server.start()

        val client = ChatClient(
            url = server.url("/api/chat/ws").toString().replaceFirst("http://", "ws://"),
            authTokenProvider = { null },
            toolRegistry = ToolRegistry(),
            reconnectPolicy = ReconnectPolicy.None,
        )
        val received = async(start = CoroutineStart.UNDISPATCHED) {
            withTimeout(10_000) {
                client.events
                    .filterIsInstance<ChatEvent.TextChunk>()
                    .take(chunkCount)
                    .map { it.content }
                    .toList()
            }
        }

        try {
            client.connect()
            assertEquals(List(chunkCount) { "$it," }, received.await())
        } finally {
            client.close()
            server.shutdown()
        }
    }

    @Test
    fun abortCancelsActiveClientToolCalls() = runBlocking {
        val started = CompletableDeferred<Unit>()
        val cancelled = CompletableDeferred<Unit>()
        val registry = ToolRegistry().apply {
            register(
                name = "slow_tool",
                description = "Waits until cancelled",
                parameters = "{\"type\":\"object\"}",
            ) {
                started.complete(Unit)
                try {
                    awaitCancellation()
                } finally {
                    cancelled.complete(Unit)
                }
            }
        }
        val server = MockWebServer()
        server.enqueue(
            MockResponse().withWebSocketUpgrade(object : WebSocketListener() {
                override fun onOpen(webSocket: WebSocket, response: Response) {
                    webSocket.send(
                        """{"type":"tool_call_request","id":"call-1","name":"slow_tool","args":{}}""",
                    )
                }
            }),
        )
        server.start()
        val client = ChatClient(
            url = server.url("/api/chat/ws").toString().replaceFirst("http://", "ws://"),
            authTokenProvider = { null },
            toolRegistry = registry,
            reconnectPolicy = ReconnectPolicy.None,
        )

        try {
            client.connect()
            withTimeout(5_000) { started.await() }
            client.sendAbort()
            withTimeout(5_000) { cancelled.await() }
        } finally {
            client.close()
            server.shutdown()
        }
    }
    @Test
    fun reconnectCarriesCursorQueryAndSnapshotChunksReassemble() = runBlocking {
        val server = MockWebServer()
        val chunks = listOf(
            """{"type":"session_snapshot","session_id":"s1","epoch":"ep1","seq":3,"state":"idle","history_version":2,"active_turn":null}""",
        )
        val splitAt = chunks[0].length / 2
        val first = chunks[0].substring(0, splitAt)
        val second = chunks[0].substring(splitAt)
        fun chunkFrame(index: Int, piece: String) = """{"type":"session_snapshot_chunk","session_id":"s1","epoch":"ep1","seq":3,"snapshot_id":"snap-1","chunk_index":$index,"chunk_count":2,"chunk":${kotlinx.serialization.json.JsonPrimitive(piece)}}"""
        server.enqueue(
            MockResponse().withWebSocketUpgrade(object : WebSocketListener() {
                override fun onOpen(webSocket: WebSocket, response: Response) {
                    webSocket.send(chunkFrame(0, first))
                    webSocket.send(chunkFrame(1, second))
                }
            }),
        )
        server.start()
        val client = ChatClient(
            url = server.url("/ws/chat").toString().replaceFirst("http://", "ws://"),
            authTokenProvider = { null },
            toolRegistry = ToolRegistry(),
            reconnectPolicy = ReconnectPolicy.None,
        )
        try {
            val snapshot = async(start = CoroutineStart.UNDISPATCHED) {
                withTimeout(5_000) {
                    client.events.filterIsInstance<ChatEvent.SessionSnapshot>().first()
                }
            }
            client.connect("s1")
            val received = snapshot.await()
            assertEquals("ep1", received.epoch)
            assertEquals(3L, received.seq)
            assertEquals("idle", received.state)
            assertEquals(2L, received.historyVersion)
            val request = server.takeRequest(1, TimeUnit.SECONDS)
            assertEquals("s1", request?.requestUrl?.queryParameter("session_id"))
            assertEquals(null, request?.requestUrl?.queryParameter("last_seq"))
        } finally {
            client.close()
            server.shutdown()
        }
    }

    @Test
    fun reconnectUsesUpdatedCursorInQueryParams() = runBlocking {
        val server = MockWebServer()
        repeat(2) { index ->
            server.enqueue(
                MockResponse().withWebSocketUpgrade(object : WebSocketListener() {
                    override fun onOpen(webSocket: WebSocket, response: Response) {
                        if (index == 0) {
                            webSocket.close(1001, "restart")
                        } else {
                            webSocket.send("""{"type":"session_start","session_id":"s1","epoch":"ep1"}""")
                        }
                    }
                }),
            )
        }
        server.start()
        val client = ChatClient(
            url = server.url("/ws/chat").toString().replaceFirst("http://", "ws://"),
            authTokenProvider = { null },
            toolRegistry = ToolRegistry(),
            reconnectPolicy = ReconnectPolicy.ExponentialBackoff(
                initialDelayMs = 200,
                maxDelayMs = 250,
                maxAttempts = 3,
            ),
        )
        try {
            client.connect("s1")
            withTimeout(5_000) {
                while (server.requestCount < 1) delay(10)
            }
            client.updateSyncCursor("ep1", 42L)
            withTimeout(5_000) {
                while (server.requestCount < 2) delay(10)
            }
            val first = server.takeRequest(1, TimeUnit.SECONDS)
            val second = server.takeRequest(1, TimeUnit.SECONDS)
            assertEquals(null, first?.requestUrl?.queryParameter("last_seq"))
            assertEquals("42", second?.requestUrl?.queryParameter("last_seq"))
            assertEquals("ep1", second?.requestUrl?.queryParameter("epoch"))
        } finally {
            client.close()
            server.shutdown()
        }
    }

}
