package dev.clawseed.sdk.core.client

import dev.clawseed.sdk.core.model.ChatEvent
import dev.clawseed.sdk.core.model.ConnectionState
import dev.clawseed.sdk.core.model.SendMode
import dev.clawseed.sdk.core.tool.ToolAsset
import dev.clawseed.sdk.core.tool.ToolRegistry
import dev.clawseed.sdk.core.tool.ToolResult
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import java.net.URLEncoder
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlin.math.min
import kotlin.random.Random
import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.suspendCancellableCoroutine

internal class ChatClient(
    private val url: String,
    private val authTokenProvider: () -> String?,
    private val toolRegistry: ToolRegistry,
    private val reconnectPolicy: ReconnectPolicy,
    private val json: Json = Json { ignoreUnknownKeys = true },
) {
    private val httpClient = OkHttpClient.Builder()
        .readTimeout(0, TimeUnit.MILLISECONDS)
        .build()

    private val scope = CoroutineScope(Dispatchers.IO + SupervisorJob())

    private val _connectionState = MutableStateFlow(ConnectionState.DISCONNECTED)
    val connectionState: StateFlow<ConnectionState> = _connectionState.asStateFlow()

    private val _events = MutableSharedFlow<ChatEvent>(extraBufferCapacity = 32)
    val events: SharedFlow<ChatEvent> = _events.asSharedFlow()
    // OkHttp delivers frames in order; one consumer preserves that order across suspending emits.
    private val eventQueue = Channel<ChatEvent>(Channel.UNLIMITED)

    @Volatile private var webSocket: WebSocket? = null
    @Volatile private var sessionId: String? = null
    @Volatile private var persona: String? = null
    @Volatile private var intentionalDisconnect = false
    @Volatile private var closed = false
    @Volatile private var reconnectAttempt = 0
    private val pendingMessages = ConcurrentLinkedQueue<String>()
    private val activeToolCalls = ConcurrentHashMap<String, Job>()
    private val connectLock = Any()
    private val connectWaiters = mutableListOf<CancellableContinuation<Unit>>()

    init {
        scope.launch {
            for (event in eventQueue) {
                _events.emit(event)
            }
        }
        toolRegistry.onToolRegistered {
            if (_connectionState.value == ConnectionState.CONNECTED) {
                registerTools()
            }
        }
    }

    suspend fun connect(sessionId: String? = null, persona: String? = null) {
        check(!closed) { "Session is closed" }
        val targetSessionId = resolveSessionId(sessionId, this.sessionId)
        val currentState = _connectionState.value
        // If already connected/connecting to the same session, no-op or await the in-flight connect.
        if ((currentState == ConnectionState.CONNECTED ||
            currentState == ConnectionState.CONNECTING ||
            currentState == ConnectionState.RECONNECTING) &&
            this.sessionId == targetSessionId
        ) {
            if (currentState == ConnectionState.CONNECTED) {
                return
            }
            awaitConnected()
            return
        }
        // Disconnect if switching sessions
        if (this.sessionId != null && this.sessionId != targetSessionId && currentState != ConnectionState.DISCONNECTED) {
            disconnect()
        }
        if (this.sessionId != targetSessionId) modelRoute = null
        this.sessionId = targetSessionId
        // Persona only takes effect on a fresh connect (the gateway binds it
        // write-once); on resume the server ignores ?persona= and uses the
        // stored binding. We still send it so a brand-new session gets bound.
        this.persona = persona
        intentionalDisconnect = false
        reconnectAttempt = 0
        _connectionState.value = ConnectionState.CONNECTING
        awaitConnected {
            openWebSocket()
        }
    }

    fun disconnect() {
        intentionalDisconnect = true
        _connectionState.value = ConnectionState.DISCONNECTED
        cancelActiveToolCalls()
        webSocket?.close(1000, null)
        webSocket = null
        pendingMessages.clear()
    }

    /** Permanently release transport resources when a session leaves its owner's pool. */
    fun close() {
        if (closed) return
        closed = true
        val socket = webSocket
        disconnect()
        failPendingConnects(IllegalStateException("Session is closed"))
        socket?.cancel()
        eventQueue.cancel()
        scope.cancel()
        toolRegistry.onToolRegistered {}
        httpClient.dispatcher.cancelAll()
        httpClient.connectionPool.evictAll()
        httpClient.dispatcher.executorService.shutdown()
    }

    @Volatile var modelRoute: Pair<String, String>? = null
    @Volatile private var syncEpoch: String? = null
    @Volatile private var syncLastSeq: Long? = null
    @Volatile private var forceReconnect = false
    private val snapshotChunks = ConcurrentHashMap<String, MutableList<Pair<Int, String>>>()
    private val snapshotChunkCounts = ConcurrentHashMap<String, Int>()

    fun updateSyncCursor(epoch: String?, lastSeq: Long?) {
        if (epoch != null) syncEpoch = epoch
        syncLastSeq = lastSeq
    }

    fun clearSyncCursor() {
        syncEpoch = null
        syncLastSeq = null
    }

    fun requestSync() {
        val epoch = syncEpoch
        val lastSeq = syncLastSeq ?: 0L
        val msg = buildJsonObject {
            put("type", "sync")
            put("last_seq", lastSeq)
            epoch?.let { put("epoch", it) }
        }.toString()
        webSocket?.send(msg)
    }

    fun sendMessage(
        content: String,
        debug: Boolean = false,
        runId: String? = null,
        mediaIds: List<String> = emptyList(),
        mode: SendMode? = null,
        requestId: String? = null,
    ) {
        require(mediaIds.size <= dev.clawseed.sdk.core.model.MediaLimits.MAX_MESSAGE_MEDIA) { "At most 8 media items may be attached" }
        require(content.isNotBlank() || mediaIds.isNotEmpty()) { "Message cannot be empty" }
        val state = _connectionState.value
        check(state == ConnectionState.CONNECTED || state == ConnectionState.RECONNECTING) {
            "Cannot send message in state $state"
        }
        val msg = buildJsonObject {
            put("type", "message")
            modelRoute?.let { (provider, model) -> put("model_route", buildJsonObject { put("provider", provider); put("model", model) }) }
            put("content", content)
            if (mediaIds.isNotEmpty()) put("media_ids", kotlinx.serialization.json.buildJsonArray {
                mediaIds.forEach { id -> add(JsonPrimitive(id)) }
            })
            if (debug) put("debug", true)
            runId?.let { put("run_id", it) }
            requestId?.let { put("request_id", it) }
            mode?.let { put("mode", it.wire) }
        }.toString()
        if (state == ConnectionState.CONNECTED) {
            check(webSocket?.send(msg) == true) { "WebSocket rejected message" }
        } else {
            pendingMessages.add(msg)
        }
    }

    fun sendQueueUpdate(itemId: String, action: String) {
        val msg = buildJsonObject {
            put("type", "queue_update")
            put("item_id", itemId)
            put("action", buildJsonObject { put("kind", action) })
        }.toString()
        webSocket?.send(msg)
    }

    fun sendAbort(turnId: String? = null): Boolean {
        cancelActiveToolCalls()
        val msg = buildJsonObject {
            put("type", "abort")
            turnId?.takeIf { it.isNotBlank() }?.let { put("turn_id", it) }
        }.toString()
        return webSocket?.send(msg) == true
    }

    fun sendAskUserResponse(
        request: ChatEvent.AskUserRequested,
        status: String,
        answer: JsonElement? = null,
    ) {
        check(_connectionState.value == ConnectionState.CONNECTED) {
            "Cannot answer a question while disconnected"
        }
        val msg = buildJsonObject {
            put("type", "ask_user_response")
            put("request_id", request.requestId)
            put("turn_id", request.turnId)
            put("tool_call_id", request.toolCallId)
            put("status", status)
            if (answer != null) put("answer", answer)
        }.toString()
        check(webSocket?.send(msg) == true) { "WebSocket rejected answer" }
    }

    fun sendApprovalResponse(request: ChatEvent.ApprovalRequested, decision: String) {
        check(_connectionState.value == ConnectionState.CONNECTED) {
            "Cannot answer an approval while disconnected"
        }
        val msg = buildJsonObject {
            put("type", "approval_response")
            put("request_id", request.requestId)
            put("turn_id", request.turnId)
            put("tool_call_id", request.toolCallId)
            put("decision", decision)
        }.toString()
        check(webSocket?.send(msg) == true) { "WebSocket rejected approval" }
    }

    fun sendApprovalPolicy(autoApprove: Boolean) {
        check(_connectionState.value == ConnectionState.CONNECTED) {
            "Cannot change approval policy while disconnected"
        }
        val msg = buildJsonObject {
            put("type", "approval_policy")
            put("auto_approve", autoApprove)
        }.toString()
        check(webSocket?.send(msg) == true) { "WebSocket rejected approval policy" }
    }

    fun sendRegenerate(debug: Boolean = false) {
        val state = _connectionState.value
        check(state == ConnectionState.CONNECTED || state == ConnectionState.RECONNECTING) {
            "Cannot regenerate in state $state"
        }
        val msg = buildJsonObject {
            put("type", "regenerate")
            modelRoute?.let { (provider, model) -> put("model_route", buildJsonObject { put("provider", provider); put("model", model) }) }
            if (debug) put("debug", true)
        }.toString()
        if (state == ConnectionState.CONNECTED) {
            webSocket?.send(msg)
        } else {
            pendingMessages.add(msg)
        }
    }

    private fun openWebSocket() {
        val wsUrl = buildString {
            append(url)
            val params = mutableListOf<String>()
            if (sessionId != null) params.add("session_id=${queryEncode(sessionId!!)}")
            if (!persona.isNullOrEmpty()) params.add("persona=${queryEncode(persona!!)}")
            syncLastSeq?.let { params.add("last_seq=$it") }
            syncEpoch?.takeIf { it.isNotEmpty() }?.let { params.add("epoch=${queryEncode(it)}") }
            if (params.isNotEmpty()) {
                append(if ("?" in url) "&" else "?")
                append(params.joinToString("&"))
            }
        }
        val reqBuilder = Request.Builder().url(wsUrl)
        authTokenProvider()?.let { reqBuilder.addHeader("Authorization", "Bearer $it") }
        webSocket = httpClient.newWebSocket(reqBuilder.build(), WsListener())
    }

    private suspend fun awaitConnected(startConnection: (() -> Unit)? = null) {
        suspendCancellableCoroutine { continuation ->
            var shouldStartConnection = false
            synchronized(connectLock) {
                if (_connectionState.value == ConnectionState.CONNECTED) {
                    continuation.resume(Unit)
                    return@suspendCancellableCoroutine
                }
                connectWaiters.add(continuation)
                shouldStartConnection = startConnection != null
            }

            continuation.invokeOnCancellation {
                synchronized(connectLock) {
                    connectWaiters.remove(continuation)
                }
            }

            if (shouldStartConnection) {
                runCatching { startConnection?.invoke() }
                    .onFailure { error ->
                        failPendingConnects(error)
                    }
            }
        }
    }

    private fun completePendingConnects() {
        val waiters = synchronized(connectLock) {
            connectWaiters.toList().also { connectWaiters.clear() }
        }
        waiters.forEach { waiter ->
            if (waiter.isActive) {
                waiter.resume(Unit)
            }
        }
    }

    private fun failPendingConnects(error: Throwable) {
        val waiters = synchronized(connectLock) {
            connectWaiters.toList().also { connectWaiters.clear() }
        }
        waiters.forEach { waiter ->
            if (waiter.isActive) {
                waiter.resumeWithException(error)
            }
        }
    }

    private fun registerTools() {
        val tools = toolRegistry.registeredTools()
        if (tools.isEmpty()) return
        val arr = buildJsonArray {
            for (tool in tools) {
                add(buildJsonObject {
                    put("name", tool.name)
                    put("description", tool.description)
                    put("parameters", tool.parameters)
                })
            }
        }
        val msg = buildJsonObject {
            put("type", "register_tools")
            put("tools", arr)
        }.toString()
        webSocket?.send(msg)
    }

    private fun dispatchToolCall(id: String, name: String, args: JsonObject) {
        val tool = toolRegistry.get(name)
        if (tool == null) {
            sendToolError(id, "Unknown tool: $name")
            return
        }
        val job = scope.launch(start = CoroutineStart.LAZY) {
            val result = try {
                tool.execute(args)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                ToolResult.Failure(error.message ?: "Handler threw exception")
            }
            when (result) {
                is ToolResult.Success -> sendToolResult(id, result.output, result.presentation, result.assets)
                is ToolResult.Failure -> sendToolError(id, result.error)
            }
        }
        activeToolCalls.put(id, job)?.cancel()
        job.invokeOnCompletion { activeToolCalls.remove(id, job) }
        job.start()
    }

    private fun cancelActiveToolCalls() {
        activeToolCalls.values.forEach { it.cancel() }
        activeToolCalls.clear()
    }

    private fun sendToolResult(
        id: String,
        output: String,
        presentation: kotlinx.serialization.json.JsonObject? = null,
        assets: List<ToolAsset> = emptyList(),
    ) {
        val msg = buildJsonObject {
            put("type", "tool_result")
            put("id", id)
            put("output", output)
            put("success", true)
            presentation?.let { put("presentation", it) }
            if (assets.isNotEmpty()) {
                put("assets", buildJsonArray {
                    assets.forEach { asset ->
                        add(buildJsonObject {
                            put("path", asset.path)
                            put("content_base64", asset.contentBase64)
                            asset.mimeType?.let { put("mime_type", it) }
                        })
                    }
                })
            }
        }.toString()
        webSocket?.send(msg)
    }

    private fun sendToolError(id: String, error: String) {
        val msg = buildJsonObject {
            put("type", "tool_error")
            put("id", id)
            put("error", error)
            put("success", false)
        }.toString()
        webSocket?.send(msg)
    }

    private fun publishEvent(event: ChatEvent) {
        check(eventQueue.trySend(event).isSuccess) { "Chat event queue is closed" }
    }

    private suspend fun handleReconnect() {
        val policy = reconnectPolicy
        if (policy is ReconnectPolicy.None || intentionalDisconnect) {
            _connectionState.value = ConnectionState.DISCONNECTED
            failPendingConnects(IllegalStateException("WebSocket reconnect is disabled or was cancelled"))
            return
        }
        val backoff = policy as ReconnectPolicy.ExponentialBackoff
        _connectionState.value = ConnectionState.RECONNECTING
        while (reconnectAttempt < backoff.maxAttempts && !intentionalDisconnect) {
            val baseDelay = min(
                backoff.initialDelayMs * (1L shl reconnectAttempt),
                backoff.maxDelayMs
            )
            val jitter = (baseDelay * Random.nextDouble(0.0, 0.5)).toLong()
            delay(baseDelay + jitter)
            reconnectAttempt++
            publishEvent(ChatEvent.TransportNotice("Reconnecting (attempt $reconnectAttempt)..."))
            openWebSocket()
            return
        }
        _connectionState.value = ConnectionState.DISCONNECTED
        failPendingConnects(IllegalStateException("WebSocket reconnect attempts exhausted"))
    }

    private inner class WsListener : WebSocketListener() {
        override fun onOpen(webSocket: WebSocket, response: Response) {
            val connectMsg = buildJsonObject {
                put("type", "connect")
                put("v", PROTOCOL_VERSION)
                sessionId?.let { put("session_id", it) }
            }.toString()
            webSocket.send(connectMsg)
            registerTools()
            _connectionState.value = ConnectionState.CONNECTED
            reconnectAttempt = 0
            completePendingConnects()
            publishEvent(ChatEvent.Connected("WebSocket connected", PROTOCOL_VERSION))
            // Flush any queued messages
            while (pendingMessages.isNotEmpty()) {
                val msg = pendingMessages.poll() ?: break
                webSocket.send(msg)
            }
        }

        override fun onMessage(webSocket: WebSocket, text: String) {
            if (handleSnapshotChunk(text)) return
            val event = ChatEvent.parse(text, json) ?: return
            when (event) {
                is ChatEvent.SessionStarted -> {
                    sessionId = event.sessionId
                    val epoch = event.epoch
                    if (epoch != null && epoch != syncEpoch) {
                        syncEpoch = epoch
                        syncLastSeq = null
                    }
                }
                is ChatEvent.SessionSnapshot -> {
                    syncEpoch = event.epoch
                    syncLastSeq = event.seq
                }
                is ChatEvent.ResyncRequired -> {
                    // Ask for a fresh snapshot on reconnect; never reuse stale seq.
                    clearSyncCursor()
                    forceReconnect = true
                }
                else -> Unit
            }
            publishEvent(event)
            if (event is ChatEvent.ToolCallRequested) {
                dispatchToolCall(event.id, event.name, event.args)
            }
        }

        private fun handleSnapshotChunk(text: String): Boolean {
            val element = runCatching { json.parseToJsonElement(text) }.getOrNull() ?: return false
            val obj = element as? JsonObject ?: return false
            if (obj["type"]?.jsonPrimitive?.content != "session_snapshot_chunk") return false
            val snapshotId = obj["snapshot_id"]?.jsonPrimitive?.content ?: return true
            val index = obj["chunk_index"]?.jsonPrimitive?.intOrNull ?: 0
            val count = obj["chunk_count"]?.jsonPrimitive?.intOrNull ?: 0
            if (count <= 0) return true
            snapshotChunkCounts[snapshotId] = count
            val chunks = snapshotChunks.getOrPut(snapshotId) { java.util.Collections.synchronizedList(mutableListOf()) }
            chunks.removeAll { it.first == index }
            chunks.add(index to (obj["chunk"]?.jsonPrimitive?.content ?: ""))
            if (chunks.size >= count) {
                snapshotChunks.remove(snapshotId)
                snapshotChunkCounts.remove(snapshotId)
                val sorted = chunks.sortedBy { it.first }
                val joined = buildString {
                    sorted.forEach { append(it.second) }
                }
                val event = ChatEvent.parse(joined, json) ?: return true
                if (event is ChatEvent.SessionSnapshot) {
                    syncEpoch = event.epoch
                    syncLastSeq = event.seq
                }
                publishEvent(event)
            }
            return true
        }

        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
            webSocket.close(1000, null)
        }

        override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
            this@ChatClient.webSocket = null
            val forced = forceReconnect
            forceReconnect = false
            if (!forced && !shouldReconnectOnClose(code, intentionalDisconnect)) {
                _connectionState.value = ConnectionState.DISCONNECTED
                failPendingConnects(IllegalStateException("WebSocket closed: $code${if (reason.isNotBlank()) " ($reason)" else ""}"))
                return
            }
            scope.launch {
                publishEvent(ChatEvent.TransportNotice("WebSocket closed: $code${if (reason.isNotBlank()) " ($reason)" else ""}"))
                handleReconnect()
            }
        }

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
            this@ChatClient.webSocket = null
            if (intentionalDisconnect) {
                failPendingConnects(IllegalStateException("WebSocket connection was cancelled", t))
                return
            }
            if (reconnectPolicy is ReconnectPolicy.None) {
                failPendingConnects(t)
            }
            scope.launch {
                if (reconnectPolicy is ReconnectPolicy.None) {
                    publishEvent(ChatEvent.Error(t.message ?: "WebSocket failure"))
                } else {
                    publishEvent(ChatEvent.TransportNotice(t.message ?: "WebSocket failure"))
                }
                handleReconnect()
            }
        }
    }

    companion object {
        internal const val PROTOCOL_VERSION = 1

        internal fun queryEncode(value: String): String =
            URLEncoder.encode(value, "UTF-8")

        internal fun resolveSessionId(requestedSessionId: String?, currentSessionId: String?): String? {
            return requestedSessionId ?: currentSessionId
        }

        internal fun shouldReconnectOnClose(code: Int, intentionalDisconnect: Boolean): Boolean {
            return !intentionalDisconnect && code != 1000
        }
    }
}
