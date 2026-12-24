package dev.clawseed.sdk.core.model

import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/** How a message sent while a turn is running reaches the agent. */
enum class SendMode(val wire: String) {
    NOW("now"),
    STEER("steer"),
    QUEUE("queue"),
    INTERRUPT("interrupt"),
}

/** A prompt waiting in the session inbox (or optimistically shown before ack). */
data class PendingPrompt(
    val requestId: String,
    val itemId: String? = null,
    val content: String,
    val mode: String = "steer",
    val slot: String? = null,
    val status: String = "sending",
    val error: String? = null,
)

/** Streaming events emitted by the ClawSeed gateway chat protocol. */
sealed class ChatEvent {
    internal var wireSeq: Long? = null
    internal var wireTurnId: String? = null

    data class AskUserOption(
        val id: String,
        val label: String,
        val description: String?,
    )

    data class AskUserRequested(
        val requestId: String,
        val sessionId: String,
        val turnId: String,
        val toolCallId: String,
        val kind: String,
        val question: String,
        val options: List<AskUserOption>,
        val placeholder: String?,
    ) : ChatEvent()

    data class AskUserAcknowledged(
        val requestId: String,
        val status: String,
        val error: String?,
        val turnId: String? = null,
    ) : ChatEvent()

    data class ApprovalRequested(
        val requestId: String,
        val sessionId: String,
        val turnId: String,
        val toolCallId: String,
        val toolName: String,
        val args: JsonObject,
        val reason: String? = null,
    ) : ChatEvent()

    data class ApprovalDecided(
        val requestId: String,
        val decision: String,
        val toolCallId: String? = null,
        val error: String? = null,
        val turnId: String? = null,
    ) : ChatEvent()

    data class ApprovalPolicy(val autoApprove: Boolean) : ChatEvent()

    data class ApprovalAcknowledged(
        val requestId: String?,
        val status: String,
        val error: String? = null,
    ) : ChatEvent()
    /** Session established or resumed successfully. */
    data class SessionStarted(
        val sessionId: String,
        val name: String?,
        val resumed: Boolean,
        val messageCount: Int,
        val version: Int?,
        /** Persona bound to this session, echoed by the gateway. Null = default. */
        val persona: String? = null,
        /** Workspace binding echoed by newer gateways; null on older ones. */
        val workspaceId: String? = null,
        val workspaceTitle: String? = null,
        val cwd: String? = null,
        val modelRoutingSupported: Boolean = false,
        /** Provider context window used by compaction and context-pressure UI. */
        val contextWindowTokens: Int? = null,
        /** Whether the bound model accepts image pixels: supported/unsupported/unknown. */
        val imageModelSupport: String = "unknown",
        /** Media v2: render by opaque id instead of paths or inline bytes. */
        val mediaV2: Boolean = false,
        val mediaUploadStream: Boolean = false,
        val mediaRange: Boolean = false,
        val mediaVideo: Boolean = false,
        /** Per-kind upload ceilings; null on gateways without media v2. */
        val mediaMaxBytes: MediaMaxBytes? = null,
        /** Runtime epoch for cursor sync; null on older gateways. */
        val epoch: String? = null,
    ) : ChatEvent()

    /** Active turn projection carried by a session snapshot. */
    data class ActiveTurn(
        val text: String,
        val thinking: String,
        val timeline: List<kotlinx.serialization.json.JsonElement>,
        val pendingQuestion: AskUserRequested?,
        val metrics: ResponseMetrics?,
        val imageContextOmittedIds: List<String>,
        val debugPrompt: DebugPrompt?,
        val pendingApproval: ApprovalRequested? = null,
    )

    /** Full runtime state snapshot used to (re)hydrate a session projection. */
    data class SessionSnapshot(
        val sessionId: String,
        val epoch: String,
        val seq: Long,
        val state: String,
        val turnId: String? = null,
        val runId: String? = null,
        val turnStartedAt: String? = null,
        val historyVersion: Long = 0,
        val activeTurn: ActiveTurn? = null,
        val approvalAutoApprove: Boolean = false,
        val inbox: List<PendingPrompt> = emptyList(),
    ) : ChatEvent()

    /** One fragment of an oversized snapshot; ChatClient reassembles chunks. */
    data class SessionSnapshotChunk(
        val sessionId: String,
        val epoch: String,
        val seq: Long,
        val snapshotId: String,
        val chunkIndex: Int,
        val chunkCount: Int,
        val chunk: String,
    ) : ChatEvent()

    /** Cursor resume response; replay events follow with seq > last applied. */
    data class SessionResumed(
        val sessionId: String,
        val epoch: String,
        val fromSeq: Long,
        val toSeq: Long,
    ) : ChatEvent()

    /** Gateway could not resume this subscriber and closed/expects re-sync. */
    data class ResyncRequired(
        val sessionId: String,
        val epoch: String,
        val reason: String,
    ) : ChatEvent()

    /** Non-fatal transport status such as reconnect attempts. */
    data class TransportNotice(val message: String) : ChatEvent()

    /** Gateway turn lifecycle markers (sequenced, UI state comes from chunks/done). */
    data class AgentStarted(
        val provider: String?,
        val model: String?,
        val runId: String?,
    ) : ChatEvent()

    data class AgentEnded(
        val provider: String? = null,
        val model: String? = null,
    ) : ChatEvent()

    /** Unknown sequenced event kept so cursor continuity is preserved. */
    data class UnknownEvent(val originalType: String) : ChatEvent()

    /** WebSocket connection acknowledged by the gateway. */
    data class Connected(val message: String, val version: Int?) : ChatEvent()

    /** Incremental assistant text delta. */
    data class TextChunk(val content: String) : ChatEvent()

    /** Incremental reasoning or thinking delta. */
    data class ThinkingChunk(val content: String) : ChatEvent()

    /** Indicates buffered text should be flushed as a completed segment. */
    class ChunkReset : ChatEvent()

    /** Final turn completion event containing the assembled response. */
    data class Done(
        val fullResponse: String,
        val metrics: ResponseMetrics? = null,
        val runId: String? = null,
    ) : ChatEvent()

    /** Informational event describing a server-side tool invocation. */
    data class ToolCallStarted(
        val id: String,
        val name: String,
        val args: JsonObject,
    ) : ChatEvent()

    /** Informational event describing a server-side tool result. */
    data class ToolCallCompleted(
        val id: String,
        val name: String,
        val output: String,
        val presentation: ToolPresentation? = null,
        val success: Boolean? = null,
    ) : ChatEvent()

    /** Requests the client to execute a registered remote tool. */
    data class ToolCallRequested(
        val id: String,
        val name: String,
        val args: JsonObject,
    ) : ChatEvent()

    /** Terminal state of a server-side background command. */
    data class BackgroundJobCompleted(
        val jobId: String,
        val status: String,
        val exitCode: Int?,
        val error: String?,
    ) : ChatEvent()

    /** Confirms remote tool registration on the gateway. */
    data class ToolsRegistered(val count: Int, val registered: Int) : ChatEvent()

    /** Confirms that a client-sent tool result was received. */
    data class ResultAcknowledged(val id: String) : ChatEvent()

    /** Indicates the current generation was aborted. */
    class Aborted : ChatEvent()

    /** Session title changed on the gateway. */
    data class TitleUpdated(val title: String) : ChatEvent()

    /** Gateway-side error surfaced through the chat stream. */
    data class Error(val message: String, val code: String? = null) : ChatEvent()

    data class ImageContext(val omittedIds: List<String>) : ChatEvent()

    /** Extra debug payload emitted when debug mode is enabled. */
    data class DebugPrompt(
        /** Estimated total input tokens, including tool definitions. */
        val messages: String, val estimatedTokens: Int,
        val toolsJson: String? = null, val estimatedToolTokens: Int = 0,
    ) : ChatEvent()

    /** Server-side token-aware context compaction progress. */
    data class ContextCompactionStarted(
        val beforeTokens: Int,
        val sourceTokens: Int,
        val totalChunks: Int,
    ) : ChatEvent()

    data class ContextCompactionProgress(
        val completedChunks: Int,
        val totalChunks: Int,
        val stage: String,
    ) : ChatEvent()

    data class ContextCompactionCompleted(
        val beforeTokens: Int,
        val afterTokens: Int,
        val summaryTokens: Int,
    ) : ChatEvent()

    data class ContextCompactionFailed(
        val beforeTokens: Int,
        val message: String,
    ) : ChatEvent()

    data class MessageAck(
        val requestId: String,
        val itemId: String? = null,
        val status: String,
        val error: String? = null,
        val code: String? = null,
    ) : ChatEvent()

    data class QueueUpdated(
        val inbox: List<PendingPrompt>,
    ) : ChatEvent()

    data class QueueUpdateAck(
        val status: String,
        val error: String? = null,
        val code: String? = null,
    ) : ChatEvent()

    data class UserMessageInjected(
        val requestId: String? = null,
        val itemId: String? = null,
        val content: String,
    ) : ChatEvent()

    companion object {
        fun parse(text: String, json: kotlinx.serialization.json.Json): ChatEvent? {
            val element = runCatching { json.parseToJsonElement(text) }.getOrElse {
                return ChatEvent.Error("Unparseable frame")
            }
            val obj = element.jsonObject
            val type = obj["type"]?.jsonPrimitive?.content ?: return null
            val parsed = when (type) {
                "session_start" -> SessionStarted(
                    modelRoutingSupported = obj["model_routing_supported"]?.jsonPrimitive?.booleanOrNull ?: false,
                    sessionId = obj["session_id"]?.jsonPrimitive?.content ?: "",
                    name = obj["name"]?.jsonPrimitive?.content?.takeIf { it.isNotEmpty() },
                    resumed = obj["resumed"]?.jsonPrimitive?.booleanOrNull ?: false,
                    messageCount = obj["message_count"]?.jsonPrimitive?.intOrNull ?: 0,
                    version = obj["v"]?.jsonPrimitive?.intOrNull,
                    persona = obj["persona"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotEmpty() },
                    contextWindowTokens = obj["context_window_tokens"]?.jsonPrimitive?.intOrNull
                        ?.takeIf { it > 0 },
                    workspaceId = obj["workspace_id"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotEmpty() },
                    workspaceTitle = obj["workspace_title"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotEmpty() },
                    cwd = obj["cwd"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotEmpty() },
                    imageModelSupport = obj["image_model_support"]?.jsonPrimitive?.contentOrNull ?: "unknown",
                    mediaV2 = obj["media_v2"]?.jsonPrimitive?.booleanOrNull ?: false,
                    mediaUploadStream = obj["media_upload_stream"]?.jsonPrimitive?.booleanOrNull ?: false,
                    mediaRange = obj["media_range"]?.jsonPrimitive?.booleanOrNull ?: false,
                    mediaVideo = obj["media_video"]?.jsonPrimitive?.booleanOrNull ?: false,
                    mediaMaxBytes = obj["media_max_bytes"]?.takeUnless { it is JsonNull }?.let {
                        runCatching { json.decodeFromJsonElement<MediaMaxBytes>(it) }.getOrNull()
                    },
                    epoch = obj["epoch"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotEmpty() },
                )
                "session_snapshot_chunk" -> SessionSnapshotChunk(
                    sessionId = obj["session_id"]?.jsonPrimitive?.content ?: "",
                    epoch = obj["epoch"]?.jsonPrimitive?.content ?: "",
                    seq = obj["seq"]?.jsonPrimitive?.longOrNull ?: 0,
                    snapshotId = obj["snapshot_id"]?.jsonPrimitive?.content ?: "",
                    chunkIndex = obj["chunk_index"]?.jsonPrimitive?.intOrNull ?: 0,
                    chunkCount = obj["chunk_count"]?.jsonPrimitive?.intOrNull ?: 0,
                    chunk = obj["chunk"]?.jsonPrimitive?.content ?: "",
                )
                "session_snapshot" -> parseSnapshot(obj, json)
                "session_resumed" -> SessionResumed(
                    sessionId = obj["session_id"]?.jsonPrimitive?.content ?: "",
                    epoch = obj["epoch"]?.jsonPrimitive?.content ?: "",
                    fromSeq = obj["from_seq"]?.jsonPrimitive?.longOrNull ?: 0,
                    toSeq = obj["to_seq"]?.jsonPrimitive?.longOrNull ?: 0,
                )
                "resync_required" -> ResyncRequired(
                    sessionId = obj["session_id"]?.jsonPrimitive?.content ?: "",
                    epoch = obj["epoch"]?.jsonPrimitive?.content ?: "",
                    reason = obj["reason"]?.jsonPrimitive?.content ?: "buffer_overflow",
                )
                "transport_notice" -> TransportNotice(
                    obj["message"]?.jsonPrimitive?.content ?: "",
                )
                "agent_start" -> AgentStarted(
                    provider = obj["provider"]?.jsonPrimitive?.contentOrNull,
                    model = obj["model"]?.jsonPrimitive?.contentOrNull,
                    runId = obj["run_id"]?.jsonPrimitive?.contentOrNull,
                )
                "agent_end" -> AgentEnded(
                    provider = obj["provider"]?.jsonPrimitive?.contentOrNull,
                    model = obj["model"]?.jsonPrimitive?.contentOrNull,
                )
                "connected" -> Connected(
                    message = obj["message"]?.jsonPrimitive?.content ?: "",
                    version = obj["v"]?.jsonPrimitive?.intOrNull,
                )
                "image_context" -> ImageContext(obj["omitted_ids"]?.jsonArray?.map { it.jsonPrimitive.content } ?: emptyList())
                "chunk" -> TextChunk(obj["content"]?.jsonPrimitive?.content ?: "")
                "thinking" -> ThinkingChunk(obj["content"]?.jsonPrimitive?.content ?: "")
                "done" -> Done(
                    fullResponse = obj["full_response"]?.jsonPrimitive?.content ?: "",
                    metrics = obj["metrics"]?.takeUnless { it is JsonNull }?.let {
                        runCatching { json.decodeFromJsonElement<ResponseMetrics>(it) }.getOrNull()
                    },
                    runId = obj["run_id"]?.jsonPrimitive?.contentOrNull,
                )
                "tool_call" -> ToolCallStarted(
                    id = obj["id"]?.jsonPrimitive?.content ?: "",
                    name = obj["name"]?.jsonPrimitive?.content ?: "",
                    args = obj["args"]?.jsonObject ?: buildJsonObject {},
                )
                "tool_result" -> ToolCallCompleted(
                    id = obj["id"]?.jsonPrimitive?.content ?: "",
                    name = obj["name"]?.jsonPrimitive?.content ?: "",
                    output = obj["output"]?.jsonPrimitive?.content ?: "",
                    presentation = parseToolPresentation(obj["presentation"]),
                    success = obj["success"]?.jsonPrimitive?.booleanOrNull,
                )
                "tool_call_request" -> ToolCallRequested(
                    id = obj["id"]?.jsonPrimitive?.content ?: "",
                    name = obj["name"]?.jsonPrimitive?.content ?: "",
                    args = obj["args"]?.jsonObject ?: buildJsonObject {},
                )
                "ask_user_request" -> parseAskUserRequest(obj)
                "ask_user_ack", "ask_user_acknowledged" -> AskUserAcknowledged(
                    requestId = obj["request_id"]?.jsonPrimitive?.content ?: "",
                    status = obj["status"]?.jsonPrimitive?.content ?: "rejected",
                    error = obj["error"]?.jsonPrimitive?.contentOrNull,
                    turnId = obj["turn_id"]?.jsonPrimitive?.contentOrNull,
                )
                "approval_request" -> ApprovalRequested(
                    requestId = obj["request_id"]?.jsonPrimitive?.content ?: "",
                    sessionId = obj["session_id"]?.jsonPrimitive?.content ?: "",
                    turnId = obj["turn_id"]?.jsonPrimitive?.content ?: "",
                    toolCallId = obj["tool_call_id"]?.jsonPrimitive?.content ?: "",
                    toolName = obj["tool_name"]?.jsonPrimitive?.content ?: "",
                    args = obj["arguments"]?.jsonObject ?: buildJsonObject {},
                    reason = obj["reason"]?.jsonPrimitive?.contentOrNull,
                )
                "approval_decided" -> ApprovalDecided(
                    requestId = obj["request_id"]?.jsonPrimitive?.content ?: "",
                    decision = obj["decision"]?.jsonPrimitive?.content ?: "",
                    toolCallId = obj["tool_call_id"]?.jsonPrimitive?.contentOrNull,
                    error = obj["error"]?.jsonPrimitive?.contentOrNull,
                    turnId = obj["turn_id"]?.jsonPrimitive?.contentOrNull,
                )
                "approval_policy" -> ApprovalPolicy(
                    autoApprove = obj["auto_approve"]?.jsonPrimitive?.booleanOrNull ?: false,
                )
                "approval_ack" -> ApprovalAcknowledged(
                    requestId = obj["request_id"]?.jsonPrimitive?.contentOrNull,
                    status = obj["status"]?.jsonPrimitive?.content ?: "rejected",
                    error = obj["error"]?.jsonPrimitive?.contentOrNull,
                )
                "background_job" -> BackgroundJobCompleted(
                    jobId = obj["job_id"]?.jsonPrimitive?.content ?: "",
                    status = obj["status"]?.jsonPrimitive?.content ?: "failed",
                    exitCode = obj["exit_code"]?.jsonPrimitive?.intOrNull,
                    error = obj["error"]?.jsonPrimitive?.contentOrNull,
                )
                "tools_registered" -> ToolsRegistered(
                    count = obj["count"]?.jsonPrimitive?.intOrNull ?: 0,
                    registered = obj["registered"]?.jsonPrimitive?.intOrNull ?: 0,
                )
                "result_acknowledged" -> ResultAcknowledged(
                    id = obj["id"]?.jsonPrimitive?.content ?: "",
                )
                "chunk_reset" -> ChunkReset()
                "message_ack" -> MessageAck(
                    requestId = obj["request_id"]?.jsonPrimitive?.content ?: "",
                    itemId = obj["item_id"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotEmpty() },
                    status = obj["status"]?.jsonPrimitive?.content ?: "failed",
                    error = obj["error"]?.jsonPrimitive?.contentOrNull,
                    code = obj["code"]?.jsonPrimitive?.contentOrNull,
                )
                "queue_updated" -> QueueUpdated(
                    inbox = parseInbox(obj["inbox"]),
                )
                "queue_update_ack" -> QueueUpdateAck(
                    status = obj["status"]?.jsonPrimitive?.content ?: "ok",
                    error = obj["error"]?.jsonPrimitive?.contentOrNull,
                    code = obj["code"]?.jsonPrimitive?.contentOrNull,
                )
                "user_message_injected" -> UserMessageInjected(
                    requestId = obj["request_id"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotEmpty() },
                    itemId = obj["item_id"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotEmpty() },
                    content = obj["content"]?.jsonPrimitive?.content ?: "",
                )
                "aborted" -> Aborted()
                "abort_ack" -> Aborted()
                "title_updated" -> TitleUpdated(obj["title"]?.jsonPrimitive?.content ?: "")
                "error" -> Error(
                    message = obj["message"]?.jsonPrimitive?.content ?: "Unknown error",
                    code = obj["code"]?.jsonPrimitive?.content?.takeIf { it.isNotEmpty() },
                )
                "debug_prompt" -> DebugPrompt(
                    messages = obj["messages"]?.jsonPrimitive?.content ?: "",
                    estimatedTokens = obj["estimated_tokens"]?.jsonPrimitive?.intOrNull ?: 0,
                    toolsJson = obj["tools"]?.jsonPrimitive?.contentOrNull,
                    estimatedToolTokens = obj["estimated_tool_tokens"]?.jsonPrimitive?.intOrNull ?: 0,
                )
                "context_compaction_started" -> ContextCompactionStarted(
                    beforeTokens = obj["before_tokens"]?.jsonPrimitive?.intOrNull ?: 0,
                    sourceTokens = obj["source_tokens"]?.jsonPrimitive?.intOrNull ?: 0,
                    totalChunks = obj["total_chunks"]?.jsonPrimitive?.intOrNull ?: 0,
                )
                "context_compaction_progress" -> ContextCompactionProgress(
                    completedChunks = obj["completed_chunks"]?.jsonPrimitive?.intOrNull ?: 0,
                    totalChunks = obj["total_chunks"]?.jsonPrimitive?.intOrNull ?: 0,
                    stage = obj["stage"]?.jsonPrimitive?.content ?: "summarizing",
                )
                "context_compaction_completed" -> ContextCompactionCompleted(
                    beforeTokens = obj["before_tokens"]?.jsonPrimitive?.intOrNull ?: 0,
                    afterTokens = obj["after_tokens"]?.jsonPrimitive?.intOrNull ?: 0,
                    summaryTokens = obj["summary_tokens"]?.jsonPrimitive?.intOrNull ?: 0,
                )
                "context_compaction_failed" -> ContextCompactionFailed(
                    beforeTokens = obj["before_tokens"]?.jsonPrimitive?.intOrNull ?: 0,
                    message = obj["message"]?.jsonPrimitive?.content ?: "unknown error",
                )
                else -> if (obj.containsKey("seq")) UnknownEvent(type) else null
            } ?: return null
            parsed.wireSeq = obj["seq"]?.jsonPrimitive?.longOrNull
            parsed.wireTurnId = obj["turn_id"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotEmpty() }
            return parsed
        }

        private fun parseInbox(value: JsonElement?): List<PendingPrompt> {
            val array = value?.takeUnless { it is JsonNull }?.let { runCatching { it.jsonArray }.getOrNull() } ?: return emptyList()
            return array.mapNotNull { item ->
                val obj = item as? JsonObject ?: return@mapNotNull null
                val id = obj["id"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotEmpty() } ?: return@mapNotNull null
                PendingPrompt(
                    requestId = obj["request_id"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotEmpty() } ?: id,
                    itemId = id,
                    content = obj["content"]?.jsonPrimitive?.content ?: "",
                    mode = obj["mode"]?.jsonPrimitive?.contentOrNull ?: "queue",
                    slot = obj["slot"]?.jsonPrimitive?.contentOrNull,
                    status = if (obj["mode"]?.jsonPrimitive?.contentOrNull == "interrupt") "stopping" else "queued",
                )
            }
        }

        private fun parseAskUserRequest(obj: JsonObject, kindKey: String = "kind"): AskUserRequested {
            return AskUserRequested(
                requestId = obj["request_id"]?.jsonPrimitive?.content ?: "",
                sessionId = obj["session_id"]?.jsonPrimitive?.content ?: "",
                turnId = obj["turn_id"]?.jsonPrimitive?.content ?: "",
                toolCallId = obj["tool_call_id"]?.jsonPrimitive?.content ?: "",
                kind = obj[kindKey]?.jsonPrimitive?.contentOrNull ?: "",
                question = obj["question"]?.jsonPrimitive?.content ?: "",
                options = obj["options"]?.jsonArray?.mapNotNull { option ->
                    val value = option as? JsonObject ?: return@mapNotNull null
                    val id = value["id"]?.jsonPrimitive?.content ?: return@mapNotNull null
                    val label = value["label"]?.jsonPrimitive?.content ?: return@mapNotNull null
                    AskUserOption(id, label, value["description"]?.jsonPrimitive?.contentOrNull)
                }.orEmpty(),
                placeholder = obj["placeholder"]?.jsonPrimitive?.contentOrNull,
            )
        }

        private fun parseDebugPrompt(obj: JsonObject): DebugPrompt = DebugPrompt(
            messages = obj["messages"]?.jsonPrimitive?.content ?: "",
            estimatedTokens = obj["estimated_tokens"]?.jsonPrimitive?.intOrNull ?: 0,
            toolsJson = obj["tools"]?.jsonPrimitive?.contentOrNull,
            estimatedToolTokens = obj["estimated_tool_tokens"]?.jsonPrimitive?.intOrNull ?: 0,
        )

        private fun parseSnapshot(obj: JsonObject, json: kotlinx.serialization.json.Json): SessionSnapshot {
            val activeObj = obj["active_turn"]?.takeUnless { it is JsonNull } as? JsonObject
            val activeTurn = activeObj?.let { active ->
                val pending = (active["pending_question"] as? JsonObject)?.let { question ->
                    parseAskUserRequest(question, kindKey = "kind").let { parsed ->
                        if (parsed.kind.isNotBlank()) parsed else parseAskUserRequest(question, kindKey = "type")
                    }
                }
                val pendingApproval = (active["pending_approval"] as? JsonObject)?.let { approval ->
                    ApprovalRequested(
                        requestId = approval["request_id"]?.jsonPrimitive?.content ?: "",
                        sessionId = approval["session_id"]?.jsonPrimitive?.content ?: "",
                        turnId = approval["turn_id"]?.jsonPrimitive?.content ?: "",
                        toolCallId = approval["tool_call_id"]?.jsonPrimitive?.content ?: "",
                        toolName = approval["tool_name"]?.jsonPrimitive?.content ?: "",
                        args = approval["arguments"]?.jsonObject ?: buildJsonObject {},
                        reason = approval["reason"]?.jsonPrimitive?.contentOrNull,
                    )
                }
                val notices = active["ui_notices"] as? JsonObject
                val debugPrompt = (notices?.get("debug_prompt") as? JsonObject)?.let(::parseDebugPrompt)
                ActiveTurn(
                    text = active["text"]?.jsonPrimitive?.content ?: "",
                    thinking = active["thinking"]?.jsonPrimitive?.content ?: "",
                    timeline = active["timeline"]?.jsonArray ?: kotlinx.serialization.json.JsonArray(emptyList()),
                    pendingQuestion = pending,
                    metrics = active["metrics"]?.takeUnless { it is JsonNull }?.let {
                        runCatching { json.decodeFromJsonElement<ResponseMetrics>(it) }.getOrNull()
                    },
                    imageContextOmittedIds = notices?.get("image_context_omitted_ids")?.jsonArray
                        ?.mapNotNull { it.jsonPrimitive.contentOrNull }.orEmpty(),
                    debugPrompt = debugPrompt,
                    pendingApproval = pendingApproval,
                )
            }
            return SessionSnapshot(
                sessionId = obj["session_id"]?.jsonPrimitive?.content ?: "",
                epoch = obj["epoch"]?.jsonPrimitive?.content ?: "",
                seq = obj["seq"]?.jsonPrimitive?.longOrNull ?: 0,
                state = obj["state"]?.jsonPrimitive?.content ?: "idle",
                turnId = obj["turn_id"]?.jsonPrimitive?.contentOrNull,
                runId = obj["run_id"]?.jsonPrimitive?.contentOrNull,
                turnStartedAt = obj["turn_started_at"]?.jsonPrimitive?.contentOrNull,
                historyVersion = obj["history_version"]?.jsonPrimitive?.longOrNull ?: 0,
                activeTurn = activeTurn,
                approvalAutoApprove = obj["approval_auto_approve"]?.jsonPrimitive?.booleanOrNull ?: false,
                inbox = parseInbox(obj["inbox"]),
            )
        }
    }
}

/** Gateway event sequence number; null for legacy frames without `seq`. */
val ChatEvent.seq: Long?
    get() = when (this) {
        is ChatEvent.SessionSnapshot -> seq
        is ChatEvent.SessionSnapshotChunk -> seq
        else -> wireSeq
    }

/** Turn id associated with this event, when present. */
val ChatEvent.turnId: String?
    get() = when (this) {
        is ChatEvent.AskUserRequested -> turnId
        is ChatEvent.AskUserAcknowledged -> turnId
        is ChatEvent.ApprovalRequested -> turnId
        is ChatEvent.ApprovalDecided -> turnId
        else -> wireTurnId
    }
