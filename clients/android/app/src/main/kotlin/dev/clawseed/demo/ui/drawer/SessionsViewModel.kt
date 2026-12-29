package dev.clawseed.demo.ui.drawer

import android.app.Application
import dev.clawseed.demo.R
import dev.clawseed.demo.data.LocalStore
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import dev.clawseed.sdk.android.ClawSeedAndroid
import dev.clawseed.sdk.core.model.PersonaInfo
import dev.clawseed.sdk.core.model.SessionSummary
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.Job
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.withTimeoutOrNull

data class SessionsUiState(
    val sessions: List<SessionSummary> = emptyList(),
    val personaVisuals: Map<String, PersonaInfo> = emptyMap(),
    /** Legacy local pin set; migrated into server-side `pinned` on load. */
    val pinnedSessionIds: Set<String> = emptySet(),
    val deletingSessionIds: Set<String> = emptySet(),
    /** Sessions with an active Agent turn, used to show the running indicator. */
    val runningSessionIds: Set<String> = emptySet(),
    val isLoading: Boolean = true,
    val error: String? = null,
    val deletionError: String? = null,
)

class SessionsViewModel(application: Application) : AndroidViewModel(application) {

    private val _uiState = MutableStateFlow(SessionsUiState())
    val uiState: StateFlow<SessionsUiState> = _uiState.asStateFlow()
    private var loadJob: Job? = null
    private val localStore = LocalStore(application)

    init {
        viewModelScope.launch {
            localStore.pinnedSessionIds.collect { ids ->
                _uiState.value = _uiState.value.copy(pinnedSessionIds = ids)
            }
        }
        viewModelScope.launch {
            val ready = withTimeoutOrNull(15_000) { ClawSeedAndroid.awaitInit(); true } ?: false
            if (!ready) return@launch
            val manager = runCatching { ClawSeedAndroid.sessionManager() }.getOrNull() ?: return@launch
            manager.generatingSessionIds.collect { ids ->
                _uiState.value = _uiState.value.copy(runningSessionIds = ids)
            }
        }
    }

    private fun gatewayClient(): dev.clawseed.sdk.core.client.GatewayClient {
        return ClawSeedAndroid.gatewayClient()
    }

    fun loadSessions() {
        if (_uiState.value.deletingSessionIds.isNotEmpty()) return
        loadJob?.cancel()
        loadJob = viewModelScope.launch {
            val showLoading = _uiState.value.sessions.isEmpty()
            _uiState.value = _uiState.value.copy(isLoading = showLoading, error = null)
            val ready = withTimeoutOrNull(15_000) { ClawSeedAndroid.awaitInit(); true } ?: false
            if (!ready) {
                _uiState.value = _uiState.value.copy(
                    isLoading = false,
                    error = getApplication<Application>().getString(R.string.drawer_gateway_wait_failed),
                )
                return@launch
            }
            runCatching { dev.clawseed.demo.scheduled.TaskSessionSync.sync(getApplication()) }
            val sessionsResult = gatewayClient().sessions()
            val personasResult = gatewayClient().personas()
            if (sessionsResult.isSuccess) {
                val visuals = personasResult.getOrElse { emptyList() }
                    .filter { it.isPersona }
                    .associateBy { it.name }
                val sessions = sessionsResult.getOrThrow()
                _uiState.value = _uiState.value.copy(
                    sessions = sessions,
                    personaVisuals = visuals,
                    isLoading = false,
                )
                migrateLegacyPins(sessions)
            } else {
                _uiState.value = _uiState.value.copy(
                    isLoading = false,
                    error = sessionsResult.exceptionOrNull()?.message
                        ?: getApplication<Application>().getString(R.string.drawer_gateway_wait_failed),
                )
            }
        }
    }

    fun deleteSession(sessionId: String, onSuccess: (() -> Unit)? = null) {
        deleteSessions(listOf(sessionId)) { onSuccess?.invoke() }
    }

    internal fun deleteSessions(sessionIds: List<String>, onComplete: (SessionDeletionResult) -> Unit = {}, onDeleted: (String) -> Unit) {
        if (sessionIds.isEmpty() || _uiState.value.deletingSessionIds.isNotEmpty()) return
        loadJob?.cancel()
        val ids = sessionIds.distinct()
        _uiState.value = _uiState.value.copy(
            deletingSessionIds = ids.toSet(), isLoading = false, error = null, deletionError = null,
        )
        viewModelScope.launch {
            val deletedIds = mutableSetOf<String>()
            val busyIds = mutableSetOf<String>()
            var completion: SessionDeletionResult? = null
            try {
                val result = deleteHistorySessions(
                    ids,
                    delete = { id ->
                        // Release pooled connections so deleted conversations cannot be reused.
                        ClawSeedAndroid.sessionManager().disconnect(id)
                        val gateway = gatewayClient()
                        val raw = gateway.deleteSession(id)
                        if (isSessionBusy(raw.exceptionOrNull())) busyIds += id
                        // A session already gone server-side counts as deleted; local
                        // cleanup below still runs so repeated deletes stay idempotent.
                        val outcome = if (isSessionGone(raw.exceptionOrNull())) Result.success(Unit) else raw
                        outcome.onSuccess {
                            kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                                dev.clawseed.demo.ui.chat.SessionMedia(getApplication(), gateway, id).delete()
                            }
                        }
                    },
                    onDeleted = { id ->
                        deletedIds += id
                        _uiState.value = _uiState.value.copy(
                            sessions = _uiState.value.sessions.filterNot { it.id == id },
                        )
                        onDeleted(id)
                    },
                )
                completion = result
                if (result.failed.isNotEmpty()) {
                    val message = if (busyIds.containsAll(result.failed)) {
                        getApplication<Application>().getString(R.string.drawer_delete_busy)
                    } else {
                        getApplication<Application>().getString(
                            R.string.drawer_delete_partial_failure, result.deleted.size, result.failed.size,
                        )
                    }
                    _uiState.value = _uiState.value.copy(deletionError = message)
                }
            } finally {
                _uiState.value = _uiState.value.copy(deletingSessionIds = emptySet())
                if (deletedIds.isNotEmpty()) {
                    saveHistoryPreference { localStore.removePinnedSessions(deletedIds) }
                }
            }
            completion?.let(onComplete)
        }
    }

    fun dismissDeletionError() {
        _uiState.value = _uiState.value.copy(deletionError = null)
    }

    fun renameSession(sessionId: String, name: String) {
        viewModelScope.launch {
            gatewayClient().renameSession(sessionId, name)
                .onSuccess { loadSessions() }
                .onFailure { e ->
                    _uiState.value = _uiState.value.copy(error = e.message)
                }
        }
    }

    /** Uploads pins that were stored only on-device by older builds. */
    private suspend fun migrateLegacyPins(sessions: List<SessionSummary>) {
        val legacy = runCatching { localStore.pinnedSessionIds.first() }.getOrDefault(emptySet())
        if (legacy.isEmpty()) return
        val migrated = mutableSetOf<String>()
        for (id in legacy) {
            val session = sessions.firstOrNull { it.id == id } ?: continue
            if (session.pinned) {
                migrated += id
                continue
            }
            if (gatewayClient().updateSession(id, pinned = true).isSuccess) {
                migrated += id
            }
        }
        if (migrated.isEmpty()) return
        runCatching { localStore.removePinnedSessions(migrated) }
        _uiState.value = _uiState.value.copy(
            sessions = _uiState.value.sessions.map { session ->
                if (session.id in migrated) session.copy(pinned = true) else session
            },
        )
    }

    fun setArchived(sessionId: String, archived: Boolean) {
        viewModelScope.launch {
            gatewayClient().updateSession(sessionId, archived = archived)
                .onSuccess {
                    _uiState.value = _uiState.value.copy(
                        sessions = _uiState.value.sessions.map { session ->
                            if (session.id == sessionId) session.copy(archived = archived) else session
                        },
                    )
                }
                .onFailure { e ->
                    _uiState.value = _uiState.value.copy(error = e.message)
                }
        }
    }

    fun archiveSessions(sessionIds: List<String>, onComplete: () -> Unit = {}) {
        val ids = sessionIds.distinct()
        if (ids.isEmpty()) return
        viewModelScope.launch {
            val archived = mutableSetOf<String>()
            var failed = 0
            for (id in ids) {
                if (gatewayClient().updateSession(id, archived = true).isSuccess) {
                    archived += id
                } else {
                    failed += 1
                }
            }
            if (archived.isNotEmpty()) {
                _uiState.value = _uiState.value.copy(
                    sessions = _uiState.value.sessions.map { session ->
                        if (session.id in archived) session.copy(archived = true) else session
                    },
                )
            }
            if (failed > 0) {
                _uiState.value = _uiState.value.copy(
                    error = getApplication<Application>().getString(
                        R.string.drawer_archive_partial_failure, archived.size, failed,
                    ),
                )
            }
            onComplete()
        }
    }

    fun togglePinned(sessionId: String) {
        val session = _uiState.value.sessions.firstOrNull { it.id == sessionId }
        val isPinned = session?.pinned == true || sessionId in _uiState.value.pinnedSessionIds
        viewModelScope.launch {
            gatewayClient().updateSession(sessionId, pinned = !isPinned)
                .onSuccess {
                    _uiState.value = _uiState.value.copy(
                        sessions = _uiState.value.sessions.map { item ->
                            if (item.id == sessionId) item.copy(pinned = !isPinned) else item
                        },
                    )
                    if (sessionId in _uiState.value.pinnedSessionIds) {
                        runCatching { localStore.removePinnedSessions(setOf(sessionId)) }
                    }
                }
                .onFailure { e ->
                    _uiState.value = _uiState.value.copy(error = e.message)
                }
        }
    }

    private fun saveHistoryPreference(save: suspend () -> Unit) {
        viewModelScope.launch {
            try {
                save()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                _uiState.value = _uiState.value.copy(
                    error = getApplication<Application>().getString(R.string.drawer_save_failed),
                )
            }
        }
    }
}
