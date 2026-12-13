package dev.clawseed.demo.ui.settings

import androidx.activity.compose.BackHandler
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
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.components.ClawSeedCard
import dev.clawseed.demo.ui.components.ClawSeedIconButton
import dev.clawseed.demo.ui.components.ClawSeedOutlinedButton
import dev.clawseed.demo.ui.components.ClawSeedSectionHeader
import dev.clawseed.demo.ui.components.ClawSeedTextField
import dev.clawseed.demo.ui.components.ClawSeedBarIconButton
import dev.clawseed.demo.ui.components.ClawSeedPageBar
import dev.clawseed.demo.ui.components.ClawSeedPageTitle
import dev.clawseed.demo.ui.components.pageScrollOffsetPx
import dev.clawseed.demo.ui.components.SettingsGroup
import dev.clawseed.sdk.core.model.SkillInfo
import dev.clawseed.sdk.core.model.ToolInfo
import dev.clawseed.sdk.core.model.PluginInfo
import androidx.compose.ui.res.stringResource

@Composable
fun SkillManagementScreen(onBack: () -> Unit) {
    val viewModel: SettingsViewModel = viewModel()
    val state by viewModel.uiState.collectAsState()
    val snackbarHostState = remember { SnackbarHostState() }
    // Skills bundled in APK assets are re-seeded by the client on every gateway
    // start, so they are protected from deletion just like gateway built-ins.
    val context = LocalContext.current
    val bundledSkillNames = remember(context) {
        runCatching { context.assets.list("skills")?.toSet().orEmpty() }.getOrDefault(emptySet())
    }

    LaunchedEffect(state.error) {
        state.error?.let { snackbarHostState.showSnackbar(it); viewModel.clearError() }
    }
    LaunchedEffect(state.successMessage) {
        state.successMessage?.let { snackbarHostState.showSnackbar(it); viewModel.clearSuccess() }
    }
    BackHandler(enabled = state.editingSkill != null) { viewModel.closeSkillEditor() }

    val skillsListState = rememberLazyListState()
    Scaffold(
        containerColor = androidx.compose.ui.graphics.Color.Transparent,
        topBar = {
            ClawSeedPageBar(
                title = stringResource(R.string.settings_skill_management),
                scrollOffsetPx = { skillsListState.pageScrollOffsetPx() },
                onBack = { if (state.editingSkill != null) viewModel.closeSkillEditor() else onBack() },
                actions = {
                    ClawSeedBarIconButton(
                        onClick = viewModel::refreshSkills,
                        contentDescription = stringResource(R.string.settings_refresh_skills),
                        enabled = !state.isRefreshingSkills,
                    ) {
                        if (state.isRefreshingSkills) {
                            CircularProgressIndicator(modifier = Modifier.size(18.dp))
                        } else {
                            Icon(Icons.Default.Refresh, contentDescription = null)
                        }
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbarHostState) },
    ) { padding ->
        if (state.editingSkill != null) {
            val skill = state.editingSkill!!
            SkillContentEditor(
                modifier = Modifier.fillMaxSize().padding(padding).padding(16.dp),
                skill = skill,
                content = state.skillContent,
                loading = state.isLoadingSkill,
                saving = state.isSavingSkill,
                onChange = viewModel::updateSkillContent,
                onSave = viewModel::saveSkill,
                onClose = viewModel::closeSkillEditor,
            )
        } else {
            LazyColumn(
                state = skillsListState,
                modifier = Modifier.fillMaxSize().padding(padding).padding(horizontal = 16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                item {
                    ClawSeedPageTitle(
                        stringResource(R.string.settings_skill_management),
                        scrollOffsetPx = { skillsListState.pageScrollOffsetPx() },
                    )
                }
                item {
                    Text(
                        stringResource(R.string.settings_skill_management_desc, state.skills.size),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(vertical = 8.dp),
                    )
                }
                item {
                    Text(
                        stringResource(R.string.settings_persona_gating_hint),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                items(state.skills, key = { it.name }) { skill ->
                    SkillManagementCard(
                        skill = skill,
                        canDelete = !skill.builtin && skill.name !in bundledSkillNames,
                        onEdit = { viewModel.editSkill(skill) },
                        onDelete = { viewModel.deleteSkill(skill.name) },
                    )
                }
            }
        }
    }
}

@Composable
private fun SkillManagementCard(skill: SkillInfo, canDelete: Boolean, onEdit: () -> Unit, onDelete: () -> Unit) {
    var confirmDelete by remember { mutableStateOf(false) }
    ClawSeedCard(modifier = Modifier.fillMaxWidth(), onClick = onEdit) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Column(modifier = Modifier.weight(1f)) {
                    ManagementCardHeader(
                        title = if (skill.version.isBlank()) skill.name else "${skill.name}  v${skill.version}",
                        subtitle = stringResource(R.string.settings_skill_edit_hint),
                    )
                }
                if (canDelete) {
                    ClawSeedIconButton(onClick = { confirmDelete = true }) {
                        Icon(
                            Icons.Default.Delete,
                            contentDescription = stringResource(R.string.settings_skill_delete),
                            tint = MaterialTheme.colorScheme.error,
                        )
                    }
                }
            }
            if (skill.description.isNotBlank()) {
                Text(skill.description, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
            if (skill.triggers.isNotEmpty()) {
                Text(skill.triggers.joinToString(" · "), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.primary, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
    }
    if (confirmDelete) {
        AlertDialog(
            onDismissRequest = { confirmDelete = false },
            title = { Text(stringResource(R.string.settings_skill_delete_title)) },
            text = { Text(stringResource(R.string.settings_skill_delete_message, skill.name)) },
            confirmButton = {
                TextButton(onClick = { confirmDelete = false; onDelete() }) {
                    Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmDelete = false }) {
                    Text(stringResource(R.string.common_cancel))
                }
            },
        )
    }
}

@Composable
private fun SkillContentEditor(
    modifier: Modifier,
    skill: SkillInfo,
    content: String?,
    loading: Boolean,
    saving: Boolean,
    onChange: (String) -> Unit,
    onSave: () -> Unit,
    onClose: () -> Unit,
) {
    Column(modifier = modifier, verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
            Column(modifier = Modifier.weight(1f)) {
                Text(skill.name, style = MaterialTheme.typography.titleMedium)
                Text(skill.description, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            ClawSeedIconButton(onClick = onClose) {
                Icon(Icons.Default.Close, contentDescription = stringResource(R.string.common_close))
            }
        }
        if (loading) {
            Box(modifier = Modifier.fillMaxWidth().weight(1f), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
        } else {
            ClawSeedTextField(
                value = content.orEmpty(),
                onValueChange = onChange,
                modifier = Modifier.fillMaxWidth().weight(1f),
                textStyle = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                label = { Text("SKILL.md") },
            )
            ClawSeedOutlinedButton(onClick = onSave, enabled = !saving, modifier = Modifier.fillMaxWidth()) {
                if (saving) CircularProgressIndicator(modifier = Modifier.size(18.dp))
                else Text(stringResource(R.string.settings_save_skill))
            }
        }
    }
}

@Composable
fun ToolManagementScreen(onBack: () -> Unit) {
    val viewModel: SettingsViewModel = viewModel()
    val state by viewModel.uiState.collectAsState()
    val snackbarHostState = remember { SnackbarHostState() }
    var expandedGroups by remember { mutableStateOf(emptySet<ToolSourceGroup>()) }
    LaunchedEffect(state.error) {
        state.error?.let { snackbarHostState.showSnackbar(it); viewModel.clearError() }
    }
    val toolsListState = rememberLazyListState()
    Scaffold(
        containerColor = androidx.compose.ui.graphics.Color.Transparent,
        topBar = {
            ClawSeedPageBar(
                title = stringResource(R.string.settings_tool_management),
                scrollOffsetPx = { toolsListState.pageScrollOffsetPx() },
                onBack = onBack,
                actions = {
                    ClawSeedBarIconButton(
                        onClick = viewModel::loadAll,
                        contentDescription = stringResource(R.string.common_refresh),
                    ) {
                        Icon(Icons.Default.Refresh, contentDescription = null)
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbarHostState) },
    ) { padding ->
        val groups = state.nonPluginTools.groupBySource()
        LazyColumn(
            state = toolsListState,
            modifier = Modifier.fillMaxSize().padding(padding).padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            item {
                ClawSeedPageTitle(
                    stringResource(R.string.settings_tool_management),
                    scrollOffsetPx = { toolsListState.pageScrollOffsetPx() },
                )
            }
            item {
                Text(
                    stringResource(R.string.settings_persona_gating_hint),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (state.plugins.isNotEmpty()) {
                item(key = "plugin-manifests-header") {
                    ClawSeedSectionHeader(
                        title = stringResource(ToolSourceGroup.PLUGIN.labelRes),
                        expanded = ToolSourceGroup.PLUGIN in expandedGroups,
                        onToggle = {
                            expandedGroups = if (ToolSourceGroup.PLUGIN in expandedGroups) {
                                expandedGroups - ToolSourceGroup.PLUGIN
                            } else {
                                expandedGroups + ToolSourceGroup.PLUGIN
                            }
                        },
                        subtitle = stringResource(R.string.settings_plugin_count, state.plugins.size),
                    )
                }
                if (ToolSourceGroup.PLUGIN in expandedGroups) {
                    items(state.plugins, key = { "plugin:${it.pluginId}" }) { plugin ->
                        PluginManagementCard(
                            plugin = plugin,
                            onDelete = { viewModel.deletePlugin(plugin.pluginId) },
                        )
                    }
                }
            }
            groups.forEach { (group, tools) ->
                item(key = "header:$group") {
                    ClawSeedSectionHeader(
                        title = stringResource(group.labelRes),
                        expanded = group in expandedGroups,
                        onToggle = {
                            expandedGroups = if (group in expandedGroups) expandedGroups - group else expandedGroups + group
                        },
                        subtitle = stringResource(R.string.settings_tool_group_count, tools.size),
                    )
                }
                if (group in expandedGroups) {
                    items(tools, key = { "tool:$group:${it.name}" }) { tool ->
                        ToolManagementCard(tool = tool)
                    }
                }
            }
        }
    }
}

@Composable
private fun PluginManagementCard(
    plugin: PluginInfo,
    onDelete: () -> Unit,
) {
    var confirmDelete by remember { mutableStateOf(false) }
    ClawSeedCard(modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Column(modifier = Modifier.weight(1f)) {
                    ManagementCardHeader(
                        title = plugin.name?.takeIf { it.isNotBlank() } ?: plugin.pluginId,
                        subtitle = listOfNotNull(
                            plugin.language?.takeIf { it.isNotBlank() },
                            plugin.version?.takeIf { it.isNotBlank() }?.let { "v$it" },
                            plugin.status,
                        ).joinToString(" · "),
                    )
                }
                ClawSeedIconButton(onClick = { confirmDelete = true }) {
                    Icon(
                        Icons.Default.Delete,
                        contentDescription = stringResource(R.string.settings_plugin_delete),
                        tint = MaterialTheme.colorScheme.error,
                    )
                }
            }
            plugin.description?.takeIf { it.isNotBlank() }?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            plugin.validationError?.takeIf { it.isNotBlank() }?.let {
                Text(it, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.error, maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
        }
    }
    if (confirmDelete) {
        AlertDialog(
            onDismissRequest = { confirmDelete = false },
            title = { Text(stringResource(R.string.settings_plugin_delete_title)) },
            text = { Text(stringResource(R.string.settings_plugin_delete_message, plugin.pluginId)) },
            confirmButton = {
                TextButton(onClick = { confirmDelete = false; onDelete() }) {
                    Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmDelete = false }) {
                    Text(stringResource(R.string.common_cancel))
                }
            },
        )
    }
}

@Composable
private fun ToolManagementCard(tool: ToolInfo) {
    ClawSeedCard(modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            ManagementCardHeader(title = tool.name, subtitle = toolSourceLabel(tool))
            if (tool.description.isNotBlank()) {
                Text(tool.description, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
private fun ManagementCardHeader(title: String, subtitle: String?) {
    Column {
        Text(title, style = MaterialTheme.typography.titleMedium)
        if (!subtitle.isNullOrBlank()) {
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

private fun toolSourceLabel(tool: ToolInfo): String = when (tool.sourceType) {
    "remote" -> "Remote${tool.source?.let { " · $it" }.orEmpty()}"
    "mcp" -> "MCP${tool.source?.let { " · $it" }.orEmpty()}"
    else -> "Built-in"
}
