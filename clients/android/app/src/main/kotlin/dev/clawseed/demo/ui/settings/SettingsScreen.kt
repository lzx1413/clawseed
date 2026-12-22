package dev.clawseed.demo.ui.settings

import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import dev.clawseed.demo.ui.components.SettingsSwitchRow
import dev.clawseed.demo.ui.components.ClawSeedSegmentedPill
import dev.clawseed.demo.ui.components.ModelReasoningSelector
import dev.clawseed.demo.ui.components.SettingsGroup
import dev.clawseed.demo.ui.components.ClawSeedButton
import dev.clawseed.demo.ui.components.ClawSeedOutlinedButton
import dev.clawseed.demo.ui.components.ClawSeedTextField
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.components.ClawSeedChoiceChip
import dev.clawseed.demo.ui.components.ClawSeedIconButton
import dev.clawseed.demo.ui.components.ClawSeedCard
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ExposedDropdownMenuAnchorType
import androidx.compose.material3.Scaffold
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Slider
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import dev.clawseed.demo.ui.components.ClawSeedBarIconButton
import dev.clawseed.demo.ui.components.ClawSeedPageBar
import dev.clawseed.demo.ui.components.ClawSeedPageTitle
import dev.clawseed.demo.ui.components.pageScrollOffsetPx
import dev.clawseed.demo.ui.components.ClawSeedGlassExposedDropdownMenu
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import kotlin.math.roundToInt
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.foundation.text.ClickableText
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.theme.success
import dev.clawseed.demo.data.LocalStore
import dev.clawseed.demo.ui.chat.TtsController
import dev.clawseed.demo.ui.chat.TtsEngineInfo
import dev.clawseed.demo.ui.chat.TtsEngineTester
import dev.clawseed.demo.ui.chat.TtsTestState
import dev.clawseed.demo.ui.chat.TtsTestStatus
import dev.clawseed.demo.ui.chat.MiMoTtsTester
import dev.clawseed.demo.ui.chat.MiMoTtsTestStatus
import dev.clawseed.demo.ui.chat.MIMO_VOICE_OPTIONS
import kotlinx.coroutines.launch

@Composable
private fun SettingSaveError(state: SettingsUiState, section: Int) {
    if (state.saveErrorSection == section) {
        state.saveErrorMessage?.let { Text(it, color = MaterialTheme.colorScheme.error) }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(
    onBack: () -> Unit,
    onManageSkills: () -> Unit = {},
    onManageTools: () -> Unit = {},
    onManageMcp: () -> Unit = {},
    localStore: LocalStore? = null,
) {
    val viewModel: SettingsViewModel = viewModel()
    val uiState by viewModel.uiState.collectAsState()
    val snackbarHostState = remember { SnackbarHostState() }
    var page by rememberSaveable { mutableStateOf<Int?>(null) }
    var hasComposed by rememberSaveable { mutableStateOf(false) }
    val settingsListState = rememberLazyListState()

    // Refresh counts/status when returning from a management screen such as MCP.
    LaunchedEffect(Unit) {
        if (hasComposed) viewModel.loadAll() else hasComposed = true
    }

    LaunchedEffect(uiState.error) {
        uiState.error?.let {
            snackbarHostState.showSnackbar(it)
            viewModel.clearError()
        }
    }

    LaunchedEffect(uiState.successMessage) {
        uiState.successMessage?.let {
            snackbarHostState.showSnackbar(it)
            viewModel.clearSuccess()
        }
    }

    val detail = page
    var editingChannel by remember(detail) { mutableStateOf(false) }
    var dataTransferDirty by remember(detail) { mutableStateOf(false) }
    var showDiscardConfirm by remember(detail) { mutableStateOf(false) }
    val pageDirty = detail != null && (detail in uiState.dirtySections ||
        (detail == R.string.settings_data_management && dataTransferDirty))
    fun leavePage() { if (editingChannel) editingChannel = false else page = null }
    fun goBack() { if (pageDirty) showDiscardConfirm = true else leavePage() }
    BackHandler(enabled = detail != null) { goBack() }
    if (showDiscardConfirm && detail != null) {
        AlertDialog(
            onDismissRequest = { showDiscardConfirm = false },
            title = { Text(stringResource(R.string.settings_unsaved_title)) },
            text = { Text(stringResource(R.string.settings_unsaved_message)) },
            confirmButton = {
                ClawSeedTextButton(dangerous = true, onClick = {
                    showDiscardConfirm = false
                    viewModel.discardSection(detail)
                    dataTransferDirty = false
                    leavePage()
                }) { Text(stringResource(R.string.settings_unsaved_discard)) }
            },
            dismissButton = {
                ClawSeedTextButton(onClick = { showDiscardConfirm = false }) {
                    Text(stringResource(R.string.common_cancel))
                }
            },
        )
    }
    if (detail == R.string.settings_llm_config && editingChannel && uiState.channelId != ChatGptSignIn.PROFILE) {
        LaunchedEffect(uiState.baseUrl, uiState.apiKey, uiState.isLoading) {
            viewModel.clearBalance()
            if (!uiState.isLoading) {
                kotlinx.coroutines.delay(600)
                while (true) {
                    viewModel.refreshBalance()
                    kotlinx.coroutines.delay(60_000)
                }
            }
        }
    }
    if (detail != null) {
        val detailScroll = rememberScrollState()
        Scaffold(
            containerColor = androidx.compose.ui.graphics.Color.Transparent,
            topBar = {
                ClawSeedPageBar(
                    title = stringResource(detail),
                    scrollOffsetPx = { detailScroll.pageScrollOffsetPx() },
                    onBack = { goBack() },
                )
            },
            bottomBar = {
                if (detail == R.string.settings_llm_config && editingChannel) Column(Modifier.navigationBarsPadding().imePadding()) {
                    HorizontalDivider()
                    ClawSeedButton(
                        onClick = { viewModel.saveConfig { editingChannel = false } },
                        loading = uiState.isSaving,
                        enabled = !uiState.isSaving && !uiState.isLoading && uiState.selectedModel.isNotBlank() && (uiState.channelId != ChatGptSignIn.PROFILE || uiState.chatGptConnected),
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                    ) {
                        Icon(Icons.Default.Check, contentDescription = null)
                        Spacer(Modifier.width(8.dp))
                        Text(stringResource(R.string.settings_llm_config_save))
                    }
                }
            },
            snackbarHost = { SnackbarHost(snackbarHostState) },
        ) { padding ->
            Column(
                Modifier.fillMaxSize().padding(padding).verticalScroll(detailScroll).padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                ClawSeedPageTitle(stringResource(detail), scrollOffsetPx = { detailScroll.pageScrollOffsetPx() })
                when (detail) {
                    R.string.settings_llm_config -> {
                        if (!editingChannel) {
                            val channels = remember(uiState.configToml) { modelChannels(uiState.configToml) }
                            SettingsGroup(modifier = Modifier.fillMaxWidth()) {
                                Column(Modifier.padding(horizontal = 16.dp)) {
                                    dev.clawseed.demo.ui.components.SettingsRow(title = stringResource(R.string.channel_subscription),
                                        onClick = { viewModel.openSubscription(); editingChannel = true })
                                    HorizontalDivider()
                                    if (channels.none { it.id == OPENCODE_GO_PROVIDER_ID }) {
                                        dev.clawseed.demo.ui.components.SettingsRow(
                                            title = stringResource(R.string.channel_opencode_go),
                                            subtitle = OPENCODE_GO_BASE_URL,
                                            onClick = { viewModel.openOpenCodeGo(); editingChannel = true })
                                        HorizontalDivider()
                                    }
                                    channels.filterNot { it.id == ChatGptSignIn.PROFILE }.forEach { channel ->
                                        dev.clawseed.demo.ui.components.SettingsRow(title = channel.name,
                                            subtitle = channel.url, onClick = {
                                                viewModel.editChannel(channel)
                                                editingChannel = true
                                            })
                                    }
                                    dev.clawseed.demo.ui.components.SettingsRow(title = stringResource(R.string.channel_add),
                                        onClick = { viewModel.editChannel(null); editingChannel = true })
                                }
                            }
                        } else ProviderFormEditor(
                            state = uiState,
                            onSignIn = viewModel::signIn,
                            onSignOut = viewModel::signOut,
                            onName = viewModel::updateChannelName,
                            onProtocol = viewModel::updateWireApi,
                            onBaseUrlChange = viewModel::updateBaseUrl,
                            onApiKeyChange = viewModel::updateApiKey,
                            onFetchModels = viewModel::fetchModels,
                            onToggleModel = viewModel::toggleCatalogModel,
                            onSelectModel = viewModel::chooseModel,
                            onModelTextChange = viewModel::selectModel,
                            onReasoningEffortChange = viewModel::updateReasoningEffort,
                            onReasoningSupportedChange = viewModel::updateReasoningSupported,
                            onVisionChange = viewModel::updateVision,
                            onUpdateMaxTokens = viewModel::updateMaxTokens,
                            onUpdateContextWindowTokens = viewModel::updateContextWindowTokens,
                        )
                        SettingSaveError(uiState, R.string.settings_llm_config)
                    }
                    R.string.settings_session_title -> {
                        SessionSettingsCard(
                            ttlHours = uiState.sessionTtlHours,
                            onTtlChange = { viewModel.updateSessionTtlHours(it) },
                        )
                        SettingSaveError(uiState, R.string.settings_session_title)
                        ClawSeedButton(
                            onClick = viewModel::saveSessionTtl,
                            enabled = !uiState.isSaving,
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            if (uiState.isSaving) {
                                CircularProgressIndicator(modifier = Modifier.size(18.dp), color = MaterialTheme.colorScheme.onPrimary)
                                Spacer(modifier = Modifier.width(8.dp))
                            }
                            Text(if (uiState.isSaving) stringResource(R.string.common_saving) else stringResource(R.string.settings_save_session_config))
                        }
                    }
                    R.string.settings_context_compaction_title -> {
                        ContextCompactionCard(
                            enabled = uiState.contextCompactionEnabled,
                            isSaving = uiState.isSaving,
                            keepRecentTurns = uiState.contextCompactionKeepRecentTurns,
                            thresholdPercent = uiState.contextCompactionThresholdPercent,
                            onToggleEnabled = viewModel::toggleContextCompaction,
                            onKeepRecentTurnsChange = viewModel::updateContextCompactionKeepRecentTurns,
                            onThresholdChange = viewModel::updateContextCompactionThresholdPercent,
                        )
                        SettingSaveError(uiState, R.string.settings_context_compaction_title)
                    }
                    R.string.settings_search_engine -> {
                        SearchEngineCard(
                            searchEngine = uiState.searchEngine,
                            providerPicker = { ServiceProviderPicker(uiState, "web_search.deepseek_provider", viewModel::selectDeepSeekProvider) },
                            tavilyApiKey = uiState.tavilyApiKey,
                            tavilyApiKeyVisible = uiState.tavilyApiKeyVisible,
                            onSearchEngineChange = viewModel::updateSearchEngine,
                            onTavilyApiKeyChange = viewModel::updateTavilyApiKey,
                            onToggleTavilyApiKeyVisibility = viewModel::toggleTavilyApiKeyVisibility,
                        )
                        SettingSaveError(uiState, R.string.settings_search_engine)
                        if (uiState.searchEngine == "tavily") {
                            ClawSeedButton(onClick = viewModel::saveSearchCredentials, enabled = !uiState.isSaving && uiState.tavilyApiKey.isNotBlank()) {
                                Text(stringResource(R.string.settings_save_search_config))
                            }
                        }
                    }
                    R.string.settings_developer_options -> if (localStore != null) {
                        DeveloperOptionsCard(localStore)
                        ProotRuntimeCard()
                        SettingsGroup(modifier = Modifier.fillMaxWidth()) {
                            Column(
                                modifier = Modifier.padding(16.dp),
                                verticalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Text(
                                    text = stringResource(R.string.settings_global_config),
                                    style = MaterialTheme.typography.titleSmall,
                                )
                                Text(
                                    text = stringResource(R.string.settings_global_config_desc),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                TomlEditor(
                                    toml = uiState.configDraft ?: uiState.configToml,
                                    onTomlChange = { viewModel.updateConfigToml(it) },
                                )
                                ClawSeedButton(
                                    onClick = { viewModel.saveConfigToml() },
                                    enabled = !uiState.isSaving,
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    if (uiState.isSaving) {
                                        CircularProgressIndicator(modifier = Modifier.size(18.dp), color = MaterialTheme.colorScheme.onPrimary)
                                        Spacer(modifier = Modifier.width(8.dp))
                                    }
                                    Text(if (uiState.isSaving) stringResource(R.string.common_saving) else stringResource(R.string.settings_save_global_config))
                                }
                            }
                        }
                    }
                    R.string.settings_voice -> if (localStore != null) {
                        VoiceSettingsCard(localStore) {
                            ServiceProviderPicker(uiState, "tts.mimo_provider", viewModel::selectMiMoProvider)
                        }
                        SettingSaveError(uiState, R.string.settings_voice)
                    }
                    R.string.settings_data_management -> DataTransferSection(
                        onDirtyChange = { dataTransferDirty = it },
                    )
                    R.string.settings_gateway_status -> GatewayDetails(uiState.status, uiState.downloadProgress)
                    R.string.settings_permissions_title -> {
                        PermissionSettingsSection(
                            phoneAccessEnabled = uiState.phoneAccessEnabled,
                            isSaving = uiState.isSaving,
                            onTogglePhoneAccess = viewModel::togglePhoneAccess,
                        )
                        SettingSaveError(uiState, R.string.settings_permissions_title)
                    }
                }
            }
        }
        return
    }

    Scaffold(
        containerColor = androidx.compose.ui.graphics.Color.Transparent,
        topBar = {
            ClawSeedPageBar(
                title = stringResource(R.string.settings_title),
                scrollOffsetPx = { settingsListState.pageScrollOffsetPx() },
                onBack = onBack,
                actions = {
                    ClawSeedBarIconButton(
                        onClick = { viewModel.loadAll() },
                        contentDescription = stringResource(R.string.common_refresh),
                    ) {
                        Icon(Icons.Default.Refresh, contentDescription = null)
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbarHostState) },
    ) { innerPadding ->
        if (uiState.isLoading && uiState.status == null) {
            Box(
                modifier = Modifier.fillMaxSize().padding(innerPadding),
                contentAlignment = Alignment.Center,
            ) {
                CircularProgressIndicator()
            }
        } else {
            LazyColumn(
                state = settingsListState,
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding)
                    .padding(horizontal = 16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                item { ClawSeedPageTitle(stringResource(R.string.settings_title), scrollOffsetPx = { settingsListState.pageScrollOffsetPx() }) }
                item { SettingsModelSummary(uiState, onOpen = { page = it }) }
                item { ModelAndChatGroup(uiState, onOpen = { page = it }) }
                item { ToolsGroup(uiState, onManageTools, onManageSkills, onManageMcp, onSearch = { page = R.string.settings_search_engine }) }
                if (localStore != null) {
                    item { AppearanceAndVoiceGroup(localStore, onVoice = { page = R.string.settings_voice }) }
                }
                item { DataAndRuntimeGroup(localStore != null, onOpen = { page = it }) }
                item { Spacer(modifier = Modifier.height(16.dp)) }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ServiceProviderPicker(state: SettingsUiState, setting: String, onSelect: (String) -> Unit) {
    val channels = remember(state.configToml) {
        modelChannels(state.configToml).filterNot { it.id == ChatGptSignIn.PROFILE }
    }
    val id = remember(state.configToml, setting) { org.tomlj.Toml.parse(state.configToml).getString(setting) }
    val selected = channels.find { it.id == id }
    var expanded by remember { mutableStateOf(false) }
    val enabled = channels.isNotEmpty() && !state.isSaving
    ExposedDropdownMenuBox(expanded = expanded, onExpandedChange = { expanded = enabled && it }) {
        ClawSeedTextField(
            value = selected?.name ?: id ?: stringResource(R.string.service_provider_automatic),
            onValueChange = {}, readOnly = true, enabled = enabled,
            label = { Text(stringResource(R.string.service_provider)) },
            trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded) },
            modifier = Modifier.fillMaxWidth().menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable),
        )
        ClawSeedGlassExposedDropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            channels.forEach { channel ->
                DropdownMenuItem(text = { Text(if (channel.id == channel.name) channel.name else "${channel.name} (${channel.id})") },
                    onClick = { expanded = false; onSelect(channel.id) })
            }
        }
    }
    val hint = when {
        id != null && selected == null -> R.string.service_provider_missing
        selected?.hasApiKey == false -> R.string.service_provider_key_missing
        channels.isEmpty() -> R.string.service_provider_empty
        else -> null
    }
    if (hint != null) Text(stringResource(hint), style = MaterialTheme.typography.bodySmall)
}

@Composable
private fun VoiceSettingsCard(localStore: LocalStore, providerPicker: @Composable () -> Unit) {
    val context = LocalContext.current
    val speechOutput by localStore.speechOutputEnabled.collectAsState(initial = false)
    val speechBackend by localStore.speechBackend.collectAsState(initial = "system")
    val speechModel by localStore.speechModel.collectAsState(initial = "mimo-v2.5-tts")
    val speechVoice by localStore.speechVoice.collectAsState(initial = "Chloe")
    val speechInstructions by localStore.speechInstructions.collectAsState(initial = "")
    val engines = remember(context) { TtsController.installedEngines(context) }
    val tester = remember(context) { TtsEngineTester(context) }
    val mimoTester = remember(context) { MiMoTtsTester(context) }
    val testState by tester.state.collectAsState()
    val mimoTestState by mimoTester.state.collectAsState()
    val testSample = stringResource(R.string.settings_voice_test_sample)
    val scope = rememberCoroutineScope()

    DisposableEffect(tester) {
        onDispose {
            tester.shutdown()
            mimoTester.shutdown()
        }
    }

    SettingsGroup(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            SettingsSwitchRow(title = stringResource(R.string.settings_voice_enabled),
                subtitle = stringResource(R.string.settings_voice_enabled_desc), checked = speechOutput,
                onCheckedChange = { value -> scope.launch { localStore.setSpeechOutputEnabled(value) } })

            Text(
                stringResource(R.string.settings_voice_backend),
                style = MaterialTheme.typography.titleSmall,
            )
            ClawSeedSegmentedPill(
                options = listOf(stringResource(R.string.settings_voice_backend_system), stringResource(R.string.settings_voice_backend_mimo)),
                selectedIndex = if (speechBackend == "mimo") 1 else 0,
                onSelect = { index -> scope.launch { localStore.setSpeechBackend(if (index == 1) "mimo" else "system") } },
                modifier = Modifier.fillMaxWidth(),
            )
            if (speechBackend == "mimo") {
                providerPicker()
                Text(
                    stringResource(R.string.settings_voice_backend_mimo_desc),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                ClawSeedTextField(
                    value = speechModel,
                    onValueChange = { value -> scope.launch { localStore.setSpeechModel(value) } },
                    label = { Text(stringResource(R.string.settings_voice_model)) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                ClawSeedTextField(
                    value = speechVoice,
                    onValueChange = { value -> scope.launch { localStore.setSpeechVoice(value) } },
                    label = { Text(stringResource(R.string.settings_voice_name)) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                ClawSeedTextField(
                    value = speechInstructions,
                    onValueChange = { value -> scope.launch { localStore.setSpeechInstructions(value) } },
                    label = { Text(stringResource(R.string.settings_voice_instructions)) },
                    minLines = 2,
                    modifier = Modifier.fillMaxWidth(),
                )

                Text(
                    stringResource(R.string.settings_voice_mimo_voices),
                    style = MaterialTheme.typography.titleSmall,
                )
                Text(
                    stringResource(R.string.settings_voice_mimo_voices_desc),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                MIMO_VOICE_OPTIONS.forEach { voice ->
                    MiMoVoiceRow(
                        voiceId = voice.id,
                        displayName = voice.displayName,
                        description = voice.description,
                        selected = speechVoice == voice.id,
                        isTesting = mimoTestState.voiceId == voice.id &&
                            mimoTestState.status == MiMoTtsTestStatus.TESTING,
                        testStatus = if (mimoTestState.voiceId == voice.id) mimoTestState.status else MiMoTtsTestStatus.IDLE,
                        testError = mimoTestState.errorMessage,
                        onSelect = {
                            scope.launch { localStore.setSpeechVoice(voice.id) }
                        },
                        onTest = {
                            mimoTester.test(voice.id, speechModel, speechInstructions, testSample)
                        },
                        onStop = mimoTester::stop,
                    )
                }
            }

            if (speechBackend == "system") {
                Text(
                    stringResource(R.string.settings_voice_engines),
                    style = MaterialTheme.typography.titleSmall,
                )
                if (engines.isEmpty()) {
                    Text(
                        stringResource(R.string.settings_voice_no_engines),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    engines.forEach { engine ->
                        VoiceEngineRow(
                            engine = engine,
                            testState = testState,
                            onTest = { tester.test(engine, testSample) },
                            onStop = tester::stop,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun MiMoVoiceRow(
    voiceId: String,
    displayName: String,
    description: String,
    selected: Boolean,
    isTesting: Boolean,
    testStatus: MiMoTtsTestStatus,
    testError: String?,
    onSelect: () -> Unit,
    onTest: () -> Unit,
    onStop: () -> Unit,
) {
    ClawSeedCard(
        modifier = Modifier.fillMaxWidth(),
        selected = selected,
        onClick = onSelect,
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                RadioButton(selected = selected, onClick = onSelect)
                Column(Modifier.weight(1f)) {
                    Text(displayName, style = MaterialTheme.typography.titleSmall)
                    Text(description, style = MaterialTheme.typography.bodySmall)
                    Text(
                        voiceId,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                ClawSeedOutlinedButton(onClick = if (isTesting) onStop else onTest) {
                    Text(stringResource(if (isTesting) R.string.chat_stop_speaking else R.string.settings_voice_mimo_test))
                }
            }
            when (testStatus) {
                MiMoTtsTestStatus.TESTING -> Text(
                    stringResource(R.string.settings_voice_testing),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                MiMoTtsTestStatus.SUCCESS -> Text(
                    stringResource(R.string.settings_voice_test_success),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.primary,
                )
                MiMoTtsTestStatus.FAILURE -> Text(
                    stringResource(R.string.settings_voice_test_failed, testError ?: "unknown"),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.error,
                )
                MiMoTtsTestStatus.IDLE -> Unit
            }
        }
    }
}

@Composable
private fun VoiceEngineRow(
    engine: TtsEngineInfo,
    testState: TtsTestState,
    onTest: () -> Unit,
    onStop: () -> Unit,
) {
    val isTesting = testState.packageName == engine.packageName && testState.status == TtsTestStatus.TESTING
    ClawSeedCard(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Column(Modifier.weight(1f)) {
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(engine.displayName, style = MaterialTheme.typography.titleSmall)
                        if (engine.isSystemDefault) {
                            Text(
                                stringResource(R.string.settings_voice_default),
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.primary,
                            )
                        }
                    }
                    Text(
                        engine.packageName,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                ClawSeedOutlinedButton(onClick = if (isTesting) onStop else onTest) {
                    Text(stringResource(if (isTesting) R.string.chat_stop_speaking else R.string.settings_voice_test))
                }
            }
            if (testState.packageName == engine.packageName) {
                when (testState.status) {
                    TtsTestStatus.TESTING -> Text(
                        stringResource(R.string.settings_voice_testing),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    TtsTestStatus.SUCCESS -> Text(
                        stringResource(R.string.settings_voice_test_success),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    TtsTestStatus.FAILURE -> Text(
                        stringResource(R.string.settings_voice_test_failed, testState.errorMessage ?: "unknown"),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                    TtsTestStatus.IDLE -> Unit
                }
            }
        }
    }
}

@Composable
private fun DeveloperOptionsCard(localStore: LocalStore) {
    val debugEnabled by localStore.showDebugInfo.collectAsState(initial = false)
    val scope = rememberCoroutineScope()

    SettingsGroup(modifier = Modifier.fillMaxWidth()) {
        SettingsSwitchRow(
            title = stringResource(R.string.settings_debug_query),
            subtitle = stringResource(R.string.settings_debug_desc),
            checked = debugEnabled,
            onCheckedChange = { scope.launch { localStore.setShowDebugInfo(it) } },
            modifier = Modifier.padding(16.dp),
        )
    }
}

@Composable
private fun ProotRuntimeCard() {
    val viewModel: ProotRuntimeViewModel = viewModel()
    val state by viewModel.uiState.collectAsState()
    var confirmClear by rememberSaveable { mutableStateOf(false) }
    var confirmRuntimeUpdate by rememberSaveable { mutableStateOf(false) }
    val statusText = when (state.status.state) {
        dev.clawseed.sdk.embedded.ProotRuntimeState.NOT_INSTALLED -> stringResource(R.string.settings_proot_runtime_not_installed)
        dev.clawseed.sdk.embedded.ProotRuntimeState.READY -> stringResource(R.string.settings_proot_runtime_ready)
        dev.clawseed.sdk.embedded.ProotRuntimeState.INSTALLING -> stringResource(R.string.settings_proot_runtime_installing)
        dev.clawseed.sdk.embedded.ProotRuntimeState.CORRUPTED -> stringResource(R.string.settings_proot_runtime_corrupted)
        dev.clawseed.sdk.embedded.ProotRuntimeState.FAILED -> stringResource(R.string.settings_proot_runtime_failed)
    }

    SettingsGroup(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = stringResource(R.string.settings_proot_runtime_title),
                        style = MaterialTheme.typography.titleSmall,
                    )
                    Text(
                        text = stringResource(R.string.settings_proot_runtime_desc),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                ClawSeedIconButton(
                    onClick = viewModel::refresh,
                    enabled = !state.isBusy,
                ) {
                    Icon(
                        Icons.Default.Refresh,
                        contentDescription = stringResource(R.string.common_refresh),
                    )
                }
            }

            StatusRow(stringResource(R.string.settings_proot_runtime_status), statusText)
            state.status.backend?.let { StatusRow(stringResource(R.string.settings_linux_runtime_backend), it) }
            state.status.version?.let {
                StatusRow(stringResource(R.string.settings_proot_runtime_version), it)
            }
            state.status.generation?.let {
                StatusRow(stringResource(R.string.settings_proot_runtime_generation), it)
            }
            state.status.path?.let {
                StatusRow(stringResource(R.string.settings_proot_runtime_path), it)
            }
            state.status.checkedAtMs?.let {
                StatusRow(stringResource(R.string.settings_proot_runtime_checked_at),
                    java.text.DateFormat.getDateTimeInstance().format(java.util.Date(it)))
            }

            state.progress?.let { progress ->
                Text(
                    text = when (progress.phase) {
                        "check" -> stringResource(R.string.settings_proot_runtime_phase_check)
                        "verify" -> stringResource(R.string.settings_proot_runtime_phase_verify)
                        "manifest" -> stringResource(R.string.settings_proot_runtime_phase_manifest)
                        "download" -> stringResource(R.string.settings_proot_runtime_phase_download)
                        "extract" -> stringResource(R.string.settings_proot_runtime_phase_extract)
                        else -> progress.phase
                    },
                    style = MaterialTheme.typography.bodySmall,
                )
                val total = progress.totalBytes
                if (total != null && total > 0L) {
                    LinearProgressIndicator(
                        progress = { (progress.downloadedBytes.toFloat() / total).coerceIn(0f, 1f) },
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Text(
                        text = "${formatBytes(progress.downloadedBytes)} / ${formatBytes(total)}",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                }
            }

            if (!state.manifestConfigured && state.status.state != dev.clawseed.sdk.embedded.ProotRuntimeState.READY) {
                Text(
                    text = stringResource(R.string.settings_proot_runtime_not_configured),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            state.status.error?.let { error ->
                Text(
                    text = error,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }

            if (state.status.path != null) {
                ClawSeedOutlinedButton(onClick = viewModel::checkHealth, enabled = !state.isBusy, modifier = Modifier.fillMaxWidth()) {
                    Text(stringResource(R.string.settings_proot_runtime_check_health))
                }
                ClawSeedOutlinedButton(onClick = { confirmRuntimeUpdate = true }, enabled = state.manifestConfigured && !state.isBusy, modifier = Modifier.fillMaxWidth()) {
                    Text(stringResource(R.string.settings_proot_runtime_update))
                }
            }
            if (state.status.canRollback) {
                ClawSeedOutlinedButton(onClick = viewModel::rollback, enabled = !state.isBusy, modifier = Modifier.fillMaxWidth()) {
                    Text(stringResource(R.string.settings_proot_runtime_rollback))
                }
            }
            if (state.status.state != dev.clawseed.sdk.embedded.ProotRuntimeState.READY) {
                ClawSeedButton(
                    onClick = viewModel::installOrRetry,
                    enabled = state.manifestConfigured && !state.isBusy,
                    loading = state.isBusy,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Icon(Icons.Default.Refresh, contentDescription = null)
                    Spacer(Modifier.width(8.dp))
                    Text(
                        text = if (state.status.state == dev.clawseed.sdk.embedded.ProotRuntimeState.FAILED) {
                            stringResource(R.string.settings_proot_runtime_retry)
                        } else {
                            stringResource(R.string.settings_proot_runtime_install)
                        },
                    )
                }
            } else {
                ClawSeedOutlinedButton(
                    onClick = { confirmClear = true },
                    enabled = !state.isBusy,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Icon(Icons.Default.Delete, contentDescription = null)
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.settings_proot_runtime_clear))
                }
            }
        }
    }

    if (confirmRuntimeUpdate) {
        AlertDialog(
            onDismissRequest = { confirmRuntimeUpdate = false },
            title = { Text(stringResource(R.string.settings_proot_runtime_update)) },
            text = { Text(stringResource(R.string.settings_proot_runtime_update_desc)) },
            confirmButton = {
                TextButton(onClick = { confirmRuntimeUpdate = false; viewModel.updateInstalled() }) {
                    Text(stringResource(R.string.settings_proot_runtime_update))
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmRuntimeUpdate = false }) { Text(stringResource(R.string.common_cancel)) }
            },
        )
    }
    if (confirmClear) {
        AlertDialog(
            onDismissRequest = { confirmClear = false },
            title = { Text(stringResource(R.string.settings_proot_runtime_clear_title)) },
            text = { Text(stringResource(R.string.settings_proot_runtime_clear_desc)) },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmClear = false
                        viewModel.clearInstalled()
                    },
                ) {
                    Text(stringResource(R.string.common_delete))
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmClear = false }) {
                    Text(stringResource(R.string.common_cancel))
                }
            },
        )
    }
}

@Composable
private fun SoulEditor(
    content: String,
    onContentChange: (String) -> Unit,
    isSaving: Boolean,
    onSave: () -> Unit,
) {
    SettingsGroup(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            ClawSeedTextField(
                value = content,
                onValueChange = onContentChange,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(300.dp),
                textStyle = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                label = { Text("SOUL.md") },
                placeholder = { Text(stringResource(R.string.settings_soul_placeholder)) },
            )

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End,
            ) {
                ClawSeedOutlinedButton(
                    onClick = onSave,
                    enabled = !isSaving,
                ) {
                    if (isSaving) {
                        CircularProgressIndicator(modifier = Modifier.size(16.dp))
                        Spacer(modifier = Modifier.width(6.dp))
                    }
                    Text(if (isSaving) stringResource(R.string.common_saving) else stringResource(R.string.settings_save_soul))
                }
            }

            Text(
                text = stringResource(R.string.settings_soul_desc),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun GatewayDetails(
    status: dev.clawseed.sdk.core.model.GatewayStatus?,
    downloadProgress: dev.clawseed.sdk.core.model.EmbeddingDownloadProgress?,
) {
    SettingsGroup {
        Column(Modifier.padding(16.dp)) {
            if (status != null) {
                StatusRow("Provider", status.provider ?: stringResource(R.string.settings_gateway_unknown))
                StatusRow("Model", status.model)
                val mem = status.memory
                if (mem != null) {
                    StatusRow("Memory", mem.backend)
                    if (mem.embeddingProvider != "none") {
                        StatusRow("Embedding", "${mem.embeddingProvider}/${mem.embeddingModel}")
                        StatusRow("Dimensions", mem.embeddingDims.toString())
                        StatusRow("Search", mem.searchMode)
                    }
                    StatusRow("Memories", mem.count.toString())
                } else {
                    StatusRow("Memory", status.memoryBackend ?: "none")
                }
            }
            if (status == null) {
                if (downloadProgress != null && !downloadProgress.isComplete) {
                    Text(
                        stringResource(R.string.settings_gateway_starting_download),
                        color = MaterialTheme.colorScheme.onSurface,
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    Spacer(modifier = Modifier.height(8.dp))
                    DownloadProgressIndicator(downloadProgress)
                } else {
                    Text(stringResource(R.string.settings_gateway_unreachable), color = MaterialTheme.colorScheme.error)
                }
            }
        }
    }
}

@Composable
private fun StatusRow(label: String, value: String) {
    dev.clawseed.demo.ui.components.SettingsRow(title = label, value = value)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ProviderFormEditor(
    state: SettingsUiState,
    onSignIn: () -> Unit,
    onSignOut: () -> Unit,
    onName: (String) -> Unit,
    onProtocol: (String) -> Unit,
    onBaseUrlChange: (String) -> Unit,
    onApiKeyChange: (String) -> Unit,
    onFetchModels: () -> Unit,
    onToggleModel: (String) -> Unit,
    onSelectModel: (String) -> Unit,
    onModelTextChange: (String) -> Unit,
    onReasoningEffortChange: (String) -> Unit,
    onReasoningSupportedChange: (Boolean) -> Unit,
    onVisionChange: (String) -> Unit,
    onUpdateMaxTokens: (String) -> Unit,
    onUpdateContextWindowTokens: (String) -> Unit,
) {
    var providerExpanded by remember { mutableStateOf(false) }
    var modelExpanded by remember { mutableStateOf(false) }
    var showApiKey by remember { mutableStateOf(false) }
    var apiKeyFocused by remember { mutableStateOf(false) }
    val autoFetchModels = state.channelId == OPENCODE_GO_PROVIDER_ID
    LaunchedEffect(state.channelId) {
        // A saved OpenCode Go profile may have been created before its catalog
        // was cached; fetch it once so the model picker opens with choices.
        if (autoFetchModels && state.apiKey.isNotBlank() &&
            state.availableModels.isEmpty() && state.discoveredModels.isEmpty() &&
            !state.isFetchingModels) {
            onFetchModels()
        }
    }

    SettingsGroup(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (state.channelId == ChatGptSignIn.PROFILE) {
                Text(stringResource(R.string.channel_subscription), style = MaterialTheme.typography.titleMedium)
                ClawSeedOutlinedButton(onClick = if (state.chatGptConnected) onSignOut else onSignIn,
                    enabled = !state.signingIn) {
                    Text(stringResource(if (state.chatGptConnected) R.string.channel_signout else R.string.channel_signin))
                }
                if (!state.chatGptConnected) return@Column
            } else {
                ClawSeedTextField(value = state.channelName, onValueChange = onName,
                    label = { Text(stringResource(R.string.channel_name)) }, singleLine = true,
                    modifier = Modifier.fillMaxWidth())
                val protocols = mapOf("chat_completions" to "OpenAI Chat Completions",
                    "anthropic" to "Anthropic Messages", "responses" to "OpenAI Responses")
                ExposedDropdownMenuBox(expanded = providerExpanded, onExpandedChange = { providerExpanded = it }) {
                    ClawSeedTextField(value = protocols[state.wireApi] ?: stringResource(R.string.channel_native),
                        onValueChange = {}, readOnly = true, label = { Text(stringResource(R.string.channel_protocol)) },
                        trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(providerExpanded) },
                        modifier = Modifier.fillMaxWidth().menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable))
                    ClawSeedGlassExposedDropdownMenu(expanded = providerExpanded, onDismissRequest = { providerExpanded = false }) {
                        protocols.forEach { (id, label) ->
                            DropdownMenuItem(text = { Text(label) }, onClick = { onProtocol(id); providerExpanded = false })
                        }
                    }
                }

                // Base URL
                ClawSeedTextField(
                    value = state.baseUrl,
                    onValueChange = onBaseUrlChange,
                    label = { Text("Base URL") },
                    modifier = Modifier.fillMaxWidth(),
                    singleLine = true,
                    placeholder = { Text("https://api.example.com/v1") },
                )

                // API Key
                val isPlaceholderKey = state.apiKey == SettingsViewModel.MASKED_KEY_PLACEHOLDER
                ClawSeedTextField(
                    value = state.apiKey,
                    onValueChange = { newValue ->
                        if (isPlaceholderKey && newValue != state.apiKey) {
                            onApiKeyChange(newValue.removePrefix(SettingsViewModel.MASKED_KEY_PLACEHOLDER))
                        } else {
                            onApiKeyChange(newValue)
                        }
                    },
                    label = { Text("API Key") },
                    modifier = Modifier.fillMaxWidth().onFocusChanged { focus ->
                        if (apiKeyFocused && !focus.isFocused && autoFetchModels &&
                            state.apiKey.isNotBlank() && state.discoveredModels.isEmpty() &&
                            !state.isFetchingModels) {
                            onFetchModels()
                        }
                        apiKeyFocused = focus.isFocused
                    },
                    singleLine = true,
                    visualTransformation = if (!isPlaceholderKey && state.apiKey.isNotEmpty() && !showApiKey)
                        PasswordVisualTransformation() else VisualTransformation.None,
                    trailingIcon = if (state.apiKey.isNotEmpty() && !isPlaceholderKey) {
                        {
                            ClawSeedIconButton(onClick = { showApiKey = !showApiKey }) {
                                Text(
                                    if (showApiKey) stringResource(R.string.common_hide) else stringResource(R.string.common_show),
                                    style = MaterialTheme.typography.labelSmall,
                                )
                            }
                        }
                    } else null,
                    supportingText = if (isPlaceholderKey && state.hasServerApiKey) {
                        { Text(stringResource(R.string.settings_server_has_key), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                    } else null,
                )

                val balanceText = when {
                    state.isFetchingBalance -> stringResource(R.string.balance_loading)
                    state.providerBalance?.status == "available" -> state.providerBalance.balances.joinToString(" · ") {
                        "${it.currency} ${it.available.toBigDecimalOrNull()?.stripTrailingZeros()?.toPlainString() ?: it.available}"
                    }
                    else -> stringResource(when (state.providerBalance?.status) {
                        "unsupported" -> R.string.balance_unsupported
                        "missing_key" -> R.string.balance_missing_key
                        "authentication_failed" -> R.string.balance_auth_failed
                        "permission_denied" -> R.string.balance_permission_denied
                        else -> R.string.balance_unavailable
                    })
                }
                Text(
                    text = stringResource(R.string.settings_provider_balance, balanceText),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )

            }

            // Fetch models button + status
            androidx.compose.foundation.layout.FlowRow(
                verticalArrangement = Arrangement.spacedBy(8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                ClawSeedOutlinedButton(
                    onClick = onFetchModels,
                    enabled = !state.isFetchingModels && state.baseUrl.isNotBlank(),
                ) {
                    if (state.isFetchingModels) {
                        CircularProgressIndicator(modifier = Modifier.size(16.dp))
                        Spacer(modifier = Modifier.width(6.dp))
                    }
                    Text(stringResource(R.string.settings_fetch_models))
                }

                when (state.connectionOk) {
                    true -> {
                        Icon(
                            Icons.Default.Check,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.success,
                            modifier = Modifier.size(20.dp),
                        )
                        Text(
                            stringResource(R.string.settings_model_count, state.discoveredModels.size),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.success,
                        )
                    }
                    false -> {
                        Icon(
                            Icons.Default.Close,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.error,
                            modifier = Modifier.size(20.dp),
                        )
                        Text(
                            stringResource(R.string.settings_connection_failed),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.error,
                        )
                    }
                    null -> {}
                }
            }

            if (state.discoveredModels.isNotEmpty() && state.channelId != OPENCODE_GO_PROVIDER_ID) {
                var pickModels by remember(state.channelId, state.discoveredModels) { mutableStateOf(true) }
                ClawSeedOutlinedButton(onClick = { pickModels = true }) { Text(stringResource(R.string.channel_models)) }
                if (pickModels) AlertDialog(onDismissRequest = { pickModels = false }, title = { Text(stringResource(R.string.channel_models)) },
                    text = { androidx.compose.foundation.lazy.LazyColumn {
                        items(state.discoveredModels.size) { index ->
                            val model = state.discoveredModels[index]
                            dev.clawseed.demo.ui.components.SettingsCheckboxRow(title = model, checked = model in state.availableModels,
                                onCheckedChange = { onToggleModel(model) })
                        }
                    } }, confirmButton = { TextButton(onClick = { pickModels = false }) { Text(stringResource(R.string.common_confirm)) } })
            }

            // Model dropdown
            if (state.availableModels.isNotEmpty()) {
                ExposedDropdownMenuBox(
                    expanded = modelExpanded,
                    onExpandedChange = { modelExpanded = it },
                ) {
                    ClawSeedTextField(
                        value = state.selectedModel,
                        onValueChange = onModelTextChange,
                        label = { Text("Model") },
                        trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded = modelExpanded) },
                        modifier = Modifier.fillMaxWidth().menuAnchor(ExposedDropdownMenuAnchorType.PrimaryEditable),
                        singleLine = true,
                    )
                    ClawSeedGlassExposedDropdownMenu(
                        expanded = modelExpanded,
                        onDismissRequest = { modelExpanded = false },
                    ) {
                        state.availableModels.forEach { model ->
                            DropdownMenuItem(
                                text = { Text(model, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                                onClick = {
                                    onSelectModel(model)
                                    modelExpanded = false
                                },
                            )
                        }
                    }
                }
            } else {
                ClawSeedTextField(
                    value = state.selectedModel,
                    onValueChange = onModelTextChange,
                    label = { Text("Model") },
                    modifier = Modifier.fillMaxWidth(),
                    singleLine = true,
                    placeholder = { Text(stringResource(R.string.settings_model_placeholder)) },
                )
            }

            dev.clawseed.demo.ui.components.VisionModeSelector(
                value = state.vision,
                onChange = onVisionChange,
            )

            if (state.vision == "auto") {
                val status = state.status
                val support = if (status?.model == state.selectedModel &&
                    status.provider == state.channelId
                ) status.imageModelSupport else "unknown"
                Text(
                    stringResource(when (support) {
                        "supported" -> R.string.settings_vision_supported
                        "unsupported" -> R.string.settings_vision_unsupported
                        else -> R.string.settings_vision_unknown
                    }),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            Spacer(modifier = Modifier.height(8.dp))

            SettingsSwitchRow(
                title = stringResource(R.string.settings_reasoning_supported),
                checked = state.reasoningSupported,
                onCheckedChange = onReasoningSupportedChange,
            )
            if (state.reasoningSupported) {
                ModelReasoningSelector(
                    state.selectedModel,
                    state.reasoningEffort,
                    onReasoningEffortChange,
                    protocol = state.wireApi,
                )
            }

            ClawSeedTextField(
                value = state.maxTokens,
                onValueChange = { newValue ->
                    if (newValue.all { it.isDigit() }) {
                        onUpdateMaxTokens(newValue)
                    }
                },
                label = { Text("Max Tokens") },
                modifier = Modifier.fillMaxWidth(),
                singleLine = true,
                placeholder = { Text("262144") },
                supportingText = {
                    Text(
                        stringResource(R.string.settings_max_tokens_desc),
                        style = MaterialTheme.typography.bodySmall,
                    )
                },
            )

            val contextWindowOptions = listOf(
                "64000" to "64K",
                "128000" to "128K",
                "256000" to "256K",
                "512000" to "512K",
                "1000000" to "1M",
            )
            val currentWindow = state.contextWindowTokens
            val windows = if (contextWindowOptions.any { it.first == currentWindow }) contextWindowOptions
                else contextWindowOptions + (currentWindow to formatTokenCount(currentWindow.toLongOrNull() ?: 0L))
            Text(stringResource(R.string.settings_context_window))
            ClawSeedSegmentedPill(
                options = windows.map { it.second },
                selectedIndex = windows.indexOfFirst { it.first == currentWindow },
                onSelect = { onUpdateContextWindowTokens(windows[it].first) },
                modifier = Modifier.fillMaxWidth(),
            )
            Text(stringResource(R.string.settings_context_window_desc), style = MaterialTheme.typography.bodySmall)
            Spacer(modifier = Modifier.height(8.dp))

        }
    }
}

@Composable
private fun TomlEditor(toml: String, onTomlChange: (String) -> Unit) {
    ClawSeedTextField(
        value = toml,
        onValueChange = onTomlChange,
        modifier = Modifier
            .fillMaxWidth()
            .height(400.dp),
        textStyle = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
        label = { Text("clawseed.toml") },
    )
}

@Composable
private fun ToolCard(
    tool: dev.clawseed.sdk.core.model.ToolInfo,
    onToggle: (Boolean) -> Unit,
) {
    dev.clawseed.demo.ui.components.ClawSeedCard(
        modifier = Modifier.fillMaxWidth(),
        containerColor = when (tool.sourceType) {
                "remote" -> MaterialTheme.colorScheme.tertiaryContainer
                "mcp" -> MaterialTheme.colorScheme.secondaryContainer
                else -> MaterialTheme.colorScheme.surfaceVariant
            },
    ) {
        Column(modifier = Modifier.padding(12.dp)) {
            SettingsSwitchRow(
                title = tool.name,
                subtitle = when (tool.sourceType) { "remote" -> "Remote"; "mcp" -> "MCP"; else -> "Built-in" },
                checked = tool.enabled, onCheckedChange = onToggle,
            )
            Text(
                text = tool.description,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun SkillCard(
    skill: dev.clawseed.sdk.core.model.SkillInfo,
    onToggle: (Boolean) -> Unit,
    onClick: () -> Unit = {},
) {
    dev.clawseed.demo.ui.components.ClawSeedCard(
        modifier = Modifier.fillMaxWidth().clickable(onClick = onClick),
        containerColor = MaterialTheme.colorScheme.surfaceVariant,
    ) {
        Column(modifier = Modifier.padding(12.dp)) {
            SettingsSwitchRow(
                title = if (skill.version.isNotBlank()) "${skill.name}  v${skill.version}" else skill.name,
                checked = skill.enabled, onCheckedChange = onToggle,
            )
            if (skill.description.isNotBlank()) {
                Spacer(modifier = Modifier.height(4.dp))
                Text(
                    text = skill.description,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (skill.triggers.isNotEmpty()) {
                Spacer(modifier = Modifier.height(6.dp))
                androidx.compose.foundation.layout.FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    skill.triggers.forEach { trigger ->
                        ClawSeedChoiceChip(
                            selected = false,
                            onClick = {},
                        choiceType = dev.clawseed.demo.ui.components.ChoiceType.Information,
                            label = {
                                Text(
                                    text = trigger,
                                    style = MaterialTheme.typography.labelSmall,
                                )
                            },
                            modifier = Modifier,
                        )
                    }
                }
            }
            if (skill.permissions.isNotEmpty()) {
                Spacer(modifier = Modifier.height(4.dp))
                androidx.compose.foundation.layout.FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    skill.permissions.forEach { perm ->
                        ClawSeedChoiceChip(
                            selected = false,
                            onClick = {},
                        choiceType = dev.clawseed.demo.ui.components.ChoiceType.Information,
                            label = {
                                Text(
                                    text = perm,
                                    style = MaterialTheme.typography.labelSmall,
                                )
                            },
                            modifier = Modifier,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun SkillEditor(
    skillName: String,
    content: String?,
    isLoading: Boolean,
    isSaving: Boolean,
    onContentChange: (String) -> Unit,
    onSave: () -> Unit,
    onClose: () -> Unit,
) {
    SettingsGroup(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = skillName,
                    style = MaterialTheme.typography.titleSmall,
                )
                ClawSeedIconButton(onClick = onClose) {
                    Icon(
                        Icons.Default.Close,
                        contentDescription = stringResource(R.string.settings_close_skill_editor),
                        modifier = Modifier.size(20.dp),
                    )
                }
            }

            if (isLoading) {
                Box(
                    modifier = Modifier.fillMaxWidth().height(200.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    CircularProgressIndicator(modifier = Modifier.size(24.dp))
                }
            } else if (content != null) {
                ClawSeedTextField(
                    value = content,
                    onValueChange = onContentChange,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(300.dp),
                    textStyle = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    label = { Text("SKILL.md") },
                )

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.End,
                ) {
                    ClawSeedOutlinedButton(
                        onClick = onSave,
                        enabled = !isSaving,
                    ) {
                        if (isSaving) {
                            CircularProgressIndicator(modifier = Modifier.size(16.dp))
                            Spacer(modifier = Modifier.width(6.dp))
                        }
                        Text(if (isSaving) stringResource(R.string.common_saving) else stringResource(R.string.settings_save_skill))
                    }
                }
            }

            Text(
                text = stringResource(R.string.settings_skill_editor_desc),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun DownloadProgressIndicator(progress: dev.clawseed.sdk.core.model.EmbeddingDownloadProgress) {
    SettingsGroup(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = stringResource(R.string.settings_downloading, progress.filename),
                style = MaterialTheme.typography.titleSmall,
            )

            if (progress.percent != null) {
                val pct = progress.percent ?: 0
                LinearProgressIndicator(
                    progress = { pct.toFloat() / 100f },
                    modifier = Modifier.fillMaxWidth(),
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = "${pct}%",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Text(
                        text = formatBytes(progress.downloadedBytes) + " / " + formatBytes(progress.totalBytes ?: 0L),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            } else {
                LinearProgressIndicator(
                    modifier = Modifier.fillMaxWidth(),
                )
                Text(
                    text = stringResource(R.string.settings_downloaded, formatBytes(progress.downloadedBytes)),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

private fun formatBytes(bytes: Long): String = when {
    bytes >= 1_000_000_000 -> "${bytes / 1_000_000_000} GB"
    bytes >= 1_000_000 -> "%.1f MB".format(bytes / 1_000_000.0)
    bytes >= 1_000 -> "${bytes / 1_000} KB"
    else -> "$bytes B"
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun EmbeddingCard(
    embeddingProvider: String,
    embeddingModel: String,
    embeddingDims: String,
    embeddingApiKey: String,
    embeddingApiKeyVisible: Boolean,
    onProviderChange: (String) -> Unit,
    onModelChange: (String) -> Unit,
    onDimsChange: (String) -> Unit,
    onApiKeyChange: (String) -> Unit,
    onToggleApiKeyVisibility: () -> Unit,
) {
    SettingsGroup(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(stringResource(R.string.settings_memory_embedding), style = MaterialTheme.typography.titleSmall)

            androidx.compose.foundation.layout.FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ClawSeedChoiceChip(
                    selected = embeddingProvider.isBlank(),
                    onClick = { onProviderChange("") },
                    label = { Text(stringResource(R.string.settings_memory_off)) },
                )
                ClawSeedChoiceChip(
                    selected = embeddingProvider == "local",
                    onClick = { onProviderChange("local") },
                    label = { Text(stringResource(R.string.settings_memory_local_model)) },
                )
                ClawSeedChoiceChip(
                    selected = embeddingProvider == "openai",
                    onClick = { onProviderChange("openai") },
                    label = { Text(stringResource(R.string.settings_memory_openai)) },
                )
                ClawSeedChoiceChip(
                    selected = embeddingProvider == "openrouter",
                    onClick = { onProviderChange("openrouter") },
                    label = { Text(stringResource(R.string.settings_memory_openrouter)) },
                )
            }

            if (embeddingProvider.isNotBlank()) {
                val isLocal = embeddingProvider == "local"

                if (!isLocal) {
                    ClawSeedTextField(
                        value = if (embeddingProvider.startsWith("custom:")) embeddingProvider.removePrefix("custom:") else "",
                        onValueChange = { onProviderChange("custom:$it") },
                        label = { Text("Base URL") },
                        modifier = Modifier.fillMaxWidth(),
                        singleLine = true,
                        placeholder = { Text("https://api.example.com/v1") },
                        enabled = !embeddingProvider.startsWith("openai") && !embeddingProvider.startsWith("openrouter"),
                    )
                }

                ClawSeedTextField(
                    value = embeddingModel,
                    onValueChange = onModelChange,
                    label = { Text("Model") },
                    modifier = Modifier.fillMaxWidth(),
                    singleLine = true,
                    placeholder = { Text(if (isLocal) "gte-multilingual-base" else "text-embedding-3-small") },
                )

                ClawSeedTextField(
                    value = embeddingDims,
                    onValueChange = { if (it.all { c -> c.isDigit() }) onDimsChange(it) },
                    label = { Text("Dimensions") },
                    modifier = Modifier.fillMaxWidth(),
                    singleLine = true,
                    placeholder = { Text(if (isLocal) "128" else "1536") },
                )

                if (isLocal) {
                    Text(
                        text = stringResource(R.string.settings_embedding_local_hint),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    ClawSeedTextField(
                        value = embeddingApiKey,
                        onValueChange = onApiKeyChange,
                        label = { Text("API Key") },
                        modifier = Modifier.fillMaxWidth(),
                        singleLine = true,
                        visualTransformation = if (embeddingApiKey.isNotEmpty() && !embeddingApiKeyVisible)
                            PasswordVisualTransformation() else VisualTransformation.None,
                        trailingIcon = if (embeddingApiKey.isNotEmpty()) {
                            {
                                ClawSeedIconButton(onClick = onToggleApiKeyVisibility) {
                                    Text(
                                        if (embeddingApiKeyVisible) stringResource(R.string.common_hide) else stringResource(R.string.common_show),
                                        style = MaterialTheme.typography.labelSmall,
                                    )
                                }
                            }
                        } else null,
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SearchEngineCard(
    providerPicker: @Composable () -> Unit,
    searchEngine: String,
    tavilyApiKey: String,
    tavilyApiKeyVisible: Boolean,
    onSearchEngineChange: (String) -> Unit,
    onTavilyApiKeyChange: (String) -> Unit,
    onToggleTavilyApiKeyVisibility: () -> Unit,
) {
    val uriHandler = LocalUriHandler.current

    val searchEngines = listOf(
        "bing" to "Bing",
        "tavily" to "Tavily",
        "deepseek" to "DeepSeek Search",
    )

    val freeApiKeyPrefix = stringResource(R.string.settings_search_free_api_key)

    SettingsGroup(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(stringResource(R.string.settings_search_engine), style = MaterialTheme.typography.titleSmall)

            ClawSeedSegmentedPill(
                options = searchEngines.map { it.second },
                selectedIndex = searchEngines.indexOfFirst { it.first == searchEngine },
                onSelect = { onSearchEngineChange(searchEngines[it].first) },
                modifier = Modifier.fillMaxWidth(),
            )
            if (searchEngine == "tavily") {
                ClawSeedTextField(
                    value = tavilyApiKey,
                    onValueChange = onTavilyApiKeyChange,
                    label = { Text("Tavily API Key") },
                    modifier = Modifier.fillMaxWidth(),
                    singleLine = true,
                    visualTransformation = if (tavilyApiKey.isNotEmpty() && !tavilyApiKeyVisible)
                        PasswordVisualTransformation() else VisualTransformation.None,
                    trailingIcon = if (tavilyApiKey.isNotEmpty()) {
                        {
                            ClawSeedIconButton(onClick = onToggleTavilyApiKeyVisibility) {
                                Text(
                                    if (tavilyApiKeyVisible) stringResource(R.string.common_hide) else stringResource(R.string.common_show),
                                    style = MaterialTheme.typography.labelSmall,
                                )
                            }
                        }
                    } else null,
                )

                ClickableText(
                    text = buildAnnotatedString {
                        append(freeApiKeyPrefix)
                        withStyle(SpanStyle(
                            color = MaterialTheme.colorScheme.primary,
                            textDecoration = TextDecoration.Underline,
                        )) {
                            append("tavily.com")
                        }
                    },
                    style = MaterialTheme.typography.bodySmall.copy(
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    ),
                ) { offset ->
                    val urlStart = freeApiKeyPrefix.length
                    if (offset >= urlStart) {
                        uriHandler.openUri("https://tavily.com")
                    }
                }
            }

            if (searchEngine == "deepseek") {
                providerPicker()
            }
        }
    }
}

// ── Session TTL helpers ──────────────────────────────────────────

internal fun ttlHoursToDays(hours: String): String {
    val h = hours.toIntOrNull() ?: 0
    // Show the stored 0 explicitly; an empty field reads as "not set".
    return if (h == 0) "0" else (h / 24).toString()
}

private fun ttlDaysToHours(days: String): String {
    val d = days.toIntOrNull() ?: 0
    return if (d == 0) "0" else (d * 24).toString()
}

internal fun formatTokenCount(tokens: Long): String = when {
    tokens >= 1_000_000L && tokens % 1_000_000L == 0L -> "${tokens / 1_000_000L}M"
    tokens >= 1_000L -> "${tokens / 1_000L}K"
    else -> tokens.toString()
}

@Composable
private fun SessionSettingsCard(
    ttlHours: String,
    onTtlChange: (String) -> Unit,
) {
    var daysValue by remember(ttlHours) {
        mutableStateOf(ttlHoursToDays(ttlHours))
    }

    SettingsGroup(modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(16.dp)) {
            Text(
                text = stringResource(R.string.settings_session_auto_cleanup),
                style = MaterialTheme.typography.titleSmall,
            )
            Spacer(modifier = Modifier.height(4.dp))
            Text(
                text = stringResource(R.string.settings_session_cleanup_desc),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(modifier = Modifier.height(12.dp))
            ClawSeedTextField(
                value = daysValue,
                onValueChange = { v ->
                    val filtered = v.filter { it.isDigit() }
                    daysValue = filtered
                    onTtlChange(ttlDaysToHours(filtered))
                },
                label = { Text(stringResource(R.string.settings_session_ttl_days_label)) },
                modifier = Modifier.fillMaxWidth(),
                singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ContextCompactionCard(
    enabled: Boolean,
    isSaving: Boolean,
    keepRecentTurns: String,
    thresholdPercent: String,
    onToggleEnabled: (Boolean) -> Unit,
    onKeepRecentTurnsChange: (String) -> Unit,
    onThresholdChange: (String) -> Unit,
) {
    SettingsGroup(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            SettingsSwitchRow(title = stringResource(R.string.settings_context_compaction_enabled), subtitle = stringResource(R.string.settings_context_compaction_enabled_desc), checked = enabled, onCheckedChange = onToggleEnabled)

            CompactionSlider(
                title = stringResource(R.string.settings_context_compaction_keep_turns),
                description = stringResource(R.string.settings_context_compaction_keep_turns_desc),
                value = keepRecentTurns.toIntOrNull() ?: 1,
                range = 1..100,
                enabled = enabled,
                isSaving = isSaving,
                format = { stringResource(R.string.settings_context_compaction_keep_turns_value, it.toString()) },
                onCommit = { onKeepRecentTurnsChange(it.toString()) },
            )
            CompactionSlider(
                title = stringResource(R.string.settings_context_compaction_threshold),
                description = stringResource(R.string.settings_context_compaction_threshold_desc),
                value = thresholdPercent.toIntOrNull() ?: 80,
                range = 5..95,
                enabled = enabled,
                isSaving = isSaving,
                format = { "$it%" },
                onCommit = { onThresholdChange(it.toString()) },
            )
        }
    }
}

@Composable
private fun CompactionSlider(
    title: String,
    description: String,
    value: Int,
    range: IntRange,
    enabled: Boolean,
    isSaving: Boolean,
    format: @Composable (Int) -> String,
    onCommit: (Int) -> Unit,
) {
    var position by remember(value, enabled) { mutableStateOf(value.coerceIn(range)) }
    LaunchedEffect(isSaving) {
        if (!isSaving) position = value.coerceIn(range)
    }
    val label = format(position)
    Column {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(title, modifier = Modifier.weight(1f))
            Text(label, style = MaterialTheme.typography.labelLarge)
        }
        Slider(
            value = position.toFloat(),
            onValueChange = { position = it.roundToInt() },
            onValueChangeFinished = { if (position != value) onCommit(position) },
            valueRange = range.first.toFloat()..range.last.toFloat(),
            enabled = enabled && !isSaving,
            modifier = Modifier.fillMaxWidth().semantics {
                contentDescription = title
                stateDescription = label
            },
        )
        Text(description, style = MaterialTheme.typography.bodySmall)
    }
}

@Composable
fun CouncilCard(
    enabled: Boolean,
    reviewers: List<CouncilReviewerDraft>,
    onToggleEnabled: (Boolean) -> Unit,
    onAddReviewer: () -> Unit,
    onRemoveReviewer: (Int) -> Unit,
    onUpdateReviewer: (Int, CouncilReviewerDraft) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        SettingsSwitchRow(title = stringResource(R.string.settings_council_enable), checked = enabled, onCheckedChange = onToggleEnabled)
        if (enabled) {
            Text(
                stringResource(R.string.settings_council_desc),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            for ((index, reviewer) in reviewers.withIndex()) {
                ReviewerEditor(
                    index = index,
                    draft = reviewer,
                    onUpdate = { onUpdateReviewer(index, it) },
                    onRemove = { onRemoveReviewer(index) },
                )
            }
            ClawSeedOutlinedButton(onClick = onAddReviewer, modifier = Modifier.fillMaxWidth()) {
                Text(stringResource(R.string.settings_add_reviewer))
            }
        }
    }
}

@Composable
fun ReviewerEditor(
    index: Int,
    draft: CouncilReviewerDraft,
    onUpdate: (CouncilReviewerDraft) -> Unit,
    onRemove: () -> Unit,
) {
    SettingsGroup(modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(stringResource(R.string.settings_reviewer_label, index + 1), style = MaterialTheme.typography.labelLarge, modifier = Modifier.weight(1f))
                ClawSeedIconButton(onClick = onRemove, dangerous = true) {
                    Icon(Icons.Default.Close, contentDescription = stringResource(R.string.common_delete), modifier = Modifier.size(16.dp))
                }
            }
            ClawSeedTextField(
                value = draft.role,
                onValueChange = { onUpdate(draft.copy(role = it)) },
                label = { Text(stringResource(R.string.settings_reviewer_role)) },
                placeholder = { Text(stringResource(R.string.settings_reviewer_role_placeholder)) },
                modifier = Modifier.fillMaxWidth(),
                singleLine = true,
            )
            ClawSeedTextField(
                value = draft.focusPrompt,
                onValueChange = { onUpdate(draft.copy(focusPrompt = it)) },
                label = { Text(stringResource(R.string.settings_reviewer_focus)) },
                placeholder = { Text(stringResource(R.string.settings_reviewer_focus_placeholder)) },
                modifier = Modifier.fillMaxWidth(),
                minLines = 2,
                maxLines = 4,
            )
            ClawSeedTextField(
                value = draft.model,
                onValueChange = { onUpdate(draft.copy(model = it)) },
                label = { Text(stringResource(R.string.settings_reviewer_model)) },
                placeholder = { Text(stringResource(R.string.settings_reviewer_model_placeholder)) },
                modifier = Modifier.fillMaxWidth(),
                singleLine = true,
            )
        }
    }
}
