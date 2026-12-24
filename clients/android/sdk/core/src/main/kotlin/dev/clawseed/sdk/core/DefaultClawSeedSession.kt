package dev.clawseed.sdk.core

import dev.clawseed.sdk.core.client.ChatClient
import dev.clawseed.sdk.core.client.GatewayClient
import dev.clawseed.sdk.core.model.ChatEvent
import dev.clawseed.sdk.core.model.SendMode
import dev.clawseed.sdk.core.model.ConnectionState
import dev.clawseed.sdk.core.model.SessionInfo
import dev.clawseed.sdk.core.tool.ToolRegistry
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

internal class DefaultClawSeedSession(
    config: ClawSeedConfig,
) : ClawSeedSession {

    private val scope = CoroutineScope(Dispatchers.IO + SupervisorJob())

    private val toolRegistry = ToolRegistry()

    private val chatClient = ChatClient(
        url = buildWsUrl(
            config.gatewayUrl,
            config.workspaceId?.let { mapOf("workspace_id" to it) } ?: emptyMap(),
        ),
        authTokenProvider = config.authTokenProvider,
        toolRegistry = toolRegistry,
        reconnectPolicy = config.reconnectPolicy,
    )

    override val gateway: GatewayClient = GatewayClient(
        baseUrl = config.gatewayUrl,
        authTokenProvider = config.authTokenProvider,
    )

    private val _sessionInfo = MutableStateFlow<SessionInfo?>(null)
    override val sessionInfo: StateFlow<SessionInfo?> = _sessionInfo.asStateFlow()
    private val _pendingQuestion = MutableStateFlow<ChatEvent.AskUserRequested?>(null)
    override val pendingQuestion: StateFlow<ChatEvent.AskUserRequested?> = _pendingQuestion.asStateFlow()
    private val _snapshot = MutableStateFlow<ChatEvent.SessionSnapshot?>(null)
    override val snapshot: StateFlow<ChatEvent.SessionSnapshot?> = _snapshot.asStateFlow()
    private val _syncState = MutableStateFlow(ChatSyncState())
    override val syncState: StateFlow<ChatSyncState> = _syncState.asStateFlow()

    override val connectionState: StateFlow<ConnectionState> = chatClient.connectionState
    override val events: SharedFlow<ChatEvent> = chatClient.events
    override val tools: ToolRegistry = toolRegistry

    init {
        scope.launch {
            events.collect { event ->
                if (event is ChatEvent.SessionStarted) {
                    _sessionInfo.value = SessionInfo(
                        sessionId = event.sessionId,
                        name = event.name,
                        resumed = event.resumed,
                        messageCount = event.messageCount,
                        persona = event.persona,
                        workspaceId = event.workspaceId,
                        workspaceTitle = event.workspaceTitle,
                        cwd = event.cwd,
                        modelRoutingSupported = event.modelRoutingSupported,
                        contextWindowTokens = event.contextWindowTokens,
                        imageModelSupport = event.imageModelSupport,
                        mediaV2 = event.mediaV2,
                        mediaUploadStream = event.mediaUploadStream,
                        mediaRange = event.mediaRange,
                        mediaVideo = event.mediaVideo,
                        mediaMaxBytes = event.mediaMaxBytes,
                    )
                }
                when (event) {
                    is ChatEvent.SessionStarted -> {
                        val epoch = event.epoch ?: _syncState.value.epoch
                        val sameEpoch = epoch == _syncState.value.epoch
                        _syncState.value = _syncState.value.copy(
                            epoch = epoch,
                            lastSeq = if (sameEpoch) _syncState.value.lastSeq else null,
                            synced = false,
                            error = null,
                        )
                    }
                    is ChatEvent.SessionSnapshot -> {
                        _snapshot.value = event
                        _pendingQuestion.value = event.activeTurn?.pendingQuestion
                        chatClient.updateSyncCursor(event.epoch, event.seq)
                        _syncState.value = ChatSyncState(
                            synced = true,
                            epoch = event.epoch,
                            lastSeq = event.seq,
                            needsResync = false,
                        )
                    }
                    is ChatEvent.SessionResumed -> {
                        _syncState.value = _syncState.value.copy(
                            synced = true,
                            epoch = event.epoch,
                            needsResync = false,
                            error = null,
                        )
                    }
                    is ChatEvent.ResyncRequired -> {
                        _syncState.value = _syncState.value.copy(
                            synced = false,
                            needsResync = true,
                            error = event.reason,
                        )
                    }
                    is ChatEvent.TransportNotice -> {
                        _syncState.value = _syncState.value.copy(error = event.message)
                    }
                    is ChatEvent.AskUserRequested -> _pendingQuestion.value = event
                    is ChatEvent.AskUserAcknowledged -> if (
                        event.requestId == _pendingQuestion.value?.requestId &&
                        event.status in setOf("accepted", "not_pending")
                    ) _pendingQuestion.value = null
                    is ChatEvent.Aborted, is ChatEvent.Done, is ChatEvent.Error -> {
                        _pendingQuestion.value = null
                    }
                    else -> Unit
                }
            }
        }
    }

    override suspend fun connect(sessionId: String?, persona: String?) {
        chatClient.connect(sessionId, persona)
    }

    override suspend fun disconnect() {
        chatClient.disconnect()
    }

    override fun sendMessage(content: String, debug: Boolean, mediaIds: List<String>) {
        check(mediaIds.isEmpty() || sessionInfo.value?.mediaV2 == true) { "当前 Gateway 不支持媒体引用，请升级 Gateway" }
        chatClient.sendMessage(content, debug, mediaIds = mediaIds)
    }

    override fun sendMessage(
        content: String,
        debug: Boolean,
        mediaIds: List<String>,
        mode: SendMode?,
        requestId: String?,
        runId: String?,
    ) {
        check(mediaIds.isEmpty() || sessionInfo.value?.mediaV2 == true) { "当前 Gateway 不支持媒体引用，请升级 Gateway" }
        chatClient.sendMessage(
            content,
            debug,
            runId = runId,
            mediaIds = mediaIds,
            mode = mode,
            requestId = requestId,
        )
    }

    override fun updateQueue(itemId: String, action: String) {
        chatClient.sendQueueUpdate(itemId, action)
    }

    override fun selectChatModel(provider: String, model: String) {
        check(sessionInfo.value?.modelRoutingSupported == true) { "Gateway does not support model selection" }
        chatClient.modelRoute = provider to model
    }

    override fun sendMessage(content: String, debug: Boolean) {
        chatClient.sendMessage(content, debug)
    }

    override fun sendMessageWithRunId(content: String, runId: String, debug: Boolean) {
        chatClient.sendMessage(content, debug, runId = runId)
    }

    override fun regenerate(debug: Boolean) {
        chatClient.sendRegenerate(debug)
    }

    override suspend fun abort() {
        abortTurn(null)
    }

    override suspend fun abortTurn(turnId: String?) {
        // WebSocket abort is authoritative when it is sent successfully; only
        // fall back to REST when the socket is unavailable, so a duplicate
        // request cannot cancel a queued prompt that just became the next turn.
        if (chatClient.sendAbort(turnId)) return
        val sid = _sessionInfo.value?.sessionId ?: return
        runCatching { gateway.abortSession(sid) }
    }

    override fun answerQuestion(
        request: ChatEvent.AskUserRequested,
        status: String,
        answer: kotlinx.serialization.json.JsonElement?,
    ) {
        chatClient.sendAskUserResponse(request, status, answer)
    }

    override fun respondApproval(request: ChatEvent.ApprovalRequested, decision: String) {
        chatClient.sendApprovalResponse(request, decision)
    }

    override fun setApprovalAutoApprove(enabled: Boolean) {
        chatClient.sendApprovalPolicy(enabled)
    }

    override fun updateSyncCursor(epoch: String?, lastSeq: Long?) {
        chatClient.updateSyncCursor(epoch, lastSeq)
        _syncState.value = _syncState.value.copy(
            epoch = epoch ?: _syncState.value.epoch,
            lastSeq = lastSeq,
        )
    }

    override fun clearSyncCursor() {
        chatClient.clearSyncCursor()
        _syncState.value = _syncState.value.copy(synced = false, lastSeq = null, needsResync = true)
    }

    override fun requestSync() {
        chatClient.requestSync()
    }

    override fun close() {
        chatClient.close()
        scope.cancel()
    }

    companion object {
        /** Converts a gateway HTTP URL to the chat WebSocket URL, appending
         *  [extraQuery] parameters (values are URL-encoded). Internal so the
         *  URL construction can be unit-tested on the JVM. */
        internal fun buildWsUrl(httpUrl: String, extraQuery: Map<String, String> = emptyMap()): String {
            val base = httpUrl.trimEnd('/')
            val queryIdx = base.indexOf('?')
            val authority = if (queryIdx >= 0) base.substring(0, queryIdx) else base
            val existingQuery = if (queryIdx >= 0) base.substring(queryIdx + 1) else ""
            val wsBase = when {
                authority.startsWith("https://") -> authority.replace("https://", "wss://") + "/ws/chat"
                authority.startsWith("http://") -> authority.replace("http://", "ws://") + "/ws/chat"
                else -> "ws://$authority/ws/chat"
            }
            val params = buildList {
                if (existingQuery.isNotEmpty()) add(existingQuery)
                extraQuery.forEach { (key, value) -> add("$key=${ChatClient.queryEncode(value)}") }
            }
            return if (params.isEmpty()) wsBase else wsBase + "?" + params.joinToString("&")
        }
    }
}
