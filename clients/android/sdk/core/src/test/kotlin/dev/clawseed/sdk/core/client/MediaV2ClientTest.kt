package dev.clawseed.sdk.core.client

import dev.clawseed.sdk.core.model.MediaKinds
import dev.clawseed.sdk.core.tool.ToolRegistry
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

class MediaV2ClientTest {

    private val json = Json { ignoreUnknownKeys = true }

    private val mediaJson =
        """{"media_id":"med_1","kind":"document","mime":"text/plain","bytes":5,
           |"name":"notes.txt","sha256":"ab"}""".trimMargin()

    @Test
    fun headerEncodingKeepsAsciiAndEscapesUtf8() {
        assertEquals("cat.png", percentEncodeHeader("cat.png"))
        assertEquals("%E4%B8%AD%E6%96%87.txt", percentEncodeHeader("中文.txt"))
        assertEquals("a%20b%25c", percentEncodeHeader("a b%c"))
        // Every produced byte is visible ASCII, as HTTP requires.
        assertTrue(percentEncodeHeader("中文 report.pdf").all { it.code in 0x21..0x7E })
    }

    @Test
    fun uploadStreamsBytesWithEncodedNameAndAuth() = runBlocking {
        val server = MockWebServer()
        server.start()
        try {
            server.enqueue(MockResponse().setResponseCode(201).setBody(mediaJson))
            val gateway = GatewayClient(server.url("/prefix").toString(), "private-test-token")
            val bytes = byteArrayOf(1, 2, 3, 4, 5)
            val ref = gateway.uploadMedia("s1", bytes, "中文.txt", "text/plain").getOrThrow()
            assertEquals("med_1", ref.mediaId)
            assertEquals(MediaKinds.DOCUMENT, ref.kind)

            val upload = server.takeRequest()
            assertEquals("/prefix/api/sessions/s1/media", upload.path)
            assertEquals("POST", upload.method)
            assertEquals("Bearer private-test-token", upload.getHeader("Authorization"))
            assertEquals("%E4%B8%AD%E6%96%87.txt", upload.getHeader("X-Media-Name"))
            assertEquals("text/plain", upload.getHeader("Content-Type"))
            assertContentEquals(bytes, upload.body.readByteArray())
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun uploadAbortsWhenTheStreamExceedsItsCeiling() = runBlocking {
        val server = MockWebServer()
        server.start()
        try {
            server.enqueue(MockResponse().setResponseCode(201).setBody(mediaJson))
            val gateway = GatewayClient(server.url("/").toString(), "token")
            val result = gateway.uploadMediaStream(
                "s1",
                ByteArray(10).inputStream(),
                "big.txt",
                "text/plain",
                4,
            )
            assertTrue(result.isFailure)
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun urlsAreSessionScopedAndOpaque() {
        val gateway = GatewayClient("http://localhost:8080/base", "token")
        assertEquals(
            "http://localhost:8080/base/api/sessions/s1/media/med_1",
            gateway.mediaUrl("s1", "med_1"),
        )
        assertEquals(
            "http://localhost:8080/base/api/sessions/s1/media/med_1/thumb",
            gateway.mediaThumbUrl("s1", "med_1"),
        )
        assertEquals(
            "http://localhost:8080/base/api/sessions/s1/workspace-media/wm_2",
            gateway.workspaceMediaUrl("s1", "wm_2"),
        )
    }

    @Test
    fun listAndDeleteUseTheSessionMediaRoutes() = runBlocking {
        val server = MockWebServer()
        server.start()
        try {
            server.enqueue(MockResponse().setBody("""{"media":[$mediaJson]}"""))
            server.enqueue(MockResponse().setResponseCode(204))
            val gateway = GatewayClient(server.url("/").toString(), "token")
            val listed = gateway.listMedia("s1").getOrThrow()
            assertEquals("med_1", listed.single().mediaId)
            assertEquals("/api/sessions/s1/media", server.takeRequest().path)

            gateway.deleteMedia("s1", "med_1").getOrThrow()
            val delete = server.takeRequest()
            assertEquals("DELETE", delete.method)
            assertEquals("/api/sessions/s1/media/med_1", delete.path)
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun readMediaEnforcesItsCeiling() = runBlocking {
        val server = MockWebServer()
        server.start()
        try {
            server.enqueue(MockResponse().setBody(okio.Buffer().write(ByteArray(10))))
            server.enqueue(MockResponse().setBody(okio.Buffer().write(ByteArray(4))))
            val gateway = GatewayClient(server.url("/").toString(), "token")
            assertTrue(gateway.readMedia("s1", "med_1", 4).isFailure)
            assertContentEquals(ByteArray(4), gateway.readMedia("s1", "med_1", 4).getOrThrow())
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun messageCarriesMediaIdsAndRejectsOversizedLists() = runBlocking {
        val frame = CompletableDeferred<String>()
        val server = MockWebServer()
        server.enqueue(
            MockResponse().withWebSocketUpgrade(object : WebSocketListener() {
                override fun onMessage(webSocket: WebSocket, text: String) {
                    if (text.contains("\"type\":\"message\"")) frame.complete(text)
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
        try {
            client.connect()
            client.sendMessage("summarize", mediaIds = listOf("med_1", "wm_2"))
            val payload = json.parseToJsonElement(withTimeout(5_000) { frame.await() }).jsonObject
            assertEquals(
                listOf("med_1", "wm_2"),
                payload["media_ids"]!!.jsonArray.map { it.jsonPrimitive.content },
            )
            assertEquals("summarize", payload["content"]!!.jsonPrimitive.content)
        } finally {
            client.close()
            server.shutdown()
        }
    }

    @Test
    fun mediaOnlyMessageIsNotEmptyButTooManyItemsAreRejected() {
        val client = ChatClient(
            url = "ws://localhost:1", authTokenProvider = { null },
            toolRegistry = ToolRegistry(), reconnectPolicy = ReconnectPolicy.None,
        )
        try {
            assertFailsWith<IllegalArgumentException> {
                client.sendMessage("x", mediaIds = List(9) { "med_$it" })
            }
            assertFailsWith<IllegalArgumentException> { client.sendMessage("   ") }
        } finally {
            client.close()
        }
    }
}