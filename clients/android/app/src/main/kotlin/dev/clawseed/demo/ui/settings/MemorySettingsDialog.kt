package dev.clawseed.demo.ui.settings

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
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
                if (state.embeddingProvider == "local") {
                    val progress = state.downloadProgress
                    if (progress != null && !progress.isComplete) {
                        Text(
                            stringResource(R.string.settings_memory_downloading_model),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        LinearProgressIndicator(
                            progress = { (progress.percent ?: 0) / 100f },
                            modifier = Modifier.fillMaxWidth(),
                        )
                        Text(
                            (progress.percent ?: 0).toString() + "%",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else if (state.embeddingModelDownloaded) {
                        Text(
                            stringResource(R.string.settings_memory_model_downloaded),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.primary,
                        )
                        ClawSeedOutlinedButton(
                            onClick = viewModel::deleteEmbeddingModel,
                            enabled = !state.isSaving,
                            modifier = Modifier.fillMaxWidth(),
                        ) { Text(stringResource(R.string.settings_memory_delete_model)) }
                    } else {
                        ClawSeedOutlinedButton(
                            onClick = viewModel::downloadEmbeddingModel,
                            enabled = ready && !state.isSaving,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text(stringResource(R.string.settings_memory_download_model))
                        }
                    }
                }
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
