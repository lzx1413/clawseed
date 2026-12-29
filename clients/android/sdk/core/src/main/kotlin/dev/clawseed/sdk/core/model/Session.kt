package dev.clawseed.sdk.core.model

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonElement

/** Metadata about the currently connected session. */
@Serializable
data class SessionInfo(
    val sessionId: String,
    val name: String?,
    val resumed: Boolean,
    val messageCount: Int,
    /** Persona bound to this session, echoed by the gateway in session_start.
     *  Null means the default (global) agent. Write-once: on resume this
     *  reflects the stored binding, not anything the client requested. */
    val persona: String? = null,
    /** Workspace this session is bound to, echoed by the gateway in session_start.
     *  Null on gateways without multi-workspace support. */
    val workspaceId: String? = null,
    val workspaceTitle: String? = null,
    val cwd: String? = null,
    val modelRoutingSupported: Boolean = false,
    /** Provider context window used by compaction and context-pressure UI. */
    val contextWindowTokens: Int? = null,
    /** Whether the bound model accepts image pixels: supported/unsupported/unknown. */
    val imageModelSupport: String = "unknown",
    /** Media v2 capabilities echoed by the gateway; false on older gateways. */
    val mediaV2: Boolean = false,
    val mediaUploadStream: Boolean = false,
    val mediaRange: Boolean = false,
    val mediaVideo: Boolean = false,
    val mediaMaxBytes: MediaMaxBytes? = null,
)

/** Summary information returned by the gateway session list API. */
@Serializable
data class SessionSummary(
    @SerialName("session_id") val id: String,
    val name: String? = null,
    @SerialName("created_at") val createdAt: String = "",
    @SerialName("last_activity") val lastActivity: String = "",
    @SerialName("message_count") val messageCount: Int = 0,
    val persona: String? = null,
    /** Workspace binding reported by newer gateways; null on older ones. */
    @SerialName("workspace_id") val workspaceId: String? = null,
    @SerialName("workspace_title") val workspaceTitle: String? = null,
    val cwd: String? = null,
    /** True when the session is hidden from the active history list. */
    val archived: Boolean = false,
    /** True when the session is pinned in the history list. */
    val pinned: Boolean = false,
    /** True when the session is owned by a scheduled task (never archived). */
    @SerialName("task_bound") val taskBound: Boolean = false,
) {
    /** Creation timestamp converted to epoch milliseconds when parsing succeeds. */
    val createdAtMillis: Long get() = parseIsoToEpochMillis(createdAt)
    /** Last activity timestamp converted to epoch milliseconds when parsing succeeds. */
    val lastActivityMillis: Long get() = parseIsoToEpochMillis(lastActivity)
}

/** One persisted message record returned by the session history API.
 *
 * Supports both legacy format (role/content only) and structured format
 * (type/data with tool calls, results, and reasoning content).
 */
@Serializable
data class SessionMessage(
    val role: String,
    val content: String? = null,
    /** Message type: "chat", "assistant_tool_calls", or "tool_results". */
    val type: String = "chat",
    /** Structured payload for non-chat types. For "assistant_tool_calls" this
     *  is a JsonObject with text/tool_calls/reasoning_content; for "tool_results"
     *  it is a JsonArray of ToolResultMessage objects. Null for legacy flat messages. */
    val data: JsonElement? = null,
    /** UI-only rich content associated with a persisted assistant message. */
    val presentation: JsonElement? = null,
    /** UI-only thinking/tool events associated with a persisted assistant turn. */
    val timeline: JsonElement? = null,
    val metrics: ResponseMetrics? = null,
    // Legacy fields (no longer populated by new API, kept for backward compat)
    @SerialName("tool_name") val toolName: String? = null,
    @SerialName("tool_args") val toolArgs: String? = null,
    @SerialName("tool_result") val toolResult: String? = null,
    val success: Boolean? = null,
    /** Media v2 references carried by a user message; bytes are fetched by id. */
    val media: List<MediaRef> = emptyList(),
    /** Stable persisted row id, when provided by the gateway. */
    val id: String? = null,
    /** Turn that produced this message, when known. */
    @SerialName("turn_id") val turnId: String? = null,
    /** Delivery status: `complete`, `streaming` or `interrupted`. */
    val status: String = "complete",
)

/** Persisted history plus the gateway's committed-history watermark. */
data class SessionHistory(
    val messages: List<SessionMessage>,
    @SerialName("history_version") val historyVersion: Long = 0,
)

/** Runtime-authoritative session state exposed by REST `/state`. */
data class SessionRuntimeState(
    val sessionId: String,
    val state: String,
    val epoch: String? = null,
    val seq: Long? = null,
    @SerialName("turn_id") val turnId: String? = null,
    @SerialName("history_version") val historyVersion: Long = 0,
)

internal fun parseIsoToEpochMillis(iso: String): Long {
    return try {
        java.time.Instant.parse(iso).toEpochMilli()
    } catch (_: Exception) {
        0L
    }
}
