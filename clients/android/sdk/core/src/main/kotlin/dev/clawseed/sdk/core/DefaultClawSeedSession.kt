package dev.clawseed.sdk.core

import dev.clawseed.sdk.core.client.ChatClient
import dev.clawseed.sdk.core.client.GatewayClient
import dev.clawseed.sdk.core.model.ChatEvent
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
        url = buildWsUrl(config.gatewayUrl),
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
                        imageAttachmentsSupported = event.imageAttachmentsSupported,
                        modelRoutingSupported = event.modelRoutingSupported,
                        fileAttachmentsSupported = event.fileAttachmentsSupported,
                        contextWindowTokens = event.contextWindowTokens,
                    )
                }
                when (event) {
                    is ChatEvent.AskUserRequested -> _pendingQuestion.value = event
                    is ChatEvent.AskUserAcknowledged -> if (
                        event.requestId == _pendingQuestion.value?.requestId &&
                        event.status in setOf("accepted", "not_pending")
                    ) _pendingQuestion.value = null
                    ChatEvent.Aborted -> _pendingQuestion.value = null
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

    override fun sendMessage(content: String, debug: Boolean, attachments: List<dev.clawseed.sdk.core.model.ImageAttachment>) {
        chatClient.sendMessage(content, debug, attachments)
    }

    override fun sendMessage(content: String, debug: Boolean, attachments: List<dev.clawseed.sdk.core.model.ImageAttachment>, files: List<dev.clawseed.sdk.core.model.FileAttachment>) {
        check(files.isEmpty() || sessionInfo.value?.fileAttachmentsSupported == true) { "当前 Gateway 不支持文件附件，请升级 Gateway" }
        chatClient.sendMessage(content, debug, attachments, files)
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
        // Try WebSocket abort first (lower latency)
        chatClient.sendAbort()
        // Also call REST abort as fallback for reliability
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

    override fun close() {
        chatClient.close()
        scope.cancel()
    }

    companion object {
        private fun buildWsUrl(httpUrl: String): String {
            val base = httpUrl.trimEnd('/')
            return when {
                base.startsWith("https://") -> base.replace("https://", "wss://") + "/ws/chat"
                base.startsWith("http://") -> base.replace("http://", "ws://") + "/ws/chat"
                else -> "ws://$base/ws/chat"
            }
        }
    }
}
