package dev.clawseed.demo.ui.profile

import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.draw.rotate
import dev.clawseed.sdk.core.model.MemoryEntry
import androidx.activity.compose.BackHandler
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import dev.clawseed.demo.ui.components.ClawSeedButton
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.components.ClawSeedTextField
import dev.clawseed.demo.ui.components.ClawSeedSegmentedPill
import dev.clawseed.demo.ui.components.ClawSeedChoiceChip
import dev.clawseed.demo.ui.components.ClawSeedIconButton
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.foundation.shape.CircleShape
import dev.clawseed.demo.ui.components.ClawSeedBarIconButton
import dev.clawseed.demo.ui.components.ClawSeedPageBar
import dev.clawseed.demo.ui.components.GlassContainer
import dev.clawseed.demo.ui.components.GlassLevel
import dev.clawseed.demo.ui.components.ClawSeedAddAction
import dev.clawseed.demo.ui.components.ClawSeedFloatingIconButton
import dev.clawseed.demo.ui.components.ClawSeedCheckbox
import dev.clawseed.demo.ui.components.ClawSeedTab
import dev.clawseed.demo.ui.components.ClawSeedTabRow
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import androidx.compose.foundation.clickable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.ui.semantics.Role
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.clawseed.demo.R
import androidx.compose.material.icons.filled.Settings
import androidx.compose.runtime.saveable.rememberSaveable
import dev.clawseed.demo.ui.settings.MemorySettingsDialog
import dev.clawseed.sdk.core.model.ProfileCategory
import dev.clawseed.sdk.core.model.ProfileStatus
import dev.clawseed.sdk.core.model.UserProfileItem
import dev.clawseed.sdk.core.model.KnowledgeEntity
import kotlin.math.roundToInt

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MemoryManagementScreen(
    onBack: () -> Unit,
    viewModel: UserProfileViewModel = viewModel(),
) {
    val uiState by viewModel.uiState.collectAsState()
    var settingsOpen by rememberSaveable { mutableStateOf(false) }
    val activity = checkNotNull(androidx.activity.compose.LocalActivity.current as? androidx.activity.ComponentActivity)
    val settings: dev.clawseed.demo.ui.settings.SettingsViewModel = viewModel(viewModelStoreOwner = activity, key = "memory-settings")
    val memorySettings by settings.uiState.collectAsState()
    LaunchedEffect(Unit) { if (!memorySettings.isLoading && !memorySettings.preparingEmbedding) settings.loadAll() }
    if (settingsOpen) MemorySettingsDialog(onDismiss = { settingsOpen = false }, viewModel = settings)
    val snackbarHostState = remember { SnackbarHostState() }
    var pendingDelete by remember { mutableStateOf<(() -> Unit)?>(null) }
    var deleteDescription by remember { mutableStateOf("") }
    pendingDelete?.let { action ->
        dev.clawseed.demo.ui.components.ClawSeedFormDialog(
            onDismissRequest = { pendingDelete = null },
            title = { Text(stringResource(R.string.profile_confirm_delete_title)) },
            text = { Text(deleteDescription) },
            confirmButton = {
                ClawSeedButton(onClick = { pendingDelete = null; action() }, dangerous = true) {
                    Text(stringResource(R.string.common_delete))
                }
            },
            dismissButton = { ClawSeedTextButton(onClick = { pendingDelete = null }) { Text(stringResource(R.string.common_cancel)) } },
        )
    }
    var batch by rememberSaveable(uiState.tab) { mutableStateOf(false) }
    var topMenu by remember { mutableStateOf(false) }
    var detailId by rememberSaveable { mutableStateOf<String?>(null) }
    val endBatch = { batch = false; viewModel.clearSelection() }
    BackHandler(enabled = batch, onBack = endBatch)
    var memoryDraft by rememberSaveable { mutableStateOf<String?>(null) }
    var content by rememberSaveable { mutableStateOf("") }
    val editMemory: (MemoryEntry) -> Unit = { memoryDraft = it.id; content = it.content }
    uiState.memories.firstOrNull { it.id == memoryDraft }?.let { entry ->
        dev.clawseed.demo.ui.components.ClawSeedFormDialog(
            onDismissRequest = { if (!uiState.isSaving) memoryDraft = null },
            title = { Text(stringResource(R.string.profile_edit)) },
            text = {
                ClawSeedTextField(value = content, onValueChange = { content = it },
                    label = { Text(entry.key) }, modifier = Modifier.fillMaxWidth(), minLines = 3)
            },
            confirmButton = { ClawSeedButton(enabled = content.isNotBlank() && !uiState.isSaving, onClick = {
                viewModel.updateMemory(entry, content) { memoryDraft = null }
            }) { Text(stringResource(R.string.common_save)) } },
            dismissButton = { ClawSeedTextButton(enabled = !uiState.isSaving, onClick = { memoryDraft = null }) {
                Text(stringResource(R.string.common_cancel))
            } },
        )
    }
    val clearDescription = stringResource(R.string.profile_confirm_clear, uiState.items.size)
    val selectedDescription = stringResource(R.string.profile_confirm_selected, uiState.selectedIds.size)
    val refresh: () -> Unit = {
        when (uiState.tab) {
            KnowledgeTab.MEMORY -> viewModel.loadMemories()
            KnowledgeTab.GRAPH -> viewModel.loadKnowledge()
            KnowledgeTab.ABOUT_ME -> viewModel.load()
        }
    }
    val context = androidx.compose.ui.platform.LocalContext.current
    val retry = stringResource(R.string.common_retry)
    LaunchedEffect(Unit) { viewModel.load() }
    LaunchedEffect(uiState.error) {
        uiState.error?.let {
            val result = snackbarHostState.showSnackbar(it, actionLabel = retry,
                duration = androidx.compose.material3.SnackbarDuration.Long)
            viewModel.clearError()
            if (result == androidx.compose.material3.SnackbarResult.ActionPerformed) refresh()
        }
    }
    uiState.items.firstOrNull { it.id == detailId }?.let { item ->
        dev.clawseed.demo.ui.components.ClawSeedFormDialog(
            onDismissRequest = { detailId = null },
            title = { Text(item.category.label()) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(UserProfileValueCodec.display(item.value), style = MaterialTheme.typography.titleMedium)
                    Text(listOf(
                        stringResource(R.string.profile_confidence, (item.confidence * 100).roundToInt()),
                        stringResource(R.string.profile_updated, item.updatedAt.take(10))).joinToString(" · "))
                    Text(item.key, style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace)
                }
            },
            confirmButton = { ClawSeedButton(onClick = { detailId = null; viewModel.edit(item) }) {
                Text(stringResource(R.string.profile_edit))
            } },
            dismissButton = { ClawSeedTextButton(onClick = { detailId = null }) { Text(stringResource(R.string.common_close)) } },
        )
    }

    uiState.editing?.let { draft ->
        UserProfileEditorDialog(
            draft = draft,
            isSaving = uiState.isSaving,
            onChange = viewModel::updateDraft,
            onDismiss = viewModel::closeEditor,
            onSave = viewModel::save,
        )
    }

    if (uiState.knowledgeCaptureOpen) {
        dev.clawseed.demo.ui.components.ClawSeedFormDialog(
            onDismissRequest = viewModel::closeKnowledgeCapture,
            title = { Text(stringResource(R.string.knowledge_capture)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    ClawSeedTextField(
                        value = uiState.knowledgeCaptureTitle,
                        onValueChange = { viewModel.updateKnowledgeCapture(title = it) },
                        label = { Text(stringResource(R.string.knowledge_entity_title)) },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    ClawSeedTextField(
                        value = uiState.knowledgeCaptureContent,
                        onValueChange = { viewModel.updateKnowledgeCapture(content = it) },
                        label = { Text(stringResource(R.string.knowledge_evidence_content)) },
                        minLines = 3,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            },
            confirmButton = {
                ClawSeedButton(onClick = viewModel::saveKnowledgeCapture, enabled = !uiState.isSaving) {
                    Text(stringResource(R.string.common_save))
                }
            },
            dismissButton = {
                ClawSeedTextButton(onClick = viewModel::closeKnowledgeCapture) {
                    Text(stringResource(R.string.common_cancel))
                }
            },
        )
    }

    if (uiState.knowledgeDetailOpen) {
        uiState.knowledgeSelectedEntity?.let { entity ->
            KnowledgeDetailDialog(
                entity = entity,
                relations = uiState.knowledgeRelations,
                relationTargets = uiState.knowledgeEntities.filter { it.id != entity.id },
                isLoading = uiState.isLoading,
                onDismiss = viewModel::closeKnowledgeDetails,
                onCreateRelation = viewModel::openKnowledgeRelation,
            )
        }
    }

    if (uiState.knowledgeRelationOpen) {
        KnowledgeRelationDialog(
            source = uiState.knowledgeSelectedEntity,
            targets = uiState.knowledgeEntities.filter { it.id != uiState.knowledgeSelectedEntity?.id },
            selectedTargetId = uiState.knowledgeRelationTargetId,
            predicate = uiState.knowledgeRelationPredicate,
            isSaving = uiState.isSaving,
            onTargetSelected = viewModel::selectKnowledgeRelationTarget,
            onPredicateChange = viewModel::updateKnowledgeRelationPredicate,
            onDismiss = viewModel::closeKnowledgeRelation,
            onSave = viewModel::saveKnowledgeRelation,
        )
    }

    Scaffold(
        containerColor = androidx.compose.ui.graphics.Color.Transparent,
        topBar = {
            ClawSeedPageBar(
                title = stringResource(R.string.memory_management_title),
                // The search field and tabs are a fixed header, so the title
                // lives in the bar rather than scrolling with the list.
                scrollOffsetPx = { Float.MAX_VALUE },
                onBack = if (batch) endBatch else onBack,
                actions = {
                    ClawSeedBarIconButton(
                        onClick = { refresh() },
                        contentDescription = stringResource(R.string.common_refresh),
                        enabled = !uiState.isLoading && !uiState.isSaving,
                    ) {
                        Icon(Icons.Default.Refresh, contentDescription = null)
                    }
                    if (!batch) {
                        ClawSeedBarIconButton(
                            onClick = { settingsOpen = true },
                            contentDescription = stringResource(R.string.memory_settings_title),
                        ) {
                            Icon(Icons.Default.Settings, contentDescription = null)
                        }
                    }
                    // Batch actions only exist on About me with entries; the
                    // overflow would otherwise hold a single item.
                    if (!batch && uiState.tab == KnowledgeTab.ABOUT_ME && uiState.items.isNotEmpty()) {
                        GlassContainer(level = GlassLevel.Chrome, shape = CircleShape) {
                            Box {
                                ClawSeedIconButton(
                                    onClick = { topMenu = true },
                                    contentDescription = stringResource(R.string.profile_more),
                                ) {
                                    Icon(Icons.Default.MoreVert, contentDescription = null)
                                }
                                DropdownMenu(expanded = topMenu, onDismissRequest = { topMenu = false }) {
                                    DropdownMenuItem(text = { Text(stringResource(R.string.profile_manage)) },
                                        enabled = !uiState.isSaving, onClick = { topMenu = false; batch = true })
                                    DropdownMenuItem(text = { Text(stringResource(R.string.profile_clear),
                                        color = MaterialTheme.colorScheme.error) }, enabled = !uiState.isSaving,
                                        onClick = {
                                            topMenu = false; deleteDescription = clearDescription
                                            pendingDelete = viewModel::clear
                                        })
                                }
                            }
                        }
                    }
                },
            )
        },
        floatingActionButton = {
            if (!batch && !uiState.isSaving && uiState.tab == KnowledgeTab.ABOUT_ME) {
                ClawSeedAddAction(
                    onClick = viewModel::create,
                    contentDescription = stringResource(R.string.profile_add),
                )
            }
            if (!uiState.isSaving && uiState.tab == KnowledgeTab.GRAPH) {
                ClawSeedAddAction(
                    onClick = viewModel::openKnowledgeCapture,
                    contentDescription = stringResource(R.string.knowledge_capture),
                )
            }
        },
        snackbarHost = { SnackbarHost(snackbarHostState) },
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .memoryTabSwipe(uiState.tab) { tab -> viewModel.selectTab(tab) },
        ) {
            dev.clawseed.demo.ui.settings.MemorySearchControls(memorySettings, settings, inSettings = false)
            ClawSeedTabRow(selectedTabIndex = uiState.tab.ordinal) {
                ClawSeedTab(
                    selected = uiState.tab == KnowledgeTab.ABOUT_ME,
                    onClick = { viewModel.selectTab(KnowledgeTab.ABOUT_ME) },
                    text = { Text(stringResource(R.string.knowledge_about_me)) },
                )
                ClawSeedTab(
                    selected = uiState.tab == KnowledgeTab.MEMORY,
                    onClick = { viewModel.selectTab(KnowledgeTab.MEMORY) },
                    text = { Text(stringResource(R.string.knowledge_memory)) },
                )
                ClawSeedTab(
                    selected = uiState.tab == KnowledgeTab.GRAPH,
                    onClick = { viewModel.selectTab(KnowledgeTab.GRAPH) },
                    text = { Text(stringResource(R.string.knowledge_graph)) },
                )
            }
            val select: (String) -> Unit = { id -> batch = true; viewModel.toggleSelection(id) }
            when {
                uiState.isLoading && uiState.items.isEmpty() && uiState.memories.isEmpty() -> Box(
                    modifier = Modifier.fillMaxSize(),
                    contentAlignment = Alignment.Center,
                ) { CircularProgressIndicator() }

                uiState.tab == KnowledgeTab.MEMORY -> {
                    val groups = uiState.memories.groupBy { it.namespace to it.category }
                    LazyColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = PaddingValues(16.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        if (groups.isEmpty()) item { Text(stringResource(R.string.memory_empty)) }
                        groups.forEach { (group, records) ->
                            val (namespace, category) = group
                            item(key = "${namespace.length}:$namespace$category") {
                                val owner = when (namespace) {
                                    "public" -> stringResource(R.string.memory_shared)
                                    else -> uiState.personaNames[namespace] ?: stringResource(R.string.persona_default)
                                }
                                val label = when (category) {
                                    "core" -> stringResource(R.string.memory_category_core)
                                    "daily" -> stringResource(R.string.memory_category_daily)
                                    "conversation" -> stringResource(R.string.memory_category_conversation)
                                    else -> category
                                }
                                MemoryGroup("$owner · $label", records.size) {
                                    records.forEach { entry ->
                                        androidx.compose.runtime.key(entry.id) {
                                            EntryRow(entry.content, batch, entry.id in uiState.selectedIds,
                                                !uiState.isSaving, { select(entry.id) }, { editMemory(entry) },
                                                { editMemory(entry) }, {
                                                    deleteDescription = context.getString(R.string.profile_delete_desc, entry.content)
                                                    pendingDelete = { viewModel.deleteMemories(listOf(entry)) }
                                                })
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                uiState.tab == KnowledgeTab.GRAPH -> KnowledgeGraphList(
                    state = uiState,
                    viewModel = viewModel,
                    modifier = Modifier.weight(1f),
                )

                else -> LazyColumn(Modifier.weight(1f).fillMaxWidth(),
                    contentPadding = PaddingValues(start = 16.dp, top = 16.dp, end = 16.dp, bottom = 90.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    items(ProfileCategory.entries.toList(), key = { it.name }) { category ->
                        val entries = uiState.items.filter { it.category == category }
                        MemoryGroup(category.label(), entries.size) {
                            entries.forEach { item ->
                                androidx.compose.runtime.key(item.id) {
                                    EntryRow(UserProfileValueCodec.display(item.value), batch, item.id in uiState.selectedIds,
                                        !uiState.isSaving, { select(item.id) }, { detailId = item.id }, { viewModel.edit(item) }, {
                                            deleteDescription = context.getString(R.string.profile_delete_desc, UserProfileValueCodec.display(item.value))
                                            pendingDelete = { viewModel.delete(item) }
                                        })
                                }
                            }
                        }
                    }
                }
            }
            if (batch) {
                Row(Modifier.fillMaxWidth().padding(12.dp), horizontalArrangement = Arrangement.End) {
                    ClawSeedTextButton(onClick = endBatch) { Text(stringResource(R.string.common_cancel)) }
                    ClawSeedButton(enabled = uiState.selectedIds.isNotEmpty() && !uiState.isSaving, dangerous = true,
                        onClick = {
                            deleteDescription = selectedDescription
                            val records = uiState.memories.filter { it.id in uiState.selectedIds }
                            val memoryTab = uiState.tab == KnowledgeTab.MEMORY
                            pendingDelete = {
                                if (memoryTab) viewModel.deleteMemories(records) else viewModel.deleteSelected()
                                batch = false
                            }
                        }) { Text(stringResource(R.string.profile_delete_selected, uiState.selectedIds.size)) }
                }
            }

            if (uiState.isSaving) {
                Box(modifier = Modifier.fillMaxWidth().padding(12.dp), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(modifier = Modifier.size(28.dp))
                }
            }
        }
    }
}

private fun Modifier.memoryTabSwipe(
    currentTab: KnowledgeTab,
    onTabSelected: (KnowledgeTab) -> Unit,
): Modifier = pointerInput(currentTab) {
    var dragDistance = 0f
    detectHorizontalDragGestures(
        onDragStart = { dragDistance = 0f },
        onDragCancel = { dragDistance = 0f },
        onDragEnd = {
            val target = when {
                dragDistance < -80f && currentTab != KnowledgeTab.GRAPH ->
                    KnowledgeTab.entries[currentTab.ordinal + 1]
                dragDistance > 80f && currentTab != KnowledgeTab.ABOUT_ME ->
                    KnowledgeTab.entries[currentTab.ordinal - 1]
                else -> null
            }
            if (target != null) onTabSelected(target)
        },
    ) { _, delta -> dragDistance += delta }
}

@Composable
private fun KnowledgeGraphList(
    state: UserProfileUiState,
    viewModel: UserProfileViewModel,
    modifier: Modifier = Modifier,
) {
    Column(modifier = modifier.fillMaxWidth().padding(horizontal = 16.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
            ClawSeedTextField(
                value = state.knowledgeQuery,
                onValueChange = viewModel::updateKnowledgeQuery,
                label = { Text(stringResource(R.string.knowledge_search)) },
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            ClawSeedButton(onClick = viewModel::searchKnowledge, enabled = !state.isLoading) {
                Text(stringResource(R.string.common_search))
            }
        }
        val stats = state.knowledgeStats
        val outbox = state.knowledgeOutbox
        Text(
            text = stringResource(
                R.string.knowledge_graph_stats,
                stats?.entities ?: 0,
                stats?.relations ?: 0,
            ),
            style = MaterialTheme.typography.bodyMedium,
            modifier = Modifier.padding(vertical = 12.dp),
        )
        Text(
            text = stringResource(
                R.string.knowledge_outbox_stats,
                outbox?.pending ?: 0,
                outbox?.failed ?: 0,
            ),
            style = MaterialTheme.typography.bodySmall,
            modifier = Modifier.padding(bottom = 8.dp),
        )
        if (state.knowledgeEntities.isEmpty()) {
            Text(stringResource(R.string.knowledge_empty), style = MaterialTheme.typography.bodyMedium)
        } else {
            LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp), contentPadding = PaddingValues(bottom = 96.dp)) {
                items(state.knowledgeEntities, key = { it.id }) { entity ->
                    Surface(
                        shape = ClawSeedShapes.Card,
                        tonalElevation = 1.dp,
                        modifier = Modifier.fillMaxWidth().clickable { viewModel.openKnowledgeDetails(entity) },
                    ) {
                        Column(modifier = Modifier.padding(14.dp)) {
                            Text(entity.title, style = MaterialTheme.typography.titleMedium)
                            Text(entity.nodeType, style = MaterialTheme.typography.labelSmall)
                            Text(entity.evidence.excerpt, maxLines = 3, overflow = TextOverflow.Ellipsis)
                            Text(entity.evidence.id, style = MaterialTheme.typography.labelSmall, fontFamily = FontFamily.Monospace)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun KnowledgeDetailDialog(
    entity: KnowledgeEntity,
    relations: List<dev.clawseed.sdk.core.model.KnowledgeRelation>,
    relationTargets: List<KnowledgeEntity>,
    isLoading: Boolean,
    onDismiss: () -> Unit,
    onCreateRelation: () -> Unit,
) {
    dev.clawseed.demo.ui.components.ClawSeedFormDialog(
        onDismissRequest = onDismiss,
        title = { Text(entity.title) },
        text = {
            Column(
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(entity.nodeType, style = MaterialTheme.typography.labelSmall)
                Text(entity.evidence.excerpt)
                Text(entity.evidence.observedAt, style = MaterialTheme.typography.labelSmall)
                Text(entity.evidence.id, style = MaterialTheme.typography.labelSmall, fontFamily = FontFamily.Monospace)
                if (isLoading) CircularProgressIndicator(modifier = Modifier.size(20.dp))
                Text(stringResource(R.string.knowledge_relations), style = MaterialTheme.typography.titleSmall)
                if (relations.isEmpty()) {
                    Text(stringResource(R.string.knowledge_no_relations), style = MaterialTheme.typography.bodySmall)
                } else {
                    relations.forEach { relation ->
                        val target = relationTargets.firstOrNull { it.id == relation.toId }
                        Text(
                            stringResource(
                                R.string.knowledge_relation_item,
                                relation.relation,
                                target?.title ?: relation.toId,
                            ),
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
            }
        },
        confirmButton = {
            ClawSeedButton(onClick = onCreateRelation, enabled = relationTargets.isNotEmpty()) {
                Text(stringResource(R.string.knowledge_add_relation))
            }
        },
        dismissButton = { ClawSeedTextButton(onClick = onDismiss) { Text(stringResource(R.string.common_close)) } },
    )
}

@Composable
private fun KnowledgeRelationDialog(
    source: KnowledgeEntity?,
    targets: List<KnowledgeEntity>,
    selectedTargetId: String?,
    predicate: String,
    isSaving: Boolean,
    onTargetSelected: (String) -> Unit,
    onPredicateChange: (String) -> Unit,
    onDismiss: () -> Unit,
    onSave: () -> Unit,
) {
    dev.clawseed.demo.ui.components.ClawSeedFormDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.knowledge_add_relation)) },
        text = {
            Column(
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                source?.let { Text(stringResource(R.string.knowledge_relation_source, it.title)) }
                ClawSeedTextField(
                    value = predicate,
                    onValueChange = onPredicateChange,
                    label = { Text(stringResource(R.string.knowledge_relation_type)) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                Text(stringResource(R.string.knowledge_relation_target), style = MaterialTheme.typography.titleSmall)
                targets.forEach { target ->
                    ClawSeedChoiceChip(
                        selected = target.id == selectedTargetId,
                        onClick = { onTargetSelected(target.id) },
                        label = { Text(target.title) },
                    )
                }
            }
        },
        confirmButton = {
            ClawSeedButton(onClick = onSave, enabled = !isSaving && selectedTargetId != null) {
                Text(stringResource(R.string.common_save))
            }
        },
        dismissButton = { ClawSeedTextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) } },
    )
}

@Composable
private fun MemoryGroup(title: String, count: Int, content: @Composable () -> Unit) {
    var expanded by rememberSaveable { mutableStateOf(false) }
    dev.clawseed.demo.ui.components.ClawSeedCard {
        Row(Modifier.fillMaxWidth().clickable(enabled = count > 0) { expanded = !expanded }.padding(16.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(title, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
            Text(stringResource(R.string.memory_entry_count, count), style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant)
            Icon(Icons.Default.ArrowDropDown, null, Modifier.size(20.dp).rotate(if (expanded) 180f else 0f))
        }
        if (expanded) content()
    }
}

@Composable
private fun EntryRow(text: String, batch: Boolean, selected: Boolean, enabled: Boolean,
    onSelect: () -> Unit, onOpen: () -> Unit, onEdit: () -> Unit, onDelete: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    androidx.compose.material3.HorizontalDivider()
    Row(Modifier.fillMaxWidth().combinedClickable(enabled = enabled, onLongClick = onSelect,
        onClick = if (batch) onSelect else onOpen).padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        if (batch) ClawSeedCheckbox(checked = selected, onCheckedChange = null, enabled = enabled)
        Text(text, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge,
            maxLines = 4, overflow = TextOverflow.Ellipsis)
        if (!batch) Box {
            ClawSeedIconButton(onClick = { menu = true }, enabled = enabled) {
                Icon(Icons.Default.MoreVert, stringResource(R.string.profile_more))
            }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                DropdownMenuItem(text = { Text(stringResource(R.string.profile_edit)) },
                    onClick = { menu = false; onEdit() })
                DropdownMenuItem(text = { Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error) },
                    onClick = { menu = false; onDelete() })
            }
        }
    }
}

@Composable
private fun UserProfileEditorDialog(
    draft: UserProfileDraft,
    isSaving: Boolean,
    onChange: ((UserProfileDraft) -> UserProfileDraft) -> Unit,
    onDismiss: () -> Unit,
    onSave: () -> Unit,
) {
    val keyValid = isUserProfileKeyValid(draft.key.trim())
    dev.clawseed.demo.ui.components.ClawSeedFormDialog(
        onDismissRequest = { if (!isSaving) onDismiss() },
        title = {
            Text(
                stringResource(
                    if (draft.originalId == null) R.string.profile_add else R.string.profile_edit,
                ),
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                ClawSeedTextField(
                    value = draft.key,
                    onValueChange = { value -> onChange { it.copy(key = value) } },
                    label = { Text(stringResource(R.string.profile_key)) },
                    readOnly = draft.originalId != null,
                    enabled = !isSaving,
                    isError = draft.key.isNotEmpty() && !keyValid,
                    supportingText = if (draft.key.isNotEmpty() && !keyValid) {
                        { Text(stringResource(R.string.profile_key_invalid)) }
                    } else {
                        null
                    },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                ClawSeedTextField(
                    value = draft.value,
                    onValueChange = { value -> onChange { it.copy(value = value) } },
                    label = { Text(stringResource(R.string.profile_value)) },
                    enabled = !isSaving,
                    minLines = 2,
                    maxLines = 6,
                    modifier = Modifier.fillMaxWidth(),
                )
                Text(stringResource(R.string.profile_category), style = MaterialTheme.typography.labelLarge)
                ClawSeedSegmentedPill(
                    options = ProfileCategory.entries.map { it.label() },
                    selectedIndex = ProfileCategory.entries.indexOf(draft.category),
                    onSelect = { index -> onChange { it.copy(category = ProfileCategory.entries[index]) } },
                    enabled = !isSaving,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = {
            ClawSeedButton(
                onClick = onSave,
                loading = isSaving,
                enabled = keyValid && !isSaving,
            ) {
                Text(stringResource(R.string.common_confirm))
            }
        },
        dismissButton = {
            ClawSeedTextButton(onClick = onDismiss, enabled = !isSaving) {
                Text(stringResource(R.string.common_cancel))
            }
        },
    )
}

@Composable
private fun ProfileCategory.label(): String = stringResource(
    when (this) {
        ProfileCategory.IDENTITY -> R.string.profile_category_identity
        ProfileCategory.PREFERENCE -> R.string.profile_category_preference
        ProfileCategory.EXPERTISE -> R.string.profile_category_expertise
        ProfileCategory.GOAL -> R.string.profile_category_goal
        ProfileCategory.CONSTRAINT -> R.string.profile_category_constraint
        ProfileCategory.ACCESSIBILITY -> R.string.profile_category_accessibility
    },
)
