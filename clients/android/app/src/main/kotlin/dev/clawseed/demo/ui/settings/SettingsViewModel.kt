package dev.clawseed.demo.ui.settings

import android.app.Application
import android.content.Intent
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import dev.clawseed.demo.BuildConfig
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.components.normalizeReasoningEffort
import dev.clawseed.demo.data.LocalStore
import dev.clawseed.demo.updater.ApkDownloader
import dev.clawseed.demo.updater.ApkInstaller
import dev.clawseed.demo.updater.AppUpdateChecker
import dev.clawseed.demo.updater.UpdateInfo
import dev.clawseed.demo.updater.UpdateStorage
import dev.clawseed.sdk.android.ClawSeedAndroid
import dev.clawseed.sdk.core.client.GatewayClient
import dev.clawseed.sdk.core.model.GatewayStatus
import dev.clawseed.sdk.core.model.SkillInfo
import dev.clawseed.sdk.core.model.ToolInfo
import dev.clawseed.sdk.core.model.PluginInfo
import dev.clawseed.sdk.core.model.McpServerInfo
import dev.clawseed.sdk.core.model.McpServerInput
import dev.clawseed.sdk.embedded.GatewayConfigManager
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.launch

data class ModelChannel(val id: String, val name: String, val url: String, val protocol: String, val hasApiKey: Boolean = false)

internal const val OPENCODE_GO_PROVIDER_ID = "opencode-go"
internal const val OPENCODE_GO_BASE_URL = "https://opencode.ai/inference/go/openai/v1"

internal fun modelChannels(toml: String): List<ModelChannel> {
    val models = org.tomlj.Toml.parse(toml).getTable("providers.models") ?: return emptyList()
    return models.keySet().sorted().mapNotNull { id ->
        val entry = models.getTable(listOf(id)) ?: return@mapNotNull null
        ModelChannel(id, entry.getString("name") ?: id, entry.getString("base_url").orEmpty(),
            entry.getString("wire_api").orEmpty(), !entry.getString("api_key").isNullOrBlank())
    }
}

data class SettingsUiState(
    val providerBalance: dev.clawseed.sdk.core.model.ProviderBalance? = null,
    val isFetchingBalance: Boolean = false,
    val status: GatewayStatus? = null,
    val tools: List<ToolInfo> = emptyList(),
    val plugins: List<PluginInfo> = emptyList(),
    val mcpServers: List<McpServerInfo> = emptyList(),
    val mcpEnabled: Boolean = false,
    val isMcpBusy: Boolean = false,
    val skills: List<SkillInfo> = emptyList(),
    val configToml: String = "",
    val configDraft: String? = null,
    val saveErrorSection: Int? = null,
    val saveErrorMessage: String? = null,
    val isLoading: Boolean = true,
    val isSaving: Boolean = false,
    val error: String? = null,
    val successMessage: String? = null,
    // Pages whose explicit-save form has edits that are not saved yet.
    val dirtySections: Set<Int> = emptySet(),
    val signingIn: Boolean = false,
    val chatGptConnected: Boolean = false,
    val channelId: String = "",
    val channelName: String = "",
    val wireApi: String = "",
    val baseUrl: String = "",
    val apiKey: String = "",
    val hasServerApiKey: Boolean = false,
    val selectedModel: String = "",
    val availableModels: List<String> = emptyList(),
    val discoveredModels: List<String> = emptyList(),
    val isFetchingModels: Boolean = false,
    val connectionOk: Boolean? = null,
    val thinkingEnabled: Boolean = false,
    val reasoningEffort: String = "auto",
    val reasoningSupported: Boolean = true,
    val vision: String = "auto",
    val maxTokens: String = "262144",
    val contextWindowTokens: String = "128000",
    val contextCompactionEnabled: Boolean = true,
    val contextCompactionKeepRecentTurns: String = "1",
    val contextCompactionThresholdPercent: String = "80",
    val userModelAutoInfer: Boolean = false,
    val sessionTtlHours: String = "0",
    val sessionAutoArchiveHours: String = "0",
    /** [filesystem] phone_access: phone-wide storage access for file tools. */
    val phoneAccessEnabled: Boolean = false,
    // Keep the app default aligned with the selector: Bing supplies image
    // result metadata, whereas the backend's legacy empty-provider fallback
    // is DuckDuckGo and only returns ordinary web links.
    val searchEngine: String = "bing",
    val tavilyApiKey: String = "",
    val tavilyApiKeyVisible: Boolean = false,
    val embeddingProvider: String = "",  // "" | "local" | "openai" | "openrouter" | "custom:URL"
    val embeddingModel: String = "",
    val embeddingDims: String = "",
    val embeddingApiKey: String = "",
    val embeddingApiKeyVisible: Boolean = false,
    val embeddingModelDownloaded: Boolean = false,
    val preparingEmbedding: Boolean = false,
    val memoryRepairRequesting: Boolean = false,
    val memoryRepairError: String? = null,
    val downloadProgress: dev.clawseed.sdk.core.model.EmbeddingDownloadProgress? = null,
    val soulContent: String? = null,
    val isRefreshingSkills: Boolean = false,
    val isSavingSoul: Boolean = false,
    val editingSkill: SkillInfo? = null,
    val skillContent: String? = null,
    val isLoadingSkill: Boolean = false,
    val isSavingSkill: Boolean = false,
    val councilEnabled: Boolean = false,
    val councilReviewers: List<CouncilReviewerDraft> = emptyList(),
    // App update state
    val updateInfo: UpdateInfo? = null,
    val isCheckingUpdate: Boolean = false,
    val isDownloadingUpdate: Boolean = false,
    val updateDownloadProgress: dev.clawseed.demo.updater.ApkDownloadProgress? = null,
    val updateApkReady: Boolean = false,
    val updateInstallError: String? = null,
    val updateCheckResult: UpdateCheckResult? = null,
) {
    val nonPluginTools: List<ToolInfo> get() = tools.filterNot { it.sourceType == "plugin" }
}

/** Result of an update check — used to show "up to date" or error messages. */
sealed class UpdateCheckResult {
    data object UpToDate : UpdateCheckResult()
    data class Skipped(val version: String) : UpdateCheckResult()
    data class Error(val message: String) : UpdateCheckResult()
}

data class CouncilReviewerDraft(
    val role: String = "",
    val focusPrompt: String = "",
    val model: String = "",
)

class SettingsViewModel(application: Application) : AndroidViewModel(application) {

    private fun client(): dev.clawseed.sdk.core.client.GatewayClient {
        return ClawSeedAndroid.gatewayClient()
    }

    private val _uiState = MutableStateFlow(SettingsUiState())
    val uiState: StateFlow<SettingsUiState> = _uiState.asStateFlow()
    private val updateChecker = AppUpdateChecker(getApplication())
    private val apkDownloader = ApkDownloader(getApplication())
    private val localStore = LocalStore(getApplication())

    init {
        loadAll()
        observeDownloadProgress()
        observeAvailableUpdate()
    }

    private fun observeDownloadProgress() {
        viewModelScope.launch {
            ClawSeedAndroid.downloadProgress().collect { progress ->
                _uiState.value = _uiState.value.copy(downloadProgress = progress)
            }
        }
    }

    fun loadAll() {
        viewModelScope.launch {
            _uiState.value = _uiState.value.copy(isLoading = true, error = null)

            if (!ClawSeedAndroid.isInitialized) {
                loadFromLocalConfig()
                return@launch
            }

            val statusResult = client().status()
            val toolsResult = client().tools()
            val pluginsResult = client().pluginCatalog()
            val pluginCatalog = pluginsResult.getOrElse { dev.clawseed.sdk.core.model.PluginCatalog() }
            val mcpResult = client().mcpServers()
            val mcpList = mcpResult.getOrElse { dev.clawseed.sdk.core.model.McpServerList() }
            val skillsResult = client().skills()
            val configResult = client().config()
            val personalityResult = client().personality()

            val toml = configResult.getOrElse { "" }
            val status = statusResult.getOrNull()

            val currentBaseUrl = extractProviderBaseUrl(toml)
            val rawApiKey = extractProviderApiKey(toml)
            val serverHasKey = rawApiKey.contains("***") || rawApiKey.isNotBlank()
            val currentApiKey = if (rawApiKey.contains("***")) MASKED_KEY_PLACEHOLDER else rawApiKey
            val currentModel = extractProviderModel(toml, status)
            val thinking = extractProviderThinking(toml)
            val reasoningEffort = extractProviderReasoningEffort(toml)
            val reasoningConfig = extractProviderReasoningConfig(toml)
            val maxTokens = extractProviderMaxTokens(toml)
            val contextWindowTokens = extractContextWindowTokens(toml)
            val contextCompactionEnabled = extractContextCompactionEnabled(toml)
            val contextCompactionKeepRecentTurns = extractContextCompactionKeepRecentTurns(toml)
            val contextCompactionThresholdPercent = extractContextCompactionThresholdPercent(toml)

            val userModelAutoInfer = UserModelConfigToml.extractAutoInfer(toml)
            val searchEngine = extractSearchEngine(toml)
            val tavilyKey = extractTavilyApiKey(toml)
            val embeddingProv = extractEmbeddingProvider(toml)
            val embeddingMod = extractEmbeddingModel(toml)
            val embeddingDim = extractEmbeddingDims(toml)
            val sessionTtl = extractSessionTtlHours(toml)
            val sessionAutoArchive = extractSessionAutoArchiveHours(toml)

            val modelDownloaded = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { ClawSeedAndroid.isEmbeddingModelDownloaded() }
            val channel = modelChannels(toml).find { it.id == activeProviderKey(toml) }
            _uiState.value = _uiState.value.copy(
                status = status,
                tools = toolsResult.getOrElse { emptyList() },
                plugins = pluginCatalog.plugins,
                mcpServers = mcpList.servers,
                mcpEnabled = mcpList.enabled,
                skills = skillsResult.getOrElse { emptyList() },
                configToml = toml,
                isLoading = false,
                error = statusResult.exceptionOrNull()?.message
                    ?: configResult.exceptionOrNull()?.message,
                channelId = channel?.id.orEmpty(),
                channelName = channel?.name.orEmpty(),
                wireApi = channel?.protocol.orEmpty(),
                baseUrl = currentBaseUrl,
                apiKey = currentApiKey,
                hasServerApiKey = serverHasKey,
                selectedModel = currentModel,
                availableModels = extractProviderModels(toml),
                thinkingEnabled = thinking,
                reasoningEffort = if (!reasoningConfig) "auto"
                else normalizeReasoningEffort(currentModel, reasoningEffort, channel?.protocol.orEmpty()),
                reasoningSupported = reasoningConfig,
                vision = extractProviderVision(toml),
                maxTokens = maxTokens,
                contextWindowTokens = contextWindowTokens,
                contextCompactionEnabled = contextCompactionEnabled,
                contextCompactionKeepRecentTurns = contextCompactionKeepRecentTurns,
                contextCompactionThresholdPercent = contextCompactionThresholdPercent,
                userModelAutoInfer = userModelAutoInfer,
                searchEngine = searchEngine,
                tavilyApiKey = tavilyKey,
                embeddingProvider = embeddingProv,
                embeddingModel = embeddingMod,
                embeddingDims = embeddingDim,
                embeddingModelDownloaded = modelDownloaded,
                sessionTtlHours = sessionTtl,
                sessionAutoArchiveHours = sessionAutoArchive,
                phoneAccessEnabled = GatewayConfigManager.phoneAccessEnabled(toml),
                soulContent = personalityResult.getOrElse { null }?.get("SOUL.md"),
            )
        }
    }

    fun updateConfigToml(toml: String) {
        _uiState.value = _uiState.value.copy(configDraft = toml, successMessage = null)
            .markDirty(R.string.settings_developer_options)
    }

    private fun SettingsUiState.markDirty(section: Int): SettingsUiState =
        if (section in dirtySections) this else copy(dirtySections = dirtySections + section)

    private fun SettingsUiState.clearDirty(section: Int): SettingsUiState =
        if (section !in dirtySections) this else copy(dirtySections = dirtySections - section)

    /** Drop unsaved edits for [section] and restore its form fields from the saved config. */
    fun discardSection(section: Int) {
        val state = _uiState.value
        val toml = state.configToml
        when (section) {
            R.string.settings_llm_config -> {
                modelChannels(toml).find { it.id == activeProviderKey(toml) }?.let { editChannel(it) }
                _uiState.value = _uiState.value
                    .copy(contextWindowTokens = extractContextWindowTokens(toml))
                    .clearDirty(section)
            }
            R.string.settings_session_title -> _uiState.value = state
                .copy(
                    sessionTtlHours = extractSessionTtlHours(toml),
                    sessionAutoArchiveHours = extractSessionAutoArchiveHours(toml),
                ).clearDirty(section)
            R.string.settings_search_engine -> _uiState.value = state
                .copy(tavilyApiKey = extractTavilyApiKey(toml)).clearDirty(section)
            R.string.settings_developer_options -> _uiState.value = state
                .copy(configDraft = null).clearDirty(section)
        }
    }

    fun editChannel(channel: ModelChannel?) {
        val id = channel?.id ?: "channel-" + java.util.UUID.randomUUID()
        val state = _uiState.value
        val saved = findSavedProviderSettings(state.configToml, id)
        val key = saved?.apiKey.orEmpty()
        val protocol = channel?.protocol ?: "chat_completions"
        val model = saved?.model.orEmpty()
        val reasoningSupported = extractProviderReasoningConfig(state.configToml, id)
        _uiState.value = state.copy(channelId = id, channelName = channel?.name.orEmpty(),
            wireApi = protocol, baseUrl = channel?.url.orEmpty(),
            apiKey = if (key.contains("***")) MASKED_KEY_PLACEHOLDER else key,
            hasServerApiKey = key.isNotEmpty(), selectedModel = model,
            discoveredModels = emptyList(), availableModels = saved?.models.orEmpty(), thinkingEnabled = saved?.thinking ?: false,
            reasoningEffort = if (!reasoningSupported) "auto"
            else normalizeReasoningEffort(model, saved?.reasoningEffort ?: "auto", protocol),
            reasoningSupported = reasoningSupported,
            vision = saved?.vision ?: "auto",
            maxTokens = saved?.maxTokens ?: "262144", connectionOk = null, isFetchingModels = false)
            .clearDirty(R.string.settings_llm_config)
    }

    fun openSubscription() {
        editChannel(ModelChannel(ChatGptSignIn.PROFILE, "ChatGPT", ChatGptSignIn.API, "responses"))
        _uiState.value = _uiState.value.copy(chatGptConnected = ChatGptSignIn.signedIn(getApplication()))
    }

    /** Prefill the OpenCode Go channel. Saving writes the profile under
     *  [OPENCODE_GO_PROVIDER_ID], so the runtime can apply its required headers. */
    fun openOpenCodeGo() {
        editChannel(ModelChannel(OPENCODE_GO_PROVIDER_ID, "OpenCode Go", OPENCODE_GO_BASE_URL, "chat_completions"))
    }

    fun signIn() {
        if (_uiState.value.signingIn) return
        _uiState.value = _uiState.value.copy(signingIn = true)
        viewModelScope.launch {
            try {
                ChatGptSignIn.login(getApplication())
                _uiState.value = _uiState.value.copy(chatGptConnected = true)
                if (_uiState.value.channelId == ChatGptSignIn.PROFILE) fetchModels()
            } catch (e: Exception) {
                if (e is kotlinx.coroutines.CancellationException) throw e
                _uiState.value = _uiState.value.copy(error = e.message)
            } finally { _uiState.value = _uiState.value.copy(signingIn = false) }
        }
    }

    fun signOut() {
        ChatGptSignIn.signOut(getApplication())
        _uiState.value = _uiState.value.copy(chatGptConnected = false, availableModels = emptyList(), selectedModel = "")
    }

    fun updateChannelName(value: String) {
        _uiState.value = _uiState.value.copy(channelName = value).markDirty(R.string.settings_llm_config)
    }
    fun updateWireApi(value: String) {
        val state = _uiState.value
        _uiState.value = state.copy(
            wireApi = value,
            reasoningEffort = normalizeReasoningEffort(state.selectedModel, state.reasoningEffort, value),
            connectionOk = null, discoveredModels = emptyList(), isFetchingModels = false,
        ).markDirty(R.string.settings_llm_config)
    }

    fun updateBaseUrl(url: String) {
        val state = _uiState.value
        val changed = url.trimEnd('/') != state.baseUrl.trimEnd('/')
        _uiState.value = state.copy(baseUrl = url, providerBalance = null, isFetchingBalance = true,
            apiKey = if (changed) "" else state.apiKey, hasServerApiKey = if (changed) false else state.hasServerApiKey,
            discoveredModels = emptyList(), connectionOk = null, isFetchingModels = false)
            .markDirty(R.string.settings_llm_config)
    }

    fun toggleCatalogModel(model: String) {
        val state = _uiState.value
        val selected = if (model in state.availableModels) state.availableModels - model else state.availableModels + model
        val active = when {
            state.selectedModel.isEmpty() || (state.selectedModel == model && model !in selected) -> selected.firstOrNull().orEmpty()
            else -> state.selectedModel
        }
        _uiState.value = state.copy(availableModels = selected, selectedModel = active)
            .markDirty(R.string.settings_llm_config)
    }

    fun updateApiKey(key: String) {
        _uiState.value = _uiState.value.copy(apiKey = key, isFetchingModels = false, successMessage = null, providerBalance = null, isFetchingBalance = true)
            .markDirty(R.string.settings_llm_config)
    }

    fun selectModel(model: String) {
        val state = _uiState.value
        _uiState.value = state.copy(
            selectedModel = model,
            vision = if (model == state.selectedModel) state.vision else "auto",
            reasoningEffort = normalizeReasoningEffort(model, state.reasoningEffort, state.wireApi),
            successMessage = null,
        ).markDirty(R.string.settings_llm_config)
    }

    fun chooseModel(model: String) {
        val state = _uiState.value
        _uiState.value = state.copy(
            selectedModel = model,
            vision = "auto",
            reasoningEffort = normalizeReasoningEffort(model, state.reasoningEffort, state.wireApi),
        ).markDirty(R.string.settings_llm_config)
    }
    fun updateVision(value: String) {
        _uiState.value = _uiState.value.copy(vision = value).markDirty(R.string.settings_llm_config)
    }
    fun updateReasoningEffort(value: String) {
        val state = _uiState.value
        val normalized = normalizeReasoningEffort(state.selectedModel, value, state.wireApi)
        _uiState.value = state.copy(
            reasoningEffort = normalized,
            thinkingEnabled = normalized != "none",
        ).markDirty(R.string.settings_llm_config)
    }

    fun updateReasoningSupported(enabled: Boolean) {
        val state = _uiState.value
        _uiState.value = state.copy(
            reasoningSupported = enabled,
            reasoningEffort = if (enabled) normalizeReasoningEffort(state.selectedModel, state.reasoningEffort, state.wireApi)
            else "auto",
        ).markDirty(R.string.settings_llm_config)
    }

    fun updateSessionTtlHours(value: String) {
        _uiState.value = _uiState.value.copy(sessionTtlHours = value, successMessage = null)
            .markDirty(R.string.settings_session_title)
    }

    fun updateSessionAutoArchiveHours(value: String) {
        _uiState.value = _uiState.value.copy(sessionAutoArchiveHours = value, successMessage = null)
            .markDirty(R.string.settings_session_title)
    }

    fun updateMaxTokens(value: String) {
        _uiState.value = _uiState.value.copy(maxTokens = value, successMessage = null)
            .markDirty(R.string.settings_llm_config)
    }

    fun updateContextWindowTokens(value: String) {
        _uiState.value = _uiState.value.copy(contextWindowTokens = value, successMessage = null)
            .markDirty(R.string.settings_llm_config)
    }

    fun toggleContextCompaction(enabled: Boolean) {
        saveSetting(R.string.settings_context_compaction_title,
            change = { setValue(it, "[agent]", "context_compaction_enabled", enabled.toString()) },
            applied = { it.copy(contextCompactionEnabled = enabled) },
        )
    }

    fun updateContextCompactionKeepRecentTurns(value: String) {
        saveSetting(R.string.settings_context_compaction_title,
            change = { removeFromSection(setValue(it, "[agent]", "context_compaction_keep_recent_turns", value), "[agent]", "context_compaction_keep_recent_messages") },
            applied = { it.copy(contextCompactionKeepRecentTurns = value) },
        )
    }

    fun updateContextCompactionThresholdPercent(value: String) {
        saveSetting(R.string.settings_context_compaction_title,
            change = { removeFromSection(setValue(it, "[agent]", "context_compaction_threshold_percent", value), "[agent]", "context_compaction_trigger_tokens") },
            applied = { it.copy(contextCompactionThresholdPercent = value) },
        )
    }

    fun saveMemorySettings(autoInfer: Boolean, autoSave: Boolean, provider: String, model: String, autoOrganize: Boolean, organizeDays: Int, onSaved: () -> Unit) {
        saveSetting(R.string.memory_management_title, change = { current ->
            val updated = UserModelConfigToml.updateAutoInfer(current, autoInfer)
            val memory = setValue(setValue(setValue(updated, "[memory]", "auto_save", autoSave.toString()), "[memory]", "auto_organize", autoOrganize.toString()), "[memory]", "organize_interval_days", organizeDays.coerceIn(1, 7).toString())
            fun optional(config: String, key: String, value: String) =
                if (value.isBlank()) removeFromSection(config, "[memory]", key)
                else setValue(config, "[memory]", key, tomlString(value.trim()))
            optional(optional(memory, "provider", provider), "model", model)
        }, applied = { it.copy(userModelAutoInfer = autoInfer) }, onSaved = onSaved)
    }

    suspend fun refreshMemoryRuntime() {
        if (ClawSeedAndroid.isInitialized) {
            client().status().onSuccess { _uiState.value = _uiState.value.copy(status = it) }
        }
    }

    fun repairMemoryEmbeddings() {
        if (_uiState.value.memoryRepairRequesting) return
        if (!ClawSeedAndroid.isInitialized) {
            _uiState.value = _uiState.value.copy(
                memoryRepairError = getApplication<Application>().getString(R.string.memory_repair_failed)
            )
            return
        }
        _uiState.value = _uiState.value.copy(memoryRepairRequesting = true, memoryRepairError = null)
        viewModelScope.launch {
            try {
                client().repairMemoryEmbeddings()
                    .onSuccess { result ->
                        val current = _uiState.value.status
                        val currentMemory = current?.memory
                        val updatedStatus = if (current != null && currentMemory != null) {
                            current.copy(memory = currentMemory.copy(embeddingRepair = result.repair))
                        } else {
                            current
                        }
                        _uiState.value = _uiState.value.copy(
                            status = updatedStatus,
                            memoryRepairError = null,
                        )
                        refreshMemoryRuntime()
                    }
                    .onFailure {
                        _uiState.value = _uiState.value.copy(
                            memoryRepairError = it.localizedMessage ?: it.toString()
                        )
                    }
            } finally {
                _uiState.value = _uiState.value.copy(memoryRepairRequesting = false)
            }
        }
    }

    fun useKeywordSearch() {
        saveSetting(R.string.settings_memory_download_model, change = {
            setValue(it, "[memory]", "search_mode", tomlString("Bm25"))
        }, restart = false)
    }

    fun downloadEmbeddingModel() {
        if (_uiState.value.preparingEmbedding) return
        _uiState.value = _uiState.value.copy(preparingEmbedding = true)
        viewModelScope.launch {
            settingsWrites.withLock {
                _uiState.value = _uiState.value.copy(
                    isSaving = true,
                    error = null,
                    saveErrorSection = null,
                    saveErrorMessage = null,
                )
                try {
                    ClawSeedAndroid.downloadEmbeddingModel()
                    val online = ClawSeedAndroid.isInitialized
                    val current = if (online) client().config().getOrThrow() else
                        kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                            GatewayConfigManager(getApplication()).ensureConfig().readText()
                        }
                    val withProvider = setValue(current, "[memory]", "embedding_provider", tomlString("local"))
                    val withModel = setValue(withProvider, "[memory]", "embedding_model", tomlString("gte-multilingual-base"))
                    val withDims = setValue(withModel, "[memory]", "embedding_dims", "128")
                    val hybrid = setValue(withDims, "[memory]", "search_mode", tomlString("Hybrid"))
                    val updated = setValue(hybrid, "[memory]", "backfill_on_startup", "true")
                    if (online) saveThroughGateway(updated).getOrThrow() else saveToLocalConfig(updated)
                    _uiState.value = _uiState.value.copy(
                        configToml = updated,
                        embeddingProvider = "local",
                        embeddingModel = "gte-multilingual-base",
                        embeddingDims = "128",
                        embeddingModelDownloaded = true,
                        successMessage = getApplication<Application>().getString(R.string.settings_memory_model_downloaded),
                    )
                    ClawSeedAndroid.restartGateway()
                    refreshMemoryRuntime()
                } catch (error: Exception) {
                    if (error is kotlinx.coroutines.CancellationException) throw error
                    _uiState.value = _uiState.value.copy(
                        saveErrorSection = R.string.settings_memory_download_model,
                        saveErrorMessage = getApplication<Application>().getString(
                            R.string.settings_save_failed,
                            error.message.orEmpty(),
                        ),
                    )
                } finally {
                    _uiState.value = _uiState.value.copy(isSaving = false, preparingEmbedding = false)
                }
            }
        }
    }

    fun deleteEmbeddingModel() {
        viewModelScope.launch {
            settingsWrites.withLock {
                _uiState.value = _uiState.value.copy(isSaving = true, error = null, saveErrorMessage = null)
                try {
                    ClawSeedAndroid.deleteEmbeddingModel()
                    _uiState.value = _uiState.value.copy(
                        embeddingModelDownloaded = false,
                        downloadProgress = null,
                        successMessage = getApplication<Application>().getString(R.string.settings_memory_model_deleted),
                    )
                } catch (error: Exception) {
                    if (error is kotlinx.coroutines.CancellationException) throw error
                    _uiState.value = _uiState.value.copy(
                        saveErrorMessage = getApplication<Application>().getString(
                            R.string.settings_save_failed, error.message.orEmpty(),
                        ),
                    )
                } finally {
                    _uiState.value = _uiState.value.copy(isSaving = false)
                }
            }
        }
    }

    fun selectMiMoProvider(id: String) {
        saveSetting(R.string.settings_voice, change = { setValue(it, "[tts]", "mimo_provider", tomlString(id)) })
    }

    fun selectDeepSeekProvider(id: String) {
        saveSetting(R.string.settings_search_engine, change = { setValue(it, "[web_search]", "deepseek_provider", tomlString(id)) })
    }

    fun updateSearchEngine(engine: String) {
        if (engine == "tavily" && extractTavilyApiKey(_uiState.value.configToml).isBlank()) {
            _uiState.value = _uiState.value.copy(searchEngine = engine)
            return
        }
        saveSetting(R.string.settings_search_engine,
            change = { setValue(it, "[web_search]", "provider", tomlString(engine)) },
            applied = { it.copy(searchEngine = engine) },
        )
    }

    fun updateTavilyApiKey(key: String) {
        _uiState.value = _uiState.value.copy(tavilyApiKey = key, successMessage = null)
            .markDirty(R.string.settings_search_engine)
    }

    fun toggleTavilyApiKeyVisibility() {
        _uiState.value = _uiState.value.copy(tavilyApiKeyVisible = !_uiState.value.tavilyApiKeyVisible)
    }

    fun updateEmbeddingProvider(provider: String) {
        val defaults = when (provider) {
            "local" -> "gte-multilingual-base" to "128"
            "openai" -> "text-embedding-3-small" to "1536"
            "openrouter" -> "openai/text-embedding-3-small" to "1536"
            else -> "" to ""
        }
        _uiState.value = _uiState.value.copy(
            embeddingProvider = provider,
            embeddingModel = if (_uiState.value.embeddingModel.isBlank()) defaults.first else _uiState.value.embeddingModel,
            embeddingDims = if (_uiState.value.embeddingDims.isBlank()) defaults.second else _uiState.value.embeddingDims,
            successMessage = null,
        )
    }

    fun updateEmbeddingModel(model: String) {
        _uiState.value = _uiState.value.copy(embeddingModel = model, successMessage = null)
    }

    fun updateEmbeddingDims(dims: String) {
        _uiState.value = _uiState.value.copy(embeddingDims = dims, successMessage = null)
    }

    fun updateEmbeddingApiKey(key: String) {
        _uiState.value = _uiState.value.copy(embeddingApiKey = key, successMessage = null)
    }

    fun toggleEmbeddingApiKeyVisibility() {
        _uiState.value = _uiState.value.copy(embeddingApiKeyVisible = !_uiState.value.embeddingApiKeyVisible)
    }

    fun toggleCouncilEnabled(enabled: Boolean) {
        _uiState.value = _uiState.value.copy(councilEnabled = enabled, successMessage = null)
    }

    fun addCouncilReviewer() {
        val current = _uiState.value.councilReviewers
        _uiState.value = _uiState.value.copy(councilReviewers = current + CouncilReviewerDraft(), successMessage = null)
    }

    fun removeCouncilReviewer(index: Int) {
        val current = _uiState.value.councilReviewers
        if (index in current.indices) {
            _uiState.value = _uiState.value.copy(councilReviewers = current.toMutableList().apply { removeAt(index) }, successMessage = null)
        }
    }

    fun updateCouncilReviewer(index: Int, draft: CouncilReviewerDraft) {
        val current = _uiState.value.councilReviewers
        if (index in current.indices) {
            _uiState.value = _uiState.value.copy(councilReviewers = current.toMutableList().apply { set(index, draft) }, successMessage = null)
        }
    }

    fun clearBalance() {
        _uiState.value = _uiState.value.copy(providerBalance = null, isFetchingBalance = true)
    }

    suspend fun refreshBalance() {
        val state = _uiState.value
        val key = state.apiKey.takeUnless { it == MASKED_KEY_PLACEHOLDER || it.contains("***") }
        val result = if (ClawSeedAndroid.isInitialized) {
            client().providerBalance(state.baseUrl, key).getOrNull()
        } else null
        kotlinx.coroutines.currentCoroutineContext().ensureActive()
        // A delayed response must never overwrite a different provider/account.
        if (_uiState.value.baseUrl == state.baseUrl && _uiState.value.apiKey == state.apiKey) {
            _uiState.value = _uiState.value.copy(
                isFetchingBalance = false,
                providerBalance = result ?: dev.clawseed.sdk.core.model.ProviderBalance("unavailable"),
            )
        }
    }

    fun fetchModels() {
        val state = _uiState.value
        if (state.baseUrl.isBlank()) return

        viewModelScope.launch {
            _uiState.value = _uiState.value.copy(isFetchingModels = true, connectionOk = null, error = null)
            val useProxy = state.apiKey == MASKED_KEY_PLACEHOLDER || state.apiKey.contains("***")
            val providerId = state.channelId
            val result = runCatching {
                if (useProxy || providerId == ChatGptSignIn.PROFILE) {
                    client().models(providerId).getOrThrow()
                } else {
                    val anthropic = state.wireApi == "anthropic" || (state.wireApi.isEmpty() && providerId == "anthropic")
                    client().fetchProviderModels(state.baseUrl, state.apiKey, anthropic).getOrThrow()
                }
            }
            if (_uiState.value.channelId != state.channelId || _uiState.value.baseUrl != state.baseUrl ||
                _uiState.value.wireApi != state.wireApi || _uiState.value.apiKey != state.apiKey) return@launch
            result
                .onSuccess { models ->
                    val normalized = models.map(String::trim).filter(String::isNotBlank).distinct()
                    // The OpenCode preset uses a single Model dropdown: make every
                    // discovered model selectable instead of showing the separate
                    // multi-select "pick models" dialog as well.
                    val current = _uiState.value
                    val autoSelectAll = current.channelId == OPENCODE_GO_PROVIDER_ID
                    val selectedModel = if (autoSelectAll) {
                        current.selectedModel.ifBlank { normalized.firstOrNull().orEmpty() }
                    } else {
                        current.selectedModel
                    }
                    _uiState.value = current.copy(
                        isFetchingModels = false,
                        discoveredModels = normalized,
                        availableModels = if (autoSelectAll) normalized else current.availableModels,
                        selectedModel = selectedModel,
                        connectionOk = true,
                    )
                }
                .onFailure { e ->
                    _uiState.value = _uiState.value.copy(
                        isFetchingModels = false,
                        connectionOk = false,
                        error = getApplication<Application>().getString(R.string.settings_fetch_models_failed, e.message?.take(100) ?: ""),
                    )
                }
        }
    }

    private suspend fun loadFromLocalConfig() {
        val configManager = GatewayConfigManager(getApplication())
        val file = configManager.ensureConfig()
        val toml = file.readText()

        val currentBaseUrl = extractProviderBaseUrl(toml)
        val rawApiKey = extractProviderApiKey(toml)
        val serverHasKey = rawApiKey.contains("***") || rawApiKey.isNotBlank()
        val currentApiKey = if (rawApiKey.contains("***")) MASKED_KEY_PLACEHOLDER else rawApiKey
        val currentModel = extractProviderModel(toml, null)
        val thinking = extractProviderThinking(toml)
        val reasoningEffort = extractProviderReasoningEffort(toml)
        val reasoningConfig = extractProviderReasoningConfig(toml)
        val maxTokens = extractProviderMaxTokens(toml)

        val userModelAutoInfer = UserModelConfigToml.extractAutoInfer(toml)
        val searchEngine = extractSearchEngine(toml)
        val tavilyKey = extractTavilyApiKey(toml)
        val embeddingProv = extractEmbeddingProvider(toml)
        val embeddingMod = extractEmbeddingModel(toml)
        val embeddingDim = extractEmbeddingDims(toml)
        val sessionTtl = extractSessionTtlHours(toml)
        val sessionAutoArchive = extractSessionAutoArchiveHours(toml)
        val contextWindowTokens = extractContextWindowTokens(toml)
        val contextCompactionEnabled = extractContextCompactionEnabled(toml)
        val contextCompactionKeepRecentTurns = extractContextCompactionKeepRecentTurns(toml)
        val contextCompactionThresholdPercent = extractContextCompactionThresholdPercent(toml)

        val modelDownloaded = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { ClawSeedAndroid.isEmbeddingModelDownloaded() }
        val channel = modelChannels(toml).find { it.id == activeProviderKey(toml) }
        _uiState.value = _uiState.value.copy(
            status = null,
            tools = emptyList(),
            plugins = emptyList(),
            skills = emptyList(),
            configToml = toml,
            isLoading = false,
            channelId = channel?.id.orEmpty(),
            channelName = channel?.name.orEmpty(),
            wireApi = channel?.protocol.orEmpty(),
            baseUrl = currentBaseUrl,
            apiKey = currentApiKey,
            hasServerApiKey = serverHasKey,
            selectedModel = currentModel,
            availableModels = extractProviderModels(toml),
            thinkingEnabled = thinking,
            reasoningEffort = if (!reasoningConfig) "auto"
            else normalizeReasoningEffort(currentModel, reasoningEffort, channel?.protocol.orEmpty()),
            reasoningSupported = reasoningConfig,
            vision = extractProviderVision(toml),
            maxTokens = maxTokens,
            contextWindowTokens = contextWindowTokens,
            contextCompactionEnabled = contextCompactionEnabled,
            contextCompactionKeepRecentTurns = contextCompactionKeepRecentTurns,
            contextCompactionThresholdPercent = contextCompactionThresholdPercent,
            userModelAutoInfer = userModelAutoInfer,
            searchEngine = searchEngine,
            tavilyApiKey = tavilyKey,
            embeddingProvider = embeddingProv,
            embeddingModel = embeddingMod,
            embeddingDims = embeddingDim,
            embeddingModelDownloaded = modelDownloaded,
            sessionTtlHours = sessionTtl,
            sessionAutoArchiveHours = sessionAutoArchive,
            phoneAccessEnabled = GatewayConfigManager.phoneAccessEnabled(toml),
        )
    }

    private suspend fun saveToLocalConfig(toml: String) {
        kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            ConfigPersistence.save(toml, null) { GatewayConfigManager(getApplication()).ensureConfig() }
        }
    }

    private val settingsWrites = Mutex()

    private fun saveSetting(
        section: Int,
        change: (String) -> String,
        applied: (SettingsUiState) -> SettingsUiState = { it },
        restart: Boolean = true,
        onSaved: () -> Unit = {},
    ) {
        viewModelScope.launch {
            settingsWrites.withLock {
                _uiState.value = _uiState.value.copy(isSaving = true, error = null, saveErrorSection = null, saveErrorMessage = null)
                try {
                    val online = ClawSeedAndroid.isInitialized
                    val current = if (online) client().config().getOrThrow() else
                        kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                            GatewayConfigManager(getApplication()).ensureConfig().readText()
                        }
                    val updated = change(current)
                    if (online) saveThroughGateway(updated).getOrThrow() else saveToLocalConfig(updated)
                    _uiState.value = applied(_uiState.value).copy(configToml = updated)
                        .clearDirty(section)
                    if (online && restart) ClawSeedAndroid.restartGateway()
                    onSaved()
                } catch (error: Exception) {
                    if (error is kotlinx.coroutines.CancellationException) throw error
                    _uiState.value = _uiState.value.copy(saveErrorSection = section,
                        saveErrorMessage = getApplication<Application>().getString(R.string.settings_save_failed, error.message.orEmpty()))
                } finally {
                    _uiState.value = _uiState.value.copy(isSaving = false)
                }
            }
        }
    }

    fun saveConfig(onSaved: () -> Unit = {}) {
        val form = _uiState.value
        saveSetting(R.string.settings_llm_config, change = { buildProviderConfig(form.copy(configToml = it)) }, applied = { state ->
            state.copy(successMessage = getApplication<Application>().getString(
                if (ClawSeedAndroid.isInitialized) R.string.settings_save_config_gateway else R.string.settings_save_config_local
            ))
        }, onSaved = onSaved)
    }

    fun saveSessionSettings() {
        val ttl = _uiState.value.sessionTtlHours
        val archive = _uiState.value.sessionAutoArchiveHours
        saveSetting(R.string.settings_session_title, change = {
            setValue(
                setValue(it, "[gateway]", "session_ttl_hours", ttl),
                "[gateway]",
                "session_auto_archive_hours",
                archive,
            )
        })
    }

    /** Toggles phone-wide storage access; the gateway restarts to apply the mount change. */
    fun togglePhoneAccess(enabled: Boolean) {
        saveSetting(
            R.string.settings_permissions_title,
            change = { GatewayConfigManager.setPhoneAccess(it, enabled) },
            applied = { it.copy(phoneAccessEnabled = enabled) },
        )
    }

    fun saveSearchCredentials() {
        val key = _uiState.value.tavilyApiKey
        saveSetting(R.string.settings_search_engine, change = {
            val config = setValue(it, "[web_search]", "provider", tomlString("tavily"))
            setValue(config, "[web_search]", "tavily_api_key", tomlString(key))
        })
    }

    private fun setValue(toml: String, section: String, key: String, raw: String): String {
        val base = if (section in toml) toml else toml.trimEnd() + "\n\n$section\n"
        return replaceInSectionRaw(base, section, key, " $raw")
    }

    fun saveConfigToml() {
        viewModelScope.launch {
            val state = _uiState.value
            _uiState.value = state.copy(isSaving = true, error = null, successMessage = null)

            val toml = state.configDraft ?: state.configToml

            if (!ClawSeedAndroid.isInitialized) {
                try {
                    saveToLocalConfig(toml)
                } catch (e: Exception) {
                    if (e is kotlinx.coroutines.CancellationException) throw e
                    showConfigSaveError(e)
                    return@launch
                }
                _uiState.value = _uiState.value.copy(
                    isSaving = false,
                    successMessage = getApplication<Application>().getString(R.string.settings_global_config_saved_local),
                    configToml = toml, configDraft = null,
                ).clearDirty(R.string.settings_developer_options)
                return@launch
            }

            saveThroughGateway(toml)
                .onSuccess {
                    _uiState.value = _uiState.value.copy(isSaving = false, configDraft = null, successMessage = getApplication<Application>().getString(R.string.settings_global_config_saved_gateway))
                        .clearDirty(R.string.settings_developer_options)
                    viewModelScope.launch {
                        ClawSeedAndroid.restartGateway()
                        loadAll()
                    }
                }
                .onFailure { e ->
                    showConfigSaveError(e)
                }
        }
    }

    private suspend fun saveThroughGateway(toml: String): Result<Unit> = runCatching {
        ConfigPersistence.save(toml, client()::updateConfig) { GatewayConfigManager(getApplication()).configFile() }
    }

    private fun showConfigSaveError(error: Throwable) {
        if (error is kotlinx.coroutines.CancellationException) throw error
        _uiState.value = _uiState.value.copy(
            isSaving = false,
            successMessage = null,
            error = getApplication<Application>().getString(R.string.settings_save_failed, error.message?.take(100) ?: ""),
        )
    }

    private fun buildProviderConfig(state: SettingsUiState): String {
        val baseUrl = state.baseUrl.trimEnd('/')
        val newProviderId = state.channelId
        val url = java.net.URI(baseUrl)
        require(url.scheme in setOf("https", "http") && !url.host.isNullOrEmpty() && url.userInfo == null &&
            url.fragment == null && url.query == null || (baseUrl.isEmpty() && state.wireApi.isEmpty())) { "Invalid channel URL" }
        var toml = setValue(state.configToml, "[providers]", "fallback", tomlString(newProviderId))
        val window = state.contextWindowTokens.toLongOrNull()?.coerceIn(1_000L, 10_000_000L) ?: 128_000L
        val effectiveReasoningEffort = if (!state.reasoningSupported) "auto"
        else normalizeReasoningEffort(state.selectedModel, state.reasoningEffort, state.wireApi)

        val sectionHeader = providerSectionHeader(toml, newProviderId)
        if (toml.contains(sectionHeader)) {
            toml = replaceInSection(toml, sectionHeader, "base_url", baseUrl)
            toml = replaceInSection(toml, sectionHeader, "model", state.selectedModel)
            toml = updateTomlArray(toml, sectionHeader, "models", (state.availableModels + state.selectedModel).distinct())
            toml = replaceInSection(toml, sectionHeader, "vision", state.vision)
            val isRealKey = state.apiKey.isNotBlank()
                    && state.apiKey != MASKED_KEY_PLACEHOLDER
                    && !state.apiKey.contains("***")
            if (isRealKey) {
                toml = replaceInSection(toml, sectionHeader, "api_key", state.apiKey)
            } else if (state.apiKey.isBlank() && !state.hasServerApiKey) {
                toml = replaceInSection(toml, sectionHeader, "api_key", "")
            }
            toml = replaceInIntSection(toml, sectionHeader, "max_tokens", state.maxTokens)
            toml = replaceInIntSection(toml, sectionHeader, "context_window_tokens", window.toString())
            toml = replaceInSection(toml, sectionHeader, "reasoning_effort", effectiveReasoningEffort)
        } else {
            val section = buildString {
                appendLine()
                appendLine(sectionHeader)
                appendLine("base_url = ${tomlString(baseUrl)}")
                appendLine("model = ${tomlString(state.selectedModel)}")
                if (state.availableModels.isNotEmpty()) {
                    appendLine("models = ${(state.availableModels + state.selectedModel).distinct().joinToString(", ", "[", "]") { tomlString(it) }}")
                }
                val isRealKey = state.apiKey.isNotBlank()
                        && state.apiKey != MASKED_KEY_PLACEHOLDER
                        && !state.apiKey.contains("***")
                if (isRealKey) {
                    appendLine("api_key = ${tomlString(state.apiKey)}")
                }
                appendLine("vision = ${tomlString(state.vision)}")
                appendLine("max_tokens = ${state.maxTokens}")
                appendLine("context_window_tokens = $window")
                appendLine("reasoning_effort = ${tomlString(effectiveReasoningEffort)}")

            }
            val agentIdx = toml.indexOf("\n[agent]")
            toml = if (agentIdx >= 0) {
                toml.substring(0, agentIdx) + section + toml.substring(agentIdx)
            } else {
                toml + section
            }
        }

        toml = if (!state.reasoningSupported) {
            updateTomlArray(toml, sectionHeader, "reasoning_levels", emptyList())
        } else {
            removeFromSection(toml, sectionHeader, "reasoning_levels")
        }
        toml = replaceInSection(toml, sectionHeader, "name", state.channelName.ifBlank { java.net.URI(baseUrl).host ?: newProviderId })
        if (state.wireApi.isNotBlank()) toml = replaceInSection(toml, sectionHeader, "wire_api", state.wireApi)
        return toml
    }

    fun clearError() {
        _uiState.value = _uiState.value.copy(error = null)
    }

    fun clearSuccess() {
        _uiState.value = _uiState.value.copy(successMessage = null)
    }

    fun updateSoulContent(content: String) {
        _uiState.value = _uiState.value.copy(soulContent = content, successMessage = null)
    }

    fun saveSoul() {
        viewModelScope.launch {
            val content = _uiState.value.soulContent ?: return@launch
            _uiState.value = _uiState.value.copy(isSavingSoul = true, error = null, successMessage = null)

            client().updatePersonality(mapOf("SOUL.md" to content))
                .onSuccess {
                    _uiState.value = _uiState.value.copy(isSavingSoul = false, successMessage = getApplication<Application>().getString(R.string.settings_soul_saved))
                }
                .onFailure { e ->
                    _uiState.value = _uiState.value.copy(
                        isSavingSoul = false,
                        error = getApplication<Application>().getString(R.string.settings_save_soul_failed, e.message?.take(100) ?: ""),
                    )
                }
        }
    }

    fun refreshMcpServers() {
        viewModelScope.launch {
            _uiState.value = _uiState.value.copy(isMcpBusy = true, error = null)
            client().mcpServers()
                .onSuccess { list ->
                    _uiState.value = _uiState.value.copy(
                        isMcpBusy = false,
                        mcpServers = list.servers,
                        mcpEnabled = list.enabled,
                    )
                }
                .onFailure { error ->
                    _uiState.value = _uiState.value.copy(isMcpBusy = false, error = mcpError(error))
                }
        }
    }

    fun saveMcpServer(originalName: String?, input: McpServerInput) {
        viewModelScope.launch {
            _uiState.value = _uiState.value.copy(isMcpBusy = true, error = null, successMessage = null)
            val result = if (originalName == null) {
                client().createMcpServer(input)
            } else {
                client().updateMcpServer(originalName, input)
            }
            result
                .onSuccess {
                    val list = client().mcpServers().getOrElse {
                        dev.clawseed.sdk.core.model.McpServerList()
                    }
                    val toolsResult = client().tools()
                    _uiState.value = _uiState.value.copy(
                        isMcpBusy = false,
                        mcpServers = list.servers,
                        mcpEnabled = list.enabled,
                        tools = toolsResult.getOrElse { _uiState.value.tools },
                        successMessage = getApplication<Application>().getString(R.string.settings_mcp_saved),
                    )
                }
                .onFailure { error ->
                    _uiState.value = _uiState.value.copy(isMcpBusy = false, error = mcpError(error))
                }
        }
    }

    fun deleteMcpServer(name: String) {
        viewModelScope.launch {
            _uiState.value = _uiState.value.copy(isMcpBusy = true, error = null, successMessage = null)
            client().deleteMcpServer(name)
                .onSuccess {
                    val list = client().mcpServers().getOrElse {
                        dev.clawseed.sdk.core.model.McpServerList()
                    }
                    val toolsResult = client().tools()
                    _uiState.value = _uiState.value.copy(
                        isMcpBusy = false,
                        mcpServers = list.servers,
                        mcpEnabled = list.enabled,
                        tools = toolsResult.getOrElse { _uiState.value.tools },
                        successMessage = getApplication<Application>().getString(R.string.settings_mcp_deleted),
                    )
                }
                .onFailure { error ->
                    _uiState.value = _uiState.value.copy(isMcpBusy = false, error = mcpError(error))
                }
        }
    }

    fun reconnectMcpServer(name: String) {
        viewModelScope.launch {
            _uiState.value = _uiState.value.copy(isMcpBusy = true, error = null)
            client().reconnectMcpServer(name)
                .onSuccess {
                    val list = client().mcpServers().getOrElse {
                        dev.clawseed.sdk.core.model.McpServerList()
                    }
                    _uiState.value = _uiState.value.copy(
                        isMcpBusy = false,
                        mcpServers = list.servers,
                        mcpEnabled = list.enabled,
                    )
                }
                .onFailure { error ->
                    _uiState.value = _uiState.value.copy(isMcpBusy = false, error = mcpError(error))
                }
        }
    }

    private fun mcpError(error: Throwable): String {
        val app = getApplication<Application>()
        val message = error.message.orEmpty()
        return if (message.isBlank()) app.getString(R.string.settings_mcp_failed)
        else app.getString(R.string.settings_save_failed, message.take(200))
    }

    fun deletePlugin(pluginId: String) {
        val previous = _uiState.value
        viewModelScope.launch {
            client().deletePlugin(pluginId)
                .onSuccess {
                    runCatching { ClawSeedAndroid.restartGateway() }
                        .onFailure { error ->
                            _uiState.value = _uiState.value.copy(error = error.message)
                        }
                    loadAll()
                }
                .onFailure { error ->
                    _uiState.value = previous.copy(
                        error = getApplication<Application>().getString(
                            R.string.settings_save_failed,
                            error.message?.take(100) ?: "",
                        ),
                    )
                }
        }
    }

    fun deleteSkill(name: String) {
        val previous = _uiState.value
        viewModelScope.launch {
            client().deleteSkill(name)
                .onSuccess {
                    val skillsResult = client().skills()
                    _uiState.value = _uiState.value.copy(
                        skills = skillsResult.getOrElse { previous.skills.filterNot { it.name == name } },
                        successMessage = getApplication<Application>().getString(R.string.settings_skill_deleted),
                    )
                }
                .onFailure { error ->
                    _uiState.value = previous.copy(
                        error = getApplication<Application>().getString(
                            R.string.settings_save_failed,
                            error.message?.take(100) ?: "",
                        ),
                    )
                }
        }
    }

    fun refreshSkills() {
        viewModelScope.launch {
            _uiState.value = _uiState.value.copy(isRefreshingSkills = true, error = null)
            client().reloadSkills()
                .onSuccess {
                    val skillsResult = client().skills()
                    _uiState.value = _uiState.value.copy(
                        isRefreshingSkills = false,
                        skills = skillsResult.getOrElse { emptyList() },
                        successMessage = getApplication<Application>().getString(R.string.settings_skills_refreshed),
                    )
                }
                .onFailure { e ->
                    _uiState.value = _uiState.value.copy(
                        isRefreshingSkills = false,
                        error = getApplication<Application>().getString(R.string.settings_refresh_skills_failed, e.message?.take(100) ?: ""),
                    )
                }
        }
    }

    // ── Skill Editor ────────────────────────────────────────────────────

    fun editSkill(skill: SkillInfo) {
        _uiState.value = _uiState.value.copy(
            editingSkill = skill,
            skillContent = null,
            isLoadingSkill = true,
            error = null,
        )
        viewModelScope.launch {
            client().skill(skill.name)
                .onSuccess { detail ->
                    _uiState.value = _uiState.value.copy(
                        skillContent = detail.content,
                        isLoadingSkill = false,
                    )
                }
                .onFailure { e ->
                    _uiState.value = _uiState.value.copy(
                        skillContent = "",
                        isLoadingSkill = false,
                        error = getApplication<Application>().getString(R.string.settings_load_skill_failed, e.message?.take(100) ?: ""),
                    )
                }
        }
    }

    fun updateSkillContent(content: String) {
        _uiState.value = _uiState.value.copy(skillContent = content, successMessage = null)
    }

    fun saveSkill() {
        val skill = _uiState.value.editingSkill ?: return
        val content = _uiState.value.skillContent ?: return
        _uiState.value = _uiState.value.copy(isSavingSkill = true, error = null, successMessage = null)
        viewModelScope.launch {
            client().updateSkill(skill.name, content)
                .onSuccess {
                    // Refresh skill index to reflect changes
                    val skillsResult = client().skills()
                    _uiState.value = _uiState.value.copy(
                        isSavingSkill = false,
                        skills = skillsResult.getOrElse { emptyList() },
                        successMessage = getApplication<Application>().getString(R.string.settings_skill_saved),
                    )
                }
                .onFailure { e ->
                    _uiState.value = _uiState.value.copy(
                        isSavingSkill = false,
                        error = getApplication<Application>().getString(R.string.settings_save_skill_failed, e.message?.take(100) ?: ""),
                    )
                }
        }
    }

    fun closeSkillEditor() {
        _uiState.value = _uiState.value.copy(
            editingSkill = null,
            skillContent = null,
            isLoadingSkill = false,
            isSavingSkill = false,
        )
    }

    // ── App Update ──────────────────────────────────────────────────

    private fun observeAvailableUpdate() {
        viewModelScope.launch {
            combine(localStore.availableUpdateInfoJson, localStore.skippedUpdateVersion) { raw, skipped ->
                raw to skipped
            }.collect { (raw, skipped) ->
                applyStoredUpdate(UpdateStorage.decode(raw), skipped)
            }
        }
    }

    private fun isNewerVersion(versionName: String): Boolean {
        val available = AppUpdateChecker.parseVersionCode(versionName) ?: return false
        val current = AppUpdateChecker.parseVersionCode(BuildConfig.VERSION_NAME) ?: return false
        return available > current
    }

    private suspend fun applyStoredUpdate(info: UpdateInfo?, skippedVersion: String?) {
        if (info == null) return
        if (!isNewerVersion(info.versionName)) {
            if (_uiState.value.updateInfo?.versionName == info.versionName && !_uiState.value.isDownloadingUpdate) {
                _uiState.value = _uiState.value.copy(
                    updateInfo = null,
                    updateApkReady = false,
                    updateDownloadProgress = null,
                )
            }
            UpdateStorage.persist(localStore, null)
            return
        }
        if (skippedVersion == info.versionName) {
            _uiState.value = _uiState.value.copy(
                updateInfo = null,
                updateApkReady = false,
                updateDownloadProgress = null,
                updateInstallError = null,
                updateCheckResult = UpdateCheckResult.Skipped(info.versionName),
            )
            return
        }
        if (_uiState.value.isDownloadingUpdate) return
        if (_uiState.value.updateInfo?.versionName == info.versionName) return
        val verifiedApk = apkDownloader.getVerifiedApk(info)
        val resumeProgress = if (verifiedApk == null) {
            withContext(Dispatchers.IO) { apkDownloader.resumeProgress(info) }
        } else {
            null
        }
        _uiState.value = _uiState.value.copy(
            updateInfo = info,
            updateApkReady = verifiedApk != null,
            updateDownloadProgress = resumeProgress,
            updateInstallError = null,
            updateCheckResult = null,
        )
    }

    /** Restore persisted update details when About opens and re-check a legacy
     *  installed version that predates full update-info persistence. */
    fun refreshUpdateForAbout() {
        viewModelScope.launch {
            val raw = localStore.availableUpdateInfoJson.first()
            val skipped = localStore.skippedUpdateVersion.first()
            val stored = UpdateStorage.decode(raw)
            applyStoredUpdate(stored, skipped)
            val legacyVersion = localStore.availableUpdateVersion.first()
            val currentCode = AppUpdateChecker.parseVersionCode(BuildConfig.VERSION_NAME)
            val availableCode = legacyVersion?.let(AppUpdateChecker::parseVersionCode)
            if (stored == null && legacyVersion != null && legacyVersion != skipped) {
                if (availableCode != null && currentCode != null && availableCode > currentCode) {
                    checkForUpdate()
                } else if (availableCode != null && currentCode != null) {
                    UpdateStorage.persist(localStore, null)
                }
            }
        }
    }

    fun checkForUpdate() {
        if (_uiState.value.isDownloadingUpdate || _uiState.value.isCheckingUpdate) return
        viewModelScope.launch {
            _uiState.value = _uiState.value.copy(
                isCheckingUpdate = true,
                updateCheckResult = null,
                updateInstallError = null,
                error = null,
            )
            try {
                val info = updateChecker.checkUpdate()
                UpdateStorage.persist(localStore, info)
                localStore.setLastUpdateCheckAt(System.currentTimeMillis())
                if (info != null) {
                    val skippedVersion = localStore.skippedUpdateVersion.first()
                    if (skippedVersion == info.versionName) {
                        _uiState.value = _uiState.value.copy(
                            isCheckingUpdate = false,
                            updateInfo = null,
                            updateApkReady = false,
                            updateDownloadProgress = null,
                            updateCheckResult = UpdateCheckResult.Skipped(info.versionName),
                        )
                    } else {
                        val verifiedApk = apkDownloader.getVerifiedApk(info)
                        val resumeProgress = if (verifiedApk == null) {
                            withContext(Dispatchers.IO) { apkDownloader.resumeProgress(info) }
                        } else {
                            null
                        }
                        _uiState.value = _uiState.value.copy(
                            isCheckingUpdate = false,
                            updateInfo = info,
                            updateApkReady = verifiedApk != null,
                            updateDownloadProgress = resumeProgress,
                            updateInstallError = null,
                            updateCheckResult = null,
                        )
                    }
                } else {
                    _uiState.value = _uiState.value.copy(
                        isCheckingUpdate = false,
                        updateInfo = null,
                        updateApkReady = false,
                        updateDownloadProgress = null,
                        updateCheckResult = UpdateCheckResult.UpToDate,
                    )
                }
            } catch (e: Exception) {
                if (e is kotlinx.coroutines.CancellationException) throw e
                _uiState.value = _uiState.value.copy(
                    isCheckingUpdate = false,
                    updateCheckResult = UpdateCheckResult.Error(e.message ?: "Unknown error"),
                )
            }
        }
    }

    fun downloadUpdate() {
        val info = _uiState.value.updateInfo ?: return
        if (_uiState.value.isDownloadingUpdate || _uiState.value.isCheckingUpdate) return
        viewModelScope.launch {
            val resumeProgress = withContext(Dispatchers.IO) { apkDownloader.resumeProgress(info) }
            _uiState.value = _uiState.value.copy(
                isDownloadingUpdate = true,
                updateDownloadProgress = resumeProgress,
                updateApkReady = false,
                updateInstallError = null,
                error = null,
            )
            try {
                apkDownloader.download(info).collect { progress ->
                    _uiState.value = _uiState.value.copy(updateDownloadProgress = progress)
                }
                val verifiedApk = apkDownloader.getVerifiedApk(info)
                _uiState.value = _uiState.value.copy(
                    isDownloadingUpdate = false,
                    updateApkReady = verifiedApk != null,
                    updateInstallError = if (verifiedApk == null) getApplication<Application>().getString(R.string.update_invalid_apk) else null,
                )
            } catch (e: Exception) {
                if (e is kotlinx.coroutines.CancellationException) throw e
                _uiState.value = _uiState.value.copy(
                    isDownloadingUpdate = false,
                    updateInstallError = getApplication<Application>().getString(R.string.update_download_failed, e.message?.take(100) ?: ""),
                )
            }
        }
    }

    fun installUpdate() {
        val info = _uiState.value.updateInfo ?: return
        if (_uiState.value.isDownloadingUpdate || _uiState.value.isCheckingUpdate) return
        viewModelScope.launch {
            val apkFile = apkDownloader.getVerifiedApk(info)
            if (apkFile == null) {
                _uiState.value = _uiState.value.copy(updateApkReady = false, updateInstallError = getApplication<Application>().getString(R.string.update_invalid_apk))
                return@launch
            }
            val context = getApplication<Application>()
            if (!ApkInstaller.canInstallPackages(context)) {
                _uiState.value = _uiState.value.copy(updateInstallError = context.getString(R.string.update_install_permission_desc))
                return@launch
            }
            try {
                ApkInstaller.install(context, apkFile)
                _uiState.value = _uiState.value.copy(updateInstallError = null)
            } catch (e: Exception) {
                _uiState.value = _uiState.value.copy(updateInstallError = context.getString(R.string.update_install_failed))
            }
        }
    }

    fun getInstallPermissionIntent(): Intent = ApkInstaller.installPermissionIntent()

    /** Skip the currently offered update version; newer versions still prompt. */
    fun skipUpdateVersion() {
        val info = _uiState.value.updateInfo ?: return
        if (_uiState.value.isDownloadingUpdate || _uiState.value.isCheckingUpdate) return
        viewModelScope.launch {
            localStore.setSkippedUpdateVersion(info.versionName)
            _uiState.value = _uiState.value.copy(
                updateInfo = null,
                updateApkReady = false,
                updateDownloadProgress = null,
                updateInstallError = null,
                updateCheckResult = UpdateCheckResult.Skipped(info.versionName),
            )
        }
    }

    /** Clear the skipped version and re-check so the update is offered again. */
    fun unskipUpdateVersion() {
        viewModelScope.launch {
            localStore.setSkippedUpdateVersion(null)
            checkForUpdate()
        }
    }

    companion object {
        /** Encode a TOML basic string so user-entered URLs, keys and model IDs
         * cannot break the document when they contain quotes or backslashes. */
        private fun tomlString(value: String): String = buildString {
            append('"')
            for (ch in value) {
                when (ch) {
                    '\\' -> append("\\\\")
                    '"' -> append("\\\"")
                    '\n' -> append("\\n")
                    '\r' -> append("\\r")
                    '\t' -> append("\\t")
                    else -> append(ch)
                }
            }
            append('"')
        }

        /** Use the same canonical table-key form as Rust's TOML serializer:
         * bare keys for ordinary provider IDs, quoted keys for URLs/custom IDs. */
        private fun tomlKey(value: String): String =
            if (value.matches(Regex("[A-Za-z0-9_-]+"))) value else tomlString(value)

        private fun activeProviderKey(toml: String): String? {
            extractTomlValue(toml, "fallback")?.takeIf { it.isNotBlank() }?.let { return it }
            val match = Regex("(?m)^\\[providers\\.models\\.(\\\"(?:\\\\.|[^\\\"])*\\\"|[A-Za-z0-9_-]+)\\]\\s*$")
                .find(toml) ?: return null
            return match.groupValues[1].removeSurrounding("\"")
        }

        private fun extractProviderBaseUrl(toml: String): String {
            val fallback = activeProviderKey(toml) ?: return ""
            val section = findSection(toml, "[providers.models.${tomlKey(fallback)}]")
            if (section.isNotEmpty()) {
                val url = extractTomlValueInBlock(section, "base_url")
                if (url != null) return url
            }
            if (fallback.startsWith("custom:")) {
                return fallback.removePrefix("custom:")
            }
            return ""
        }

        private fun extractProviderApiKey(toml: String): String {
            val fallback = activeProviderKey(toml) ?: return ""
            val section = findSection(toml, "[providers.models.${tomlKey(fallback)}]")
            if (section.isNotEmpty()) {
                return extractTomlValueInBlock(section, "api_key") ?: ""
            }
            return extractTomlValue(toml, "default_api_key") ?: ""
        }

        private fun extractProviderModel(toml: String, status: GatewayStatus?): String {
            val fallback = activeProviderKey(toml) ?: return ""
            val section = findSection(toml, "[providers.models.${tomlKey(fallback)}]")
            return extractTomlValueInBlock(section, "model") ?: ""
        }

        private fun extractProviderModels(toml: String): List<String> {
            val fallback = activeProviderKey(toml) ?: return emptyList()
            val section = findSection(toml, "[providers.models.${tomlKey(fallback)}]")
            val saved = parseTomlArray(section, "", "models")
            if (saved.isNotEmpty()) return saved
            return listOfNotNull(extractTomlValueInBlock(section, "model")?.takeIf(String::isNotBlank))
        }

        private fun extractProviderThinking(toml: String): Boolean {
            val fallback = activeProviderKey(toml) ?: return false
            val section = findSection(toml, "[providers.models.${tomlKey(fallback)}]")
            if (sectionHasThinkingEnabled(section)) return true
            val subTableHeader = "[providers.models.${tomlKey(fallback)}.provider_extra.thinking]"
            val subSection = findSection(toml, subTableHeader)
            if (subSection.isNotEmpty()) {
                val typeVal = extractTomlValueInBlock(subSection, "type")
                return typeVal == "enabled"
            }
            return false
        }

        private fun extractProviderReasoningEffort(toml: String): String {
            val fallback = activeProviderKey(toml) ?: return "auto"
            return findSavedProviderSettings(toml, fallback)?.reasoningEffort ?: "auto"
        }

        private fun extractProviderReasoningConfig(
            toml: String,
            providerKey: String? = activeProviderKey(toml),
        ): Boolean {
            if (providerKey.isNullOrBlank()) return true
            val section = findSection(toml, "[providers.models.${tomlKey(providerKey)}]")
            if (section.isEmpty()) return true
            val hasKey = section.lines().any { line ->
                val trimmed = line.trim()
                trimmed.startsWith("reasoning_levels ") || trimmed.startsWith("reasoning_levels=")
            }
            if (!hasKey) return true
            return parseTomlArray(section, "", "reasoning_levels").isNotEmpty()
        }

        private fun extractProviderMaxTokens(toml: String): String {
            val fallback = activeProviderKey(toml) ?: return "262144"
            val section = findSection(toml, "[providers.models.${tomlKey(fallback)}]")
            return extractTomlValueInBlock(section, "max_tokens") ?: "262144"
        }

        private fun extractContextWindowTokens(toml: String): String {
            activeProviderKey(toml)?.let { provider ->
                val providerSection = findSection(toml, "[providers.models.${tomlKey(provider)}]")
                extractTomlValueInBlock(providerSection, "context_window_tokens")?.let { return it }
            }
            val section = findSection(toml, "[agent]")
            return extractTomlValueInBlock(section, "context_window_tokens") ?: "128000"
        }

        private fun extractContextCompactionEnabled(toml: String): Boolean {
            val section = findSection(toml, "[agent]")
            return extractTomlValueInBlock(section, "context_compaction_enabled") != "false"
        }

        private fun extractContextCompactionKeepRecentTurns(toml: String): String {
            val section = findSection(toml, "[agent]")
            extractTomlValueInBlock(section, "context_compaction_keep_recent_turns")
                ?.toIntOrNull()
                ?.coerceIn(1, 100)
                ?.let { return it.toString() }
            // Legacy configs counted messages. Convert their value to a
            // conservative number of user/assistant turns for the UI.
            return extractTomlValueInBlock(section, "context_compaction_keep_recent_messages")
                ?.toIntOrNull()
                ?.coerceAtLeast(1)
                ?.plus(1)
                ?.div(2)
                ?.coerceIn(1, 100)
                ?.toString()
                ?: "1"
        }

        private fun extractContextCompactionThresholdPercent(toml: String): String {
            val section = findSection(toml, "[agent]")
            return extractTomlValueInBlock(section, "context_compaction_threshold_percent")
                ?.toIntOrNull()
                ?.coerceIn(5, 95)
                ?.toString()
                ?: "80"
        }

        internal fun extractProviderVision(toml: String): String {
            val fallback = activeProviderKey(toml) ?: return "auto"
            val section = findSection(toml, "[providers.models.${tomlKey(fallback)}]")
            return extractTomlValueInBlock(section, "vision") ?: "auto"
        }

        private data class SavedProviderSettings(
            val apiKey: String,
            val model: String,
            val models: List<String>,
            val thinking: Boolean,
            val vision: String,
            val maxTokens: String,
            val reasoningEffort: String,
        )

        private fun findSavedProviderSettings(toml: String, providerKey: String): SavedProviderSettings? {
            if (providerKey.isBlank()) return null
            val sectionHeader = providerSectionHeader(toml, providerKey)
            val section = findSection(toml, sectionHeader)
            if (section.isEmpty()) return null
            val apiKey = extractTomlValueInBlock(section, "api_key") ?: ""
            val model = extractTomlValueInBlock(section, "model") ?: ""
            val models = parseTomlArray(section, "", "models")
            val maxTokens = extractTomlValueInBlock(section, "max_tokens") ?: "262144"
            var thinking = sectionHasThinkingEnabled(section)
            if (!thinking) {
                val subSection = findSection(toml, "[providers.models.${tomlKey(providerKey)}.provider_extra.thinking]")
                if (subSection.isNotEmpty()) {
                    thinking = extractTomlValueInBlock(subSection, "type") == "enabled"
                }
            }
            val reasoningEffort = extractTomlValueInBlock(section, "reasoning_effort")
                ?.lowercase()
                ?.takeIf { it.isNotBlank() }
                ?: when {
                    thinking -> "medium"
                    section.contains("disabled") && section.lineSequence().any { it.trim().startsWith("provider_extra") && it.contains("disabled") } -> "none"
                    extractTomlValueInBlock(findSection(toml, "[providers.models.${tomlKey(providerKey)}.provider_extra.thinking]"), "type") == "disabled" -> "none"
                    else -> "auto"
                }
            return SavedProviderSettings(apiKey, model, models, thinking, extractTomlValueInBlock(section, "vision") ?: "auto", maxTokens, reasoningEffort)
        }

        private fun sectionHasThinkingEnabled(section: String): Boolean {
            for (line in section.lines()) {
                val trimmed = line.trim()
                if (trimmed.startsWith("provider_extra")) {
                    return trimmed.contains("enabled")
                }
            }
            return false
        }

        private fun findSection(toml: String, header: String): String {
            val headers = buildList {
                add(header)
                if (header.startsWith("[providers.models.")) {
                    val prefix = "[providers.models."
                    val rest = header.removePrefix(prefix)
                    val keyEnd = rest.indexOfAny(charArrayOf('.', ']'))
                    if (keyEnd >= 0) {
                        val keyToken = rest.substring(0, keyEnd)
                        val tail = rest.substring(keyEnd)
                        val unquoted = keyToken.removeSurrounding("\"")
                        val alternate = if (keyToken.startsWith('"')) {
                            "$prefix$unquoted$tail"
                        } else {
                            "$prefix\"$unquoted\"$tail"
                        }
                        if (alternate != header) add(alternate)
                    }
                }
            }
            for (candidate in headers) {
                val idx = toml.indexOf(candidate)
                if (idx == -1) continue
                val afterHeader = idx + candidate.length
                val nextSection = toml.indexOf("\n[", afterHeader).let { if (it == -1) toml.length else it }
                return toml.substring(afterHeader, nextSection)
            }
            return ""
        }

        private fun providerSectionHeader(toml: String, providerKey: String): String {
            val canonical = "[providers.models.${tomlKey(providerKey)}]"
            if (toml.contains(canonical)) return canonical
            val quoted = "[providers.models.${tomlString(providerKey)}]"
            return if (toml.contains(quoted)) quoted else canonical
        }

        private fun extractTomlValueInBlock(block: String, key: String): String? {
            for (line in block.lines()) {
                val trimmed = line.trim()
                if (trimmed.startsWith("$key ") || trimmed.startsWith("$key=")) {
                    val eqIdx = trimmed.indexOf('=')
                    if (eqIdx >= 0) {
                        return trimmed.substring(eqIdx + 1).trim().removeSurrounding("\"")
                    }
                }
            }
            return null
        }

        fun extractTomlValue(toml: String, key: String): String? {
            for (line in toml.lines()) {
                val trimmed = line.trim()
                if (trimmed.startsWith("$key ") || trimmed.startsWith("$key=")) {
                    val eqIdx = trimmed.indexOf('=')
                    if (eqIdx >= 0) {
                        return trimmed.substring(eqIdx + 1).trim().removeSurrounding("\"")
                    }
                }
            }
            return null
        }

        private fun replaceInSection(toml: String, sectionHeader: String, key: String, value: String): String {
            return replaceInSectionRaw(toml, sectionHeader, key, " ${tomlString(value)}")
        }

        private fun replaceInIntSection(toml: String, sectionHeader: String, key: String, value: String): String {
            return replaceInSectionRaw(toml, sectionHeader, key, " $value")
        }

        private fun replaceInSectionRaw(toml: String, sectionHeader: String, key: String, rawValue: String): String {
            val idx = toml.indexOf(sectionHeader)
            if (idx == -1) return toml
            val afterHeader = idx + sectionHeader.length
            val nextSection = toml.indexOf("\n[", afterHeader).let { if (it == -1) toml.length else it }
            val before = toml.substring(0, afterHeader)
            val section = toml.substring(afterHeader, nextSection)
            val after = toml.substring(nextSection)

            val lines = section.lines().toMutableList()
            var found = false
            for (i in lines.indices) {
                val trimmed = lines[i].trim()
                if (trimmed.startsWith("$key ") || trimmed.startsWith("$key=")) {
                    val eqIdx = lines[i].indexOf('=')
                    if (eqIdx >= 0) {
                        lines[i] = lines[i].substring(0, eqIdx + 1) + rawValue
                        found = true
                        break
                    }
                }
            }
            if (!found) {
                lines.add("$key =$rawValue")
            }
            return before + lines.joinToString("\n") + after
        }

        private fun removeFromSection(toml: String, sectionHeader: String, key: String): String {
            val idx = toml.indexOf(sectionHeader)
            if (idx == -1) return toml
            val afterHeader = idx + sectionHeader.length
            val nextSection = toml.indexOf("\n[", afterHeader).let { if (it == -1) toml.length else it }
            val before = toml.substring(0, afterHeader)
            val section = toml.substring(afterHeader, nextSection)
            val after = toml.substring(nextSection)
            val lines = section.lines()
            val filtered = mutableListOf<String>()
            var i = 0
            while (i < lines.size) {
                val trimmed = lines[i].trim()
                if (trimmed.startsWith("$key ") || trimmed.startsWith("$key=")) {
                    i = tomlArrayEndLine(lines, i) + 1
                    continue
                }
                filtered.add(lines[i])
                i++
            }
            return before + filtered.joinToString("\n") + after
        }

        private fun replaceOrAppendTomlValue(toml: String, key: String, value: String): String {
            val lines = toml.lines().toMutableList()
            for (i in lines.indices) {
                val trimmed = lines[i].trim()
                if (trimmed.startsWith("$key ") || trimmed.startsWith("$key=")) {
                    val eqIdx = lines[i].indexOf('=')
                    if (eqIdx >= 0) {
                        lines[i] = lines[i].substring(0, eqIdx + 1) + " ${tomlString(value)}"
                        return lines.joinToString("\n")
                    }
                }
            }
            val providersIdx = lines.indexOfFirst { it.trim() == "[providers]" }
            if (providersIdx >= 0) {
                lines.add(providersIdx + 1, "$key = ${tomlString(value)}")
            }
            return lines.joinToString("\n")
        }

        const val MASKED_KEY_PLACEHOLDER = "••••••••"

        private fun extractEmbeddingProvider(toml: String): String {
            val section = findSection(toml, "[memory]")
            return extractTomlValueInBlock(section, "embedding_provider") ?: ""
        }

        private fun extractEmbeddingModel(toml: String): String {
            val section = findSection(toml, "[memory]")
            return extractTomlValueInBlock(section, "embedding_model") ?: ""
        }

        private fun extractEmbeddingDims(toml: String): String {
            val section = findSection(toml, "[memory]")
            return extractTomlValueInBlock(section, "embedding_dims") ?: ""
        }

        private fun extractSearchEngine(toml: String): String {
            val section = findSection(toml, "[web_search]")
            return extractTomlValueInBlock(section, "provider") ?: "bing"
        }

        private fun extractTavilyApiKey(toml: String): String {
            val section = findSection(toml, "[web_search]")
            return extractTomlValueInBlock(section, "tavily_api_key") ?: ""
        }

        private fun extractSessionTtlHours(toml: String): String {
            val section = findSection(toml, "[gateway]")
            return extractTomlValueInBlock(section, "session_ttl_hours") ?: "0"
        }

        private fun extractSessionAutoArchiveHours(toml: String): String {
            val section = findSection(toml, "[gateway]")
            return extractTomlValueInBlock(section, "session_auto_archive_hours") ?: "0"
        }


        /** Parse a TOML array value like `denied_tools = ["shell", "http_request"]` from a section. */
        fun parseTomlArray(toml: String, sectionHeader: String, key: String): List<String> {
            val section = if (sectionHeader.isBlank()) toml else findSection(toml, sectionHeader)
            if (section.isEmpty()) return emptyList()
            val lines = section.lines()
            for (i in lines.indices) {
                val trimmed = lines[i].trim()
                if (trimmed.startsWith("$key ") || trimmed.startsWith("$key=")) {
                    val endIndex = tomlArrayEndLine(lines, i)
                    val value = lines.subList(i, endIndex + 1)
                        .joinToString(" ")
                        .substringAfter('=')
                        .trim()
                    if (!value.startsWith("[") || !value.endsWith("]")) return emptyList()
                    return splitTomlArrayItems(value.substring(1, value.length - 1))
                }
            }
            return emptyList()
        }

        private fun splitTomlArrayItems(inner: String): List<String> {
            val items = mutableListOf<String>()
            val current = StringBuilder()
            var basicString = false
            var literalString = false
            var escaped = false
            for (ch in inner) {
                if (basicString) {
                    current.append(ch)
                    if (escaped) {
                        escaped = false
                    } else if (ch == '\\') {
                        escaped = true
                    } else if (ch == '"') {
                        basicString = false
                    }
                    continue
                }
                if (literalString) {
                    current.append(ch)
                    if (ch == '\'') literalString = false
                    continue
                }
                when (ch) {
                    '"' -> {
                        basicString = true
                        current.append(ch)
                    }
                    '\'' -> {
                        literalString = true
                        current.append(ch)
                    }
                    ',' -> {
                        val item = current.toString().trim()
                        if (item.isNotBlank()) items.add(item)
                        current.clear()
                    }
                    else -> current.append(ch)
                }
            }
            val last = current.toString().trim()
            if (last.isNotBlank()) items.add(last)
            return items.map { item ->
                item.removeSurrounding("\"")
                    .replace("\\\"", "\"")
                    .replace("\\\\", "\\")
            }
        }

        /** Update or add a TOML array value in a section. Creates the section if missing. */
        fun updateTomlArray(toml: String, sectionHeader: String, key: String, values: List<String>): String {
            val arrayStr = if (values.isEmpty()) {
                "[]"
            } else {
                values.joinToString(", ", "[", "]") { tomlString(it) }
            }
            val newLine = "$key = $arrayStr"

            if (!toml.contains(sectionHeader)) {
                // Section doesn't exist — append it
                return toml.trimEnd() + "\n\n$sectionHeader\n$newLine\n"
            }

            val idx = toml.indexOf(sectionHeader)
            val afterHeader = idx + sectionHeader.length
            val nextSection = toml.indexOf("\n[", afterHeader).let { if (it == -1) toml.length else it }
            val before = toml.substring(0, afterHeader)
            val section = toml.substring(afterHeader, nextSection)
            val after = toml.substring(nextSection)

            val lines = section.lines().toMutableList()
            var found = false
            for (i in lines.indices) {
                val trimmed = lines[i].trim()
                if (trimmed.startsWith("$key ") || trimmed.startsWith("$key=")) {
                    // TOML arrays may be formatted over several lines. Replace
                    // the whole value, otherwise the old continuation lines
                    // remain after the new one and make the document invalid.
                    val endIndex = tomlArrayEndLine(lines, i)
                    lines.subList(i, endIndex + 1).clear()
                    lines.add(i, newLine)
                    found = true
                    break
                }
            }
            if (!found) {
                lines.add(newLine)
            }
            return before + lines.joinToString("\n") + after
        }

        /** Return the last line belonging to an array value starting at [start]. */
        private fun tomlArrayEndLine(lines: List<String>, start: Int): Int {
            var depth = 0
            var basicString = false
            var literalString = false
            var escaped = false
            var sawArray = false

            for (lineIndex in start until lines.size) {
                val line = lines[lineIndex]
                val charStart = if (lineIndex == start) line.indexOf('=').let { if (it >= 0) it + 1 else 0 } else 0
                for (charIndex in charStart until line.length) {
                    val ch = line[charIndex]
                    if (basicString) {
                        if (escaped) {
                            escaped = false
                        } else if (ch == '\\') {
                            escaped = true
                        } else if (ch == '"') {
                            basicString = false
                        }
                        continue
                    }
                    if (literalString) {
                        if (ch == '\'') literalString = false
                        continue
                    }
                    when (ch) {
                        '"' -> basicString = true
                        '\'' -> literalString = true
                        '[' -> {
                            depth++
                            sawArray = true
                        }
                        ']' -> {
                            depth--
                            if (sawArray && depth <= 0) return lineIndex
                        }
                    }
                }
            }
            return start
        }
    }
}
