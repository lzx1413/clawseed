package dev.clawseed.sdk.core

import dev.clawseed.sdk.core.client.GatewayClient
import dev.clawseed.sdk.core.model.ChatEvent
import dev.clawseed.sdk.core.model.ConnectionState
import dev.clawseed.sdk.core.model.SendMode
import dev.clawseed.sdk.core.model.SessionInfo
import dev.clawseed.sdk.core.tool.ToolRegistry
import kotlinx.serialization.json.JsonElement
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import java.io.Closeable

/**
 * Represents one chat session connected to a ClawSeed gateway.
 */
interface ClawSeedSession : Closeable {
    /** Current WebSocket transport state. */
    val connectionState: StateFlow<ConnectionState>
    /** Session metadata reported after connection or resume. */
    val sessionInfo: StateFlow<SessionInfo?>
    /** Current structured question, retained across UI recreation and reconnect. */
    val pendingQuestion: StateFlow<ChatEvent.AskUserRequested?>
        get() = kotlinx.coroutines.flow.MutableStateFlow(null)
    /** Latest runtime snapshot used to hydrate UI state after reconnect. */
    val snapshot: StateFlow<ChatEvent.SessionSnapshot?>
        get() = kotlinx.coroutines.flow.MutableStateFlow(null)
    /** Transport-level sync state (epoch/cursor/synced flag). */
    val syncState: StateFlow<ChatSyncState>
        get() = kotlinx.coroutines.flow.MutableStateFlow(ChatSyncState())
    /** Raw event stream emitted by the gateway. */
    val events: SharedFlow<ChatEvent>
    /** Registry of remote-callable tools exposed by the client. */
    val tools: ToolRegistry
    /** REST client bound to the same gateway configuration. */
    val gateway: GatewayClient

    /**
     * Connects the session and optionally resumes [sessionId].
     *
     * [persona] selects a named persona (分身) for a **new** session; it is
     * sent as `?persona=` on the WebSocket URL. On resume (non-null
     * [sessionId] with an existing binding) the gateway ignores this parameter
     * and uses the stored binding — persona is write-once per session.
     */
    suspend fun connect(sessionId: String? = null, persona: String? = null)
    /** Gracefully disconnects the session from the gateway. */
    suspend fun disconnect()
    /** Sends a user message to the agent. */
    fun selectChatModel(provider: String, model: String) { throw UnsupportedOperationException("Model selection is unavailable") }

    fun sendMessage(content: String, debug: Boolean = false)
    /** Sends a message and associates it with a caller-owned execution ID. */
    fun sendMessageWithRunId(content: String, runId: String, debug: Boolean = false) {
        sendMessage(content, debug)
    }
    /** Sends a message carrying media v2 references (images, documents, audio, video). */
    fun sendMessage(content: String, debug: Boolean, mediaIds: List<String>) {
        check(mediaIds.isEmpty()) { "This session implementation does not support media" }
        sendMessage(content, debug)
    }
    /** Sends a message with an explicit delivery mode and idempotency id. */
    fun sendMessage(
        content: String,
        debug: Boolean,
        mediaIds: List<String>,
        mode: SendMode?,
        requestId: String?,
        runId: String? = null,
    ) {
        sendMessage(content, debug, mediaIds)
    }
    /** Removes or steers a waiting prompt in the session inbox. */
    fun updateQueue(itemId: String, action: String) {
        error("This session implementation does not support queued prompts")
    }
    /** Requests the agent to regenerate its last response. */
    fun regenerate(debug: Boolean = false)
    /** Requests cancellation of the current agent turn. */
    suspend fun abort()
    /** Requests cancellation of a specific turn; late duplicates are ignored. */
    suspend fun abortTurn(turnId: String?) {
        abort()
    }
    /** Answers a pending structured question from the agent. */
    fun answerQuestion(request: ChatEvent.AskUserRequested, status: String, answer: JsonElement? = null) {
        error("This session implementation does not support structured questions")
    }
    /** Answers a pending tool approval request (`allow_once`, `allow_session`, `reject`). */
    fun respondApproval(request: ChatEvent.ApprovalRequested, decision: String) {
        error("This session implementation does not support tool approvals")
    }
    /** Enables or disables session-wide auto-approval for future tool calls. */
    fun setApprovalAutoApprove(enabled: Boolean) {
        error("This session implementation does not support tool approvals")
    }
    /** Feeds the gateway cursor into the next reconnect handshake. */
    fun updateSyncCursor(epoch: String?, lastSeq: Long?) {}
    /** Forgets the cursor so the next connect requests a full snapshot. */
    fun clearSyncCursor() {}
    /** Requests an in-place sync from the current cursor. */
    fun requestSync() {}

    override fun close() {
        // Default: no-op, subclasses manage their own lifecycle
    }
}

/** Client-side sync cursor and alignment status. */
data class ChatSyncState(
    val synced: Boolean = false,
    val epoch: String? = null,
    val lastSeq: Long? = null,
    val needsResync: Boolean = false,
    val error: String? = null,
)
