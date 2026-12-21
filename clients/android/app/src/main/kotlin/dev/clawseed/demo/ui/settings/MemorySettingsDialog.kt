package dev.clawseed.demo.ui.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.Slider
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.components.ClawSeedButton
import dev.clawseed.demo.ui.components.ClawSeedFormDialog
import dev.clawseed.demo.ui.components.ClawSeedOutlinedButton
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.components.ProviderModelSelector
import dev.clawseed.demo.ui.components.SettingsSwitchRow
import dev.clawseed.sdk.android.ClawSeedAndroid
import dev.clawseed.sdk.core.model.MemoryOrganizationStats
import dev.clawseed.sdk.core.model.ProviderInfo
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.tomlj.Toml

@Composable
internal fun MemorySettingsDialog(onDismiss: () -> Unit, viewModel: SettingsViewModel = viewModel()) {
    val state by viewModel.uiState.collectAsState()
    val config = remember(state.configToml) { Toml.parse(state.configToml) }
    val ready = state.configToml.isNotBlank() && !config.hasErrors()
    val repairStatus = state.status?.memory?.embeddingRepair
    LaunchedEffect(Unit) { viewModel.refreshMemoryRuntime() }
    LaunchedEffect(repairStatus?.state, state.memoryRepairRequesting) {
        while (true) {
            val latest = viewModel.uiState.value
            val running = latest.memoryRepairRequesting ||
                latest.status?.memory?.embeddingRepair?.state == "running"
            if (!running) break
            kotlinx.coroutines.delay(1000)
            viewModel.refreshMemoryRuntime()
        }
    }
    var autoSave by rememberSaveable(state.configToml) { mutableStateOf(config.getBoolean("memory.auto_save") == true) }
    var infer by rememberSaveable(state.configToml) { mutableStateOf(state.userModelAutoInfer) }
    var provider by rememberSaveable(state.configToml) { mutableStateOf(config.getString("memory.provider").orEmpty()) }
    var model by rememberSaveable(state.configToml) { mutableStateOf(config.getString("memory.model").orEmpty()) }
    var organize by rememberSaveable(state.configToml) { mutableStateOf(config.getBoolean("memory.auto_organize") == true) }
    var organizeDays by rememberSaveable(state.configToml) { mutableFloatStateOf((config.getLong("memory.organize_interval_days") ?: 7L).coerceIn(1, 7).toFloat()) }
    val profiles = remember(config) {
        val table = config.getTable("providers.models")
        table?.keySet().orEmpty().map { id ->
            val profile = table?.getTable(listOf(id))
            ProviderInfo(id = id, name = profile?.getString("name").orEmpty(),
                model = profile?.getString("model"), models = profile?.getArray("models")?.toList()?.filterIsInstance<String>().orEmpty())
        }
    }
    val followChat = ProviderInfo(name = stringResource(R.string.memory_follow_chat))
    var catalogs by remember { mutableStateOf(emptyMap<String, List<String>>()) }
    var fetching by remember { mutableStateOf(false) }
    var fetchError by remember { mutableStateOf<String?>(null) }
    var organizing by remember { mutableStateOf(false) }
    var organizeStats by remember { mutableStateOf<MemoryOrganizationStats?>(null) }
    var organizeError by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    ClawSeedFormDialog(
        title = { Text(stringResource(R.string.memory_settings_title)) },
        onDismissRequest = { if (!state.isSaving) onDismiss() },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                if (state.isLoading) CircularProgressIndicator()
                if (ready) {
                    SettingsSwitchRow(stringResource(R.string.settings_user_model_auto_infer), infer, { infer = it },
                        subtitle = stringResource(R.string.settings_user_model_auto_infer_desc))
                    SettingsSwitchRow(stringResource(R.string.memory_auto_save), autoSave, { autoSave = it },
                        subtitle = stringResource(R.string.memory_auto_save_desc))
                    SettingsSwitchRow(stringResource(R.string.memory_auto_organize), organize, { organize = it },
                        subtitle = stringResource(R.string.memory_auto_organize_desc))
                    if (organize) {
                        Text(stringResource(R.string.memory_organize_interval, organizeDays.toInt()))
                        Slider(value = organizeDays, onValueChange = { organizeDays = it }, valueRange = 1f..7f, steps = 5)
                    }
                    ClawSeedTextButton(enabled = !organizing, onClick = {
                        if (organizing) return@ClawSeedTextButton
                        organizing = true
                        organizeStats = null
                        organizeError = null
                        scope.launch {
                            try {
                                ClawSeedAndroid.gatewayClient().organizeMemories()
                                    .onSuccess { organizeStats = it.stats }
                                    .onFailure { organizeError = it.localizedMessage ?: it.toString() }
                            } finally {
                                organizing = false
                            }
                        }
                    }) { Text(stringResource(if (organizing) R.string.memory_organizing else R.string.memory_organize_now)) }
                    organizeStats?.let { Text(stringResource(R.string.memory_organize_result, it.inspected, it.removedDuplicates)) }
                    organizeError?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                    val backendEnabled = config.getString("memory.backend") != "none"
                    if (backendEnabled) {
                        val embedProvider = state.embeddingProvider.ifBlank {
                            config.getString("memory.embedding_provider").orEmpty()
                        }
                        val localEmbedding = embedProvider == "local"
                        val hasEmbedding = embedProvider.isNotBlank() ||
                            (config.getArray("providers.embedding_routes")?.size() ?: 0) > 0
                        val keywordOnly = config.getString("memory.search_mode").equals("bm25", ignoreCase = true)
                        val repairAvailable = hasEmbedding && !keywordOnly &&
                            (!localEmbedding || state.embeddingModelDownloaded)
                        val repairRunning = repairStatus?.state == "running" || state.memoryRepairRequesting
                        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(
                                stringResource(R.string.memory_repair_embeddings_title),
                                style = MaterialTheme.typography.titleSmall,
                            )
                            Text(
                                stringResource(R.string.memory_repair_embeddings_desc),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                            when {
                                repairRunning -> {
                                    val total = repairStatus?.total ?: 0
                                    val processed = repairStatus?.processed ?: 0
                                    if (total > 0) {
                                        LinearProgressIndicator(
                                            progress = { processed.toFloat() / total },
                                            modifier = Modifier.fillMaxWidth(),
                                        )
                                        Text(
                                            stringResource(R.string.memory_repair_progress, processed, total),
                                            style = MaterialTheme.typography.bodySmall,
                                        )
                                    } else {
                                        LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                                        Text(
                                            stringResource(R.string.memory_repair_preparing),
                                            style = MaterialTheme.typography.bodySmall,
                                        )
                                    }
                                }
                                repairStatus?.state == "failed" -> Text(
                                    stringResource(R.string.memory_repair_failed),
                                    color = MaterialTheme.colorScheme.error,
                                )
                                repairStatus?.state == "completed" && repairStatus.processed > 0 -> Text(
                                    stringResource(R.string.memory_repair_completed, repairStatus.processed),
                                )
                                repairStatus != null && repairStatus.pending == 0 -> Text(
                                    stringResource(R.string.memory_repair_up_to_date),
                                )
                                repairStatus != null && repairStatus.pending > 0 -> Text(
                                    stringResource(R.string.memory_repair_pending, repairStatus.pending),
                                )
                            }
                            if (repairStatus?.state == "failed") {
                                repairStatus.error?.let {
                                    Text(it, color = MaterialTheme.colorScheme.error)
                                }
                            }
                            state.memoryRepairError?.let {
                                Text(it, color = MaterialTheme.colorScheme.error)
                            }
                            if (!repairAvailable) {
                                Text(
                                    stringResource(R.string.memory_repair_unavailable),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            ClawSeedTextButton(
                                enabled = repairAvailable && !repairRunning && !state.isSaving,
                                onClick = { viewModel.repairMemoryEmbeddings() },
                            ) {
                                Text(
                                    stringResource(
                                        if (repairRunning) R.string.memory_repair_running
                                        else R.string.memory_repair_action
                                    )
                                )
                            }
                        }
                    }
                    ProviderModelSelector(
                        providerId = provider, modelName = model,
                        availableProviders = listOf(followChat) + profiles.map { it.copy(models = catalogs[it.id] ?: it.models) },
                        availableModels = emptyList(), isFetchingModels = fetching,
                        onProvider = { provider = it.id; model = it.model.orEmpty(); fetchError = null },
                        onModelEdit = { model = it }, onModelSelect = { model = it },
                        onFetchModels = {
                            val id = provider
                            fetching = true
                            scope.launch {
                                try {
                                    val models = ClawSeedAndroid.gatewayClient().models(id).getOrThrow()
                                    catalogs = catalogs + (id to models)
                                    fetchError = null
                                } catch (error: Exception) {
                                    if (error is CancellationException) throw error
                                    fetchError = error.message
                                } finally {
                                    fetching = false
                                }
                            }
                        },
                    )
                }
                if (ready) MemorySearchControls(state, viewModel, inSettings = true)
                (state.saveErrorMessage ?: fetchError ?: state.error)?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            ClawSeedButton(enabled = ready && !state.isSaving, onClick = {
                viewModel.saveMemorySettings(infer, autoSave, provider, model, organize, organizeDays.toInt(), onDismiss)
            }) { Text(stringResource(R.string.common_save)) }
        },
        dismissButton = {
            ClawSeedTextButton(enabled = !state.isSaving, onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) }
        },
    )
}

internal fun shouldOfferMemoryDownload(config: org.tomlj.TomlParseResult): Boolean =
    !config.hasErrors() && config.getString("memory.backend") != "none" &&
        config.getString("memory.embedding_provider").isNullOrBlank() &&
        (config.getArray("providers.embedding_routes")?.size() ?: 0) == 0 &&
        !config.getString("memory.search_mode").equals("bm25", ignoreCase = true)

@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
internal fun MemorySearchControls(state: SettingsUiState, viewModel: SettingsViewModel, inSettings: Boolean) {
    if (state.configToml.isBlank() || state.isLoading) return
    val config = remember(state.configToml) { Toml.parse(state.configToml) }
    if (config.hasErrors() || config.getString("memory.backend") == "none") return
    val offer = remember(config, state.embeddingProvider, state.embeddingModelDownloaded) {
        shouldOfferMemoryDownload(config) ||
            (state.embeddingProvider == "local" && !state.embeddingModelDownloaded)
    }
    val context = androidx.compose.ui.platform.LocalContext.current
    val size = android.text.format.Formatter.formatShortFileSize(context,
        dev.clawseed.sdk.embedded.EmbeddingModelDownloader.defaultModelBytes)
    val download = stringResource(R.string.memory_download_size, size)
    val local = state.embeddingProvider == "local"
    val remote = (!local && state.embeddingProvider.isNotBlank()) ||
        (config.getArray("providers.embedding_routes")?.size() ?: 0) > 0
    val runtime = state.status?.memory?.semanticSearchStatus
    val failure = state.saveErrorMessage.takeIf { state.saveErrorSection == R.string.settings_memory_download_model }
    var dismissed by rememberSaveable { mutableStateOf(false) }
    if (!inSettings && offer && !dismissed && !state.preparingEmbedding && failure == null) {
        dev.clawseed.demo.ui.components.ClawSeedBottomSheet(
            onDismissRequest = { dismissed = true; viewModel.useKeywordSearch() },
            sheetState = androidx.compose.material3.rememberModalBottomSheetState(skipPartiallyExpanded = true),
        ) {
            Column(Modifier.fillMaxWidth().padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.memory_semantic_offer), style = MaterialTheme.typography.titleLarge)
                Text(stringResource(R.string.memory_semantic_explanation))
                ClawSeedButton(onClick = { dismissed = true; viewModel.downloadEmbeddingModel() },
                    modifier = Modifier.fillMaxWidth()) { Text(download) }
                ClawSeedTextButton(onClick = { dismissed = true; viewModel.useKeywordSearch() },
                    modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.memory_skip_embedding)) }
            }
        }
    }
    if (!inSettings && local) {
        LaunchedEffect(state.configToml, state.preparingEmbedding) {
            do {
                viewModel.refreshMemoryRuntime()
                val status = viewModel.uiState.value.status?.memory?.semanticSearchStatus
                if (status != "indexing") break
                kotlinx.coroutines.delay(1500)
            } while (true)
        }
    }
    if (inSettings || state.preparingEmbedding || failure != null || local || runtime == "indexing" || runtime == "ready" || config.getString("memory.search_mode").equals("bm25", ignoreCase = true)) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp)) {
            val label = when {
                state.preparingEmbedding && state.downloadProgress?.isComplete == true -> R.string.memory_activating_model
                state.preparingEmbedding -> R.string.settings_memory_downloading_model
                runtime == "indexing" -> R.string.memory_building_index
                runtime == "failed" -> R.string.memory_index_failed
                runtime == "ready" -> R.string.memory_search_hybrid
                else -> R.string.memory_search_keyword
            }
            Text(stringResource(label), style = MaterialTheme.typography.bodyMedium)
            if (state.preparingEmbedding) {
                state.downloadProgress?.takeUnless { it.isComplete }?.let { progress ->
                    LinearProgressIndicator(progress = { (progress.percent ?: 0) / 100f }, modifier = Modifier.fillMaxWidth())
                    Text("${progress.filename} · ${progress.percent ?: 0}%")
                }
            } else {
                failure?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                if (!remote && (failure != null || (local && runtime == "failed") ||
                        (inSettings && (!local || !state.embeddingModelDownloaded || runtime == "keyword")))) {
                    ClawSeedTextButton(onClick = viewModel::downloadEmbeddingModel, enabled = !state.isSaving) {
                        Text(if (failure != null || runtime == "failed") stringResource(R.string.common_retry) else download)
                    }
                }
                if (inSettings && local && state.embeddingModelDownloaded) {
                    ClawSeedTextButton(onClick = viewModel::deleteEmbeddingModel, enabled = !state.isSaving) {
                        Text(stringResource(R.string.settings_memory_delete_model))
                    }
                }
            }
        }
    }
}
