package dev.clawseed.demo.ui.settings

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import dev.clawseed.demo.BuildConfig
import dev.clawseed.sdk.embedded.ProotRuntimeConfig
import dev.clawseed.sdk.embedded.ProotRuntimeManager
import dev.clawseed.sdk.embedded.ProotRuntimeProgress
import dev.clawseed.sdk.embedded.ProotRuntimeState
import dev.clawseed.sdk.embedded.ProotRuntimeStatus
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

data class ProotRuntimeUiState(
    val status: ProotRuntimeStatus = ProotRuntimeStatus(ProotRuntimeState.NOT_INSTALLED),
    val progress: ProotRuntimeProgress? = null,
    val isBusy: Boolean = false,
    val manifestConfigured: Boolean = false,
    /** True once the first filesystem status read has completed. */
    val statusLoaded: Boolean = false,
)

class ProotRuntimeViewModel(application: Application) : AndroidViewModel(application) {
    private val manager = ProotRuntimeManager(
        application,
        ProotRuntimeConfig(
            manifestUrl = BuildConfig.PROOT_RUNTIME_MANIFEST_URL.takeIf { it.isNotBlank() },
            publisherKeys = BuildConfig.PROOT_RUNTIME_PUBLISHER_KEY
                .takeIf { it.isNotBlank() }
                ?.let { mapOf(BuildConfig.PROOT_RUNTIME_PUBLISHER_KEY_ID to it) }
                ?: emptyMap(),
            allowUnsignedManifest = BuildConfig.PROOT_RUNTIME_ALLOW_UNSIGNED,
        ),
    )
    private val _uiState = MutableStateFlow(
        ProotRuntimeUiState(
            manifestConfigured = manager.hasInstallSource(),
        ),
    )
    val uiState: StateFlow<ProotRuntimeUiState> = _uiState.asStateFlow()

    init {
        refresh()
    }

    fun refresh() {
        if (_uiState.value.isBusy) return
        viewModelScope.launch {
            val status = withContext(Dispatchers.IO) { manager.status() }
            _uiState.update { it.copy(status = status, statusLoaded = true) }
        }
    }

    fun installOrRetry() {
        if (_uiState.value.isBusy || !_uiState.value.manifestConfigured) return
        viewModelScope.launch {
            _uiState.update { it.copy(isBusy = true, progress = ProotRuntimeProgress("manifest")) }
            val status = manager.ensureReady { progress ->
                _uiState.update { it.copy(progress = progress) }
            }
            _uiState.update { it.copy(status = status, progress = null, isBusy = false, statusLoaded = true) }
        }
    }

    fun clearInstalled() {
        if (_uiState.value.isBusy) return
        viewModelScope.launch {
            _uiState.update { it.copy(isBusy = true) }
            try {
                withContext(Dispatchers.IO) { check(manager.clearInstalled()) { "Could not remove Linux runtime" } }
                val status = withContext(Dispatchers.IO) { manager.status() }
                _uiState.update { it.copy(status = status, statusLoaded = true) }
            } catch (error: Exception) {
                if (error is kotlinx.coroutines.CancellationException) throw error
                _uiState.update { it.copy(status = it.status.copy(error = error.message)) }
            } finally {
                _uiState.update { it.copy(isBusy = false) }
            }
        }
    }

    fun checkHealth() = runtimeAction("check") { manager.checkHealth() }

    fun updateInstalled() = runtimeAction("manifest") {
        manager.updateInstalled { progress -> _uiState.update { it.copy(progress = progress) } }
    }

    fun rollback() = runtimeAction("check") { manager.rollback() }

    private fun runtimeAction(phase: String, action: suspend () -> ProotRuntimeStatus) {
        if (_uiState.value.isBusy) return
        viewModelScope.launch {
            _uiState.update { it.copy(isBusy = true, progress = ProotRuntimeProgress(phase)) }
            try {
                val status = action()
                _uiState.update { it.copy(status = status, statusLoaded = true) }
            } catch (error: Exception) {
                if (error is kotlinx.coroutines.CancellationException) throw error
                _uiState.update { it.copy(status = it.status.copy(error = error.message)) }
            } finally {
                _uiState.update { it.copy(isBusy = false, progress = null) }
            }
        }
    }
}
