package dev.clawseed.sdk.android

import dev.clawseed.sdk.core.ClawSeedSession
import dev.clawseed.sdk.core.model.ChatEvent
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import java.util.concurrent.atomic.AtomicLong

/**
 * Accumulates raw [ChatEvent] values into UI-friendly streaming and history state.
 */
class ChatAccumulator(private val session: ClawSeedSession) {

    private val _streamingContent = MutableStateFlow("")
    /** Streaming assistant text for the current turn. */
    val streamingContent: StateFlow<String> = _streamingContent.asStateFlow()

    private val _thinkingContent = MutableStateFlow("")
    /** Streaming reasoning text for the current turn. */
    val thinkingContent: StateFlow<String> = _thinkingContent.asStateFlow()

    private val _isGenerating = MutableStateFlow(false)
    val isGenerating: StateFlow<Boolean> = _isGenerating.asStateFlow()

    private val _error = MutableStateFlow<String?>(null)
    val error: StateFlow<String?> = _error.asStateFlow()

    private val _messages = MutableStateFlow<List<AccumulatedMessage>>(emptyList())
    /** Completed message history accumulated from chat events. */
    val messages: StateFlow<List<AccumulatedMessage>> = _messages.asStateFlow()

    private val _sessionTitle = MutableStateFlow<String?>(null)
    /** Latest session title announced by the gateway. */
    val sessionTitle: StateFlow<String?> = _sessionTitle.asStateFlow()

    private val idCounter = AtomicLong(0)
    private var collectionJob: Job? = null
    private var publicationJob: Job? = null
    private var collectionScope: CoroutineScope? = null
    private val textBuffer = StringBuilder()
    private val thinkingBuffer = StringBuilder()
    private var publishedFirstChunk = false
    /** The currently streaming reasoning block, if any. */
    private var activeThinkingId: String? = null
    private var activeThinkingTimestamp: Long = 0L

    private fun publishBuffers() {
        _streamingContent.value = textBuffer.toString()
        _thinkingContent.value = thinkingBuffer.toString()
        publishThinkingBlock()
    }

    /**
     * Publishes the current reasoning buffer into the ordered message stream.
     * The entry is updated in place so a streaming block keeps one stable key.
     */
    private fun publishThinkingBlock(active: Boolean = true) {
        val id = activeThinkingId ?: return
        val content = thinkingBuffer.toString()
        val message = AccumulatedMessage.Thinking(
            id = id,
            timestamp = activeThinkingTimestamp,
            active = active,
            content = content,
        )
        val index = _messages.value.indexOfFirst { it.id == id }
        if (index < 0) {
            append(message)
        } else if (_messages.value[index] != message) {
            _messages.value = _messages.value.toMutableList().apply { set(index, message) }
        }
    }

    /** Ends the current reasoning block without removing it from the timeline. */
    private fun closeThinkingBlock() {
        if (activeThinkingId != null) {
            publishThinkingBlock(active = false)
            activeThinkingId = null
            activeThinkingTimestamp = 0L
        }
        thinkingBuffer.setLength(0)
        _thinkingContent.value = ""
    }

    private fun schedulePublication() {
        // Show the first chunk immediately, then merge bursts into bounded UI updates.
        if (!publishedFirstChunk) {
            publishBuffers()
            publishedFirstChunk = true
        }
        val scope = collectionScope
        if (scope == null) {
            // Store-driven consumption has no collector scope; publish inline.
            publishBuffers()
            return
        }
        if (publicationJob == null) publicationJob = scope.launch {
            delay(40)
            publishBuffers()
            publicationJob = null
        }
    }

    private fun clearBuffers() {
        publicationJob?.cancel()
        publicationJob = null
        // Keep the latest reasoning text in the ordered history even when a
        // turn ends through abort/error instead of Done.
        closeThinkingBlock()
        textBuffer.setLength(0)
        thinkingBuffer.setLength(0)
        _streamingContent.value = ""
        _thinkingContent.value = ""
        publishedFirstChunk = false
    }

    /** Release event collection when the owning session leaves the pool. */
    fun stop() {
        collectionJob?.cancel()
        collectionJob = null
        clearBuffers()
        collectionScope = null
    }
    private var currentTurnFlushed = false
    private var regenerating = false
    private var compactionMessageId: String? = null
    private var debugMessageId: String? = null
    private var pendingEstimatedTokens: Int? = null
    private var pendingEstimatedToolTokens: Int? = null
    var generationId: Long = 0
        private set

    /** Consumes a single already-ordered event (used by the app-level session store). */
    fun consume(event: ChatEvent) {
        handleEvent(event)
    }

    /**
     * Replaces the live turn projection with a runtime snapshot.
     * Completed history lives in persisted history; this resets the accumulator
     * to only the in-flight turn (or empty when idle).
     */
    fun applySnapshot(activeTurn: ChatEvent.ActiveTurn?, running: Boolean) {
        publicationJob?.cancel()
        publicationJob = null
        closeThinkingBlock()
        textBuffer.setLength(0)
        thinkingBuffer.setLength(0)
        _streamingContent.value = ""
        _thinkingContent.value = ""
        publishedFirstChunk = false
        _messages.value = emptyList()
        _error.value = null
        currentTurnFlushed = false
        regenerating = false
        compactionMessageId = null
        debugMessageId = null
        clearPendingDebugEstimates()
        generationId++
        if (activeTurn == null) {
            _isGenerating.value = running
            return
        }
        if (activeTurn.imageContextOmittedIds.isNotEmpty()) {
            append(AccumulatedMessage.System(
                id = nextId(),
                timestamp = System.currentTimeMillis(),
                content = "部分历史图片已超出本轮图片上下文，仍可查看；如需继续询问这些图片，请重新附图。",
            ))
        }
        activeTurn.debugPrompt?.let { handleEvent(it) }
        var lastTimelineKind: String? = null
        var lastTimelineThinking: Triple<String, Long, String>? = null
        for (element in activeTurn.timeline) {
            val item = element as? JsonObject ?: continue
            val kind = item["kind"]?.jsonPrimitive?.contentOrNull
            lastTimelineKind = kind
            when (kind) {
                "thinking" -> {
                    val id = nextId()
                    val timestamp = System.currentTimeMillis()
                    val content = item["content"]?.jsonPrimitive?.contentOrNull.orEmpty()
                    lastTimelineThinking = Triple(id, timestamp, content)
                    append(AccumulatedMessage.Thinking(
                        id = id,
                        timestamp = timestamp,
                        content = content,
                        active = false,
                    ))
                }
                "tool_call" -> {
                    val args = item["args"]?.let { args ->
                        if (args is JsonObject) args.toString() else args.jsonPrimitive.contentOrNull ?: "{}"
                    } ?: "{}"
                    append(AccumulatedMessage.ToolCall(
                        id = nextId(),
                        timestamp = System.currentTimeMillis(),
                        callId = item["id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                        name = item["name"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                        args = args,
                    ))
                }
                "tool_result" -> append(AccumulatedMessage.ToolResult(
                    id = nextId(),
                    timestamp = System.currentTimeMillis(),
                    callId = item["id"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                    name = item["name"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                    output = item["output"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                    success = item["success"]?.jsonPrimitive?.booleanOrNull,
                ))
            }
        }
        if (activeTurn.text.isNotEmpty()) {
            textBuffer.append(activeTurn.text)
            _streamingContent.value = activeTurn.text
            publishedFirstChunk = true
        }
        val timelineThinking = lastTimelineThinking
        if (timelineThinking != null && lastTimelineKind == "thinking" && activeTurn.text.isEmpty() && running) {
            // Continue an in-flight reasoning block from the snapshot so later
            // thinking deltas append to the same row instead of starting a new
            // partial block.
            activeThinkingId = timelineThinking.first
            activeThinkingTimestamp = timelineThinking.second
            thinkingBuffer.setLength(0)
            thinkingBuffer.append(timelineThinking.third)
            publishThinkingBlock(active = true)
            _thinkingContent.value = timelineThinking.third
        } else if (activeTurn.thinking.isNotEmpty()) {
            if (timelineThinking == null) {
                val id = nextId()
                val timestamp = System.currentTimeMillis()
                if (running) {
                    activeThinkingId = id
                    activeThinkingTimestamp = timestamp
                    thinkingBuffer.setLength(0)
                    thinkingBuffer.append(activeTurn.thinking)
                    publishThinkingBlock(active = true)
                } else {
                    append(AccumulatedMessage.Thinking(
                        id = id,
                        timestamp = timestamp,
                        content = activeTurn.thinking,
                        active = false,
                    ))
                }
            }
            _thinkingContent.value = activeTurn.thinking
        }
        _isGenerating.value = running
    }

    /** Clears the live turn projection after persisted history takes over. */
    fun clearLiveProjection(keepError: Boolean = true) {
        publicationJob?.cancel()
        publicationJob = null
        closeThinkingBlock()
        textBuffer.setLength(0)
        thinkingBuffer.setLength(0)
        _streamingContent.value = ""
        _thinkingContent.value = ""
        publishedFirstChunk = false
        _messages.value = emptyList()
        _isGenerating.value = false
        if (!keepError) _error.value = null
        currentTurnFlushed = false
        regenerating = false
        compactionMessageId = null
        debugMessageId = null
        clearPendingDebugEstimates()
        generationId++
    }

    /** Starts collecting [session] events inside [scope]. */
    fun startIn(scope: CoroutineScope) {
        collectionJob?.cancel()
        collectionScope = scope
        collectionJob = scope.launch {
            session.events.collect { event -> handleEvent(event) }
        }
    }

    /** Records a local user message so UI state stays aligned with sent input.
     *  Clears streaming buffers defensively — a new user turn always starts fresh,
     *  preventing any residual content from a previous turn leaking into the next. */
    /** Appends a user message that arrived mid-turn (steer/queued dispatch)
     *  without resetting the active turn or its streaming buffers. */
    fun appendInjectedUserMessage(content: String, media: List<dev.clawseed.sdk.core.model.MediaRef> = emptyList()) {
        closeThinkingBlock()
        append(AccumulatedMessage.User(
            id = nextId(),
            timestamp = System.currentTimeMillis(),
            content = content,
            media = media,
        ))
    }

    fun addUserMessage(content: String, media: List<dev.clawseed.sdk.core.model.MediaRef> = emptyList()) {
        beginTurn()
        append(AccumulatedMessage.User(
            id = nextId(),
            timestamp = System.currentTimeMillis(),
            content = content,
            media = media,
        ))
    }

    /** Prepares the accumulator for a regenerate: clears the last assistant turn but keeps the user message.
     *  Also clears streaming buffers so the regenerated response starts fresh. */
    fun prepareRegenerate() {
        beginTurn()
        val messages = _messages.value
        val lastUserIndex = messages.indexOfLast { it is AccumulatedMessage.User }
        if (lastUserIndex < 0) return
        // Remove everything after the last user message (assistant responses, tool calls, etc.)
        // but keep the user message itself — the server does NOT re-emit it as a ChatEvent.
        _messages.value = messages.subList(0, lastUserIndex + 1).toList()
        clearBuffers()
        regenerating = true
        currentTurnFlushed = false
    }

    /** Clears all accumulated state for session switching or full reset. */
    fun reset() {
        finishTurn()
        clearError()
        clearBuffers()
        _messages.value = emptyList()
        _sessionTitle.value = null
        idCounter.set(0)
        currentTurnFlushed = false
        regenerating = false
        compactionMessageId = null
        debugMessageId = null
        clearPendingDebugEstimates()
    }

    private fun beginTurn() {
        generationId++
        clearBuffers()
        compactionMessageId = null
        debugMessageId = null
        clearPendingDebugEstimates()
        currentTurnFlushed = false
        clearError()
        _isGenerating.value = true
    }

    fun finishTurn() {
        clearBuffers()
        debugMessageId = null
        clearPendingDebugEstimates()
        _isGenerating.value = false
    }

    fun finishTurnIfCurrent(id: Long) {
        if (id == generationId) finishTurn()
    }

    fun clearError() {
        _error.value = null
    }

    /** Surface a non-turn error (for example a rejected queue action). */
    fun setError(message: String) {
        _error.value = message
    }

    fun failTurn(message: String) {
        finishTurn()
        _error.value = message
    }

    private fun handleEvent(event: ChatEvent) {
        when (event) {
            is ChatEvent.ImageContext -> {
                if (event.omittedIds.isNotEmpty()) append(AccumulatedMessage.System(
                    id = nextId(), timestamp = System.currentTimeMillis(),
                    content = "部分历史图片已超出本轮图片上下文，仍可查看；如需继续询问这些图片，请重新附图。",
                ))
            }
            is ChatEvent.TextChunk -> {
                _isGenerating.value = true
                currentTurnFlushed = false
                closeThinkingBlock()
                textBuffer.append(event.content)
                schedulePublication()
            }
            is ChatEvent.ThinkingChunk -> {
                _isGenerating.value = true
                currentTurnFlushed = false
                if (activeThinkingId == null) {
                    activeThinkingId = nextId()
                    activeThinkingTimestamp = System.currentTimeMillis()
                }
                thinkingBuffer.append(event.content)
                schedulePublication()
            }
            is ChatEvent.ChunkReset -> {
                // The gateway sends chunk_reset immediately before the
                // authoritative done event so clients can discard any
                // provisional draft text collected during tool use.
                textBuffer.setLength(0)
                _streamingContent.value = ""
                currentTurnFlushed = false
            }
            is ChatEvent.Done -> {
                val hasPendingBuffers = textBuffer.isNotEmpty() || thinkingBuffer.isNotEmpty()
                if (hasPendingBuffers || !currentTurnFlushed) {
                    flushBuffers(event.fullResponse)
                } else {
                    reconcileCompletedAssistantMessage(event.fullResponse)
                }
                event.metrics?.let { metrics ->
                    val exactInputTokens = metrics.inputTokens
                        ?.coerceAtMost(Int.MAX_VALUE.toLong())
                        ?.toInt()
                    val updatedMessages = _messages.value.toMutableList()
                    val index = _messages.value.indexOfLast { it is AccumulatedMessage.Assistant }
                    val userIndex = _messages.value.indexOfLast { it is AccumulatedMessage.User }
                    if (index > userIndex) {
                        val assistant = updatedMessages[index] as AccumulatedMessage.Assistant
                        updatedMessages[index] = assistant.copy(
                            metrics = metrics,
                            // Once Done arrives this is the exact input from
                            // the latest provider request, not a prediction.
                            estimatedTokens = exactInputTokens ?: assistant.estimatedTokens,
                        )
                    }
                    if (exactInputTokens != null) {
                        pendingEstimatedTokens = exactInputTokens
                        debugMessageId?.let { debugId ->
                            val debugIndex = updatedMessages.indexOfFirst { it.id == debugId }
                            if (debugIndex >= 0) {
                                val debug = updatedMessages[debugIndex] as? AccumulatedMessage.Debug
                                if (debug != null) {
                                    updatedMessages[debugIndex] = debug.copy(
                                        estimatedTokens = exactInputTokens,
                                    )
                                }
                            }
                        }
                    }
                    if (updatedMessages != _messages.value) {
                        _messages.value = updatedMessages
                    }
                }
                currentTurnFlushed = true
                _isGenerating.value = false
            }
            is ChatEvent.ToolCallStarted -> {
                _isGenerating.value = true
                // A subsequent reasoning chunk belongs after this tool call.
                closeThinkingBlock()
                append(AccumulatedMessage.ToolCall(
                    id = nextId(),
                    timestamp = System.currentTimeMillis(),
                    callId = event.id,
                    name = event.name,
                    args = event.args.toString(),
                ))
            }
            is ChatEvent.ToolCallCompleted -> {
                append(AccumulatedMessage.ToolResult(
                    id = nextId(),
                    timestamp = System.currentTimeMillis(),
                    callId = event.id,
                    name = event.name,
                    output = event.output,
                    presentation = event.presentation,
                    success = event.success,
                ))
            }
            is ChatEvent.Aborted -> {
                finishTurn()
                append(AccumulatedMessage.System(
                    id = nextId(),
                    timestamp = System.currentTimeMillis(),
                    content = "Generation aborted.",
                ))
                currentTurnFlushed = false
            }
            is ChatEvent.TitleUpdated -> {
                _sessionTitle.value = event.title
            }
            is ChatEvent.Error -> {
                failTurn(event.message)
                append(AccumulatedMessage.Error(
                    id = nextId(),
                    timestamp = System.currentTimeMillis(),
                    message = event.message,
                ))
            }
            is ChatEvent.DebugPrompt -> {
                pendingEstimatedTokens = event.estimatedTokens
                pendingEstimatedToolTokens = event.estimatedToolTokens
                val id = debugMessageId ?: nextId().also { debugMessageId = it }
                upsertDebug(AccumulatedMessage.Debug(
                    id = id,
                    timestamp = System.currentTimeMillis(),
                    messagesJson = event.messages,
                    estimatedTokens = event.estimatedTokens,
                    toolsJson = event.toolsJson,
                    estimatedToolTokens = event.estimatedToolTokens,
                ))
            }
            is ChatEvent.ContextCompactionStarted -> {
                _isGenerating.value = true
                val id = compactionMessageId ?: nextId().also { compactionMessageId = it }
                upsertCompaction(AccumulatedMessage.ContextCompaction(
                    id = id,
                    timestamp = System.currentTimeMillis(),
                    beforeTokens = event.beforeTokens,
                    sourceTokens = event.sourceTokens,
                    totalChunks = event.totalChunks,
                ))
            }
            is ChatEvent.ContextCompactionProgress -> {
                val current = _messages.value
                    .filterIsInstance<AccumulatedMessage.ContextCompaction>()
                    .lastOrNull { it.id == compactionMessageId }
                val id = compactionMessageId ?: nextId().also { compactionMessageId = it }
                upsertCompaction(AccumulatedMessage.ContextCompaction(
                    id = id,
                    timestamp = current?.timestamp ?: System.currentTimeMillis(),
                    beforeTokens = current?.beforeTokens ?: 0,
                    sourceTokens = current?.sourceTokens ?: 0,
                    completedChunks = event.completedChunks,
                    totalChunks = event.totalChunks,
                    stage = event.stage,
                ))
            }
            is ChatEvent.ContextCompactionCompleted -> {
                val current = _messages.value
                    .filterIsInstance<AccumulatedMessage.ContextCompaction>()
                    .lastOrNull { it.id == compactionMessageId }
                val id = compactionMessageId ?: nextId().also { compactionMessageId = it }
                upsertCompaction(AccumulatedMessage.ContextCompaction(
                    id = id,
                    timestamp = System.currentTimeMillis(),
                    beforeTokens = event.beforeTokens,
                    sourceTokens = current?.sourceTokens ?: 0,
                    completedChunks = current?.completedChunks ?: 0,
                    totalChunks = current?.totalChunks ?: 0,
                    afterTokens = event.afterTokens,
                    summaryTokens = event.summaryTokens,
                    stage = "completed",
                ))
                compactionMessageId = null
            }
            is ChatEvent.ContextCompactionFailed -> {
                val current = _messages.value
                    .filterIsInstance<AccumulatedMessage.ContextCompaction>()
                    .lastOrNull { it.id == compactionMessageId }
                val id = compactionMessageId ?: nextId().also { compactionMessageId = it }
                upsertCompaction(AccumulatedMessage.ContextCompaction(
                    id = id,
                    timestamp = System.currentTimeMillis(),
                    beforeTokens = event.beforeTokens,
                    sourceTokens = current?.sourceTokens ?: 0,
                    completedChunks = current?.completedChunks ?: 0,
                    totalChunks = current?.totalChunks ?: 0,
                    stage = "failed",
                    error = event.message,
                ))
                compactionMessageId = null
            }
            // SessionStarted, Connected, ToolsRegistered, ResultAcknowledged — no accumulation needed
            is ChatEvent.SessionStarted,
            is ChatEvent.Connected,
            is ChatEvent.ToolsRegistered,
            is ChatEvent.ResultAcknowledged,
            is ChatEvent.BackgroundJobCompleted,
            is ChatEvent.AskUserRequested,
            is ChatEvent.AskUserAcknowledged,
            is ChatEvent.ApprovalRequested,
            is ChatEvent.ApprovalDecided,
            is ChatEvent.ApprovalPolicy,
            is ChatEvent.ApprovalAcknowledged,
            is ChatEvent.ToolCallRequested,
            is ChatEvent.SessionSnapshot,
            is ChatEvent.SessionSnapshotChunk,
            is ChatEvent.SessionResumed,
            is ChatEvent.ResyncRequired,
            is ChatEvent.TransportNotice,
            is ChatEvent.AgentStarted,
            is ChatEvent.AgentEnded,
            is ChatEvent.MessageAck,
            is ChatEvent.QueueUpdated,
            is ChatEvent.QueueUpdateAck,
            is ChatEvent.UserMessageInjected,
            is ChatEvent.UnknownEvent -> {}
        }
    }

    private fun flushBuffers(fullResponseFallback: String? = null) {
        // Reasoning blocks are appended as they stream, which preserves their
        // position relative to tool calls. Done only closes the active block
        // before appending the final assistant response.
        closeThinkingBlock()
        val completedContent = fullResponseFallback
            ?.takeIf { it.isNotEmpty() }
            ?: textBuffer.toString()
        val (estimatedTokens, estimatedToolTokens) = consumePendingDebugEstimates()
        if (completedContent.isNotEmpty()) {
            append(AccumulatedMessage.Assistant(
                id = nextId(),
                timestamp = System.currentTimeMillis(),
                content = completedContent,
                estimatedTokens = estimatedTokens,
                estimatedToolTokens = estimatedToolTokens,
            ))
        }
        clearBuffers()
    }

    private fun reconcileCompletedAssistantMessage(fullResponse: String) {
        if (fullResponse.isEmpty()) {
            return
        }

        val turnStartIndex = _messages.value.indexOfLast { it is AccumulatedMessage.User }.let { index ->
            if (index >= 0) index + 1 else 0
        }
        val assistantIndices = _messages.value.indices.filter { index ->
            index >= turnStartIndex && _messages.value[index] is AccumulatedMessage.Assistant
        }

        if (assistantIndices.isEmpty()) {
            val (estimatedTokens, estimatedToolTokens) = consumePendingDebugEstimates()
            append(AccumulatedMessage.Assistant(
                id = nextId(),
                timestamp = System.currentTimeMillis(),
                content = fullResponse,
                estimatedTokens = estimatedTokens,
                estimatedToolTokens = estimatedToolTokens,
            ))
            return
        }

        val assistantContent = assistantIndices.joinToString(separator = "") { index ->
            (_messages.value[index] as AccumulatedMessage.Assistant).content
        }
        if (assistantContent == fullResponse || !fullResponse.startsWith(assistantContent)) {
            return
        }

        val lastAssistantIndex = assistantIndices.last()
        val lastAssistant = _messages.value[lastAssistantIndex] as AccumulatedMessage.Assistant
        val missingSuffix = fullResponse.removePrefix(assistantContent)
        if (missingSuffix.isEmpty()) {
            return
        }

        val updatedMessages = _messages.value.toMutableList()
        updatedMessages[lastAssistantIndex] = lastAssistant.copy(
            content = lastAssistant.content + missingSuffix,
        )
        _messages.value = updatedMessages
    }

    private fun append(msg: AccumulatedMessage) {
        _messages.value = _messages.value + msg
    }

    private fun upsertCompaction(msg: AccumulatedMessage.ContextCompaction) {
        val index = _messages.value.indexOfFirst { it.id == msg.id }
        if (index < 0) {
            append(msg)
        } else {
            _messages.value = _messages.value.toMutableList().apply { set(index, msg) }
        }
    }

    private fun upsertDebug(msg: AccumulatedMessage.Debug) {
        val index = _messages.value.indexOfFirst { it.id == msg.id }
        if (index < 0) {
            append(msg)
        } else {
            _messages.value = _messages.value.toMutableList().apply { set(index, msg) }
        }
    }

    private fun clearPendingDebugEstimates() {
        pendingEstimatedTokens = null
        pendingEstimatedToolTokens = null
    }

    private fun consumePendingDebugEstimates(): Pair<Int?, Int?> {
        val estimates = pendingEstimatedTokens to pendingEstimatedToolTokens
        clearPendingDebugEstimates()
        return estimates
    }

    private fun nextId(): String = "msg-${idCounter.incrementAndGet()}"
}
