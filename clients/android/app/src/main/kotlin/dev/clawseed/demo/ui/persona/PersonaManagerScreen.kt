package dev.clawseed.demo.ui.persona

import dev.clawseed.demo.ui.components.ProviderModelSelector
import dev.clawseed.demo.ui.settings.groupBySource
import dev.clawseed.demo.ui.components.ClawSeedSectionHeader
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import dev.clawseed.demo.ui.components.SettingsGroup
import dev.clawseed.demo.ui.components.ClawSeedButton
import dev.clawseed.demo.ui.components.ClawSeedOutlinedButton
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.components.ClawSeedTextField
import dev.clawseed.demo.ui.components.ClawSeedSegmentedPill
import dev.clawseed.demo.ui.components.ModelReasoningSelector
import dev.clawseed.demo.ui.components.displayedEffort
import dev.clawseed.demo.ui.components.normalizeReasoningEffort
import dev.clawseed.demo.ui.components.effortLabel
import dev.clawseed.sdk.core.model.ProviderInfo
import dev.clawseed.demo.ui.components.ClawSeedChoiceChip
import dev.clawseed.demo.ui.components.ClawSeedIconButton
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Star
import dev.clawseed.demo.ui.components.ClawSeedFormDialog
import dev.clawseed.demo.ui.components.ClawSeedAddAction
import dev.clawseed.demo.ui.components.ClawSeedFloatingIconButton
import dev.clawseed.demo.ui.components.ClawSeedGlassExposedDropdownMenu
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.ExposedDropdownMenuAnchorType
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import dev.clawseed.demo.ui.components.ClawSeedPageBar
import dev.clawseed.demo.ui.components.ClawSeedPageTitle
import dev.clawseed.demo.ui.components.pageScrollOffsetPx
import dev.clawseed.demo.ui.settings.ToolSourceGroup
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.launch
import kotlin.math.roundToInt
import dev.clawseed.demo.R
import dev.clawseed.demo.data.LocalStore
import dev.clawseed.sdk.core.model.SkillInfo
import dev.clawseed.sdk.core.model.PersonaDetail
import dev.clawseed.sdk.core.model.PersonaInfo
import dev.clawseed.sdk.core.model.ToolInfo

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PersonaManagerScreen(
    onBack: () -> Unit,
    onStartChat: (String) -> Unit,
    initialPersona: String? = null,
    viewModel: PersonaViewModel = viewModel(),
) {
    val uiState by viewModel.uiState.collectAsState()
    val context = LocalContext.current
    val localStore = remember(context) { LocalStore(context.applicationContext) }
    val defaultPersonaName by localStore.defaultPersonaName.collectAsState(initial = null)
    val scope = rememberCoroutineScope()

    LaunchedEffect(Unit) {
        viewModel.load()
    }

    LaunchedEffect(initialPersona) {
        if (!initialPersona.isNullOrBlank()) {
            viewModel.view(initialPersona)
        }
    }

    val pageTitle = when {
        uiState.editing != null -> stringResource(R.string.persona_edit_title)
        uiState.viewing != null -> personaDisplayName(uiState.viewing!!.name)
        else -> stringResource(R.string.persona_manager_title)
    }
    val personaListState = rememberLazyListState()
    val listShowing = uiState.editing == null && uiState.viewing == null && uiState.personas.isNotEmpty()
    Scaffold(
        containerColor = androidx.compose.ui.graphics.Color.Transparent,
        topBar = {
            ClawSeedPageBar(
                title = pageTitle,
                // The list carries the large title; the editor and detail views
                // have their own headers, so their bar title stays visible.
                scrollOffsetPx = { if (listShowing) personaListState.pageScrollOffsetPx() else Float.MAX_VALUE },
                onBack = {
                    when {
                        uiState.editing != null -> viewModel.closeEditor()
                        uiState.viewing != null && !initialPersona.isNullOrBlank() -> onBack()
                        uiState.viewing != null -> viewModel.closeEditor()
                        else -> onBack()
                    }
                },
            )
        },
        floatingActionButton = {
            if (!uiState.isLoading && uiState.editing == null && uiState.viewing == null) {
                ClawSeedAddAction(
                    onClick = viewModel::newPersona,
                    contentDescription = stringResource(R.string.persona_create),
                )
            }
        },
    ) { padding ->
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding),
        ) {
            when {
                uiState.editing != null -> PersonaEditor(
                    draft = uiState.editing!!,
                    needsSave = uiState.editing?.needsSaveComparedTo(uiState.savedDraft) ?: false,
                    tools = uiState.tools,
                    skills = uiState.skills,
                    availableModels = uiState.availableModels,
                    availableProviders = uiState.availableProviders,
                    isFetchingModels = uiState.isFetchingModels,
                    isSaving = uiState.isSaving,
                    onFetchModels = viewModel::fetchModelsForEditingProvider,
                    onDraftChange = { viewModel.updateDraft { _ -> it } },
                    onChoice = viewModel::applyChoice,
                    onSave = viewModel::save,
                )

                uiState.viewing != null -> PersonaDetailView(
                    detail = uiState.viewing!!,
                    providers = uiState.availableProviders,
                    tools = uiState.tools,
                    skills = uiState.skills,
                    onStart = onStartChat,
                    onEdit = { viewModel.edit(uiState.viewing!!.name) },
                    onDuplicate = { viewModel.duplicate(uiState.viewing!!.toInfo()) },
                )

                uiState.isLoading && uiState.personas.isEmpty() -> CircularProgressIndicator(
                    modifier = Modifier.align(Alignment.Center),
                )

                uiState.personas.isEmpty() -> EmptyPersonaState(
                    onCreate = viewModel::newPersona,
                )

                else -> PersonaList(
                    personas = uiState.personas,
                    tools = uiState.tools,
                    listState = personaListState,
                    defaultPersonaName = defaultPersonaName,
                    onStart = onStartChat,
                    onView = viewModel::view,
                    onEdit = viewModel::edit,
                    onDuplicate = viewModel::duplicate,
                    onDelete = viewModel::delete,
                    onSetDefault = { name ->
                        scope.launch { localStore.setDefaultPersonaName(name) }
                    },
                )
            }

            uiState.error?.let { error ->
                dev.clawseed.demo.ui.components.ClawSeedCard(
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .padding(16.dp)
                        .fillMaxWidth(),
                    containerColor = MaterialTheme.colorScheme.errorContainer,
                ) {
                    Text(
                        text = error,
                        modifier = Modifier.padding(12.dp),
                        color = MaterialTheme.colorScheme.onErrorContainer,
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
            }
        }
    }
}

@Composable
private fun PersonaList(
    personas: List<PersonaInfo>,
    tools: List<ToolInfo>,
    listState: LazyListState,
    defaultPersonaName: String?,
    onStart: (String) -> Unit,
    onView: (String) -> Unit,
    onEdit: (String) -> Unit,
    onDuplicate: (PersonaInfo) -> Unit,
    onDelete: (String) -> Unit,
    onSetDefault: (String) -> Unit,
) {
    LazyColumn(
        state = listState,
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(start = 16.dp, top = 16.dp, end = 16.dp, bottom = 96.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        item {
            ClawSeedPageTitle(
                stringResource(R.string.persona_manager_title),
                scrollOffsetPx = { listState.pageScrollOffsetPx() },
            )
        }
        items(personas, key = { it.name }) { persona ->
            var confirmDelete by remember { mutableStateOf(false) }
            var showCardMenu by remember { mutableStateOf(false) }
            if (confirmDelete) {
                ClawSeedFormDialog(
                    onDismissRequest = { confirmDelete = false },
                    title = { Text(stringResource(R.string.persona_delete_title)) },
                    text = { Text(stringResource(R.string.persona_delete_desc)) },
                    confirmButton = {
                        ClawSeedTextButton(onClick = { confirmDelete = false; onDelete(persona.name) }) {
                            Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error)
                        }
                    },
                    dismissButton = {
                        ClawSeedTextButton(onClick = { confirmDelete = false }) {
                            Text(stringResource(R.string.common_cancel))
                        }
                    },
                )
            }

            PersonaCard(
                name = persona.name,
                colorOverride = persona.color,
                modifier = Modifier.fillMaxWidth(),
                onClick = { onView(persona.name) },
            ) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        PersonaDot(persona.name, Modifier.size(40.dp), showInitial = true,
                            avatar = persona.avatar, color = persona.color)
                        Spacer(Modifier.width(12.dp))
                        Column(Modifier.weight(1f)) {
                            Text(personaDisplayName(persona.name), style = MaterialTheme.typography.titleMedium)
                            Text(personaSummary(persona, tools), style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3,
                                overflow = TextOverflow.Ellipsis)
                        }
                    }
                    androidx.compose.foundation.layout.FlowRow(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        val isDefault = persona.name == (defaultPersonaName ?: "default")
                        ClawSeedChoiceChip(
                            selected = isDefault,
                            onClick = { if (!isDefault) onSetDefault(persona.name) },
                            choiceType = dev.clawseed.demo.ui.components.ChoiceType.Single,
                            leadingIcon = {
                                Icon(
                                    imageVector = Icons.Default.Star,
                                    contentDescription = null,
                                    modifier = Modifier.size(16.dp),
                                )
                            },
                            label = {
                                Text(
                                    stringResource(
                                        if (isDefault) R.string.persona_default_badge
                                        else R.string.persona_set_default,
                                    ),
                                )
                            },
                        )
                        ClawSeedFloatingIconButton(
                            onClick = { onStart(persona.name) },
                            contentDescription = stringResource(R.string.persona_start_chat),
                        ) {
                            Icon(Icons.Default.PlayArrow, contentDescription = null)
                        }
                        ClawSeedFloatingIconButton(
                            onClick = { onEdit(persona.name) },
                            contentDescription = stringResource(R.string.persona_edit),
                            tooltip = stringResource(R.string.persona_edit),
                        ) {
                            Icon(Icons.Default.Edit, contentDescription = null)
                        }
                        // Duplicate and delete live in the overflow menu so the only
                        // "+" on screen is the FAB that creates a new persona.
                        Box {
                            ClawSeedFloatingIconButton(
                                onClick = { showCardMenu = true },
                                contentDescription = stringResource(R.string.persona_more_actions),
                                tooltip = stringResource(R.string.persona_more_actions),
                            ) {
                                Icon(Icons.Default.MoreVert, contentDescription = null)
                            }
                            DropdownMenu(expanded = showCardMenu, onDismissRequest = { showCardMenu = false }) {
                                DropdownMenuItem(
                                    text = { Text(stringResource(R.string.persona_duplicate)) },
                                    leadingIcon = { Icon(Icons.Default.Add, contentDescription = null) },
                                    onClick = { showCardMenu = false; onDuplicate(persona) },
                                )
                                if (persona.name != "default") {
                                    DropdownMenuItem(
                                        text = { Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error) },
                                        leadingIcon = { Icon(Icons.Default.Delete, contentDescription = null, tint = MaterialTheme.colorScheme.error) },
                                        onClick = { showCardMenu = false; confirmDelete = true },
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun PersonaDetailView(
    detail: PersonaDetail,
    providers: List<ProviderInfo>,
    tools: List<ToolInfo>,
    skills: List<SkillInfo>,
    onStart: (String) -> Unit,
    onEdit: () -> Unit,
    onDuplicate: () -> Unit,
) {
    val profile = detail.effectiveProvider(providers)
    val model = detail.effectiveModel(providers)
    val providerLabel = detail.effectiveProviderLabel(providers)
    val effort = effectiveEffort(detail.reasoningEffort.takeUnless { detail.usesProviderDefaults },
        detail.thinkingEnabled.takeUnless { detail.usesProviderDefaults }, profile)
    val effortText = effortLabel(displayedEffort(model, effort, profile?.wireApi))
    val vision = detail.vision.takeUnless { detail.usesProviderDefaults } ?: inheritedVision(profile, model)
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item {
            PersonaIdentityHeader(detail, effortText, tools, model)
        }
        item {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                ClawSeedFloatingIconButton(
                    onClick = { onStart(detail.name) },
                    contentDescription = stringResource(R.string.persona_start_chat),
                ) {
                    Icon(Icons.Default.PlayArrow, contentDescription = null)
                }
                ClawSeedFloatingIconButton(
                    onClick = onEdit,
                    contentDescription = stringResource(R.string.persona_edit),
                    tooltip = stringResource(R.string.persona_edit),
                ) {
                    Icon(Icons.Default.Edit, contentDescription = null)
                }
                ClawSeedFloatingIconButton(
                    onClick = onDuplicate,
                    contentDescription = stringResource(R.string.persona_duplicate),
                    tooltip = stringResource(R.string.persona_duplicate),
                ) {
                    Icon(Icons.Default.Add, contentDescription = null)
                }
            }
        }
        item {
            PersonaSection(title = stringResource(R.string.persona_llm_section)) {
                SettingLine(
                    label = stringResource(R.string.persona_provider_label),
                    value = providerLabel ?: stringResource(R.string.persona_not_configured),
                )
                SettingLine(
                    label = stringResource(R.string.persona_model_label),
                    value = model.takeIf { it.isNotBlank() }
                        ?: stringResource(R.string.persona_model_not_configured),
                )
                SettingLine(
                    label = stringResource(R.string.settings_reasoning_effort),
                    value = effortText,
                )
                SettingLine(
                    label = stringResource(R.string.persona_iterations_label),
                    value = (detail.maxToolIterations ?: detail.inheritedMaxToolIterations).toString(),
                )
                SettingLine(
                    label = stringResource(R.string.settings_vision),
                    value = stringResource(when (vision) {
                        "enabled" -> R.string.settings_vision_on
                        "disabled" -> R.string.settings_vision_off
                        else -> R.string.settings_vision_auto
                    }),
                )
            }
        }
        item {
            PersonaSection(title = stringResource(R.string.persona_memory_section)) {
                SettingLine(
                    label = stringResource(R.string.persona_memory_section),
                    value = detail.memoryNamespace?.takeIf { it.isNotBlank() }
                        ?: stringResource(R.string.persona_memory_shared),
                )
            }
        }
        val allowedTools = liveToolNames(
            effectiveAllowedTools(detail.allowedTools, detail.toolsConfigured, tools),
            tools,
        )
        val deniedTools = liveToolNames(detail.deniedTools, tools)
        item {
            Text(stringResource(R.string.persona_tools_section), style = MaterialTheme.typography.titleMedium)
            if (allowedTools.isEmpty()) {
                Text(stringResource(R.string.persona_tools_none), style = MaterialTheme.typography.bodySmall)
            }
        }
        groupToolNames(allowedTools).forEach { (group, names) ->
            item(key = "allowed:$group") {
                ToolPermissionGroup(stringResource(group.labelRes), names, tools)
            }
        }
        if (deniedTools.isNotEmpty()) {
            item(key = "denied") {
                ToolPermissionGroup(stringResource(R.string.tools_blocked), deniedTools, tools)
            }
        }
        item {
            PersonaSection(title = stringResource(R.string.persona_skills_section)) {
                val enabledSkills = skills
                    .filter { !detail.deniedSkills.contains(it.name) }
                    .map { it.name }
                SettingLine(
                    label = stringResource(R.string.persona_skills_enabled),
                    value = enabledSkills.takeIf { it.isNotEmpty() }
                        ?.joinToString(", ")
                        ?: stringResource(R.string.persona_skills_none_enabled),
                )
            }
        }
    }
}

@Composable
private fun ToolPermissionGroup(title: String, names: List<String>, tools: List<ToolInfo>) {
    var expanded by remember { mutableStateOf(false) }
    dev.clawseed.demo.ui.components.ClawSeedExpandableSection(
        title = stringResource(R.string.tools_group_count, title, names.size),
        expanded = expanded, onToggle = { expanded = !expanded },
    ) {
        SettingsGroup {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                names.forEach { name ->
                    dev.clawseed.demo.ui.components.SettingsRow(title = name,
                        subtitle = tools.find { it.name == name }?.description?.takeIf { it.isNotBlank() })
                }
            }
        }
    }
}

@Composable
private fun PersonaIdentityHeader(
    detail: PersonaDetail,
    effortText: String,
    tools: List<ToolInfo>,
    model: String,
) {
    PersonaCard(
        name = detail.name,
        colorOverride = detail.color,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(16.dp),
            verticalAlignment = Alignment.Top,
        ) {
            PersonaDot(
                detail.name,
                Modifier.size(52.dp),
                showInitial = true,
                avatar = detail.avatar,
                color = detail.color,
            )
            Spacer(Modifier.width(14.dp))
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    text = personaDisplayName(detail.name),
                    style = MaterialTheme.typography.titleMedium,
                )
            }
        }
        FlowRow(modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 16.dp),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    personaFeatureTags(detail, effortText, tools, model).forEach { tag ->
                        ClawSeedChoiceChip(
                            selected = false,
                            onClick = {},
                            choiceType = dev.clawseed.demo.ui.components.ChoiceType.Information,
                            label = {
                                Text(
                                    text = tag,
                                    style = MaterialTheme.typography.labelSmall,
                                )
                            },
                        )
                    }
        }
    }
}

@Composable
private fun personaFeatureTags(
    detail: PersonaDetail,
    effortText: String,
    tools: List<ToolInfo>,
    model: String,
): List<String> {
    return buildList {
        addAll(personaTypeTags(detail))
        add(
            if (detail.hasSystemPrompt || detail.hasIdentity) {
                stringResource(R.string.persona_feature_custom_soul)
            } else {
                stringResource(R.string.persona_feature_global_soul)
            }
        )
        add(
            model.takeIf { it.isNotBlank() }
                ?: stringResource(R.string.persona_not_configured)
        )
        add(effortText)
        add(
            if (detail.memoryNamespace.isNullOrBlank()) {
                stringResource(R.string.persona_feature_shared_memory)
            } else {
                stringResource(R.string.persona_feature_private_memory)
            }
        )
        val allowedTools = liveToolNames(
            effectiveAllowedTools(detail.allowedTools, detail.toolsConfigured, tools),
            tools,
        )
        if (allowedTools.isNotEmpty()) {
            add(stringResource(R.string.persona_feature_tools_count, allowedTools.size))
        }
    }.distinct().take(6)
}

@Composable
private fun personaTypeTags(detail: PersonaDetail): List<String> {
    val text = "${detail.name} ${detail.systemPrompt.orEmpty()}".lowercase()
    val tags = mutableListOf<String>()
    if (listOf("翻译", "translate", "translation", "translator").any { text.contains(it) }) {
        tags.add(stringResource(R.string.persona_type_translation))
    }
    if (listOf("代码", "编程", "coding", "code", "developer", "program").any { text.contains(it) }) {
        tags.add(stringResource(R.string.persona_type_coding))
    }
    if (listOf("写作", "文案", "writing", "writer", "copy").any { text.contains(it) }) {
        tags.add(stringResource(R.string.persona_type_writing))
    }
    if (listOf("计划", "规划", "plan", "planner", "strategy").any { text.contains(it) }) {
        tags.add(stringResource(R.string.persona_type_planning))
    }
    if (listOf("研究", "搜索", "research", "analysis", "analyst").any { text.contains(it) }) {
        tags.add(stringResource(R.string.persona_type_research))
    }
    return tags.take(2)
}

@Composable
private fun SettingLine(label: String, value: String) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(
            text = value,
            style = MaterialTheme.typography.bodyMedium,
        )
    }
}

@Composable
private fun EmptyPersonaState(onCreate: () -> Unit) {
    Column(
        modifier = Modifier
            .fillMaxSize().verticalScroll(rememberScrollState())
            .padding(32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Text(
            text = stringResource(R.string.persona_empty_title),
            style = MaterialTheme.typography.titleMedium,
        )
        Spacer(Modifier.height(8.dp))
        Text(
            text = stringResource(R.string.persona_empty_desc),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Spacer(Modifier.height(16.dp))
        ClawSeedButton(onClick = onCreate) {
            Icon(Icons.Default.Add, contentDescription = null)
            Spacer(Modifier.width(8.dp))
            Text(stringResource(R.string.persona_create))
        }
    }
}

@Composable
private fun PersonaAppearanceSection(
    draft: PersonaDraft,
    onDraftChange: (PersonaDraft) -> Unit,
) {
    val context = LocalContext.current
    val avatarPicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            val storedAvatar = PersonaAvatarStorage.saveAvatar(context, draft.name, uri)
            if (storedAvatar != null) {
                onDraftChange(draft.copy(avatar = storedAvatar))
            }
        }
    }

    PersonaSection(title = stringResource(R.string.persona_appearance_section)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            val chooseImage = stringResource(R.string.persona_avatar_choose)
            ClawSeedIconButton(
                onClick = { avatarPicker.launch(arrayOf("image/*")) },
                modifier = Modifier.semantics { contentDescription = chooseImage },
            ) {
                PersonaDot(
                    draft.name.ifBlank { stringResource(R.string.persona_default) },
                    Modifier.size(42.dp),
                    showInitial = true,
                    avatar = draft.avatar,
                    color = draft.color,
                )
            }
            Spacer(Modifier.width(12.dp))
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    text = stringResource(R.string.persona_avatar_label),
                    style = MaterialTheme.typography.bodyMedium,
                )
                Text(
                    text = stringResource(R.string.persona_avatar_desc),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        if (draft.avatar.isNotBlank()) {
            ClawSeedOutlinedButton(onClick = { onDraftChange(draft.copy(avatar = "", color = "")) }) {
                Text(stringResource(R.string.persona_avatar_clear))
            }
        }
    }
}

internal fun effectiveEffort(override: String?, legacy: Boolean?, provider: ProviderInfo?): String =
    override ?: legacy?.let { if (it) "medium" else "none" } ?: provider?.reasoningEffort ?: "auto"

internal fun inheritedVision(provider: ProviderInfo?, model: String): String =
    if (provider?.model == model) provider.vision else "auto"

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PersonaEditor(
    draft: PersonaDraft,
    needsSave: Boolean,
    tools: List<ToolInfo>,
    skills: List<SkillInfo>,
    availableModels: List<String>,
    availableProviders: List<dev.clawseed.sdk.core.model.ProviderInfo>,
    isFetchingModels: Boolean,
    isSaving: Boolean,
    onFetchModels: () -> Unit,
    onDraftChange: (PersonaDraft) -> Unit,
    onSave: () -> Unit,
    onChoice: ((PersonaDraft) -> PersonaDraft) -> Unit,
) {
    var soulExpanded by remember { mutableStateOf(false) }
    var toolsExpanded by remember { mutableStateOf(false) }
    var skillsExpanded by remember { mutableStateOf(false) }

    LazyColumn(
        modifier = Modifier.fillMaxSize().imePadding(),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item {
            ClawSeedTextField(
                value = if (draft.originalName == "default") {
                    stringResource(R.string.persona_default_desc)
                } else {
                    draft.name
                },
                onValueChange = { onDraftChange(draft.copy(name = it)) },
                modifier = Modifier.fillMaxWidth(),
                singleLine = true,
                enabled = draft.originalName != "default",
                label = { Text(stringResource(R.string.persona_name_label)) },
            )
        }
        item {
            PersonaAppearanceSection(
                draft = draft,
                onDraftChange = { updated -> onChoice { it.copy(avatar = updated.avatar, color = updated.color) } },
            )
        }
        item {
            CollapsiblePersonaSection(
                title = stringResource(R.string.persona_soul_section),
                subtitle = if (draft.systemPrompt.isBlank()) {
                    stringResource(R.string.persona_soul_not_set_short)
                } else {
                    stringResource(R.string.persona_soul_customized)
                },
                expanded = soulExpanded,
                onToggle = { soulExpanded = !soulExpanded },
            ) {
                ClawSeedTextField(
                    value = draft.systemPrompt,
                    onValueChange = { onDraftChange(draft.copy(systemPrompt = it)) },
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 220.dp),
                    textStyle = MaterialTheme.typography.bodySmall,
                    label = { Text(stringResource(R.string.persona_soul_label)) },
                    placeholder = { Text(stringResource(R.string.persona_soul_placeholder)) },
                )
            }
        }
        item {
            PersonaSection(title = stringResource(R.string.persona_llm_section)) {
                val profile = availableProviders.firstOrNull { it.id == draft.provider }
                ProviderModelSelector(
                    providerId = draft.provider, modelName = draft.model,
                    availableProviders = availableProviders, availableModels = availableModels,
                    isFetchingModels = isFetchingModels, onFetchModels = onFetchModels,
                    onProvider = { provider ->
                        val nextModel = provider.model ?: provider.models.firstOrNull().orEmpty()
                        onChoice {
                            it.copy(
                                provider = provider.id,
                                model = nextModel,
                                reasoningEffort = it.reasoningEffort?.let { value ->
                                    normalizeReasoningEffort(nextModel, value, provider.wireApi)
                                },
                            )
                        }
                    },
                    onModelEdit = { model ->
                        onDraftChange(
                            draft.copy(
                                model = model,
                                reasoningEffort = draft.reasoningEffort?.let { value ->
                                    normalizeReasoningEffort(model, value, profile?.wireApi)
                                },
                            ),
                        )
                    },
                    onModelSelect = { model ->
                        onChoice {
                            it.copy(
                                model = model,
                                reasoningEffort = it.reasoningEffort?.let { value ->
                                    normalizeReasoningEffort(model, value, profile?.wireApi)
                                },
                            )
                        }
                    },
                )
                dev.clawseed.demo.ui.components.VisionModeSelector(
                    value = draft.vision ?: inheritedVision(profile, draft.model),
                    onChange = { value -> onChoice { it.copy(vision = value) } },
                )
                if (draft.vision != null) {
                    androidx.compose.material3.TextButton(onClick = { onChoice { it.copy(vision = null) } }) {
                        Text(stringResource(R.string.persona_reset_model_setting))
                    }
                }
                if (profile?.reasoningLevels?.isEmpty() != true) {
                    ModelReasoningSelector(
                        model = draft.model,
                        value = effectiveEffort(draft.reasoningEffort, draft.thinkingEnabled, profile),
                        onChange = { value -> onChoice { it.copy(reasoningEffort = value, thinkingEnabled = null) } },
                        protocol = profile?.wireApi,
                    )
                }
                if (draft.reasoningEffort != null || draft.thinkingEnabled != null) {
                    androidx.compose.material3.TextButton(onClick = { onChoice { it.copy(reasoningEffort = null, thinkingEnabled = null) } }) {
                        Text(stringResource(R.string.persona_reset_model_setting))
                    }
                }
                val iterationsTitle = stringResource(R.string.persona_iterations_label)
                val inheritedIterations = draft.inheritedMaxToolIterations
                val currentIterations = draft.maxToolIterations.toIntOrNull() ?: inheritedIterations
                val iterationOptions = iterationPresets(currentIterations, inheritedIterations)
                val selectedIndex = iterationOptions.indexOf(currentIterations).coerceAtLeast(0)
                var sliderIndex by remember(iterationOptions, selectedIndex) {
                    mutableFloatStateOf(selectedIndex.toFloat())
                }
                val sliderValue = iterationOptions[
                    sliderIndex.roundToInt().coerceIn(iterationOptions.indices)
                ]
                Column(Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(iterationsTitle)
                        Text(sliderValue.toString(), style = MaterialTheme.typography.labelLarge)
                    }
                    Slider(
                        value = sliderIndex,
                        onValueChange = { sliderIndex = it },
                        onValueChangeFinished = {
                            val selected = iterationOptions[
                                sliderIndex.roundToInt().coerceIn(iterationOptions.indices)
                            ]
                            if (selected != currentIterations) {
                                onChoice {
                                    it.copy(
                                        maxToolIterations = maxToolIterationsSelection(
                                            selected,
                                            it.inheritedMaxToolIterations,
                                        ),
                                    )
                                }
                            }
                        },
                        valueRange = 0f..iterationOptions.lastIndex.toFloat(),
                        steps = (iterationOptions.size - 2).coerceAtLeast(0),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        iterationOptions.forEach { option ->
                            Text(
                                option.toString(),
                                style = MaterialTheme.typography.labelSmall,
                                color = if (option == sliderValue) {
                                    MaterialTheme.colorScheme.primary
                                } else {
                                    MaterialTheme.colorScheme.onSurfaceVariant
                                },
                            )
                        }
                    }
                    Text(
                        stringResource(R.string.persona_iterations_desc),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
        item {
            PersonaSection(title = stringResource(R.string.persona_memory_section)) {
                ClawSeedSegmentedPill(
                    options = listOf(stringResource(R.string.persona_memory_shared), stringResource(R.string.persona_memory_isolated)),
                    selectedIndex = if (draft.memoryMode == "isolated") 1 else 0,
                    onSelect = { index -> onChoice { it.copy(memoryMode = if (index == 1) "isolated" else "shared") } },
                    modifier = Modifier.fillMaxWidth(),
                )
                Text(stringResource(R.string.persona_isolated_memory_desc), style = MaterialTheme.typography.bodySmall)
            }
        }
        item {
            CollapsiblePersonaSection(
                title = stringResource(R.string.persona_tools_section),
                subtitle = stringResource(
                    R.string.persona_tools_summary,
                    liveToolNames(draft.allowedTools, tools).size,
                    tools.size,
                ),
                expanded = toolsExpanded,
                onToggle = { toolsExpanded = !toolsExpanded },
            ) {
                ToolSelector(
                    tools = tools,
                    allowed = draft.allowedTools,
                    onToggle = { tool ->
                        onChoice { it.copy(allowedTools = it.allowedTools.toggle(tool)) }
                    },
                    onToggleMany = { names, enabled ->
                        onChoice {
                            val updated = if (enabled) {
                                it.allowedTools + names
                            } else {
                                it.allowedTools - names.toSet()
                            }
                            it.copy(allowedTools = updated)
                        }
                    },
                )
            }
        }
        item {
            CollapsiblePersonaSection(
                title = stringResource(R.string.persona_skills_section),
                subtitle = stringResource(
                    R.string.persona_skills_summary,
                    skills.count { it.name !in draft.deniedSkills },
                    skills.size,
                ),
                expanded = skillsExpanded,
                onToggle = { skillsExpanded = !skillsExpanded },
            ) {
                SkillSelector(
                    skills = skills,
                    denied = draft.deniedSkills,
                    onToggle = { skill ->
                        onChoice { it.copy(deniedSkills = it.deniedSkills.toggle(skill)) }
                    },
                )
            }
        }
        if (needsSave) {
            item {
                Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
                    ClawSeedOutlinedButton(onClick = onSave, enabled = !isSaving, loading = isSaving) {
                        Text(stringResource(if (draft.originalName == null) R.string.persona_create else R.string.suggestion_save))
                    }
                }
            }
        }
    }
}

@Composable
private fun personaDisplayName(name: String): String =
    if (name == "default") stringResource(R.string.persona_default_desc) else name

@Composable
private fun CollapsiblePersonaSection(
    title: String,
    subtitle: String,
    expanded: Boolean,
    onToggle: () -> Unit,
    content: @Composable ColumnScope.() -> Unit,
) {
    dev.clawseed.demo.ui.components.ClawSeedExpandableSection(title, expanded, onToggle, subtitle) {
        SettingsGroup(Modifier.fillMaxWidth()) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp), content = content)
        }
    }
}

@Composable
private fun PersonaSection(title: String, content: @Composable ColumnScope.() -> Unit) {
    SettingsGroup(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(title, style = MaterialTheme.typography.titleSmall)
            content()
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ToolSelector(
    tools: List<ToolInfo>,
    allowed: Set<String>,
    onToggle: (String) -> Unit,
    onToggleMany: (List<String>, Boolean) -> Unit,
) {
    if (tools.isEmpty()) {
        Text(
            stringResource(R.string.persona_tools_empty),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        return
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        tools.groupBySource().forEach { (group, members) ->
            var expanded by rememberSaveable(group) { mutableStateOf(false) }
            ClawSeedSectionHeader(
                title = stringResource(group.labelRes),
                subtitle = stringResource(R.string.settings_tool_group_count, members.size),
                expanded = expanded,
                onToggle = { expanded = !expanded },
            )
            if (expanded) {
                if (group == ToolSourceGroup.MCP) {
                    members
                        .groupBy { it.source?.takeIf(String::isNotBlank) ?: "MCP" }
                        .toSortedMap()
                        .forEach { (server, serverTools) ->
                            var serverToolsExpanded by rememberSaveable(server) {
                                mutableStateOf(false)
                            }
                            val enabledCount = serverTools.count { it.name in allowed }
                            dev.clawseed.demo.ui.components.ClawSeedCard(
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Column(
                                    modifier = Modifier.padding(12.dp),
                                    verticalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    dev.clawseed.demo.ui.components.SettingsSwitchRow(
                                        title = server,
                                        subtitle = stringResource(
                                            R.string.persona_tools_mcp_server_summary,
                                            enabledCount,
                                            serverTools.size,
                                        ),
                                        checked = serverTools.isNotEmpty() && enabledCount == serverTools.size,
                                        onCheckedChange = { enabled ->
                                            onToggleMany(serverTools.map { it.name }, enabled)
                                        },
                                    )
                                    ClawSeedTextButton(
                                        onClick = { serverToolsExpanded = !serverToolsExpanded },
                                    ) {
                                        Text(
                                            if (serverToolsExpanded) {
                                                stringResource(R.string.settings_mcp_hide_tools)
                                            } else {
                                                stringResource(
                                                    R.string.settings_mcp_show_tools,
                                                    serverTools.size,
                                                )
                                            }
                                        )
                                    }
                                    if (serverToolsExpanded) {
                                        serverTools.forEach { tool ->
                                            PersonaToolCard(
                                                tool = tool,
                                                enabled = tool.name in allowed,
                                                onToggle = { onToggle(tool.name) },
                                            )
                                        }
                                    }
                                }
                            }
                        }
                } else {
                    members.forEach { tool ->
                        PersonaToolCard(
                            tool = tool,
                            enabled = tool.name in allowed,
                            onToggle = { onToggle(tool.name) },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun PersonaToolCard(
    tool: ToolInfo,
    enabled: Boolean,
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
            dev.clawseed.demo.ui.components.SettingsSwitchRow(
                title = tool.name,
                subtitle = tool.source,
                checked = enabled, onCheckedChange = onToggle,
            )
            if (tool.description.isNotBlank()) {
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
}

@Composable
private fun SkillSelector(
    skills: List<SkillInfo>,
    denied: Set<String>,
    onToggle: (String) -> Unit,
) {
    if (skills.isEmpty()) {
        Text(
            stringResource(R.string.persona_skills_empty),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        return
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        skills.forEach { skill ->
            PersonaSkillCard(
                skill = skill,
                enabled = !denied.contains(skill.name),
                onToggle = { onToggle(skill.name) },
            )
        }
    }
}

@Composable
private fun PersonaSkillCard(
    skill: SkillInfo,
    enabled: Boolean,
    onToggle: (Boolean) -> Unit,
) {
    SettingsGroup(modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp)) {
            dev.clawseed.demo.ui.components.SettingsSwitchRow(
                title = skill.name,
                checked = enabled,
                onCheckedChange = onToggle,
            )
            if (skill.description.isNotBlank()) {
                Text(
                    skill.description,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

fun personaSummary(persona: PersonaInfo, tools: List<ToolInfo> = emptyList()): String {
    val parts = mutableListOf<String>()
    if (persona.hasIdentity || persona.hasSystemPrompt) parts.add("Soul")
    persona.model?.takeIf { it.isNotBlank() }?.let { parts.add("model $it") }
    persona.reasoningEffort?.let { parts.add("reasoning $it") }
    persona.maxToolIterations?.let { parts.add("iterations $it") }
    if (persona.memoryNamespace != null) parts.add("isolated memory")
    val allowed = liveToolNames(
        effectiveAllowedTools(persona.allowedTools, persona.toolsConfigured, tools),
        tools,
    )
    val denied = liveToolNames(persona.deniedTools, tools)
    if (allowed.isNotEmpty()) parts.add("allowed ${allowed.size} tools")
    if (denied.isNotEmpty()) parts.add("blocked ${denied.size} tools")
    return parts.ifEmpty { listOf("Persona") }.joinToString(" · ")
}

fun personaSummary(persona: dev.clawseed.sdk.core.model.PersonaDetail, tools: List<ToolInfo> = emptyList()): String {
    val parts = mutableListOf<String>()
    if (persona.hasIdentity || persona.hasSystemPrompt) parts.add("Soul")
    persona.model?.takeIf { it.isNotBlank() }?.let { parts.add("model: $it") }
    persona.reasoningEffort?.let { parts.add("reasoning: $it") }
    persona.maxToolIterations?.let { parts.add("iterations: $it") }
    if (persona.memoryNamespace != null) parts.add("isolated memory: ${persona.memoryNamespace}")
    val allowed = liveToolNames(
        effectiveAllowedTools(persona.allowedTools, persona.toolsConfigured, tools),
        tools,
    )
    val denied = liveToolNames(persona.deniedTools, tools)
    if (allowed.isNotEmpty()) parts.add("allowed: ${allowed.joinToString(", ")}")
    if (denied.isNotEmpty()) parts.add("blocked: ${denied.joinToString(", ")}")
    return parts.ifEmpty { listOf("Persona") }.joinToString("\n")
}

private fun PersonaDetail.toInfo(): PersonaInfo =
    PersonaInfo(
        name = name,
        isPersona = isPersona,
        hasIdentity = hasIdentity,
        hasSystemPrompt = hasSystemPrompt,
        memoryNamespace = memoryNamespace,
        provider = provider,
        allowedTools = allowedTools,
        toolsConfigured = toolsConfigured,
        deniedTools = deniedTools,
        deniedSkills = deniedSkills,
        model = model,
        thinkingEnabled = thinkingEnabled,
        reasoningEffort = reasoningEffort,
        maxToolIterations = maxToolIterations,
        inheritedMaxToolIterations = inheritedMaxToolIterations,
        vision = vision,
        avatar = avatar,
        color = color,
    )

private fun Set<String>.toggle(value: String): Set<String> =
    if (contains(value)) this - value else this + value
