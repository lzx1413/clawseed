package dev.clawseed.demo.ui.chat

import dev.clawseed.demo.AppPermissions

import android.app.PendingIntent
import android.app.Application
import android.content.Context
import android.location.Geocoder
import android.location.Location
import android.location.LocationManager
import android.os.Build
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.viewModelScope
import dev.clawseed.demo.R
import dev.clawseed.demo.data.ChatEntry
import dev.clawseed.demo.data.FileChange
import dev.clawseed.demo.data.LocalStore
import dev.clawseed.demo.data.ToolCallInfo
import dev.clawseed.demo.data.TurnState
import dev.clawseed.demo.data.fileChangesOf
import dev.clawseed.demo.scheduled.ManualTaskRunRequest
import dev.clawseed.demo.scheduled.ScheduledTask
import dev.clawseed.demo.scheduled.TaskSessionMode
import dev.clawseed.demo.scheduled.TaskStatus
import dev.clawseed.demo.ui.chat.markdown.StreamingSpeakableExtractor
import dev.clawseed.demo.ui.chat.markdown.toSpeakableText
import dev.clawseed.demo.scheduled.ScheduledTaskManager
import dev.clawseed.demo.scheduled.ScheduledTaskStore
import dev.clawseed.demo.scheduled.TaskRepeat
import dev.clawseed.demo.scheduled.AlarmSchedule
import dev.clawseed.sdk.android.ClawSeedAndroid
import dev.clawseed.sdk.android.ChatAccumulator
import dev.clawseed.sdk.android.ChatSessionStore
import dev.clawseed.sdk.core.ClawSeedSession
import dev.clawseed.sdk.core.model.ConnectionState
import dev.clawseed.sdk.core.model.ChatEvent
import dev.clawseed.sdk.core.model.PendingPrompt
import dev.clawseed.sdk.core.model.SendMode
import dev.clawseed.sdk.core.model.ContentBlock
import dev.clawseed.sdk.core.model.PersonaInfo
import dev.clawseed.sdk.core.model.SessionMessage
import dev.clawseed.sdk.core.model.ToolPresentation
import dev.clawseed.sdk.core.model.parseToolPresentation
import dev.clawseed.sdk.core.tool.ToolResult
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.Job
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.async
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.int
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.contentOrNull
import java.util.Locale

/** Stable UI key for the assistant reply that is still streaming in. */
const val STREAMING_ENTRY_ID = "__streaming__"

/**
 * Strip enrichment prefixes that the gateway adds for LLM prompt cache fidelity.
 * These are invisible to the end-user and should not appear in the chat UI:
 * - Timestamp prefix: [YYYY-MM-DD HH:MM:SS TZ]
 * - Memory context block: [Memory context]...\n[/Memory context]\n\n
 * - Context snapshot block: [Context]...\n[/Context]\n\n
 * - Context update block: [Context update]...\n[/Context update]\n\n
 */
fun stripEnrichmentPrefixes(content: String): String {
    // Multi-line enrichment blocks; [\s\S] is used instead of `.`.
    val memoryContext = Regex("^\\[Memory context\\]\\r?\\n[\\s\\S]*?\\r?\\n\\[/Memory context\\]\\r?\\n\\r?\\n")
    val contextSnapshot = Regex("^\\[Context\\]\\r?\\n[\\s\\S]*?\\r?\\n\\[/Context\\]\\r?\\n\\r?\\n")
    val contextUpdate = Regex("^\\[Context update\\]\\r?\\n[\\s\\S]*?\\r?\\n\\[/Context update\\]\\r?\\n\\r?\\n")
    // Provider-only tool-result image projection; never persisted, stripped defensively.
    val toolResultImages = Regex("^\\[Tool result images\\]\\r?\\n[\\s\\S]*?\\r?\\n\\[/Tool result images\\](?:\\r?\\n\\r?\\n)?")
    // Strip timestamp prefix: [YYYY-MM-DD HH:MM:SS TZ]
    val timestamp = Regex("^\\[\\d{4}-\\d{2}-\\d{2} \\d{2}:\\d{2}:\\d{2} [^\\]]+\\]\\s*")
    fun stripPass(input: String): String {
        // The gateway emits blocks in any order before the timestamp, but accept any
        // combination so older or future persisted content is also cleaned up.
        var result = input
        while (true) {
            val stripped = result
                .replace(timestamp, "")
                .replace(memoryContext, "")
                .replace(contextSnapshot, "")
                .replace(contextUpdate, "")
                .replace(toolResultImages, "")
            if (stripped == result) return result
            result = stripped
        }
    }
    var result = stripPass(content)
    // Older builds could persist the tail of an enrichment block when a failed
    // turn was regenerated with malformed prefixes. Recover the real user text
    // after the last stale closing delimiter.
    val staleClosing = Regex("\\r?\\n\\[/Context(?: update)?\\]\\r?\\n\\r?\\n|\\r?\\n\\[/Memory context\\]\\r?\\n\\r?\\n")
    while (true) {
        val last = staleClosing.findAll(result).lastOrNull() ?: break
        val tail = stripPass(result.substring(last.range.last + 1))
        if (tail == result) break
        result = tail
    }
    return result
}

internal fun normalizeSessionTitle(value: String): String? = value.trim().takeIf { it.isNotEmpty() }

data class AuthPrompt(
    val providerPackageName: String,
    val hint: String,
    val authorizeIntent: String?,
    val resolution: PendingIntent?,
    val requestId: String?,
    val errorCode: String,
)

data class ChatUiState(
    val showDebugInfo: Boolean = false,
    val imageModelSupport: String = "unknown",
    val mediaV2: Boolean = false,
    val modelRoutingSupported: Boolean = false,
    /** Session-level model override chosen in the chat model picker; null = gateway default. */
    val currentProvider: String? = null,
    val currentModel: String? = null,
    val messages: List<ChatEntry> = emptyList(),
    /** Current todo list folded from the conversation timeline. */
    val todos: List<TodoItem>? = null,
    val streamingContent: String = "",
    val thinkingContent: String = "",
    val turnState: TurnState = TurnState.IDLE,
    val isGenerating: Boolean = false,
    val connState: ConnectionState = ConnectionState.DISCONNECTED,
    val sessionName: String? = null,
    val currentSessionId: String? = null,
    val error: String? = null,
    val isRenamingSession: Boolean = false,
    val renameError: String? = null,
    val authPrompt: AuthPrompt? = null,
    val pendingQuestion: ChatEvent.AskUserRequested? = null,
    val questionSubmitting: Boolean = false,
    /** Pending tool permission card for the active session. */
    val pendingApproval: ChatEvent.ApprovalRequested? = null,
    /** Prompts waiting in the server inbox (steering/queued) or failed local sends. */
    val pendingPrompts: List<PendingPrompt> = emptyList(),
    /** Whether this conversation auto-allows future tool approvals. */
    val approvalAutoApprove: Boolean = false,
    val speechOutputEnabled: Boolean = false,
    val isSpeaking: Boolean = false,
    val speakingMessageId: String? = null,
    /** Persona bound to the active session (from session_start echo). Null = default. */
    val currentPersona: String? = null,
    /** Provider context window reported at session_start; null hides context pressure. */
    val contextWindowTokens: Int? = null,
    val personaVisuals: Map<String, PersonaInfo> = emptyMap(),
    /** Workspace bound to the active session (from session_start echo).
     *  Null on gateways without multi-workspace support. */
    val currentWorkspaceId: String? = null,
    val currentWorkspaceTitle: String? = null,
    val currentWorkspaceCwd: String? = null,
)

private fun ChatUiState.withMessages(messages: List<ChatEntry>): ChatUiState =
    copy(messages = messages, todos = foldTodos(messages))

/**
 * Per-session state kept alive in the background pool.
 * When the user switches away, the accumulator keeps collecting
 * events so that switching back shows the completed response.
 */
internal data class SessionSlot(
    val session: ClawSeedSession,
    val accumulator: ChatAccumulator,
    var history: List<ChatEntry> = emptyList(),
    var lifetimeJob: Job? = null,
    var pendingQuestion: ChatEvent.AskUserRequested? = null,
    var questionSubmitting: Boolean = false,
    var pendingApproval: ChatEvent.ApprovalRequested? = null,
    var pendingPrompts: List<PendingPrompt> = emptyList(),
    var approvalAutoApprove: Boolean = false,
    val onGenerationStateChanged: (Boolean) -> Unit = {},
    val storeHandle: ChatSessionStore.SessionHandle? = null,
) {
    fun close() {
        lifetimeJob?.cancel()
        // The app-level store owns event collection when attached; only legacy
        // standalone slots stop their accumulator here.
        if (storeHandle == null) accumulator.stop()
    }

    fun messages(): List<ChatEntry> = history + mapAccumulatedToEntries(accumulator.messages.value, generating = accumulator.isGenerating.value).first

    fun sendMessage(content: String, debug: Boolean = false, expectedSessionId: String? = null, media: List<dev.clawseed.sdk.core.model.MediaRef> = emptyList(), runId: String? = null, mode: SendMode = SendMode.NOW): Boolean {
        val handle = storeHandle
        if (handle != null) {
            return handle.sendMessage(
                session = session,
                content = content,
                debug = debug,
                media = media,
                runId = runId,
                expectedSessionId = expectedSessionId,
                mode = mode,
            )
        }
        if ((content.isBlank() && media.isEmpty()) || accumulator.isGenerating.value || session.connectionState.value != ConnectionState.CONNECTED) return false
        if (expectedSessionId != null && session.sessionInfo.value?.sessionId != expectedSessionId) return false
        accumulator.addUserMessage(content, media)
        // Mark the turn before writing to the WebSocket. If the Activity goes to
        // the background immediately after sendMessage(), the foreground service
        // must already know that it has work to keep alive.
        onGenerationStateChanged(true)
        return runCatching {
            if (runId != null) {
                session.sendMessageWithRunId(content, runId, debug)
            } else {
                session.sendMessage(content, debug, mediaIds = media.map { it.mediaId })
            }
        }
            .onFailure {
                onGenerationStateChanged(false)
                accumulator.failTurn(it.message ?: "Failed to send message")
            }
            .isSuccess
    }

    fun regenerate(debug: Boolean = false) {
        val handle = storeHandle
        if (handle != null) {
            handle.regenerate(session, debug)
            return
        }
        if (accumulator.isGenerating.value || session.connectionState.value != ConnectionState.CONNECTED) return
        prepareRegenerate()
        // Register generation before writing to the socket for the same reason
        // as sendMessage: locking the screen right after regenerate must keep
        // the service awake while the turn runs.
        onGenerationStateChanged(true)
        runCatching { session.regenerate(debug) }
            .onFailure {
                onGenerationStateChanged(false)
                accumulator.failTurn(it.message ?: "Failed to regenerate response")
            }
    }

    fun prepareRegenerate() {
        if (accumulator.messages.value.none { it is dev.clawseed.sdk.android.AccumulatedMessage.User }) {
            val lastUser = history.indexOfLast { it is ChatEntry.UserMessage }
            if (lastUser >= 0) history = history.take(lastUser + 1)
        }
        accumulator.prepareRegenerate()
    }
}

    /**
     * Maps accumulated messages to ChatEntry list, merging ToolCall + ToolResult
     * into grouped ToolInvocations entries. Returns entries and collected error messages.
     */
    private fun mapAccumulatedToEntries(
        accumulated: List<dev.clawseed.sdk.android.AccumulatedMessage>,
        stripEnrichment: Boolean = false,
        generating: Boolean = false,
    ): Pair<List<ChatEntry>, List<String>> {
        val errors = mutableListOf<String>()

        // Build a lookup of callId → ToolResult data for merging
        val resultMap = accumulated
            .filterIsInstance<dev.clawseed.sdk.android.AccumulatedMessage.ToolResult>()
            .associateBy { it.callId }

        // Presentations belong to the completed assistant turn, not to the
        // diagnostic tool-call row. Collect them as tool results arrive and
        // attach them to the next assistant message flushed for this turn.
        val pendingPresentationBlocks = mutableListOf<dev.clawseed.sdk.core.model.ContentBlock>()
        val intermediate = mutableListOf<Any>()
        val lastUser = accumulated.indexOfLast { it is dev.clawseed.sdk.android.AccumulatedMessage.User }
        for ((index, msg) in accumulated.withIndex()) {
            when (msg) {
                is dev.clawseed.sdk.android.AccumulatedMessage.User -> {
                    // A user boundary must never inherit media from an
                    // interrupted or failed preceding turn.
                    pendingPresentationBlocks.clear()
                    intermediate.add(ChatEntry.UserMessage(
                        id = msg.id,
                        timestamp = msg.timestamp,
                        content = if (stripEnrichment) stripEnrichmentPrefixes(msg.content) else msg.content,
                        media = msg.media,
                    ))
                }
                is dev.clawseed.sdk.android.AccumulatedMessage.Assistant -> {
                    val presentation = pendingPresentationBlocks
                        .takeIf { it.isNotEmpty() }
                        ?.let { ToolPresentation(version = 1, blocks = it.toList()) }
                    pendingPresentationBlocks.clear()
                    intermediate.add(ChatEntry.AssistantMessage(
                        id = msg.id,
                        timestamp = msg.timestamp,
                        content = msg.content,
                        presentation = presentation,
                        metrics = msg.metrics,
                        estimatedTokens = msg.estimatedTokens,
                        estimatedToolTokens = msg.estimatedToolTokens,
                    ))
                }
                is dev.clawseed.sdk.android.AccumulatedMessage.ToolCall -> {
                    val result = resultMap[msg.callId]
                    intermediate.add(ToolCallInfo(
                        toolCallId = msg.callId,
                        toolName = msg.name,
                        toolArgs = msg.args,
                        toolResult = result?.output,
                        toolSuccess = result?.success,
                        running = generating && index > lastUser && result == null,
                        presentation = result?.presentation?.searchResultsOnly(),
                    ))
                }
                is dev.clawseed.sdk.android.AccumulatedMessage.ToolResult -> {
                    msg.presentation?.assistantPresentation()?.blocks?.let(pendingPresentationBlocks::addAll)
                }
                is dev.clawseed.sdk.android.AccumulatedMessage.Thinking -> intermediate.add(ChatEntry.Thinking(
                    active = msg.active,
                    id = msg.id,
                    timestamp = msg.timestamp,
                    content = msg.content,
                ))
                is dev.clawseed.sdk.android.AccumulatedMessage.System -> intermediate.add(ChatEntry.SystemMessage(
                    id = msg.id,
                    timestamp = msg.timestamp,
                    content = msg.content,
                ))
                is dev.clawseed.sdk.android.AccumulatedMessage.Debug -> intermediate.add(ChatEntry.DebugInfo(
                    id = msg.id,
                    timestamp = msg.timestamp,
                    messagesJson = msg.messagesJson,
                    estimatedTokens = msg.estimatedTokens,
                    toolsJson = msg.toolsJson,
                    estimatedToolTokens = msg.estimatedToolTokens,
                ))
                is dev.clawseed.sdk.android.AccumulatedMessage.ContextCompaction -> intermediate.add(ChatEntry.ContextCompactionStatus(
                    id = msg.id,
                    timestamp = msg.timestamp,
                    beforeTokens = msg.beforeTokens,
                    sourceTokens = msg.sourceTokens,
                    completedChunks = msg.completedChunks,
                    totalChunks = msg.totalChunks,
                    stage = msg.stage,
                    afterTokens = msg.afterTokens,
                    summaryTokens = msg.summaryTokens,
                    error = msg.error,
                ))
                is dev.clawseed.sdk.android.AccumulatedMessage.Error -> {
                    errors.add(msg.message)
                }
            }
        }

        if (pendingPresentationBlocks.isNotEmpty()) {
            val last = accumulated.lastOrNull()
            intermediate.add(ChatEntry.AssistantMessage(
                id = "presentation-${last?.id ?: "turn"}",
                timestamp = last?.timestamp ?: System.currentTimeMillis(),
                content = "",
                presentation = ToolPresentation(version = 1, blocks = pendingPresentationBlocks.toList()),
            ))
            pendingPresentationBlocks.clear()
        }

        // Group consecutive ToolCallInfo items into ChatEntry.ToolInvocations
        val entries = collapseCompletedTurnActivities(groupToolCalls(intermediate))
        return Pair(entries, errors)
    }

    /**
     * Scans a mixed list of ChatEntry and ToolCallInfo items, grouping consecutive
     * ToolCallInfo items into ChatEntry.ToolInvocations entries.
     */
    private fun groupToolCalls(items: List<Any>): List<ChatEntry> {
        val result = mutableListOf<ChatEntry>()
        var pendingTools = mutableListOf<ToolCallInfo>()
        var pendingStartIndex = -1

        fun flushPendingTools() {
            if (pendingTools.isEmpty()) return
            result.add(ChatEntry.ToolInvocations(
                id = toolGroupId(pendingStartIndex, pendingTools),
                timestamp = System.currentTimeMillis(),
                invocations = pendingTools.toList(),
            ))
            pendingTools = mutableListOf()
            pendingStartIndex = -1
        }

        for ((index, item) in items.withIndex()) {
            if (item is ToolCallInfo) {
                if (pendingTools.isEmpty()) {
                    pendingStartIndex = index
                }
                pendingTools.add(item)
            } else {
                flushPendingTools()
                result.add(item as ChatEntry)
            }
        }
        flushPendingTools()
        return result
    }

    /**
     * Keeps completed-turn activity compact while preserving the original
     * thinking/tool ordering for expansion. An active turn has no final
     * assistant entry yet, so its nodes remain individually visible.
     */
    private fun collapseCompletedTurnActivities(entries: List<ChatEntry>): List<ChatEntry> {
        val result = mutableListOf<ChatEntry>()
        val activities = mutableListOf<ChatEntry>()

        fun flushActivities() {
            if (activities.isEmpty()) return
            result += activities
            activities.clear()
        }

        /** Folds the pending activities into one row and reports what they changed. */
        fun collapseActivitiesBefore(assistant: ChatEntry.AssistantMessage): Pair<Int, List<FileChange>> {
            val toolCalls = activities
                .filterIsInstance<ChatEntry.ToolInvocations>()
                .flatMap { it.invocations }
            val files = fileChangesOf(toolCalls)
            if (activities.isNotEmpty()) {
                result += ChatEntry.TurnActivity(
                    id = "turn-activity-${assistant.id}",
                    timestamp = activities.first().timestamp,
                    activities = activities.toList(),
                    toolCount = toolCalls.size,
                )
                activities.clear()
            }
            return toolCalls.size to files
        }

        for (entry in entries) {
            when (entry) {
                is ChatEntry.UserMessage -> {
                    flushActivities()
                    result += entry
                }
                is ChatEntry.Thinking, is ChatEntry.ToolInvocations -> activities += entry
                is ChatEntry.AssistantMessage -> {
                    if (!entry.isStreaming) {
                        val (toolCount, files) = collapseActivitiesBefore(entry)
                        result += if (toolCount > 0) entry.copy(stepCount = toolCount) else entry
                        // The change card stays outside the fold, after the answer.
                        if (files.isNotEmpty()) {
                            result += ChatEntry.ChangedFiles(
                                id = "changed-${entry.id}",
                                timestamp = entry.timestamp,
                                files = files,
                            )
                        }
                    } else {
                        flushActivities()
                        result += entry
                    }
                }
                else -> {
                    flushActivities()
                    result += entry
                }
            }
        }
        flushActivities()
        return result
    }

private fun toolGroupId(startIndex: Int, tools: List<ToolCallInfo>): String {
    val first = tools.first()
    val suffix = first.toolCallId.ifBlank { first.toolName }.hashCode().toUInt().toString(16)
    return "tools-$startIndex-$suffix"
}

private fun jsonText(value: JsonElement?): String? = when (value) {
    is JsonPrimitive -> value.contentOrNull
    null -> null
    else -> value.toString()
}

private fun ToolPresentation.searchResultsOnly(): ToolPresentation? {
    val searchBlocks = blocks.filterIsInstance<ContentBlock.SearchResults>()
    return searchBlocks.takeIf { it.isNotEmpty() }?.let { ToolPresentation(version, it) }
}

private fun ToolPresentation.assistantPresentation(): ToolPresentation? {
    val remainingBlocks = blocks.filterNot { block ->
        // Older gateways emitted read-only profile search cards without a plan or operation.
        block is ContentBlock.SearchResults ||
            (block is ContentBlock.Profile && block.title == "User profile" &&
                block.planId == null && block.operationId == null)
    }
    return remainingBlocks.takeIf { it.isNotEmpty() }?.let { ToolPresentation(version, it) }
}

private fun jsonObjectOrNull(content: String?): JsonObject? {
    val trimmed = content?.trim().orEmpty()
    if (trimmed.isEmpty() || (!trimmed.startsWith("{") && !trimmed.startsWith("["))) return null
    return runCatching { Json.parseToJsonElement(trimmed).jsonObject }.getOrNull()
}

private fun toolCallInfoFromJson(value: JsonElement): ToolCallInfo? {
    val obj = value as? JsonObject ?: return null
    val function = obj["function"] as? JsonObject
    val name = jsonText(obj["name"] ?: function?.get("name")).orEmpty()
    if (name.isBlank()) return null
    val args = jsonText(
        obj["arguments"] ?: obj["args"] ?: function?.get("arguments") ?: function?.get("args"),
    ).orEmpty()
    return ToolCallInfo(
        toolCallId = jsonText(obj["id"] ?: obj["tool_call_id"]).orEmpty(),
        toolName = name,
        toolArgs = args,
    )
}

private fun toolResultInfoFromJson(value: JsonElement): ToolCallInfo? {
    val obj = value as? JsonObject ?: return null
    val output = jsonText(obj["content"] ?: obj["output"] ?: obj["result"]).orEmpty()
    return ToolCallInfo(
        toolCallId = jsonText(obj["tool_call_id"] ?: obj["id"]).orEmpty(),
        toolName = jsonText(obj["name"] ?: obj["tool_name"]).orEmpty(),
        toolArgs = "",
        toolResult = output,
        toolSuccess = obj["success"]?.jsonPrimitive?.contentOrNull?.toBooleanStrictOrNull(),
        presentation = parseToolPresentation(obj["presentation"])?.searchResultsOnly(),
    )
}

private fun appendStructuredAssistantPayload(
    intermediate: MutableList<Any>,
    payload: JsonObject,
    idPrefix: String,
    timestamp: Long,
) {
    val reasoning = jsonText(payload["reasoning_content"] ?: payload["reasoning"])
    if (!reasoning.isNullOrEmpty()) {
        intermediate += ChatEntry.Thinking("$idPrefix-think", timestamp, reasoning)
    }
    (payload["tool_calls"] as? JsonArray)?.forEach { call ->
        toolCallInfoFromJson(call)?.let { intermediate += it }
    }
    val text = jsonText(payload["text"] ?: payload["content"]).orEmpty()
    if (text.isNotEmpty()) {
        intermediate += ChatEntry.AssistantMessage("$idPrefix-assistant", timestamp, text)
    }
}

private fun appendPersistedTimeline(
    intermediate: MutableList<Any>,
    timeline: JsonElement,
    idPrefix: String,
    timestamp: Long,
) {
    val events = when (timeline) {
        is JsonArray -> timeline
        is JsonObject -> timeline["events"] as? JsonArray
        else -> null
    } ?: return
    events.forEachIndexed { index, event ->
        val obj = event as? JsonObject ?: return@forEachIndexed
        when (jsonText(obj["kind"])) {
            "thinking" -> jsonText(obj["content"])?.takeIf { it.isNotEmpty() }?.let {
                intermediate += ChatEntry.Thinking("$idPrefix-think-$index", timestamp, it)
            }
            "tool_call" -> {
                val name = jsonText(obj["name"]).orEmpty()
                if (name.isNotEmpty()) {
                    intermediate += ToolCallInfo(
                        toolCallId = jsonText(obj["id"]).orEmpty(),
                        toolName = name,
                        toolArgs = jsonText(obj["args"] ?: obj["arguments"]).orEmpty(),
                    )
                }
            }
            "tool_result" -> intermediate += ToolCallInfo(
                toolCallId = jsonText(obj["id"] ?: obj["tool_call_id"]).orEmpty(),
                toolName = jsonText(obj["name"]).orEmpty(),
                toolArgs = "",
                toolResult = jsonText(obj["output"] ?: obj["content"]).orEmpty(),
                toolSuccess = obj["success"]?.jsonPrimitive?.contentOrNull?.toBooleanStrictOrNull(),
                presentation = parseToolPresentation(obj["presentation"])?.searchResultsOnly(),
            )
        }
    }
}

private fun mergePersistedToolResults(items: List<Any>): List<Any> {
    val resultById = items
        .filterIsInstance<ToolCallInfo>()
        .filter { it.toolResult != null }
        .associateBy { it.toolCallId }
    if (resultById.isEmpty()) return items

    val firstCallIndex = items
        .mapIndexedNotNull { index, item ->
            (item as? ToolCallInfo)?.takeIf { it.toolResult == null }?.toolCallId?.let { it to index }
        }
        .toMap()
    val callIds = firstCallIndex.keys
    return items.mapIndexedNotNull { index, item ->
        if (item is ToolCallInfo && item.toolResult != null && item.toolCallId in callIds && firstCallIndex[item.toolCallId] != index) {
            null
        } else if (item !is ToolCallInfo || item.toolResult != null || item.toolCallId !in callIds) {
            item
        } else {
            resultById[item.toolCallId]?.let { result ->
                item.copy(
                    toolResult = result.toolResult,
                    toolSuccess = result.toolSuccess,
                    presentation = result.presentation,
                )
            } ?: item
        }
    }
}

/** Converts both structured history records and legacy role/content records into the chat timeline. */
internal fun mapPersistedSessionMessages(messages: List<SessionMessage>): List<ChatEntry> {
    val intermediate = mutableListOf<Any>()
    for ((idx, msg) in messages.withIndex()) {
        val timestamp = System.currentTimeMillis()
        when (msg.type) {
            "chat" -> when (msg.role) {
                "user" -> intermediate += ChatEntry.UserMessage(
                    id = "hist-$idx",
                    timestamp = timestamp,
                    content = stripEnrichmentPrefixes(msg.content.orEmpty()),
                    media = msg.media,
                )
                "assistant" -> {
                    val persistedTimeline = msg.timeline
                    if (persistedTimeline != null) {
                        appendPersistedTimeline(intermediate, persistedTimeline, "hist-$idx", timestamp)
                        intermediate += ChatEntry.AssistantMessage(
                            id = "hist-$idx",
                            timestamp = timestamp,
                            content = msg.content.orEmpty(),
                            presentation = parseToolPresentation(msg.presentation)?.assistantPresentation(),
                            metrics = msg.metrics,
                        )
                        continue
                    }
                    val payload = jsonObjectOrNull(msg.content)
                    val hasStructuredActivity = payload != null &&
                        (payload.containsKey("tool_calls") || payload.containsKey("reasoning_content") || payload.containsKey("reasoning"))
                    val legacyToolName = msg.toolName
                    if (!hasStructuredActivity && legacyToolName != null) {
                        intermediate += ToolCallInfo(
                            toolCallId = "legacy-$idx",
                            toolName = legacyToolName,
                            toolArgs = msg.toolArgs.orEmpty(),
                            toolResult = msg.toolResult,
                            toolSuccess = msg.success,
                            presentation = parseToolPresentation(msg.presentation)?.searchResultsOnly(),
                        )
                    }
                    if (hasStructuredActivity) {
                        appendStructuredAssistantPayload(intermediate, checkNotNull(payload), "hist-$idx", timestamp)
                    } else {
                        intermediate += ChatEntry.AssistantMessage(
                            id = "hist-$idx",
                            timestamp = timestamp,
                            content = msg.content.orEmpty(),
                            presentation = parseToolPresentation(msg.presentation)?.assistantPresentation(),
                            metrics = msg.metrics,
                        )
                    }
                }
                "tool" -> {
                    jsonObjectOrNull(msg.content)?.let { payload ->
                        toolResultInfoFromJson(payload)?.let { intermediate += it }
                    }
                }
            }
            "assistant_tool_calls" -> {
                val payload = (msg.data as? JsonObject) ?: jsonObjectOrNull(msg.content)
                if (payload != null) appendStructuredAssistantPayload(intermediate, payload, "hist-$idx", timestamp)
            }
            "tool_results" -> {
                val values = (msg.data as? kotlinx.serialization.json.JsonArray)
                    ?: runCatching { Json.parseToJsonElement(msg.content.orEmpty()).jsonArray }.getOrNull()
                values?.forEach { value -> toolResultInfoFromJson(value)?.let { intermediate += it } }
            }
            else -> {
                // Older gateways omitted the type or used an unknown type while
                // retaining the role/content payload.
                when (msg.role) {
                    "user" -> intermediate += ChatEntry.UserMessage("hist-$idx", timestamp, stripEnrichmentPrefixes(msg.content.orEmpty()), media = msg.media)
                    "assistant" -> intermediate += ChatEntry.AssistantMessage("hist-$idx", timestamp, msg.content.orEmpty(), presentation = parseToolPresentation(msg.presentation)?.assistantPresentation(), metrics = msg.metrics)
                }
            }
        }
    }
    return collapseCompletedTurnActivities(groupToolCalls(mergePersistedToolResults(intermediate)))
}

class ChatViewModel(application: Application, private val savedStateHandle: SavedStateHandle) : AndroidViewModel(application) {

    private val _uiState = MutableStateFlow(ChatUiState())
    val uiState: StateFlow<ChatUiState> = _uiState.asStateFlow()
    private val draftStore = ChatDrafts(savedStateHandle)
    val drafts = draftStore.drafts

    fun updateDraft(key: String, text: String) {
        draftStore.update(key, text)
    }

    private val fileStore = ChatFileAttachments(application)
    internal val fileDrafts = fileStore.entries
    internal val fileDraftsReady = fileStore.ready

    /** Streams a staged document to the session media endpoint (plan §12). */
    private fun fileUploader(target: ImageDraftTarget): suspend (java.io.File, ChatFileDraft) -> dev.clawseed.sdk.core.model.MediaRef = { file, draft ->
        val limit = currentSlot?.session?.sessionInfo?.value?.mediaMaxBytes
            ?.limitFor(dev.clawseed.sdk.core.model.MediaKinds.DOCUMENT) ?: (200L * 1024 * 1024)
        withContext(Dispatchers.IO) {
            file.inputStream().use { input ->
                target.gateway.uploadMediaStream(target.sessionId, input, draft.name, draft.mime, limit).getOrThrow()
            }
        }
    }

    internal fun addFiles(target: ImageDraftTarget, uris: List<android.net.Uri>) {
        if (imageDraftTarget()?.key != target.key || !imageOperations.add(target.key)) return
        viewModelScope.launch {
            try {
                check(mediaV2Enabled(target.sessionId)) { "当前 Gateway 不支持媒体上传，请升级 Gateway" }
                check(fileDrafts.value[target.key].orEmpty().count { !it.sent } + uris.size <= 4) { "每条消息最多 4 个文件" }
                val upload = fileUploader(target)
                for (uri in uris) fileStore.import(target.key, uri, upload = upload)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                _uiState.value = _uiState.value.copy(error = error.message)
            } finally { imageOperations.remove(target.key) }
        }
    }

    internal fun changeFile(target: ImageDraftTarget, id: String, retry: Boolean) {
        if (!imageOperations.add(target.key)) return
        viewModelScope.launch {
            try { if (retry) fileStore.retry(target.key, id, fileUploader(target)) else fileStore.remove(target.key, id) }
            catch (error: Exception) {
                if (error is CancellationException) throw error
                _uiState.value = _uiState.value.copy(error = error.message)
            } finally { imageOperations.remove(target.key) }
        }
    }

    private val sharedInbox = dev.clawseed.demo.sharing.SharedInbox(application)
    private val checkedShares = mutableSetOf<String>()

    internal fun importSharedDraft(target: ImageDraftTarget) {
        if (target.key in checkedShares || !imageOperations.add(target.key)) return
        viewModelScope.launch {
            try {
                val received = sharedInbox.load(target.sessionId)
                if (received == null || received.imported) {
                    checkedShares += target.key
                    return@launch
                }
                val bundle = sharedInbox.bind(target.sessionId, target.key)
                check(bundle.items.none { it.image } || canPickImages()) { "当前网关不支持图片，分享副本已保存，请切换配置后重试" }
                check(bundle.items.none { !it.image } || currentSlot?.session?.sessionInfo?.value?.mediaV2 == true) { "当前网关不支持文件，分享副本已保存，请升级后重试" }
                val staged = mutableListOf<ChatImageDraft>()
                for (item in bundle.items) {
                    val uri = android.net.Uri.fromFile(sharedInbox.file(bundle, item))
                    if (item.image) {
                        val existing = imageDrafts.value[target.key].orEmpty().find { it.id == item.id }
                        if (existing != null) {
                            if (existing.mediaRef == null) staged += existing
                        } else {
                            check(imageDrafts.value[target.key].orEmpty().size < 4) { "每条消息最多 4 张图片" }
                            val draft = imageDraftStore.stageImage(uri, item.id)
                            imageDraftStore.transform(target.key) { it + draft }
                            staged += draft
                        }
                    } else {
                        val id = "file_" + item.id.replace("-", "")
                        val upload = fileUploader(target)
                        if (fileDrafts.value[target.key].orEmpty().any { it.id == id } && !fileStore.hasOriginal(id)) fileStore.retry(target.key, id, upload)
                        else fileStore.import(target.key, uri, id, upload)
                        check(fileStore.hasOriginal(id)) { "文件副本保存失败，请释放存储空间后重新打开会话" }
                    }
                }
                if (bundle.text.isNotBlank() && imageDraftStore.savedText(target.key).isBlank() && drafts.value[target.sessionId].isNullOrBlank()) {
                    imageDraftStore.saveText(target.key, bundle.text)
                    draftStore.update(target.sessionId, bundle.text)
                }
                sharedInbox.complete(bundle.id)
                checkedShares += target.key
                if (bundle.warnings.isNotEmpty() && imageDraftTarget()?.key == target.key) {
                    _uiState.value = _uiState.value.copy(error = bundle.warnings.joinToString("\n"))
                }
                for (draft in staged) uploadDraft(target, draft)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (imageDraftTarget()?.key == target.key) _uiState.value = _uiState.value.copy(error = error.message ?: "分享导入失败，副本已保留，请重新打开会话重试")
            } finally { imageOperations.remove(target.key) }
        }
    }

    private val imageDraftStore = ChatImageDrafts(application)
    internal val imageDrafts = imageDraftStore.drafts
    internal val imageDraftsReady = imageDraftStore.ready
    private val imageOperations = mutableSetOf<String>()
    /** Serializes staging/removal so rapid recent-thumbnail taps stay consistent. */
    private val imageDraftMutex = Mutex()
    private val activeImageUploads = mutableSetOf<String>()

    internal fun canPickImages(): Boolean =
        currentSlot?.session?.sessionInfo?.value?.let { it.mediaV2 && it.imageModelSupport == "supported" } == true

    internal fun imageDraftTarget(): ImageDraftTarget? {
        val session = currentSlot?.session ?: return null
        val id = session.sessionInfo.value?.sessionId ?: return null
        return ImageDraftTarget(ChatImageDrafts.key(session.gateway, id), id, session.gateway)
    }

    internal fun imageDraftText(key: String): String =
        if (imageDrafts.value[key].orEmpty().any { it.awaitingReply } || fileDrafts.value[key].orEmpty().any { it.awaitingReply }) ""
        else imageDraftStore.savedText(key)

    internal fun imageDraftFile(id: String) = imageDraftStore.file(id)

    internal fun removeImage(target: ImageDraftTarget, id: String) {
        viewModelScope.launch {
            try {
                imageDraftMutex.withLock { imageDraftStore.remove(target.key, id) }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                _uiState.value = _uiState.value.copy(error = error.message)
            }
        }
    }

    internal fun addImages(target: ImageDraftTarget, uris: List<android.net.Uri>, onComplete: () -> Unit = {}) {
        if (!canPickImages() || imageDraftTarget()?.key != target.key) {
            onComplete()
            return
        }
        viewModelScope.launch {
            val staged = mutableListOf<ChatImageDraft>()
            try {
                imageDraftMutex.withLock {
                    check(imageDrafts.value[target.key].orEmpty().size + uris.size <= 4) { "每条消息最多选择 4 张图片" }
                    for (uri in uris) {
                        try {
                            val image = imageDraftStore.stageImage(uri)
                            imageDraftStore.transform(target.key) { it + image }
                            staged += image
                        } catch (error: Exception) {
                            if (error is CancellationException) throw error
                            _uiState.value = _uiState.value.copy(error = error.message ?: "图片读取失败")
                        }
                    }
                }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                _uiState.value = _uiState.value.copy(error = error.message ?: "图片处理失败")
            } finally { onComplete() }
            // Publish every local preview before processing or uploading any image.
            staged.forEach { launchImageUpload(target, it) }
        }
    }

    /** Adds a recent thumbnail to the draft, or removes it when already staged. */
    internal fun toggleRecentImage(target: ImageDraftTarget, uri: android.net.Uri) {
        if (!canPickImages() || imageDraftTarget()?.key != target.key) return
        viewModelScope.launch {
            val staged = try {
                imageDraftMutex.withLock {
                    val current = imageDrafts.value[target.key].orEmpty().filterNot { it.awaitingReply }
                    val source = uri.toString()
                    val existing = current.firstOrNull { it.sourceUri == source }
                    if (existing != null) {
                        imageDraftStore.remove(target.key, existing.id)
                        null
                    } else {
                        check(current.size < 4) { "每条消息最多选择 4 张图片" }
                        val image = imageDraftStore.stageImage(uri)
                        imageDraftStore.transform(target.key) { it + image }
                        image
                    }
                }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                _uiState.value = _uiState.value.copy(error = error.message ?: "图片处理失败")
                null
            }
            staged?.let { launchImageUpload(target, it) }
        }
    }

    internal fun retryImage(target: ImageDraftTarget, id: String) {
        val image = imageDrafts.value[target.key].orEmpty().find { it.id == id } ?: return
        if (image.preparing || image.uploading) return
        launchImageUpload(target, image)
    }

    private fun launchImageUpload(target: ImageDraftTarget, image: ChatImageDraft) {
        if (!activeImageUploads.add(image.id)) return
        viewModelScope.launch {
            try { uploadDraft(target, image) }
            catch (error: Exception) {
                if (error is CancellationException) throw error
                _uiState.value = _uiState.value.copy(error = error.message)
            } finally { activeImageUploads.remove(image.id) }
        }
    }

    private suspend fun uploadDraft(target: ImageDraftTarget, image: ChatImageDraft) {
        var prepared = image
        try {
            if (imageDraftStore.needsPreparation(image.id)) {
                imageDraftStore.replace(target.key, image.copy(preparing = true, error = null))
                prepared = imageDraftStore.prepareImage(image)
            }
            imageDraftStore.replace(target.key, prepared.copy(preparing = false, uploading = true, error = null))
            val file = withContext(Dispatchers.IO) { imageDraftStore.file(image.id) }
            val info = currentSlot?.session?.sessionInfo?.value
            check(info != null && info.mediaV2) { "当前 Gateway 不支持媒体上传，请升级 Gateway" }
            // Stream the prepared bytes so a large image never sits in memory twice.
            val mime = if (file.extension == "jpg") "image/jpeg" else "image/png"
            val limit = info.mediaMaxBytes?.limitFor(dev.clawseed.sdk.core.model.MediaKinds.IMAGE)
                ?: (5L * 1024 * 1024)
            val ref = withContext(Dispatchers.IO) {
                file.inputStream().use { input ->
                    target.gateway.uploadMediaStream(target.sessionId, input, file.name, mime, limit).getOrThrow()
                }
            }
            imageDraftStore.replace(target.key, prepared.copy(mediaRef = ref, preparing = false, uploading = false, error = null))
        } catch (error: Exception) {
            if (error is kotlinx.coroutines.CancellationException) throw error
            imageDraftStore.replace(target.key, prepared.copy(preparing = false, uploading = false, error = error.message ?: "图片处理或上传失败"))
        }
    }

    internal fun sendImageDraft(content: String, target: ImageDraftTarget): Boolean {
        val slot = currentSlot ?: return false
        if (imageDraftTarget()?.key != target.key || target.key in imageOperations) return false
        val images = imageDrafts.value[target.key].orEmpty().filterNot { it.awaitingReply }
        val fileDrafts = fileDrafts.value[target.key].orEmpty().filter { !it.sent && !it.awaitingReply }
        if (images.isEmpty() && fileDrafts.isEmpty()) return sendMessage(content, target.sessionId)
        if (fileDrafts.any { it.status != "ready" }) return false
        if (images.any { it.preparing || it.uploading || it.mediaRef == null || it.error != null }) return false
        if (!imageOperations.add(target.key)) return false
        viewModelScope.launch {
            try {
                // Preserve crash recovery before sending, without blocking keyboard dismissal.
                imageDraftStore.saveText(target.key, content)
                if (currentSlot !== slot || imageDraftTarget()?.key != target.key) return@launch
                val fileMedia = fileStore.mediaRefs(target.key)
                val fileIds = fileDrafts.map { it.id }.toSet()
                fileStore.markSending(target.key, fileIds)
                kotlinx.coroutines.coroutineScope {
                    // Subscribe before sending so a very fast response cannot be missed.
                    val response = async(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) {
                        slot.session.events.first {
                            it is dev.clawseed.sdk.core.model.ChatEvent.Done ||
                                it is dev.clawseed.sdk.core.model.ChatEvent.Error ||
                                it is dev.clawseed.sdk.core.model.ChatEvent.Aborted
                        }
                    }
                    val disconnected = async(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) {
                        slot.session.connectionState.first { it == ConnectionState.DISCONNECTED }
                        dev.clawseed.sdk.core.model.ChatEvent.Error(
                            getApplication<Application>().getString(R.string.chat_connection_interrupted),
                        )
                    }
                    if (!slot.sendMessage(content, debugEnabled, target.sessionId, media = images.mapNotNull { it.mediaRef } + fileMedia)) {
                        response.cancel()
                        disconnected.cancel()
                        fileStore.finish(target.key, fileIds, false)
                        return@coroutineScope
                    }
                    val ids = images.map { it.id }.toSet()
                    imageDraftStore.transform(target.key) { current ->
                        current.map { if (it.id in ids) it.copy(awaitingReply = true) else it }
                    }
                    if (drafts.value[target.sessionId] == content) draftStore.update(target.sessionId, "")
                    val event = kotlinx.coroutines.selects.select<dev.clawseed.sdk.core.model.ChatEvent> {
                        response.onAwait { it }
                        disconnected.onAwait { it }
                    }
                    response.cancel()
                    disconnected.cancel()
                    fileStore.finish(target.key, fileIds, event is dev.clawseed.sdk.core.model.ChatEvent.Done)
                    when (event) {
                        is dev.clawseed.sdk.core.model.ChatEvent.Done -> imageDraftStore.removeAll(target.key, ids)
                        else -> imageDraftStore.transform(target.key) { current ->
                            current.map {
                                if (it.id in ids) it.copy(
                                    awaitingReply = false,
                                    error = (event as? dev.clawseed.sdk.core.model.ChatEvent.Error)?.message,
                                ) else it
                            }
                        }
                    }
                }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                fileStore.finish(target.key, fileDrafts.map { it.id }.toSet(), false)
                _uiState.value = _uiState.value.copy(error = error.message ?: "附件发送失败")
            } finally {
                imageOperations.remove(target.key)
            }
        }
        return true
    }

    internal fun mediaGateway(id: String?): dev.clawseed.sdk.core.client.GatewayClient? {
        val session = currentSlot?.session ?: return null
        if (id == null || session.sessionInfo.value?.sessionId != id) return null
        return session.gateway
    }

    /** The live session handle for the media album, guarded like [mediaGateway]. */
    internal fun mediaSession(id: String?): dev.clawseed.sdk.core.ClawSeedSession? {
        val session = currentSlot?.session ?: return null
        if (id == null || session.sessionInfo.value?.sessionId != id) return null
        return session
    }

    /** Whether the active session's gateway advertised media v2 at session start. */
    internal fun mediaV2Enabled(id: String?): Boolean = mediaSession(id)?.sessionInfo?.value?.mediaV2 == true

    private val localStore = LocalStore(application)
    private var debugEnabled = false
    private var currentSlot: SessionSlot? = null
    private var migrateNewDraft = false
    private val sessionSwitchVersions = SessionSwitchVersionGate()

    /** Speech output engine. Lives for the ViewModel lifetime; released in onCleared. */
    val tts = TtsController(application)

    // ── Speech playback state ──
    // Enabled speech follows the streaming draft as it is generated (see updateStreamingSpeech),
    // then hands off to the authoritative finalized message so a tool-use turn that rewrites the
    // draft is still read in full without replaying what was already spoken.
    // ttsLastSpokenMsgId dedupes so a message is spoken once even if the messages flow re-emits;
    // it's also used as a baseline when switching into a session so pre-existing messages aren't
    // spoken on arrival.
    private var ttsLastSpokenMsgId: String? = null

    // ── Streaming speech state ──
    private val streamingSpeechExtractor = StreamingSpeakableExtractor()
    private var streamingSpeechStream: TtsController.SpeechStream? = null
    private val streamedRawText = StringBuilder()
    private var lastStreamingText = ""
    /** Set when the gateway cleared the draft (chunk_reset); the next draft starts a new stream. */
    private var streamingDraftReset = false
    /** Raw text covered by a stream that ended before the authoritative message landed. */
    private var finishedStreamRawText: String? = null
    /** The user stopped speech this turn; don't start reading the finalized reply again. */
    private var skipAutoSpeechTurn = false

    /** Pool of active session slots. Kept alive across session switches. */
    private val sessionSlots = HashMap<String, SessionSlot>()
    private val sessionTitleOverrides = HashMap<String, String>()
    // Per-session model picker overrides, mirroring ChatClient.modelRoute which
    // resets whenever the client connects to a different session.
    private val sessionModelRoutes = HashMap<String, Pair<String, String>>()
    private var registeredSession: ClawSeedSession? = null
    private var currentSessionId: String? = null
    private var currentSession: ClawSeedSession? = null
    private var accumulator: ChatAccumulator? = null
    private var connectJob: Job? = null
    private var abortJob: Job? = null
    private var abortingAccumulator: ChatAccumulator? = null
    private var accumulatorObservationJob: Job? = null
    private var sessionObservationJob: Job? = null
    private var storeObservationJob: Job? = null
    private var authEventJob: Job? = null
    private var activeProviderRequestId: String? = null
    private val queuedAuthPrompts = ArrayDeque<AuthPrompt>()

    init {
        viewModelScope.launch {
            runCatching { fileStore.load() }
                .onFailure { _uiState.value = _uiState.value.copy(error = it.message) }
            runCatching { imageDraftStore.load() }
                .onFailure { _uiState.value = _uiState.value.copy(error = it.message) }
        }
        viewModelScope.launch {
            localStore.showDebugInfo.collect {
                debugEnabled = it
                _uiState.value = _uiState.value.copy(showDebugInfo = it)
            }
        }
        viewModelScope.launch {
            localStore.speechOutputEnabled.collect { enabled ->
                // Flipping speech off should immediately stop any in-progress playback.
                if (!enabled) {
                    resetStreamingSpeech()
                    tts.stop()
                    ttsLastSpokenMsgId = null
                }
                _uiState.value = _uiState.value.copy(speechOutputEnabled = enabled)
            }
        }
        viewModelScope.launch {
            localStore.speechBackend.collect { backend ->
                tts.setBackend(if (backend == "mimo") SpeechBackend.MIMO else SpeechBackend.SYSTEM)
            }
        }
        viewModelScope.launch {
            combine(localStore.speechModel, localStore.speechVoice, localStore.speechInstructions) {
                    model, voice, instructions -> Triple(model, voice, instructions)
                }.collect { (model, voice, instructions) ->
                    tts.setMiMoSettings(model, voice, instructions)
                }
        }
        viewModelScope.launch {
            tts.isSpeaking.collect { speaking ->
                _uiState.value = _uiState.value.copy(isSpeaking = speaking)
            }
        }
        viewModelScope.launch {
            tts.speakingMessageId.collect { id ->
                _uiState.value = _uiState.value.copy(speakingMessageId = id)
            }
        }
        viewModelScope.launch {
            ClawSeedAndroid.awaitInit()
            sessionManager().pooledSessions.collect { pooled ->
                val iterator = sessionSlots.iterator()
                while (iterator.hasNext()) {
                    val (id, slot) = iterator.next()
                    if (pooled[id] !== slot.session) {
                        slot.close()
                        iterator.remove()
                    }
                }
            }
        }
        refreshPersonaVisuals()
    }

    override fun onCleared() {
        activeProviderRequestId?.let {
            ClawSeedAndroid.externalToolBridge().cancelPendingAction(it)
        }
        queuedAuthPrompts.mapNotNull { it.requestId }.forEach {
            ClawSeedAndroid.externalToolBridge().cancelPendingAction(it)
        }
        // Chat projection and event collection live in the app-level store;
        // Activity/ViewModel destruction only detaches UI observation.
        tts.shutdown()
        super.onCleared()
    }

    /**
     * Speak a finalized assistant message once it lands. Called from the messages collector when a
     * new authoritative AssistantMessage arrives.
     *
     * While the reply was streaming, speech already followed the draft chunk by chunk. In that
     * case only the text the finalized reply adds beyond the draft is spoken, and the stream is
     * pointed at [msg]'s id so the stop button follows the finished bubble. When no stream ran
     * (speech enabled mid-turn, an empty draft, an error path that already closed the stream)
     * the usual one-shot playback covers what is left.
     */
    private fun speakAssistantMessage(msg: dev.clawseed.sdk.android.AccumulatedMessage.Assistant) {
        ttsLastSpokenMsgId = msg.id
        if (!_uiState.value.speechOutputEnabled) {
            resetStreamingSpeech()
            return
        }
        if (skipAutoSpeechTurn) {
            skipAutoSpeechTurn = false
            resetStreamingSpeech()
            return
        }
        if (streamingSpeechStream != null) {
            finishStreamingSpeech(msg)
            return
        }
        val covered = finishedStreamRawText
        if (covered != null) {
            // The stream was closed before the authoritative message arrived (abort/error
            // path). Speak only what the final reply adds beyond what was already read.
            finishedStreamRawText = null
            if (msg.content.startsWith(covered)) {
                val remainder = msg.content.removePrefix(covered).toSpeakableText()
                if (remainder.hasSpeakableContent()) tts.speak(remainder, msg.id)
            }
            return
        }
        val chunk = msg.content.toSpeakableText()
        if (chunk.isNotEmpty()) tts.speak(chunk, msg.id)
    }

    /**
     * Feed each newly published streaming-text delta into the speech extractor. The assistant
     * reply starts playing once its first sentence is complete, instead of waiting for `done`.
     */
    private fun updateStreamingSpeech(content: String) {
        if (!_uiState.value.speechOutputEnabled) {
            resetStreamingSpeech()
            return
        }
        if (content.isEmpty()) {
            // The gateway clears the draft right before `done`. Keep the stream alive: the
            // authoritative message that follows decides whether the tail was provisional.
            if (lastStreamingText.isNotEmpty() && streamingSpeechStream != null) {
                streamingDraftReset = true
            }
            lastStreamingText = ""
            return
        }
        if (streamingDraftReset) {
            // Text arrived after the draft was cleared, so the earlier draft was provisional.
            // What was queued cannot be unspoken; stop here rather than reading it twice.
            resetStreamingSpeech()
            streamingDraftReset = false
        }
        if (!content.startsWith(lastStreamingText)) {
            resetStreamingSpeech()
        }
        if (content == lastStreamingText) return
        val delta = content.substring(lastStreamingText.length)
        lastStreamingText = content
        streamedRawText.append(delta)
        emitStreamingSpeech(streamingSpeechExtractor.append(delta))
    }

    private fun emitStreamingSpeech(chunks: List<String>) {
        if (chunks.isEmpty()) return
        val stream = streamingSpeechStream
            ?: tts.beginStream(STREAMING_ENTRY_ID).also { streamingSpeechStream = it }
        chunks.forEach(stream::append)
    }

    /**
     * Close the streaming speech for this turn. [message] is the authoritative reply when it is
     * already available; its id is used for playback state and any text the draft was missing
     * (a tool-use turn can replace the draft) is spoken before the tail is flushed.
     */
    private fun finishStreamingSpeech(
        message: dev.clawseed.sdk.android.AccumulatedMessage.Assistant?,
    ) {
        val stream = streamingSpeechStream ?: return
        if (message != null) {
            val draft = streamedRawText.toString()
            if (message.content.startsWith(draft)) {
                val remainder = message.content.substring(draft.length)
                if (remainder.isNotEmpty()) {
                    emitStreamingSpeech(streamingSpeechExtractor.append(remainder))
                }
            } else if (draft.isEmpty()) {
                emitStreamingSpeech(streamingSpeechExtractor.append(message.content))
            }
            emitStreamingSpeech(streamingSpeechExtractor.flush())
            stream.rename(message.id)
            finishedStreamRawText = message.content
        } else {
            emitStreamingSpeech(streamingSpeechExtractor.flush())
            finishedStreamRawText = streamedRawText.toString()
        }
        stream.finish()
        streamingSpeechStream = null
        streamingSpeechExtractor.reset()
        streamedRawText.setLength(0)
        lastStreamingText = ""
        streamingDraftReset = false
    }

    /** Cancel streaming speech and forget this turn's text; playback stops as well. */
    private fun resetStreamingSpeech() {
        val stream = streamingSpeechStream
        streamingSpeechStream = null
        stream?.cancel()
        streamingSpeechExtractor.reset()
        streamedRawText.setLength(0)
        lastStreamingText = ""
        streamingDraftReset = false
        finishedStreamRawText = null
    }

    private fun String.hasSpeakableContent(): Boolean =
        any { it.isLetterOrDigit() || it.code >= 0x2E80 }

    fun toggleSpeechOutput() {
        viewModelScope.launch {
            localStore.setSpeechOutputEnabled(!_uiState.value.speechOutputEnabled)
        }
    }

    fun speakMessage(content: String, messageId: String) {
        tts.speak(content.toSpeakableText(), messageId)
    }

    fun stopSpeech() {
        // A stop during generation also opts this turn out of the automatic read-aloud of
        // the finalized message.
        if (_uiState.value.isGenerating) skipAutoSpeechTurn = true
        resetStreamingSpeech()
        tts.stop()
    }

    private fun sessionManager(): dev.clawseed.sdk.android.SessionManager {
        return ClawSeedAndroid.sessionManager()
    }

    fun refreshPersonaVisuals() {
        viewModelScope.launch {
            runCatching {
                ClawSeedAndroid.awaitInit()
                ClawSeedAndroid.gatewayClient().personas().getOrThrow()
                    .filter { it.isPersona }
                    .associateBy { it.name }
            }.onSuccess { visuals ->
                _uiState.value = _uiState.value.copy(personaVisuals = visuals)
            }
        }
    }

    fun switchToSession(
        sessionId: String?,
        persona: String? = null,
        requestVersion: Int? = null,
    ) {
        if (requestVersion != null && !sessionSwitchVersions.tryAcquire(requestVersion)) {
            return
        }
        refreshPersonaVisuals()
        // If already connected to the same session, skip reconnection
        val currentSid = currentSession?.sessionInfo?.value?.sessionId
        if (currentSid != null && currentSid == sessionId
            && currentSession?.connectionState?.value == ConnectionState.CONNECTED
            && currentSlot != null
        ) {
            return
        }

        // ── Save the current slot to the pool (don't disconnect or reset) ──
        val oldSid = currentSession?.sessionInfo?.value?.sessionId ?: currentSessionId
        if (oldSid != null && currentSession != null && accumulator != null) {
            currentSlot?.let { sessionSlots[oldSid] = it }
        }

        // ── Cancel UI observation of the old session ──
        // The accumulator's collection job keeps running — events are still
        // collected in the background so the response is preserved.
        accumulatorObservationJob?.cancel()
        sessionObservationJob?.cancel()
        storeObservationJob?.cancel()
        connectJob?.cancel()
        currentSlot = null
        migrateNewDraft = sessionId == null
        currentSession = null
        accumulator = null
        currentSessionId = null

        // ── Reset UI state for the new session ──
        _uiState.value = _uiState.value.copy(
            messages = emptyList(),
            todos = null,
            streamingContent = "",
            thinkingContent = "",
            turnState = TurnState.IDLE,
            isGenerating = false,
            connState = ConnectionState.DISCONNECTED,
            sessionName = null,
            currentSessionId = null,
            currentPersona = null,
            contextWindowTokens = null,
            currentWorkspaceId = null,
            currentWorkspaceTitle = null,
            currentWorkspaceCwd = null,
            isRenamingSession = false,
            renameError = null,
            imageModelSupport = "unknown",
            mediaV2 = false,
            modelRoutingSupported = false,
            pendingQuestion = null,
            questionSubmitting = false,
            pendingApproval = null,
            approvalAutoApprove = false,
            error = null,
        )

        // The SDK owns connection reuse and LRU access order, including cached UI slots.
        doConnect(sessionId, persona)
    }

    /**
     * Start a brand-new session bound to [persona] (null = user's default persona).
     * Persona is write-once: it only takes effect on a fresh session; the
     * gateway stores the binding and echoes it back in session_start.
     */
    fun startNewSession(persona: String?) {
        switchToSession(null, persona)
    }

    /**
     * Reuse a session slot from the pool.  The accumulator has been running
     * in the background, so its state reflects any events that occurred
     * while the user was viewing a different session.
     */
    private fun reuseExistingSlot(sessionId: String) {
        val slot = sessionSlots[sessionId] ?: return
        currentSession = slot.session
        currentSlot = slot
        currentSessionId = sessionId
        accumulator = slot.accumulator
        slot.storeHandle?.let { handle ->
            slot.pendingQuestion = handle.pendingQuestion.value
            slot.questionSubmitting = handle.questionSubmitting.value
            slot.pendingApproval = handle.pendingApproval.value
            slot.pendingPrompts = handle.pendingPrompts.value
            slot.approvalAutoApprove = handle.approvalAutoApprove.value
            viewModelScope.launch {
                val entries = withContext(Dispatchers.Default) {
                    mapHistoryMessages(slot.session, handle.sessionId, handle.history.value)
                }
                slot.history = entries
                if (currentSlot === slot) {
                    _uiState.value = _uiState.value.withMessages(slot.messages())
                }
            }
        }

        // Populate UI from the live store projection / accumulator state
        val existingMessages = slot.messages()

        val isStreaming = slot.accumulator.streamingContent.value.isNotEmpty()
        _uiState.value = _uiState.value.copy(
            messages = existingMessages,
            todos = foldTodos(existingMessages),
            streamingContent = slot.accumulator.streamingContent.value,
            thinkingContent = slot.accumulator.thinkingContent.value,
            turnState = if (isStreaming) TurnState.STREAMING_TEXT else TurnState.IDLE,
            isGenerating = slot.accumulator.isGenerating.value,
            error = slot.accumulator.error.value,
            connState = slot.session.connectionState.value,
            sessionName = sessionTitleOverrides[sessionId]
                ?: slot.accumulator.sessionTitle.value
                ?: slot.session.sessionInfo.value?.name,
            currentSessionId = sessionId,
            isRenamingSession = false,
            renameError = null,
            currentPersona = slot.session.sessionInfo.value?.persona,
            contextWindowTokens = slot.session.sessionInfo.value?.contextWindowTokens,
            currentWorkspaceId = slot.session.sessionInfo.value?.workspaceId,
            currentWorkspaceTitle = slot.session.sessionInfo.value?.workspaceTitle,
            currentWorkspaceCwd = slot.session.sessionInfo.value?.cwd,
            currentProvider = sessionModelRoutes[sessionId]?.first,
            currentModel = sessionModelRoutes[sessionId]?.second,
            imageModelSupport = slot.session.sessionInfo.value?.imageModelSupport ?: "unknown",
            mediaV2 = slot.session.sessionInfo.value?.mediaV2 == true,
            modelRoutingSupported = slot.session.sessionInfo.value?.modelRoutingSupported == true,
            pendingQuestion = slot.pendingQuestion,
            questionSubmitting = slot.questionSubmitting,
            pendingApproval = slot.pendingApproval,
            pendingPrompts = slot.pendingPrompts,
            approvalAutoApprove = slot.approvalAutoApprove,
        )

        // Resume observation
        observeAccumulator(slot)
        observeConnectionState(slot.session)
        observeStoreHandle(slot)
        observeAuthEvents()
    }

    private fun doConnect(sessionId: String?, persona: String? = null) {
        connectJob?.cancel()
        connectJob = viewModelScope.launch {
            try {
                ClawSeedAndroid.awaitInit()
                // Resolve the saved default for every new-session entry point,
                // including startup, before opening the connection.
                val targetPersona = if (sessionId == null) {
                    persona ?: localStore.defaultPersonaName.first() ?: "default"
                } else {
                    persona
                }
                // Workspace binding is persona-owned and resolved by the
                // gateway: new sessions bind the persona's auto-generated
                // workspace, resumes keep the server-side binding.
                val session = sessionManager().connect(sessionId, targetPersona, null)
                currentSession = session

                val sid = session.sessionInfo.value?.sessionId ?: sessionId
                currentSessionId = sid
                if (sid != null && sessionSlots[sid]?.session === session) {
                    reuseExistingSlot(sid)
                    return@launch
                }

                if (registeredSession !== session) {
                    registerTools(session)
                    registeredSession = session
                }

                val handle = sid?.let { ClawSeedAndroid.chatSessionStore().attach(it, session) }
                val history = if (handle != null) {
                    withContext(Dispatchers.Default) {
                        mapHistoryMessages(session, handle.sessionId, handle.history.value)
                    }
                } else {
                    emptyList()
                }

                accumulatorObservationJob?.cancel()
                sessionObservationJob?.cancel()
                storeObservationJob?.cancel()

                val acc = handle?.accumulator ?: ChatAccumulator(session).also { it.startIn(viewModelScope) }
                accumulator = acc
                val slot = SessionSlot(
                    session = session,
                    accumulator = acc,
                    history = history,
                    pendingQuestion = handle?.pendingQuestion?.value ?: session.pendingQuestion.value,
                    questionSubmitting = handle?.questionSubmitting?.value ?: false,
                    pendingApproval = handle?.pendingApproval?.value,
                    pendingPrompts = handle?.pendingPrompts?.value ?: emptyList(),
                    approvalAutoApprove = handle?.approvalAutoApprove?.value ?: false,
                    storeHandle = handle,
                )
                currentSlot = slot
                currentSession = session
                currentSessionId = sid

                if (sid != null) {
                    sessionSlots.put(sid, slot)?.close()
                    reuseExistingSlot(sid)
                } else {
                    observeAccumulator(slot)
                    observeConnectionState(session)
                    observeAuthEvents()
                }
            } catch (e: Exception) {
                if (e is CancellationException) throw e
                _uiState.value = _uiState.value.copy(error = e.message)
            }
        }
    }

    private fun registerTools(session: ClawSeedSession) {
        session.tools.register(
            name = "media_present",
            description = "在 Android 客户端显示媒体。当前会话已有的媒体使用 media_ids（med_ 或 wm_）。path 仅适用于内嵌网关，是相对当前会话 workspace 的路径（找不到时回退到网关锚点 workspace）。插件已经返回 presentation 时不要调用此工具。",
            parameters = """{
                "type":"object",
                "properties":{
                    "media_ids":{"type":"array","items":{"type":"string"},"maxItems":8},
                    "path":{"type":"string","description":"相对当前会话 workspace（或网关锚点 workspace）的媒体路径"},
                    "media_type":{"type":"string","enum":["image","audio","video","document"],"description":"path 模式可省略，将按文件内容识别"},
                    "mime_type":{"type":"string"}
                },
                "additionalProperties":false
            }""",
        ) { args ->
            try {
                val path = args["path"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
                require(path == null || (!path.startsWith('/') && path.split('/').none { it == ".." })) {
                    "媒体路径必须是 workspace 内的相对路径"
                }
                val mediaIds = args["media_ids"]?.jsonArray
                    ?.mapNotNull { it.jsonPrimitive.contentOrNull?.takeIf(String::isNotBlank) }
                    .orEmpty()
                require(mediaIds.size <= dev.clawseed.sdk.core.model.MediaLimits.MAX_MESSAGE_MEDIA) { "一次展示的媒体过多" }
                require(mediaIds.all { it.startsWith("med_") || it.startsWith("wm_") }) { "media_ids 必须是媒体 ID" }
                require(path != null || mediaIds.isNotEmpty()) { "缺少 path 或 media_ids" }
                require(path == null || mediaIds.isEmpty()) { "path 与 media_ids 只能选择一个" }
                val mediaType = args["media_type"]?.jsonPrimitive?.contentOrNull
                require(mediaType == null || mediaType in setOf("image", "audio", "video", "document")) { "不支持的媒体类型" }
                val mimeType = args["mime_type"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() }
                val info = session.sessionInfo.value ?: error("会话未连接")
                val sessionId = info.sessionId
                val limits = info.mediaMaxBytes
                val webKind = path?.let(::webDocumentKindOf)
                if (path != null && webKind != null) {
                    val document = withContext(Dispatchers.IO) {
                        SessionMedia(getApplication(), session.gateway, sessionId, info.cwd)
                            .readWebDocument(path, webKind)
                    }
                    val block = buildJsonObject {
                        put("type", "web")
                        put("kind", document.kind)
                        put("title", document.name)
                        put("content", document.content)
                    }
                    val presentation = buildJsonObject {
                        put("version", 2)
                        put("blocks", buildJsonArray { add(block) })
                    }
                    return@register ToolResult.Success("已请求 Android 客户端显示网页内容。", presentation)
                }
                val refs: List<dev.clawseed.sdk.core.model.MediaRef?> = if (path != null) {
                    listOf(
                        withContext(Dispatchers.IO) {
                            SessionMedia(getApplication(), session.gateway, sessionId, info.cwd)
                                .upload(path, mimeType, limits)
                        },
                    )
                } else {
                    val known = session.gateway.listMedia(sessionId).getOrThrow().associateBy { it.mediaId }
                    mediaIds.map { id ->
                        // Workspace snapshots are not listed by /media; they stay
                        // renderable by id alone.
                        known[id] ?: if (id.startsWith("wm_")) null else error("media_ids 必须属于当前会话")
                    }
                }
                if (path == null) {
                    val normalizedMime = mimeType?.substringBefore(';')?.trim()?.lowercase()
                    require(normalizedMime == null || refs.all { it == null || it.mime.equals(normalizedMime, ignoreCase = true) }) {
                        "mime_type 与当前会话媒体不匹配"
                    }
                    require(mediaType == null || refs.all { it == null || it.kind == mediaType }) { "media_type 与会话媒体不匹配" }
                }
                val kind = refs.firstNotNullOfOrNull { it?.kind } ?: mediaType ?: dev.clawseed.sdk.core.model.MediaKinds.IMAGE
                require(refs.all { it == null || it.kind == kind }) { "一次只能展示同一类媒体" }
                val items = buildJsonArray {
                    refs.forEachIndexed { index, ref ->
                        add(buildJsonObject {
                            put("media_id", ref?.mediaId ?: mediaIds[index])
                            ref?.let {
                                put("mime", it.mime)
                                put("bytes", it.bytes)
                                it.width?.let { w -> put("width", w) }
                                it.height?.let { h -> put("height", h) }
                                it.durationMs?.let { d -> put("duration_ms", d) }
                                put("name", it.name)
                            }
                        })
                    }
                }
                val isFile = kind == dev.clawseed.sdk.core.model.MediaKinds.DOCUMENT
                val block = buildJsonObject {
                    put("type", if (isFile) "file" else "media")
                    if (!isFile) {
                        put("kind", kind)
                        put("status", "done")
                    }
                    put("items", items)
                }
                val presentation = buildJsonObject {
                    put("version", 2)
                    put("blocks", buildJsonArray { add(block) })
                }
                ToolResult.Success("已请求 Android 客户端显示媒体。", presentation)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                ToolResult.Failure(error.message ?: "媒体展示失败")
            }
        }
        session.tools.register(
            name = "device_info",
            description = "获取Android设备信息，包括型号、制造商、Android版本",
            parameters = """{"type":"object","properties":{},"required":[]}""",
        ) { _ ->
            val info = buildJsonObject {
                put("model", Build.MODEL)
                put("manufacturer", Build.MANUFACTURER)
                put("android_version", Build.VERSION.RELEASE)
                put("sdk_int", Build.VERSION.SDK_INT)
            }
            ToolResult.Success(info.toString())
        }

        session.tools.register(
            name = "get_location",
            description = "获取用户当前的地理位置信息，包括经纬度和城市名称。当用户询问天气、附近地点、本地服务等需要位置信息的问题时使用此工具。",
            parameters = """{"type":"object","properties":{},"required":[]}""",
        ) { _ ->
            handleGetLocation()
        }

        session.tools.register(
            name = "scheduled_task",
            description = "管理定时任务。支持查询、创建、删除定时任务。定时任务会在设定的时间自动唤醒设备并执行指定的消息。" +
                "操作类型：list=查询所有任务，add=创建新任务，delete=删除指定任务。" +
                "repeat可选值：once=单次，daily=每天，weekday=工作日。",
            parameters = """{
                "type":"object",
                "properties":{
                    "operation":{"type":"string","enum":["list","add","delete"],"description":"操作类型"},
                    "name":{"type":"string","description":"任务名称（add时必填）"},
                    "message":{"type":"string","description":"完整、可独立执行的指令，写清本次讨论中需要引用的对象"},
                    "hour":{"type":"integer","description":"执行时间-小时0-23（add时必填）"},
                    "minute":{"type":"integer","description":"执行时间-分钟0-59（add时必填）"},
                    "repeat":{"type":"string","enum":["once","daily","weekday"],"description":"重复模式，默认daily"},
                    "session_mode":{"type":"string","enum":["new","dedicated","existing"],"description":"默认new；跨次跟踪用dedicated；明确接着当前聊天才用existing"},
                    "task_id":{"type":"string","description":"任务ID（delete时必填）"}
                },
                "required":["operation"]
            }""",
        ) { args ->
            handleScheduledTask(args, session)
        }

        session.tools.register(
            name = "set_alarm",
            description = "在设备上设置应用内闹钟（会响铃和震动唤醒用户）。适用于用户需要被闹钟叫醒或提醒的场景。" +
                "参数：hour（小时0-23）、minute（分钟0-59）、message（闹钟标签，可选）、repeat_days（重复的星期几1-7对应周一到周日，可选，空表示一次性闹钟）",
            parameters = """{"type":"object","properties":{"hour":{"type":"integer","description":"闹钟小时（0-23）","minimum":0,"maximum":23},"minute":{"type":"integer","description":"闹钟分钟（0-59）","minimum":0,"maximum":59},"message":{"type":"string","description":"闹钟标签/备注信息"},"repeat_days":{"type":"array","description":"重复的星期几（1=周一，2=周二，...7=周日），空数组或null表示一次性闹钟","items":{"type":"integer","minimum":1,"maximum":7}}},"required":["hour","minute"]}""",
        ) { args ->
            handleSetAlarm(args)
        }
    }

    fun answerQuestion(status: String, answer: JsonElement? = null) {
        val slot = currentSlot ?: return
        val request = slot.pendingQuestion ?: return
        if (slot.questionSubmitting) return
        val handle = slot.storeHandle
        if (handle != null) {
            handle.answerQuestion(status, answer)
            return
        }
        slot.questionSubmitting = true
        _uiState.value = _uiState.value.copy(questionSubmitting = true)
        runCatching { slot.session.answerQuestion(request, status, answer) }
            .onFailure { error ->
                slot.questionSubmitting = false
                _uiState.value = _uiState.value.copy(
                    questionSubmitting = false,
                    error = error.message ?: "回答发送失败",
                )
            }
    }

    fun respondApproval(decision: String) {
        val slot = currentSlot ?: return
        val request = slot.pendingApproval ?: return
        val handle = slot.storeHandle
        if (handle != null) {
            if (!handle.respondApproval(decision)) {
                _uiState.value = _uiState.value.copy(
                    error = getApplication<Application>().getString(R.string.chat_approval_send_failed),
                )
            }
            return
        }
        runCatching { slot.session.respondApproval(request, decision) }
            .onFailure { error ->
                _uiState.value = _uiState.value.copy(
                    error = error.message ?: getApplication<Application>().getString(R.string.chat_approval_send_failed),
                )
            }
    }

    fun setApprovalAutoApprove(enabled: Boolean) {
        val slot = currentSlot ?: return
        val update = {
            slot.approvalAutoApprove = enabled
            _uiState.value = _uiState.value.copy(approvalAutoApprove = enabled)
        }
        val handle = slot.storeHandle
        if (handle != null) {
            if (handle.setApprovalAutoApprove(enabled)) {
                update()
            } else {
                _uiState.value = _uiState.value.copy(
                    error = getApplication<Application>().getString(R.string.chat_approval_policy_failed),
                )
            }
            return
        }
        runCatching {
            slot.session.setApprovalAutoApprove(enabled)
            update()
        }.onFailure { error ->
            _uiState.value = _uiState.value.copy(
                error = error.message ?: getApplication<Application>().getString(R.string.chat_approval_policy_failed),
            )
        }
    }

    private suspend fun mapHistoryMessages(
        session: ClawSeedSession,
        sessionId: String,
        messages: List<SessionMessage>,
    ): List<ChatEntry> {
        fileStore.load()
        fileStore.reconcile(
            ChatImageDrafts.key(session.gateway, sessionId),
            messages.flatMap { it.media }.map { it.mediaId }.toSet(),
        )
        return mapPersistedSessionMessages(messages)
    }

    private fun observeStoreHandle(slot: SessionSlot) {
        val handle = slot.storeHandle ?: return
        storeObservationJob?.cancel()
        storeObservationJob = viewModelScope.launch {
            launch {
                handle.history.collect { messages ->
                    val entries = withContext(Dispatchers.Default) {
                        mapHistoryMessages(slot.session, handle.sessionId, messages)
                    }
                    slot.history = entries
                    if (currentSlot === slot) {
                        _uiState.value = _uiState.value.withMessages(slot.messages())
                    }
                }
            }
            launch {
                handle.pendingQuestion.collect { question ->
                    slot.pendingQuestion = question
                    if (question == null) slot.questionSubmitting = false
                    if (currentSlot === slot) {
                        _uiState.value = _uiState.value.copy(
                            pendingQuestion = question,
                            questionSubmitting = if (question == null) false else slot.questionSubmitting,
                        )
                    }
                }
            }
            launch {
                handle.questionSubmitting.collect { submitting ->
                    slot.questionSubmitting = submitting
                    if (currentSlot === slot) {
                        _uiState.value = _uiState.value.copy(questionSubmitting = submitting)
                    }
                }
            }
            launch {
                handle.pendingPrompts.collect { prompts ->
                    slot.pendingPrompts = prompts
                    if (currentSlot === slot) {
                        _uiState.value = _uiState.value.copy(pendingPrompts = prompts)
                    }
                }
            }
            launch {
                handle.pendingApproval.collect { request ->
                    slot.pendingApproval = request
                    if (currentSlot === slot) {
                        _uiState.value = _uiState.value.copy(pendingApproval = request)
                    }
                }
            }
            launch {
                handle.approvalAutoApprove.collect { enabled ->
                    slot.approvalAutoApprove = enabled
                    if (currentSlot === slot) {
                        _uiState.value = _uiState.value.copy(approvalAutoApprove = enabled)
                    }
                }
            }
        }
    }

    private fun observeAccumulator(slot: SessionSlot) {
        val acc = slot.accumulator
        accumulatorObservationJob?.cancel()
        // Fresh accumulator for a (possibly different) session — stop any playback and seed the
        // dedupe baseline with the last already-known assistant message so switching into a
        // session doesn't immediately speak its pre-existing history.
        resetStreamingSpeech()
        skipAutoSpeechTurn = false
        tts.stop()
        ttsLastSpokenMsgId = acc.messages.value.lastOrNull()
            ?.let { (it as? dev.clawseed.sdk.android.AccumulatedMessage.Assistant)?.id }
        // Switching into a turn that is already generating: treat the draft that already existed
        // as covered, so speech resumes with the next new text instead of replaying the reply.
        val draftSeed = acc.streamingContent.value
        if (draftSeed.isNotEmpty()) {
            streamedRawText.append(draftSeed)
            lastStreamingText = draftSeed
            finishedStreamRawText = draftSeed
        }
        accumulatorObservationJob = viewModelScope.launch {
            launch {
                var wasGenerating = acc.isGenerating.value
                acc.isGenerating.collect { generating ->
                    if (currentSlot !== slot) return@collect
                    if (generating && !wasGenerating) {
                        // A new turn starts: nothing from the previous turn is still pending.
                        skipAutoSpeechTurn = false
                        resetStreamingSpeech()
                    } else if (!generating && wasGenerating) {
                        // Turn ended through an error/abort/disconnect instead of `done`.
                        finishStreamingSpeech(null)
                    }
                    wasGenerating = generating
                    _uiState.value = _uiState.value
                        .withMessages(slot.messages())
                        .copy(isGenerating = generating)
                }
            }
            launch {
                acc.error.collect { error ->
                    if (currentSlot !== slot) return@collect
                    _uiState.value = _uiState.value.copy(error = error)
                }
            }
            launch {
                acc.streamingContent.collect { content ->
                    if (currentSlot !== slot) return@collect
                    val isStreaming = content.isNotEmpty()
                    _uiState.value = _uiState.value.copy(
                        streamingContent = content,
                        turnState = if (isStreaming) TurnState.STREAMING_TEXT else TurnState.IDLE,
                    )
                    updateStreamingSpeech(content)
                }
            }
            launch {
                acc.thinkingContent.collect { content ->
                    if (currentSlot !== slot) return@collect
                    _uiState.value = _uiState.value.copy(thinkingContent = content)
                }
            }
            launch {
                acc.messages.collect { accumulated ->
                    if (currentSlot !== slot) return@collect
                    _uiState.value = _uiState.value.withMessages(slot.messages())
                    // Speak the authoritative finalized assistant message once it lands.
                    val lastAcc = accumulated.lastOrNull()
                    if (lastAcc is dev.clawseed.sdk.android.AccumulatedMessage.Assistant &&
                        lastAcc.id != ttsLastSpokenMsgId
                    ) {
                        speakAssistantMessage(lastAcc)
                    }
                }
            }
            launch {
                acc.sessionTitle.collect { title ->
                    if (currentSlot !== slot) return@collect
                    val sid = slot.session.sessionInfo.value?.sessionId
                    _uiState.value = _uiState.value.copy(
                        sessionName = sid?.let { sessionTitleOverrides[it] } ?: title,
                    )
                }
            }
        }
    }

    private fun observeConnectionState(session: ClawSeedSession) {
        sessionObservationJob?.cancel()
        sessionObservationJob = viewModelScope.launch {
            launch {
                session.connectionState.collect { state ->
                    if (currentSlot?.session !== session) return@collect
                    // A transport drop no longer fails the turn: the gateway keeps
                    // running and the store reconciles via snapshot/REST on reconnect.
                    val error = if (state == ConnectionState.CONNECTED) null else _uiState.value.error
                    _uiState.value = _uiState.value.copy(connState = state, error = error)
                }
            }
            launch {
                session.sessionInfo.collect { info ->
                    if (currentSlot?.session !== session) return@collect
                    if (info != null && migrateNewDraft) {
                        draftStore.moveNewDraft(info.sessionId)
                        migrateNewDraft = false
                    }
                    _uiState.value = _uiState.value.copy(
                        sessionName = info?.sessionId?.let { sessionTitleOverrides[it] }
                            ?: info?.name
                            ?: _uiState.value.sessionName,
                        currentSessionId = info?.sessionId,
                        // Persona is echoed by the gateway on every connect/resume;
                        // null is a valid value (default global agent), only set
                        // when we actually have session info so the chip clears on disconnect.
                        currentPersona = info?.persona,
                        contextWindowTokens = info?.contextWindowTokens,
                        currentWorkspaceId = info?.workspaceId,
                        currentWorkspaceTitle = info?.workspaceTitle,
                        currentWorkspaceCwd = info?.cwd,
                        currentProvider = info?.sessionId?.let { sessionModelRoutes[it]?.first },
                        currentModel = info?.sessionId?.let { sessionModelRoutes[it]?.second },
                        imageModelSupport = info?.imageModelSupport ?: "unknown",
                        mediaV2 = info?.mediaV2 == true,
                        modelRoutingSupported = info?.modelRoutingSupported == true,
                    )
                    // Update pool slot sessionId if the gateway assigned a new one
                    val sid = info?.sessionId
                    if (sid != null && currentSessionId != sid) {
                        val oldId = currentSessionId
                        currentSessionId = sid
                        val slot = sessionSlots.remove(oldId)
                        if (slot != null && slot.session === session) {
                            // Migrate slot entry from old key to real sessionId
                            sessionSlots[sid] = slot
                        } else {
                            currentSlot?.let { sessionSlots[sid] = it }
                        }
                    }
                }
            }
        }
    }

    fun sendMessage(
        content: String,
        expectedSessionId: String? = null,
        mode: SendMode = SendMode.NOW,
    ): Boolean = currentSlot?.sendMessage(content, debugEnabled, expectedSessionId, mode = mode) ?: false

    /** Takes a waiting prompt out of the server inbox or moves it to the running turn. */
    fun updateQueuedPrompt(prompt: PendingPrompt, action: String): Boolean {
        val itemId = prompt.itemId ?: return false
        val slot = currentSlot ?: return false
        val handle = slot.storeHandle
        return if (handle != null) {
            handle.updateQueue(itemId, action, slot.session)
        } else {
            runCatching { slot.session.updateQueue(itemId, action) }.isSuccess
        }
    }

    /** Sends a waiting prompt immediately: stops the turn (if running) and removes the old queue item. */
    fun sendQueuedPromptNow(prompt: PendingPrompt): Boolean {
        val slot = currentSlot ?: return false
        if (prompt.itemId != null && !updateQueuedPrompt(prompt, "remove")) return false
        slot.pendingPrompts = slot.pendingPrompts.filterNot { it.requestId == prompt.requestId }
        if (currentSlot === slot) {
            _uiState.value = _uiState.value.copy(pendingPrompts = slot.pendingPrompts)
        }
        val mode = if (accumulator?.isGenerating?.value == true) SendMode.INTERRUPT else SendMode.NOW
        return sendMessage(prompt.content, slot.session.sessionInfo.value?.sessionId, mode)
    }

    /** Execute a scheduled task "Run now" inside the session the user just opened. */
    fun startManualTaskRun(request: ManualTaskRunRequest) {
        viewModelScope.launch {
            val app = getApplication<Application>()
            val store = ScheduledTaskStore(app)
            val defaultPersona = localStore.defaultPersonaName.first() ?: "default"
            val claimed = store.claim(
                taskId = request.taskId,
                planned = null,
                sessionOverride = request.sessionId,
                defaultPersona = defaultPersona,
            )
            if (claimed == null) {
                _uiState.value = _uiState.value.copy(error = app.getString(R.string.svc_execution_failed))
                return@launch
            }
            val run = claimed.runs.last()
            val slot = currentSlot
            val session = slot?.session
            if (slot == null || session == null || run.sessionId != session.sessionInfo.value?.sessionId) {
                val message = app.getString(R.string.svc_task_session_missing)
                store.finishRun(request.taskId, run.id, TaskStatus.FAILED, message)
                _uiState.value = _uiState.value.copy(error = message)
                return@launch
            }

            val result = CompletableDeferred<Result<String>>()
            val collector = viewModelScope.launch(start = CoroutineStart.UNDISPATCHED) {
                session.events.collect { event ->
                    when (event) {
                        is ChatEvent.Done -> {
                            if (event.runId == null || event.runId == run.id) {
                                result.complete(Result.success(event.fullResponse))
                            }
                        }
                        is ChatEvent.Error -> result.complete(Result.failure(IllegalStateException(event.message)))
                        else -> Unit
                    }
                }
            }
            try {
                val sent = slot.sendMessage(
                    content = claimed.message,
                    debug = debugEnabled,
                    expectedSessionId = run.sessionId,
                    runId = run.id,
                )
                if (!sent) {
                    val message = app.getString(R.string.svc_execution_failed)
                    store.finishRun(request.taskId, run.id, TaskStatus.FAILED, message)
                    _uiState.value = _uiState.value.copy(error = message)
                    return@launch
                }
                store.markDispatched(request.taskId, run.id)
                val completed = withTimeoutOrNull(300_000L) { result.await() }
                when {
                    completed == null -> {
                        val message = app.getString(R.string.svc_no_response)
                        store.finishRun(request.taskId, run.id, TaskStatus.FAILED, message)
                        _uiState.value = _uiState.value.copy(error = message)
                    }
                    completed.isSuccess -> {
                        val response = completed.getOrNull().orEmpty()
                        if (response.isBlank()) {
                            val message = app.getString(R.string.svc_no_response)
                            store.finishRun(request.taskId, run.id, TaskStatus.FAILED, message)
                            _uiState.value = _uiState.value.copy(error = message)
                        } else {
                            store.finishRun(request.taskId, run.id, TaskStatus.SUCCESS, response)
                        }
                    }
                    else -> {
                        val message = completed.exceptionOrNull()?.message
                            ?: app.getString(R.string.svc_execution_failed)
                        store.finishRun(request.taskId, run.id, TaskStatus.FAILED, message)
                        _uiState.value = _uiState.value.copy(error = message)
                    }
                }
            } catch (e: CancellationException) {
                withContext(NonCancellable) {
                    runCatching {
                        store.finishRun(
                            request.taskId,
                            run.id,
                            TaskStatus.FAILED,
                            app.getString(R.string.task_error_interrupted),
                        )
                    }
                }
                throw e
            } finally {
                collector.cancel()
            }
        }
    }

    fun selectChatModel(sessionId: String, provider: String, model: String) {
        val session = currentSlot?.session ?: return
        val info = session.sessionInfo.value ?: return
        if (info.sessionId == sessionId && info.modelRoutingSupported) {
            session.selectChatModel(provider, model)
            sessionModelRoutes[sessionId] = provider to model
            _uiState.value = _uiState.value.copy(currentProvider = provider, currentModel = model)
        }
    }

    fun renameCurrentSession(name: String, onSuccess: () -> Unit = {}) {
        val trimmed = normalizeSessionTitle(name)
        val sessionId = _uiState.value.currentSessionId ?: currentSessionId
        if (trimmed == null) {
            _uiState.value = _uiState.value.copy(renameError = getApplication<Application>().getString(R.string.chat_title_empty))
            return
        }
        if (sessionId.isNullOrBlank()) {
            _uiState.value = _uiState.value.copy(renameError = getApplication<Application>().getString(R.string.chat_title_unavailable))
            return
        }
        _uiState.value = _uiState.value.copy(isRenamingSession = true, renameError = null)
        viewModelScope.launch {
            ClawSeedAndroid.gatewayClient().renameSession(sessionId, trimmed)
                .onSuccess {
                    sessionTitleOverrides[sessionId] = trimmed
                    _uiState.value = _uiState.value.copy(
                        sessionName = trimmed,
                        isRenamingSession = false,
                        renameError = null,
                    )
                    onSuccess()
                }
                .onFailure { error ->
                    _uiState.value = _uiState.value.copy(
                        isRenamingSession = false,
                        renameError = error.message
                            ?: getApplication<Application>().getString(R.string.chat_title_save_failed),
                    )
                }
        }
    }

    fun clearRenameError() {
        _uiState.value = _uiState.value.copy(renameError = null)
    }

    fun regenerateLastResponse() {
        val session = currentSession ?: return
        if (accumulator?.isGenerating?.value == true || session.connectionState.value != ConnectionState.CONNECTED) return
        // Stop any in-progress playback of the old reply before it's replaced.
        resetStreamingSpeech()
        tts.stop()
        currentSlot?.regenerate(debugEnabled)
        _uiState.value = _uiState.value
            .withMessages(currentSlot?.messages().orEmpty())
            .copy(error = null)
    }

    fun retryLastRequest() {
        val sid = currentSessionId ?: _uiState.value.currentSessionId
        if (currentSession?.connectionState?.value != ConnectionState.CONNECTED || currentSlot == null) {
            switchToSession(sid)
            return
        }
        clearError()
        if (_uiState.value.messages.any { it is ChatEntry.UserMessage }) regenerateLastResponse()
    }

    suspend fun awaitSessionReady(expectedSessionId: String?) {
        connectJob?.join()
        uiState.first {
            it.connState == ConnectionState.CONNECTED && it.currentSessionId != null && currentSlot != null &&
                (expectedSessionId == null || it.currentSessionId == expectedSessionId)
        }
    }

    fun reportConnectionTimeout() {
        _uiState.value = _uiState.value.copy(
            error = _uiState.value.error ?: getApplication<Application>().getString(R.string.chat_connection_interrupted),
        )
    }

    fun abortGeneration() {
        val slot = currentSlot ?: return
        val acc = accumulator ?: return
        if (abortJob?.isActive == true && abortingAccumulator === acc) return
        resetStreamingSpeech()
        tts.stop()
        val handle = slot.storeHandle
        abortingAccumulator = acc
        if (handle != null) {
            abortJob = handle.abort(slot.session)
            return
        }
        val session = currentSession
        val generationId = acc.generationId
        abortJob = viewModelScope.launch {
            try {
                kotlinx.coroutines.withTimeoutOrNull(5_000) { session?.abort() }
            } finally {
                // A delayed REST abort must not clear a newer turn's local state.
                acc.finishTurnIfCurrent(generationId)
            }
        }
    }

    fun clearError() {
        accumulator?.clearError()
        _uiState.value = _uiState.value.copy(error = null)
    }

    fun dismissAuthPrompt() {
        _uiState.value.authPrompt?.requestId?.let {
            ClawSeedAndroid.externalToolBridge().cancelPendingAction(it)
        }
        _uiState.value = _uiState.value.copy(authPrompt = null)
        showNextAuthPrompt()
    }

    fun markProviderActionStarted(requestId: String) {
        activeProviderRequestId = requestId
        _uiState.value = _uiState.value.copy(authPrompt = null)
    }

    fun completeProviderAction() {
        activeProviderRequestId?.let {
            ClawSeedAndroid.externalToolBridge().resumePendingAction(it)
        }
        activeProviderRequestId = null
        showNextAuthPrompt()
    }

    fun failProviderAction(requestId: String? = activeProviderRequestId) {
        requestId?.let { ClawSeedAndroid.externalToolBridge().cancelPendingAction(it) }
        activeProviderRequestId = null
        _uiState.value = _uiState.value.copy(
            authPrompt = null,
            error = getApplication<Application>().getString(R.string.chat_auth_launch_failed),
        )
        showNextAuthPrompt()
    }

    fun handleAuthAction() {
        val prompt = _uiState.value.authPrompt ?: return
        val launched = runCatching {
            if (prompt.resolution != null) {
                prompt.resolution.send()
                true
            } else if (prompt.authorizeIntent != null) {
                val intent = android.content.Intent(prompt.authorizeIntent).apply {
                    setPackage(prompt.providerPackageName)
                    addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)
                }
                getApplication<Application>().startActivity(intent)
                true
            } else {
                false
            }
        }.getOrDefault(false)
        _uiState.value = if (launched) {
            _uiState.value.copy(authPrompt = null)
        } else {
            _uiState.value.copy(
                authPrompt = null,
                error = getApplication<Application>().getString(R.string.chat_auth_launch_failed),
            )
        }
        showNextAuthPrompt()
    }

    private fun observeAuthEvents() {
        authEventJob?.cancel()
        authEventJob = viewModelScope.launch {
            ClawSeedAndroid.externalToolBridge().authEvents.collect { event ->
                val prompt = AuthPrompt(
                    providerPackageName = event.providerPackageName,
                    hint = event.resolutionHint ?: getApplication<Application>().getString(R.string.chat_auth_hint, event.providerLabel),
                    authorizeIntent = event.authorizeIntent,
                    resolution = event.resolution,
                    requestId = event.requestId,
                    errorCode = event.errorCode,
                )
                if (_uiState.value.authPrompt == null && activeProviderRequestId == null) {
                    _uiState.value = _uiState.value.copy(authPrompt = prompt)
                } else {
                    queuedAuthPrompts.addLast(prompt)
                }
            }
        }
    }

    private fun showNextAuthPrompt() {
        if (_uiState.value.authPrompt != null || activeProviderRequestId != null) return
        val next = queuedAuthPrompts.removeFirstOrNull() ?: return
        _uiState.value = _uiState.value.copy(authPrompt = next)
    }

    private suspend fun handleScheduledTask(args: kotlinx.serialization.json.JsonObject, session: ClawSeedSession): ToolResult {
        val op = args["operation"]?.jsonPrimitive?.content ?: return ToolResult.Failure("Missing operation parameter")
        val ctx = getApplication<Application>()
        val store = ScheduledTaskStore(ctx)

        when (op) {
            "list" -> {
                val tasks = store.tasksAsList()
                val arr = kotlinx.serialization.json.buildJsonArray {
                    for (task in tasks) {
                        add(kotlinx.serialization.json.buildJsonObject {
                            put("id", task.id)
                            put("name", task.name)
                            put("message", task.message)
                            put("hour", task.hour)
                            put("minute", task.minute)
                            put("repeat", task.repeat.name.lowercase())
                            put("enabled", task.enabled)
                            task.persona?.let { put("persona", it) }
                            task.sessionMode?.let { put("session_mode", it.name.lowercase()) }
                            task.lastRunAt?.let { put("last_run_at", it) }
                            task.lastStatus?.let { put("last_status", it.name.lowercase()) }
                            task.lastError?.let { put("last_error", it) }
                            task.lastResult?.let { put("last_result", it) }
                        })
                    }
                }
                return ToolResult.Success(buildJsonObject { put("tasks", arr) }.toString())
            }
            "add" -> {
                val name = args["name"]?.jsonPrimitive?.content
                    ?: return ToolResult.Failure("Missing name parameter")
                val message = args["message"]?.jsonPrimitive?.content
                    ?: return ToolResult.Failure("Missing message parameter")
                val hour = args["hour"]?.jsonPrimitive?.int
                    ?: return ToolResult.Failure("Missing hour parameter")
                val minute = args["minute"]?.jsonPrimitive?.int
                    ?: return ToolResult.Failure("Missing minute parameter")
                if (hour !in 0..23) return ToolResult.Failure("hour must be between 0-23")
                if (minute !in 0..59) return ToolResult.Failure("minute must be between 0-59")
                val repeatStr = args["repeat"]?.jsonPrimitive?.content ?: "daily"
                val repeat = when (repeatStr) {
                    "once" -> TaskRepeat.ONCE
                    "daily" -> TaskRepeat.DAILY
                    "weekday" -> TaskRepeat.WEEKDAY
                    else -> return ToolResult.Failure("repeat must be once/daily/weekday")
                }
                val source = session.sessionInfo.value ?: return ToolResult.Failure("Chat session is not ready")
                val modeName = args["session_mode"]?.jsonPrimitive?.content ?: "new"
                val mode = TaskSessionMode.entries.find { it.name.equals(modeName, ignoreCase = true) }
                    ?: return ToolResult.Failure("Invalid session_mode")
                val task = ScheduledTask(
                    name = name,
                    message = message,
                    hour = hour,
                    minute = minute,
                    repeat = repeat,
                    sessionId = source.sessionId.takeIf { mode == TaskSessionMode.EXISTING },
                    persona = source.persona ?: "default",
                    sessionMode = mode,
                )
                store.addTask(task)
                ScheduledTaskManager.scheduleAlarm(ctx, task)
                runCatching { dev.clawseed.demo.scheduled.TaskSessionSync.sync(ctx) }
                return ToolResult.Success(buildJsonObject {
                    put("id", task.id)
                    put("name", task.name)
                    put("persona", task.persona)
                    put("session_mode", mode.name.lowercase())
                    put("scheduled", "${String.format("%02d:%02d", hour, minute)} ${repeatStr}")
                }.toString())
            }
            "delete" -> {
                val taskId = args["task_id"]?.jsonPrimitive?.content
                    ?: return ToolResult.Failure("Missing task_id parameter")
                val existing = store.tasksAsList().find { it.id == taskId }
                    ?: return ToolResult.Failure("Task $taskId not found")
                ScheduledTaskManager.cancelAlarm(ctx, taskId)
                store.deleteTask(taskId)
                runCatching { dev.clawseed.demo.scheduled.TaskSessionSync.sync(ctx) }
                return ToolResult.Success(buildJsonObject {
                    put("deleted", taskId)
                    put("name", existing.name)
                }.toString())
            }
            else -> return ToolResult.Failure("Unknown operation: $op, supported: list/add/delete")
        }
    }

    private suspend fun handleSetAlarm(args: kotlinx.serialization.json.JsonObject): ToolResult {
        val ctx = getApplication<Application>()
        val hour = args["hour"]?.jsonPrimitive?.intOrNull
        val minute = args["minute"]?.jsonPrimitive?.intOrNull

        if (hour == null || minute == null) {
            return ToolResult.Failure("Missing required parameters: hour and minute")
        }
        if (hour < 0 || hour > 23 || minute < 0 || minute > 59) {
            return ToolResult.Failure("Invalid parameter range: hour should be 0-23, minute should be 0-59")
        }

        val message = args["message"]?.jsonPrimitive?.content ?: ""
        val repeatDays = try {
            AlarmSchedule.parseDays(args["repeat_days"])
        } catch (e: IllegalArgumentException) {
            return ToolResult.Failure(e.message ?: "Invalid repeat_days")
        }
        val repeat = AlarmSchedule.repeat(repeatDays)

        val taskName = if (message.isNotEmpty()) "Alarm: $message" else "Alarm ${String.format("%02d:%02d", hour, minute)}"
        val alarmMessage = if (message.isNotEmpty()) message else "Alarm fired"

        val store = ScheduledTaskStore(ctx)
        val task = ScheduledTask(
            name = taskName,
            message = alarmMessage,
            hour = hour,
            minute = minute,
            repeat = repeat,
            enabled = true,
            isAlarm = true,
            repeatDays = repeatDays,
        )
        store.addTask(task)
        ScheduledTaskManager.scheduleAlarm(ctx, task)

        return ToolResult.Success(buildJsonObject {
            put("id", task.id)
            put("name", taskName)
            put("hour", hour)
            put("minute", minute)
            put("repeat", repeat.name.lowercase())
            put("is_alarm", true)
            put("repeat_days", kotlinx.serialization.json.JsonArray(repeatDays.map { kotlinx.serialization.json.JsonPrimitive(it) }))
        }.toString())
    }

    @Suppress("MissingPermission")
    private fun handleGetLocation(): ToolResult {
        val ctx = getApplication<Application>()

        if (!AppPermissions.hasLocation(ctx)) {
            return ToolResult.Failure("Location permission not granted, please allow it in Settings > Permission management")
        }

        val locationManager = ctx.getSystemService(Context.LOCATION_SERVICE) as LocationManager

        val providers = listOf(
            LocationManager.GPS_PROVIDER,
            LocationManager.NETWORK_PROVIDER,
            LocationManager.PASSIVE_PROVIDER,
        )

        var bestLocation: Location? = null
        for (provider in providers) {
            if (!locationManager.isProviderEnabled(provider)) continue
            val loc = try { locationManager.getLastKnownLocation(provider) } catch (_: Exception) { null }
            if (loc != null && (bestLocation == null || loc.time > bestLocation.time)) {
                bestLocation = loc
            }
        }

        if (bestLocation == null) {
            return ToolResult.Failure("Unable to get location, please ensure GPS or network location is enabled")
        }

        val gcj02 = dev.clawseed.demo.CoordinateConverter.wgs84ToGcj02(bestLocation.latitude, bestLocation.longitude)

        val result = buildJsonObject {
            put("latitude", gcj02.latitude)
            put("longitude", gcj02.longitude)
            put("accuracy_meters", bestLocation.accuracy.toDouble())
            put("provider", bestLocation.provider ?: "")
        }

        try {
            val geocoder = Geocoder(ctx, Locale.getDefault())
            @Suppress("DEPRECATION")
            val addresses = geocoder.getFromLocation(bestLocation.latitude, bestLocation.longitude, 1)
            if (!addresses.isNullOrEmpty()) {
                val addr = addresses[0]
                val additional = buildJsonObject {
                    addr.locality?.let { put("city", it) }
                    addr.adminArea?.let { put("province", it) }
                    addr.subLocality?.let { put("district", it) }
                    addr.getAddressLine(0)?.let { put("address", it) }
                }
                // Merge additional fields into result
                val merged = kotlinx.serialization.json.buildJsonObject {
                    result.forEach { (k, v) -> put(k, v) }
                    additional.forEach { (k, v) -> put(k, v) }
                }
                return ToolResult.Success(merged.toString())
            }
        } catch (_: Exception) {
            // Geocoder not available on this device
        }

        return ToolResult.Success(result.toString())
    }
}

internal class SessionSwitchVersionGate {
    private var lastVersion: Int? = null

    fun tryAcquire(version: Int): Boolean {
        if (lastVersion == version) return false
        lastVersion = version
        return true
    }
}
