package dev.clawseed.sdk.android

import dev.clawseed.sdk.core.ChatSyncState
import dev.clawseed.sdk.core.ClawSeedSession
import dev.clawseed.sdk.core.model.ChatEvent
import dev.clawseed.sdk.core.model.ConnectionState
import dev.clawseed.sdk.core.model.MediaRef
import dev.clawseed.sdk.core.model.PendingPrompt
import dev.clawseed.sdk.core.model.SendMode
import dev.clawseed.sdk.core.model.SessionHistory
import dev.clawseed.sdk.core.model.SessionMessage
import dev.clawseed.sdk.core.model.seq
import dev.clawseed.sdk.core.model.turnId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonElement
import java.util.UUID

/** App-layer hooks invoked by [ChatSessionStore]; notifications/leases are injected here. */
interface ChatSessionListener {
    fun onTurnCompleted(sessionId: String, turnId: String?, runId: String?, response: String) {}
    fun onTurnFailed(sessionId: String, turnId: String?, runId: String?, error: String) {}
    fun onBackgroundJobCompleted(sessionId: String, event: ChatEvent.BackgroundJobCompleted) {}
}

/**
 * Application-scoped session projection store.
 *
 * Owns each session's event pipeline, streaming projection, sync cursor and
 * re-sync state machine. UI (ViewModel) only observes handles; notifications
 * and keep-alive leases are driven through [ChatSessionListener].
 */
class ChatSessionStore(
    private val scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Default),
) {
    private val lock = Any()
    private val entries = LinkedHashMap<String, SessionEntry>()
    private val notifiedTurns = LinkedHashSet<String>()

    private val _generatingSessionIds = MutableStateFlow<Set<String>>(emptySet())
    val generatingSessionIds: StateFlow<Set<String>> = _generatingSessionIds.asStateFlow()
    private val _generatingSessionCount = MutableStateFlow(0)
    val generatingSessionCount: StateFlow<Int> = _generatingSessionCount.asStateFlow()

    @Volatile
    var listener: ChatSessionListener? = null

    /** A session's UI projection handle. */
    class SessionHandle internal constructor(internal val entry: SessionEntry) {
        val sessionId: String get() = entry.sessionId
        val accumulator: ChatAccumulator get() = entry.accumulator
        val history: StateFlow<List<SessionMessage>> get() = entry.history
        val pendingQuestion: StateFlow<ChatEvent.AskUserRequested?> get() = entry.pendingQuestion
        val questionSubmitting: StateFlow<Boolean> get() = entry.questionSubmitting
        val pendingApproval: StateFlow<ChatEvent.ApprovalRequested?> get() = entry.pendingApproval
        val approvalAutoApprove: StateFlow<Boolean> get() = entry.approvalAutoApprove
        val sync: StateFlow<ChatSyncState> get() = entry.sync
        val sessionTitle: StateFlow<String?> get() = entry.accumulator.sessionTitle
        val isGenerating: StateFlow<Boolean> get() = entry.accumulator.isGenerating
        val streamingContent: StateFlow<String> get() = entry.accumulator.streamingContent
        val thinkingContent: StateFlow<String> get() = entry.accumulator.thinkingContent
        val messages: StateFlow<List<AccumulatedMessage>> get() = entry.accumulator.messages
        val error: StateFlow<String?> get() = entry.accumulator.error
        val pendingPrompts: StateFlow<List<PendingPrompt>> get() = entry.pendingPrompts

        fun sendMessage(
            session: ClawSeedSession,
            content: String,
            debug: Boolean = false,
            media: List<MediaRef> = emptyList(),
            runId: String? = null,
            expectedSessionId: String? = null,
            mode: SendMode = SendMode.NOW,
        ): Boolean = entry.store.sendMessage(
            sessionId, session, content, debug, media, runId, expectedSessionId, mode,
        )

        fun updateQueue(itemId: String, action: String, session: ClawSeedSession? = null): Boolean =
            entry.store.updateQueue(sessionId, itemId, action, session)

        fun regenerate(session: ClawSeedSession, debug: Boolean = false): Boolean =
            entry.store.regenerate(sessionId, session, debug)

        fun abort(session: ClawSeedSession? = null): Job? =
            entry.store.abort(sessionId, session)

        fun refreshHistory() {
            entry.store.refreshHistory(sessionId)
        }

        fun answerQuestion(status: String, answer: JsonElement? = null): Boolean {
            val request = pendingQuestion.value ?: return false
            return entry.store.answerQuestion(this, request, status, answer)
        }

        fun respondApproval(decision: String): Boolean {
            val request = pendingApproval.value ?: return false
            return entry.store.respondApproval(this, request, decision)
        }

        fun setApprovalAutoApprove(enabled: Boolean): Boolean =
            entry.store.setApprovalAutoApprove(this, enabled)

        fun clearError() {
            accumulator.clearError()
        }
    }

    internal class SessionEntry(
        val store: ChatSessionStore,
        val sessionId: String,
        firstSession: ClawSeedSession,
    ) {
        val accumulator = ChatAccumulator(firstSession)
        val _history = MutableStateFlow<List<SessionMessage>>(emptyList())
        val history: StateFlow<List<SessionMessage>> = _history.asStateFlow()
        val _pendingQuestion = MutableStateFlow<ChatEvent.AskUserRequested?>(null)
        val pendingQuestion: StateFlow<ChatEvent.AskUserRequested?> = _pendingQuestion.asStateFlow()
        val _questionSubmitting = MutableStateFlow(false)
        val questionSubmitting: StateFlow<Boolean> = _questionSubmitting.asStateFlow()
        val _pendingApproval = MutableStateFlow<ChatEvent.ApprovalRequested?>(null)
        val pendingApproval: StateFlow<ChatEvent.ApprovalRequested?> = _pendingApproval.asStateFlow()
        val _approvalAutoApprove = MutableStateFlow(false)
        val approvalAutoApprove: StateFlow<Boolean> = _approvalAutoApprove.asStateFlow()
        val _pendingPrompts = MutableStateFlow<List<PendingPrompt>>(emptyList())
        val pendingPrompts: StateFlow<List<PendingPrompt>> = _pendingPrompts.asStateFlow()
        val _sync = MutableStateFlow(ChatSyncState())
        val sync: StateFlow<ChatSyncState> = _sync.asStateFlow()
        val mutex = Mutex()
        val attachmentLock = Any()
        val jobs = HashMap<ClawSeedSession, Job>()
        val connectionJobs = HashMap<ClawSeedSession, Job>()
        var reconcileJob: Job? = null
        var epoch: String? = null
        var lastSeq: Long? = null
        var historyVersion: Long = 0
        var historyLoaded: Boolean = false
        var state: String = "idle"
        var turnId: String? = null
        var knownRunningTurnId: String? = null
        var awaitingSync: Boolean = false
    }

    /** Attach a connection to (or create) a session projection. */
    fun attach(sessionId: String, session: ClawSeedSession): SessionHandle {
        val entry = synchronized(lock) {
            entries[sessionId] ?: SessionEntry(this, sessionId, session).also {
                entries[sessionId] = it
                scope.launch {
                    it.accumulator.isGenerating.collect { refreshGenerating() }
                }
            }
        }
        var added = false
        synchronized(entry.attachmentLock) {
            if (session !in entry.jobs) {
                entry.jobs[session] = scope.launch {
                    session.events.collect { event ->
                        entry.mutex.withLock { processEvent(entry, session, event) }
                    }
                }
                entry.connectionJobs[session] = scope.launch {
                    session.connectionState.collect { state ->
                        if (state != ConnectionState.CONNECTED) {
                            scheduleReconcile(entry, session)
                        } else {
                            synchronized(entry.attachmentLock) {
                                entry.reconcileJob?.cancel()
                                entry.reconcileJob = null
                            }
                        }
                    }
                }
                added = true
            }
        }
        if (added) {
            // Hydrate from the latest cached snapshot, then request a fresh
            // sync to fill any gap between connect and store attachment.
            scope.launch {
                entry.mutex.withLock {
                    session.snapshot.value?.let { applySnapshot(entry, session, it, notifyMissed = false) }
                    if (!entry.historyLoaded) {
                        fetchAndApplyHistory(entry, session)
                    }
                }
                session.requestSync()
            }
        }
        return SessionHandle(entry)
    }

    fun get(sessionId: String): SessionHandle? =
        synchronized(lock) { entries[sessionId]?.let(::SessionHandle) }

    fun detach(sessionId: String, session: ClawSeedSession? = null) {
        val entry = synchronized(lock) { entries[sessionId] } ?: return
        var dispose = false
        synchronized(entry.attachmentLock) {
            if (session == null) {
                entry.jobs.values.forEach { it.cancel() }
                entry.jobs.clear()
                entry.connectionJobs.values.forEach { it.cancel() }
                entry.connectionJobs.clear()
                dispose = true
            } else {
                entry.jobs.remove(session)?.cancel()
                entry.connectionJobs.remove(session)?.cancel()
                dispose = entry.jobs.isEmpty()
            }
            if (dispose) {
                entry.reconcileJob?.cancel()
                entry.reconcileJob = null
            }
        }
        if (dispose) {
            entry.accumulator.stop()
            synchronized(lock) { entries.remove(sessionId, entry) }
            refreshGenerating()
        }
    }

    fun sendMessage(
        sessionId: String,
        session: ClawSeedSession,
        content: String,
        debug: Boolean = false,
        media: List<MediaRef> = emptyList(),
        runId: String? = null,
        expectedSessionId: String? = null,
        mode: SendMode = SendMode.NOW,
    ): Boolean {
        val entry = entryOrNull(sessionId) ?: return false
        if ((content.isBlank() && media.isEmpty()) ||
            session.connectionState.value != ConnectionState.CONNECTED
        ) return false
        if (expectedSessionId != null && session.sessionInfo.value?.sessionId != expectedSessionId) return false
        val generating = entry.accumulator.isGenerating.value
        val effective = if (generating) {
            if (mode == SendMode.NOW) SendMode.STEER else mode
        } else {
            SendMode.NOW
        }
        val requestId = UUID.randomUUID().toString()
        if (generating) {
            val status = when (effective) {
                SendMode.INTERRUPT -> "stopping"
                SendMode.QUEUE -> "sending"
                else -> "sending"
            }
            val pending = PendingPrompt(
                requestId = requestId,
                content = content.ifBlank { "[media]" },
                mode = effective.wire,
                status = status,
            )
            entry._pendingPrompts.value = entry._pendingPrompts.value + pending
        } else {
            entry.accumulator.addUserMessage(content, media)
        }
        refreshGenerating()
        return runCatching {
            if (runId != null) {
                session.sendMessage(content, debug, media.map { it.mediaId }, effective, requestId, runId)
            } else {
                session.sendMessage(content, debug, media.map { it.mediaId }, effective, requestId)
            }
        }.onFailure { error ->
            if (generating) {
                markPendingFailed(entry, requestId, error.message ?: "Failed to send message")
            } else {
                entry.accumulator.failTurn(error.message ?: "Failed to send message")
            }
            refreshGenerating()
        }.isSuccess
    }

    fun updateQueue(
        sessionId: String,
        itemId: String,
        action: String,
        session: ClawSeedSession? = null,
    ): Boolean {
        val entry = entryOrNull(sessionId) ?: return false
        val target = session ?: activeSession(entry) ?: return false
        return runCatching { target.updateQueue(itemId, action) }.isSuccess
    }

    private fun markPendingFailed(entry: SessionEntry, requestId: String, message: String?) {
        entry._pendingPrompts.value = entry._pendingPrompts.value.map { item ->
            if (item.requestId == requestId) item.copy(status = "failed", error = message) else item
        }
    }

    private fun reconcilePending(entry: SessionEntry, inbox: List<PendingPrompt>) {
        val local = entry._pendingPrompts.value
        val merged = ArrayList<PendingPrompt>(inbox.size + local.size)
        val matchedLocal = HashSet<String>()
        for (item in inbox) {
            val existing = local.firstOrNull {
                (it.itemId != null && it.itemId == item.itemId) || it.requestId == item.requestId
            }
            if (existing != null) matchedLocal.add(existing.requestId)
            merged.add(
                (existing ?: item).copy(
                    requestId = existing?.requestId ?: item.requestId,
                    itemId = item.itemId,
                    content = item.content.ifBlank { existing?.content.orEmpty() },
                    mode = item.mode,
                    slot = item.slot,
                    status = if (item.mode == "interrupt") "stopping" else if (item.slot == "next-step") "steered" else "queued",
                    error = null,
                )
            )
        }
        for (item in local) {
            if (item.requestId in matchedLocal) continue
            if (item.status == "failed" || item.status == "sending" || item.status == "stopping") {
                // Keep local prompts that have not been reconciled yet (or failed ones).
                if (item.status == "failed" || item.status == "sending") merged.add(item)
            }
        }
        entry._pendingPrompts.value = merged
    }

    private fun handleMessageAck(entry: SessionEntry, event: ChatEvent.MessageAck) {
        if (event.status == "started") {
            entry._pendingPrompts.value = entry._pendingPrompts.value.filterNot { it.requestId == event.requestId }
            return
        }
        val pending = entry._pendingPrompts.value
        if (event.status == "failed" && pending.none { it.requestId == event.requestId }) {
            // Idle sends do not create a pending bubble; surface the rejection
            // the same way the old error frame did.
            entry.accumulator.failTurn(event.error ?: event.code ?: "Failed to send message")
            return
        }
        entry._pendingPrompts.value = pending.map { item ->
            if (item.requestId != event.requestId) return@map item
            if (event.status == "failed") {
                item.copy(status = "failed", error = event.error ?: event.code ?: "send failed")
            } else {
                item.copy(
                    itemId = event.itemId ?: item.itemId,
                    status = event.status,
                    error = null,
                )
            }
        }
    }

    fun regenerate(sessionId: String, session: ClawSeedSession, debug: Boolean = false): Boolean {
        val entry = entryOrNull(sessionId) ?: return false
        if (entry.accumulator.isGenerating.value ||
            session.connectionState.value != ConnectionState.CONNECTED
        ) return false
        // Locally drop the previous assistant turn while the gateway trims it.
        val history = entry._history.value
        val lastUser = history.indexOfLast { it.role == "user" }
        if (lastUser >= 0) entry._history.value = history.subList(0, lastUser + 1)
        entry.accumulator.prepareRegenerate()
        refreshGenerating()
        return runCatching {
            session.regenerate(debug)
        }.onFailure {
            entry.accumulator.failTurn(it.message ?: "Failed to regenerate response")
            refreshGenerating()
        }.isSuccess
    }

    fun abort(sessionId: String, session: ClawSeedSession?): Job? {
        val entry = entryOrNull(sessionId) ?: return null
        val generationId = entry.accumulator.generationId
        val target = session ?: synchronized(entry.attachmentLock) { entry.jobs.keys.firstOrNull() } ?: return null
        val turnId = entry.knownRunningTurnId ?: entry.turnId
        return scope.launch {
            try {
                withTimeoutOrNull(5_000) { target.abortTurn(turnId) }
            } finally {
                entry.accumulator.finishTurnIfCurrent(generationId)
                refreshGenerating()
            }
        }
    }

    fun answerQuestion(
        handle: SessionHandle,
        request: ChatEvent.AskUserRequested,
        status: String,
        answer: JsonElement? = null,
    ): Boolean {
        val entry = handle.entry
        if (entry.questionSubmitting.value) return false
        entry._questionSubmitting.value = true
        val session = synchronized(entry.attachmentLock) {
            val keys = entry.jobs.keys.toList()
            keys.firstOrNull { it.connectionState.value == ConnectionState.CONNECTED }
                ?: keys.firstOrNull()
        }
        if (session == null) {
            entry._questionSubmitting.value = false
            return false
        }
        return runCatching {
            session.answerQuestion(request, status, answer)
        }.onFailure { error ->
            entry._questionSubmitting.value = false
            entry.accumulator.failTurn(error.message ?: "回答发送失败")
            refreshGenerating()
        }.isSuccess
    }

    fun respondApproval(
        handle: SessionHandle,
        request: ChatEvent.ApprovalRequested,
        decision: String,
    ): Boolean {
        val entry = handle.entry
        val session = activeSession(entry) ?: return false
        return runCatching {
            session.respondApproval(request, decision)
        }.isSuccess
    }

    fun setApprovalAutoApprove(handle: SessionHandle, enabled: Boolean): Boolean {
        val entry = handle.entry
        val session = activeSession(entry) ?: return false
        return runCatching {
            session.setApprovalAutoApprove(enabled)
            entry._approvalAutoApprove.value = enabled
        }.isSuccess
    }

    private fun activeSession(entry: SessionEntry): ClawSeedSession? =
        synchronized(entry.attachmentLock) {
            val keys = entry.jobs.keys.toList()
            keys.firstOrNull { it.connectionState.value == ConnectionState.CONNECTED }
                ?: keys.firstOrNull()
        }

    /** Trigger a full history refresh for a session projection. */
    fun refreshHistory(sessionId: String) {
        val entry = entryOrNull(sessionId) ?: return
        val session = synchronized(entry.attachmentLock) { entry.jobs.keys.firstOrNull() } ?: return
        scope.launch {
            entry.mutex.withLock { fetchAndApplyHistory(entry, session) }
        }
    }

    private fun entryOrNull(sessionId: String): SessionEntry? = synchronized(lock) { entries[sessionId] }

    private fun refreshGenerating() {
        val ids = synchronized(lock) {
            entries.filterValues { it.accumulator.isGenerating.value }.keys.toSet()
        }
        _generatingSessionIds.value = ids
        _generatingSessionCount.value = ids.size
    }

    private suspend fun processEvent(entry: SessionEntry, session: ClawSeedSession, event: ChatEvent) {
        when (event) {
            is ChatEvent.SessionStarted -> {
                val epoch = event.epoch
                if (epoch != null && epoch != entry.epoch) {
                    entry.epoch = epoch
                    entry.lastSeq = null
                    entry.awaitingSync = true
                    session.updateSyncCursor(epoch, null)
                }
                return
            }
            is ChatEvent.SessionSnapshot -> {
                applySnapshot(entry, session, event, notifyMissed = true)
                return
            }
            is ChatEvent.SessionSnapshotChunk -> return
            is ChatEvent.SessionResumed -> {
                entry.epoch = event.epoch
                entry.awaitingSync = false
                entry._sync.update {
                    it.copy(synced = true, epoch = event.epoch, needsResync = false, error = null)
                }
                session.updateSyncCursor(event.epoch, entry.lastSeq)
                return
            }
            is ChatEvent.ResyncRequired -> {
                entry.awaitingSync = true
                entry.lastSeq = null
                entry._sync.update {
                    it.copy(synced = false, needsResync = true, lastSeq = null, error = event.reason)
                }
                session.clearSyncCursor()
                return
            }
            is ChatEvent.TransportNotice -> {
                entry._sync.update { it.copy(synced = false, error = event.message) }
                return
            }
            is ChatEvent.BackgroundJobCompleted -> {
                listener?.onBackgroundJobCompleted(entry.sessionId, event)
            }
            is ChatEvent.MessageAck -> {
                handleMessageAck(entry, event)
            }
            is ChatEvent.QueueUpdated -> {
                reconcilePending(entry, event.inbox)
            }
            is ChatEvent.UserMessageInjected -> {
                entry._pendingPrompts.value = entry._pendingPrompts.value.filterNot {
                    (event.itemId != null && it.itemId == event.itemId) || it.requestId == event.requestId
                }
                // A history refresh may already include this persisted user
                // message (for example after abort settled the previous turn);
                // avoid rendering it twice.
                val persisted = entry._history.value
                    .lastOrNull { it.role == "user" }
                    ?.content
                    ?.contains(event.content) == true
                if (!persisted) {
                    entry.accumulator.appendInjectedUserMessage(event.content)
                }
            }
            is ChatEvent.QueueUpdateAck -> {
                if (event.status == "failed") {
                    event.error?.takeIf { it.isNotBlank() }?.let { entry.accumulator.setError(it) }
                }
            }
            is ChatEvent.Connected, is ChatEvent.ToolsRegistered, is ChatEvent.ResultAcknowledged,
            is ChatEvent.ToolCallRequested -> {
                // Transport/control frames should not affect turn projection.
            }
            else -> Unit
        }

        val eventSeq = event.seq
        if (eventSeq != null) {
            if (entry.awaitingSync) return
            val last = entry.lastSeq
            if (last != null) {
                if (eventSeq <= last) return
                if (eventSeq > last + 1) {
                    triggerResync(entry, session)
                    return
                }
            }
        }

        val wasGenerating = entry.accumulator.isGenerating.value
        val metadataTurnId = event.turnId
        when (event) {
            is ChatEvent.AskUserRequested -> {
                entry._pendingQuestion.value = event
                entry._questionSubmitting.value = false
            }
            is ChatEvent.AskUserAcknowledged -> {
                if (event.requestId == entry._pendingQuestion.value?.requestId &&
                    event.status in setOf("accepted", "not_pending")
                ) {
                    entry._pendingQuestion.value = null
                }
                entry._questionSubmitting.value = false
                val ackError = event.error
                if (event.status == "rejected" && ackError != null) {
                    entry.accumulator.failTurn(ackError)
                }
            }
            is ChatEvent.ApprovalRequested -> {
                entry._pendingApproval.value = event
            }
            is ChatEvent.ApprovalDecided -> {
                if (event.requestId == entry._pendingApproval.value?.requestId) {
                    entry._pendingApproval.value = null
                }
                if (event.decision == "allow_session") {
                    entry._approvalAutoApprove.value = true
                }
            }
            is ChatEvent.ApprovalPolicy -> {
                entry._approvalAutoApprove.value = event.autoApprove
            }
            is ChatEvent.Aborted, is ChatEvent.Done, is ChatEvent.Error -> {
                entry._pendingQuestion.value = null
                entry._questionSubmitting.value = false
                entry._pendingApproval.value = null
            }
            else -> Unit
        }

        if (eventSeq != null) {
            entry.lastSeq = eventSeq
            session.updateSyncCursor(entry.epoch, eventSeq)
            entry._sync.update { it.copy(synced = true, lastSeq = eventSeq, error = null) }
        }

        if (metadataTurnId != null &&
            event !is ChatEvent.Done && event !is ChatEvent.Error && event !is ChatEvent.Aborted
        ) {
            entry.knownRunningTurnId = metadataTurnId
            entry.turnId = metadataTurnId
            entry.state = "running"
        }

        entry.accumulator.consume(event)

        when (event) {
            is ChatEvent.Done -> {
                val turnId = metadataTurnId ?: entry.knownRunningTurnId
                entry.knownRunningTurnId = null
                entry.turnId = null
                entry.state = "idle"
                entry._pendingQuestion.value = null
                entry._questionSubmitting.value = false
                entry._pendingApproval.value = null
                notifyCompleted(entry, turnId, event.runId, event.fullResponse)
                settleHistoryFromTerminal(entry, session, turnId, event.fullResponse)
            }
            is ChatEvent.Error -> {
                val turnId = metadataTurnId ?: entry.knownRunningTurnId
                if (wasGenerating || metadataTurnId != null || entry.knownRunningTurnId != null) {
                    notifyFailed(entry, turnId, null, event.message)
                }
                entry.knownRunningTurnId = null
                entry.turnId = null
                entry.state = "error"
                entry._pendingQuestion.value = null
                entry._questionSubmitting.value = false
                entry._pendingApproval.value = null
                settleHistoryFromTerminal(entry, session, turnId, null)
            }
            is ChatEvent.Aborted -> {
                val turnId = metadataTurnId ?: entry.knownRunningTurnId
                if (wasGenerating) {
                    notifyFailed(entry, turnId, null, "Generation aborted")
                }
                entry.knownRunningTurnId = null
                entry.turnId = null
                entry.state = "idle"
                entry._pendingQuestion.value = null
                entry._questionSubmitting.value = false
                entry._pendingApproval.value = null
                settleHistoryFromTerminal(entry, session, turnId, null)
            }
            else -> Unit
        }
        refreshGenerating()
    }

    private suspend fun triggerResync(entry: SessionEntry, session: ClawSeedSession) {
        entry.awaitingSync = true
        entry._sync.update { it.copy(synced = false, needsResync = true) }
        session.clearSyncCursor()
        session.requestSync()
    }

    private suspend fun applySnapshot(
        entry: SessionEntry,
        session: ClawSeedSession,
        snapshot: ChatEvent.SessionSnapshot,
        notifyMissed: Boolean,
    ) {
        val previousTurn = entry.knownRunningTurnId ?: entry.turnId
        val previousGenerating = entry.accumulator.isGenerating.value
        entry.epoch = snapshot.epoch
        entry.lastSeq = snapshot.seq
        entry.awaitingSync = false
        entry.turnId = snapshot.turnId
        entry.state = snapshot.state
        entry._sync.value = ChatSyncState(
            synced = true,
            epoch = snapshot.epoch,
            lastSeq = snapshot.seq,
            needsResync = false,
        )
        session.updateSyncCursor(snapshot.epoch, snapshot.seq)
        entry._pendingQuestion.value = snapshot.activeTurn?.pendingQuestion
        if (snapshot.activeTurn?.pendingQuestion == null) {
            entry._questionSubmitting.value = false
        }
        entry._pendingApproval.value = snapshot.activeTurn?.pendingApproval
        entry._approvalAutoApprove.value = snapshot.approvalAutoApprove
        reconcilePending(entry, snapshot.inbox)
        entry.knownRunningTurnId = if (snapshot.state == "running") snapshot.turnId else null
        entry.accumulator.applySnapshot(
            snapshot.activeTurn,
            running = snapshot.state == "running",
        )
        refreshGenerating()

        val refreshed = refreshHistoryForExpectedVersion(entry, session, snapshot.historyVersion)
        if (notifyMissed && snapshot.state != "running" &&
            (previousGenerating || previousTurn != null) &&
            (previousTurn == null || previousTurn != snapshot.turnId)
        ) {
            notifyMissedCompletion(entry, previousTurn)
        }
        if (refreshed == false) {
            entry._sync.update { it.copy(needsResync = true) }
            session.requestSync()
        }
    }

    /** Returns true when aligned, false when fetch succeeded with a mismatched version, null on fetch failure. */
    private suspend fun refreshHistoryForExpectedVersion(
        entry: SessionEntry,
        session: ClawSeedSession,
        expectedVersion: Long,
    ): Boolean? {
        if (expectedVersion > 0 && entry.historyVersion == expectedVersion && entry.historyLoaded) {
            return true
        }
        var latest: SessionHistory? = null
        repeat(3) { attempt ->
            val fetched = fetchHistory(entry, session)
            if (fetched != null) {
                latest = fetched
                if (fetched.historyVersion == expectedVersion) {
                    applyHistory(entry, fetched)
                    return true
                }
            }
            if (attempt < 2) delay(100)
        }
        latest?.let { applyHistory(entry, it) }
        return if (latest == null) null else false
    }

    private suspend fun fetchAndApplyHistory(entry: SessionEntry, session: ClawSeedSession) {
        fetchHistory(entry, session)?.let { applyHistory(entry, it) }
    }

    private suspend fun fetchHistory(entry: SessionEntry, session: ClawSeedSession): SessionHistory? {
        return session.gateway.sessionHistory(entry.sessionId).getOrNull()
    }

    private fun applyHistory(entry: SessionEntry, history: SessionHistory) {
        entry.historyVersion = history.historyVersion
        entry.historyLoaded = true
        entry._history.value = history.messages.filter { it.status != "streaming" }
    }

    private suspend fun settleHistoryFromTerminal(
        entry: SessionEntry,
        session: ClawSeedSession,
        turnId: String?,
        fullResponse: String?,
    ) {
        val history = fetchHistory(entry, session) ?: return
        applyHistory(entry, history)
        if (fullResponse != null) {
            val replyPersisted = history.messages.any {
                it.role == "assistant" &&
                    (turnId == null || it.turnId == turnId || it.content == fullResponse)
            }
            if (replyPersisted) {
                // Completed history is authoritative; drop the live projection
                // so the same reply is not rendered twice.
                entry.accumulator.clearLiveProjection(keepError = false)
                refreshGenerating()
            }
            return
        }
        // Error/abort: once the persisted history already contains this turn's
        // user message (or an interrupted assistant row), prefer history and
        // keep only the error banner from the live projection.
        val localUsers = entry.accumulator.messages.value
            .filterIsInstance<AccumulatedMessage.User>()
            .map { it.content }
        val lastUser = history.messages.lastOrNull { it.role == "user" }?.content.orEmpty()
        val userPersisted = localUsers.isNotEmpty() && localUsers.any { lastUser.contains(it) }
        val hasInterrupted = history.messages.any {
            it.role == "assistant" && it.status == "interrupted" &&
                (turnId == null || it.turnId == null || it.turnId == turnId)
        }
        if (userPersisted || hasInterrupted) {
            entry.accumulator.clearLiveProjection(keepError = true)
            refreshGenerating()
        }
    }

    private fun notifyMissedCompletion(entry: SessionEntry, previousTurn: String?) {
        val history = entry._history.value
        val lastUserIndex = history.indexOfLast { it.role == "user" }
        val lastAssistant = if (lastUserIndex >= 0) {
            history.drop(lastUserIndex + 1).lastOrNull { it.role == "assistant" }
        } else {
            history.lastOrNull { it.role == "assistant" }
        } ?: return
        if (previousTurn != null &&
            lastAssistant.turnId != null &&
            lastAssistant.turnId != previousTurn
        ) return
        val turnId = previousTurn ?: lastAssistant.turnId ?: lastAssistant.id
        val content = lastAssistant.content.orEmpty()
        if (lastAssistant.status == "interrupted") {
            notifyFailed(entry, turnId, null, content.ifBlank { "Generation interrupted" })
        } else if (content.isNotBlank()) {
            notifyCompleted(entry, turnId, null, content)
        }
    }

    private fun shouldNotify(entry: SessionEntry, turnId: String?): Boolean {
        if (turnId == null) return true
        val key = "${entry.sessionId}:$turnId"
        synchronized(lock) {
            if (!notifiedTurns.add(key)) return false
            while (notifiedTurns.size > 500) {
                val oldest = notifiedTurns.first()
                notifiedTurns.remove(oldest)
            }
        }
        return true
    }

    private fun notifyCompleted(
        entry: SessionEntry,
        turnId: String?,
        runId: String?,
        response: String,
    ) {
        if (!shouldNotify(entry, turnId)) return
        listener?.onTurnCompleted(entry.sessionId, turnId, runId, response)
    }

    private fun notifyFailed(
        entry: SessionEntry,
        turnId: String?,
        runId: String?,
        error: String,
    ) {
        if (!shouldNotify(entry, turnId)) return
        listener?.onTurnFailed(entry.sessionId, turnId, runId, error)
    }

    /** Reconciles a projection with gateway REST authority (called periodically by the app). */
    fun reconcileNow(sessionId: String) {
        val entry = entryOrNull(sessionId) ?: return
        val session = synchronized(entry.attachmentLock) {
            val sessions = entry.jobs.keys.toList()
            // While a WebSocket is healthy, snapshot/event ordering is authoritative;
            // REST polling only serves disconnected leases.
            if (sessions.any { it.connectionState.value == ConnectionState.CONNECTED }) {
                null
            } else {
                sessions.firstOrNull()
            }
        } ?: return
        scope.launch {
            val state = session.gateway.sessionState(sessionId).getOrNull() ?: return@launch
            if (state.state == "running") {
                state.turnId?.let { entry.knownRunningTurnId = it }
                return@launch
            }
            entry.mutex.withLock {
                settleExternalIdle(entry, session, state.state, state.turnId, state.historyVersion)
            }
        }
    }

    private suspend fun settleExternalIdle(
        entry: SessionEntry,
        session: ClawSeedSession,
        state: String,
        turnId: String?,
        historyVersion: Long,
    ) {
        if (!entry.accumulator.isGenerating.value && entry.knownRunningTurnId == null) return
        val previousTurn = entry.knownRunningTurnId ?: entry.turnId
        fetchAndApplyHistory(entry, session)
        if (historyVersion > entry.historyVersion) {
            fetchAndApplyHistory(entry, session)
        }
        notifyMissedCompletion(entry, previousTurn ?: turnId)
        entry.accumulator.applySnapshot(null, false)
        entry._pendingQuestion.value = null
        entry._questionSubmitting.value = false
        entry._pendingApproval.value = null
        entry.knownRunningTurnId = null
        entry.turnId = turnId
        entry.state = state
        refreshGenerating()
    }

    private fun scheduleReconcile(entry: SessionEntry, session: ClawSeedSession) {
        synchronized(entry.attachmentLock) {
            if (entry.reconcileJob?.isActive == true) return
            entry.reconcileJob = scope.launch {
                try {
                    while (session.connectionState.value != ConnectionState.CONNECTED) {
                        if (!entry.accumulator.isGenerating.value && entry.knownRunningTurnId == null) {
                            return@launch
                        }
                        delay(1_500)
                        val state = session.gateway.sessionState(entry.sessionId).getOrNull() ?: continue
                        if (state.state != "running") {
                            entry.mutex.withLock {
                                settleExternalIdle(
                                    entry,
                                    session,
                                    state.state,
                                    state.turnId,
                                    state.historyVersion,
                                )
                                entry._sync.update {
                                    it.copy(synced = true, lastSeq = state.seq ?: it.lastSeq)
                                }
                            }
                            return@launch
                        } else if (state.turnId != null) {
                            entry.knownRunningTurnId = state.turnId
                        }
                    }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                }
            }
        }
    }
}
