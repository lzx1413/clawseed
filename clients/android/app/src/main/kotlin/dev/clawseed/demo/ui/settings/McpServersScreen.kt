package dev.clawseed.demo.ui.settings

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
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
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.components.ClawSeedBarIconButton
import dev.clawseed.demo.ui.components.ClawSeedCard
import dev.clawseed.demo.ui.components.ClawSeedIconButton
import dev.clawseed.demo.ui.components.ClawSeedOutlinedButton
import dev.clawseed.demo.ui.components.ClawSeedPageBar
import dev.clawseed.demo.ui.components.ClawSeedPageTitle
import dev.clawseed.demo.ui.components.ClawSeedSegmentedPill
import dev.clawseed.demo.ui.components.ClawSeedTextField
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.components.SettingsSwitchRow
import dev.clawseed.demo.ui.components.pageScrollOffsetPx
import dev.clawseed.sdk.core.model.McpServerInfo
import dev.clawseed.sdk.core.model.McpServerInput

private data class McpEditorState(
    val originalName: String?,
    val name: String,
    val enabled: Boolean,
    val transport: String,
    val command: String,
    val args: String,
    val cwd: String,
    val envText: String,
    val url: String,
    val headersText: String,
    val timeoutMs: String,
    val failOnStartupError: Boolean,
    val existingEnv: List<String>,
    val existingHeaders: List<String>,
) {
    companion object {
        fun create() = McpEditorState(
            originalName = null,
            name = "",
            enabled = true,
            transport = "streamable-http",
            command = "",
            args = "",
            cwd = "",
            envText = "",
            url = "",
            headersText = "",
            timeoutMs = "60000",
            failOnStartupError = false,
            existingEnv = emptyList(),
            existingHeaders = emptyList(),
        )

        fun edit(server: McpServerInfo) = McpEditorState(
            originalName = server.name,
            name = server.name,
            enabled = server.enabled,
            transport = server.transport,
            command = server.command.orEmpty(),
            args = server.args.joinToString("\n"),
            cwd = server.cwd.orEmpty(),
            envText = "",
            url = server.url.orEmpty(),
            headersText = "",
            timeoutMs = server.toolCallTimeoutMs.toString(),
            failOnStartupError = server.failOnStartupError,
            existingEnv = server.configuredEnv,
            existingHeaders = server.configuredHeaders,
        )
    }
}

@Composable
fun McpServersScreen(onBack: () -> Unit, onOpenDetail: (String) -> Unit = {}) {
    val viewModel: SettingsViewModel = viewModel()
    val state by viewModel.uiState.collectAsState()
    val snackbarHostState = remember { SnackbarHostState() }
    var editor by remember { mutableStateOf<McpEditorState?>(null) }
    var deleteTarget by remember { mutableStateOf<McpServerInfo?>(null) }
    var hasComposed by rememberSaveable { mutableStateOf(false) }
    val listState = rememberLazyListState()

    LaunchedEffect(Unit) {
        if (hasComposed) viewModel.refreshMcpServers() else hasComposed = true
    }

    LaunchedEffect(state.error) {
        state.error?.let {
            snackbarHostState.showSnackbar(it)
            viewModel.clearError()
        }
    }
    LaunchedEffect(state.successMessage) {
        state.successMessage?.let {
            snackbarHostState.showSnackbar(it)
            viewModel.clearSuccess()
        }
    }
    BackHandler(enabled = editor != null) { editor = null }

    Scaffold(
        containerColor = androidx.compose.ui.graphics.Color.Transparent,
        topBar = {
            ClawSeedPageBar(
                title = if (editor == null) {
                    stringResource(R.string.settings_mcp_servers)
                } else if (editor?.originalName == null) {
                    stringResource(R.string.settings_mcp_add)
                } else {
                    stringResource(R.string.settings_mcp_edit)
                },
                scrollOffsetPx = { if (editor == null) listState.pageScrollOffsetPx() else 0f },
                onBack = { if (editor != null) editor = null else onBack() },
                actions = {
                    if (editor == null) {
                        ClawSeedBarIconButton(
                            onClick = viewModel::refreshMcpServers,
                            contentDescription = stringResource(R.string.common_refresh),
                            enabled = !state.isMcpBusy,
                        ) {
                            if (state.isMcpBusy) {
                                CircularProgressIndicator(modifier = Modifier.size(18.dp))
                            } else {
                                Icon(Icons.Default.Refresh, contentDescription = null)
                            }
                        }
                        ClawSeedBarIconButton(
                            onClick = { editor = McpEditorState.create() },
                            contentDescription = stringResource(R.string.settings_mcp_add),
                        ) {
                            Icon(Icons.Default.Add, contentDescription = null)
                        }
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbarHostState) },
    ) { padding ->
        val currentEditor = editor
        if (currentEditor != null) {
            McpServerEditor(
                modifier = Modifier.fillMaxSize().padding(padding),
                initial = currentEditor,
                busy = state.isMcpBusy,
                onCancel = { editor = null },
                onSave = { input ->
                    viewModel.saveMcpServer(currentEditor.originalName, input)
                    editor = null
                },
            )
        } else {
            LazyColumn(
                state = listState,
                modifier = Modifier.fillMaxSize().padding(padding).padding(horizontal = 16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                item {
                    ClawSeedPageTitle(
                        stringResource(R.string.settings_mcp_servers),
                        scrollOffsetPx = { listState.pageScrollOffsetPx() },
                    )
                }
                item {
                    Text(
                        stringResource(
                            R.string.settings_mcp_servers_desc,
                            state.mcpServers.size,
                            state.mcpServers.count { it.status == "connected" },
                        ),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (!state.mcpEnabled || state.mcpServers.isEmpty()) {
                    item {
                        Text(
                            stringResource(
                                if (!state.mcpEnabled) R.string.settings_mcp_disabled_hint
                                else R.string.settings_mcp_empty
                            ),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                items(state.mcpServers, key = { it.name }) { server ->
                    McpServerCard(
                        server = server,
                        busy = state.isMcpBusy,
                        onToggle = { enabled ->
                            viewModel.saveMcpServer(server.name, McpServerInput(enabled = enabled))
                        },
                        onToggleTool = { toolName, enabled ->
                            viewModel.toggleMcpTool(server.name, toolName, enabled)
                        },
                        onDetails = { onOpenDetail(server.name) },
                        onEdit = { editor = McpEditorState.edit(server) },
                        onReconnect = { viewModel.reconnectMcpServer(server.name) },
                        onDelete = { deleteTarget = server },
                    )
                }
                item {
                    Spacer(modifier = Modifier.height(4.dp))
                    ClawSeedOutlinedButton(
                        onClick = { editor = McpEditorState.create() },
                        enabled = !state.isMcpBusy,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Icon(Icons.Default.Add, contentDescription = null, modifier = Modifier.size(18.dp))
                        Spacer(modifier = Modifier.size(8.dp))
                        Text(stringResource(R.string.settings_mcp_add))
                    }
                    Spacer(modifier = Modifier.height(16.dp))
                }
            }
        }
    }

    deleteTarget?.let { target ->
        AlertDialog(
            onDismissRequest = { deleteTarget = null },
            title = { Text(stringResource(R.string.settings_mcp_delete_title)) },
            text = { Text(stringResource(R.string.settings_mcp_delete_message, target.name)) },
            confirmButton = {
                TextButton(onClick = {
                    deleteTarget = null
                    viewModel.deleteMcpServer(target.name)
                }) {
                    Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = {
                TextButton(onClick = { deleteTarget = null }) {
                    Text(stringResource(R.string.common_cancel))
                }
            },
        )
    }
}

@Composable
private fun McpServerCard(
    server: McpServerInfo,
    busy: Boolean,
    onToggle: (Boolean) -> Unit,
    onToggleTool: (String, Boolean) -> Unit,
    onDetails: () -> Unit,
    onEdit: () -> Unit,
    onReconnect: () -> Unit,
    onDelete: () -> Unit,
) {
    var showTools by remember(server.name) { mutableStateOf(false) }
    ClawSeedCard(modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            SettingsSwitchRow(
                title = server.name,
                subtitle = "${mcpTransportLabel(server.transport)} · ${mcpStatusLabel(server.status)}",
                checked = server.enabled,
                onCheckedChange = onToggle,
                enabled = !busy,
            )
            val toolCount = stringResource(R.string.settings_mcp_tool_count, server.toolCount)
            Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    toolCount,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                if (server.supportsResources) {
                    Spacer(modifier = Modifier.size(8.dp))
                    Text(
                        stringResource(R.string.settings_mcp_resources),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
                if (server.supportsPrompts) {
                    Spacer(modifier = Modifier.size(8.dp))
                    Text(
                        stringResource(R.string.settings_mcp_prompts),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
            }
            if (server.tools.isNotEmpty()) {
                ClawSeedTextButton(onClick = { showTools = !showTools }, enabled = !busy) {
                    Text(
                        if (showTools) stringResource(R.string.settings_mcp_hide_tools)
                        else stringResource(R.string.settings_mcp_show_tools, server.toolCount)
                    )
                }
                if (showTools) {
                    server.tools.forEach { tool ->
                        val prefix = "mcp__${server.name}__"
                        val label = tool.name.removePrefix(prefix)
                        SettingsSwitchRow(
                            title = label,
                            subtitle = tool.description.takeIf { it.isNotBlank() }?.take(120),
                            checked = tool.enabled,
                            onCheckedChange = { enabled -> onToggleTool(tool.name, enabled) },
                            enabled = !busy,
                        )
                    }
                }
            }
            server.lastError?.takeIf { it.isNotBlank() }?.let { error ->
                Text(
                    error,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                ClawSeedTextButton(onClick = onDetails, enabled = !busy) {
                    Text(stringResource(R.string.settings_mcp_details))
                }
                ClawSeedTextButton(onClick = onEdit, enabled = !busy) {
                    Text(stringResource(R.string.settings_mcp_edit))
                }
                ClawSeedTextButton(onClick = onReconnect, enabled = !busy) {
                    Text(stringResource(R.string.settings_mcp_reconnect))
                }
                Spacer(modifier = Modifier.weight(1f))
                ClawSeedIconButton(
                    onClick = onDelete,
                    enabled = !busy,
                    dangerous = true,
                    contentDescription = stringResource(R.string.settings_mcp_delete),
                ) {
                    Icon(
                        Icons.Default.Delete,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.error,
                    )
                }
            }
        }
    }
}

@Composable
internal fun mcpTransportLabel(transport: String): String = when (transport) {
    "stdio" -> stringResource(R.string.settings_mcp_transport_stdio)
    else -> stringResource(R.string.settings_mcp_transport_http)
}

@Composable
internal fun mcpStatusLabel(status: String?): String = when (status) {
    "connected" -> stringResource(R.string.settings_mcp_status_connected)
    "failed" -> stringResource(R.string.settings_mcp_status_failed)
    "disabled" -> stringResource(R.string.settings_mcp_status_disabled)
    else -> stringResource(R.string.settings_mcp_status_unknown)
}

private fun parseLineList(text: String): List<String> =
    text.lines().map { it.trim() }.filter { it.isNotEmpty() }

private fun parseKeyValues(text: String, separator: Char): Pair<Map<String, String>?, Int?> {
    val result = linkedMapOf<String, String>()
    for ((index, raw) in text.lines().withIndex()) {
        val line = raw.trim()
        if (line.isEmpty()) continue
        val position = line.indexOf(separator)
        if (position <= 0) return null to (index + 1)
        val key = line.substring(0, position).trim()
        val value = line.substring(position + 1).trim()
        if (key.isEmpty()) return null to (index + 1)
        result[key] = value
    }
    return result to null
}

@Composable
private fun McpServerEditor(
    modifier: Modifier,
    initial: McpEditorState,
    busy: Boolean,
    onCancel: () -> Unit,
    onSave: (McpServerInput) -> Unit,
) {
    var name by remember { mutableStateOf(initial.name) }
    var enabled by remember { mutableStateOf(initial.enabled) }
    var transport by remember { mutableStateOf(initial.transport) }
    var command by remember { mutableStateOf(initial.command) }
    var args by remember { mutableStateOf(initial.args) }
    var cwd by remember { mutableStateOf(initial.cwd) }
    var envText by remember { mutableStateOf(initial.envText) }
    var url by remember { mutableStateOf(initial.url) }
    var headersText by remember { mutableStateOf(initial.headersText) }
    var timeoutMs by remember { mutableStateOf(initial.timeoutMs) }
    var failOnStartup by remember { mutableStateOf(initial.failOnStartupError) }
    var localError by remember { mutableStateOf<String?>(null) }

    val isNew = initial.originalName == null
    val nameValid = name.trim().matches(Regex("[A-Za-z0-9_-]{1,64}"))

    fun save() {
        localError = null
        if (!nameValid) {
            localError = "invalid-name"
            return
        }
        val timeout = timeoutMs.trim().toLongOrNull()
        if (timeout == null || timeout <= 0) {
            localError = "invalid-timeout"
            return
        }
        val env = if (transport == "stdio") {
            if (envText.isBlank()) {
                if (isNew) emptyMap() else null
            } else {
                val (parsed, badLine) = parseKeyValues(envText, '=')
                if (parsed == null) {
                    localError = "env:$badLine"
                    return
                }
                parsed
            }
        } else {
            null
        }
        val headers = if (transport == "streamable-http") {
            if (headersText.isBlank()) {
                if (isNew) emptyMap() else null
            } else {
                val (parsed, badLine) = parseKeyValues(headersText, ':')
                if (parsed == null) {
                    localError = "headers:$badLine"
                    return
                }
                parsed
            }
        } else {
            null
        }
        val input = McpServerInput(
            name = if (isNew) name.trim() else null,
            enabled = enabled,
            transport = transport,
            command = if (transport == "stdio") command.trim().ifEmpty { null } else null,
            args = if (transport == "stdio") parseLineList(args) else null,
            cwd = if (transport == "stdio") cwd.trim().ifEmpty { null } else null,
            env = env,
            url = if (transport == "streamable-http") url.trim().ifEmpty { null } else null,
            headers = headers,
            toolCallTimeoutMs = timeout,
            failOnStartupError = failOnStartup,
        )
        onSave(input)
    }

    Column(
        modifier = modifier.verticalScroll(rememberScrollState()).padding(horizontal = 16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        ClawSeedTextField(
            value = name,
            onValueChange = { name = it },
            modifier = Modifier.fillMaxWidth(),
            enabled = isNew && !busy,
            singleLine = true,
            label = { Text(stringResource(R.string.settings_mcp_name)) },
        )
        SettingsSwitchRow(
            title = stringResource(R.string.settings_mcp_enabled),
            checked = enabled,
            onCheckedChange = { enabled = it },
            enabled = !busy,
        )
        Text(
            stringResource(R.string.settings_mcp_transport),
            style = MaterialTheme.typography.labelLarge,
        )
        ClawSeedSegmentedPill(
            options = listOf(
                stringResource(R.string.settings_mcp_transport_http),
                stringResource(R.string.settings_mcp_transport_stdio),
            ),
            selectedIndex = if (transport == "stdio") 1 else 0,
            onSelect = { transport = if (it == 1) "stdio" else "streamable-http" },
            modifier = Modifier.fillMaxWidth(),
            enabled = !busy,
        )
        if (transport == "stdio") {
            Text(
                stringResource(R.string.settings_mcp_stdio_hint),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            ClawSeedTextField(
                value = command,
                onValueChange = { command = it },
                modifier = Modifier.fillMaxWidth(),
                enabled = !busy,
                singleLine = true,
                label = { Text(stringResource(R.string.settings_mcp_command)) },
            )
            ClawSeedTextField(
                value = args,
                onValueChange = { args = it },
                modifier = Modifier.fillMaxWidth(),
                enabled = !busy,
                label = { Text(stringResource(R.string.settings_mcp_args)) },
                minLines = 2,
                maxLines = 5,
            )
            ClawSeedTextField(
                value = cwd,
                onValueChange = { cwd = it },
                modifier = Modifier.fillMaxWidth(),
                enabled = !busy,
                singleLine = true,
                label = { Text(stringResource(R.string.settings_mcp_cwd)) },
            )
            ClawSeedTextField(
                value = envText,
                onValueChange = { envText = it },
                modifier = Modifier.fillMaxWidth(),
                enabled = !busy,
                label = { Text(stringResource(R.string.settings_mcp_env)) },
                supportingText = {
                    Text(
                        if (initial.existingEnv.isNotEmpty() && !isNew) {
                            stringResource(
                                R.string.settings_mcp_existing_secrets,
                                initial.existingEnv.joinToString(", "),
                            )
                        } else {
                            stringResource(R.string.settings_mcp_kv_hint)
                        }
                    )
                },
                minLines = 2,
                maxLines = 5,
            )
        } else {
            ClawSeedTextField(
                value = url,
                onValueChange = { url = it },
                modifier = Modifier.fillMaxWidth(),
                enabled = !busy,
                singleLine = true,
                label = { Text(stringResource(R.string.settings_mcp_url)) },
            )
            ClawSeedTextField(
                value = headersText,
                onValueChange = { headersText = it },
                modifier = Modifier.fillMaxWidth(),
                enabled = !busy,
                label = { Text(stringResource(R.string.settings_mcp_headers)) },
                supportingText = {
                    Text(
                        if (initial.existingHeaders.isNotEmpty() && !isNew) {
                            stringResource(
                                R.string.settings_mcp_existing_secrets,
                                initial.existingHeaders.joinToString(", "),
                            )
                        } else {
                            stringResource(R.string.settings_mcp_header_hint)
                        }
                    )
                },
                minLines = 2,
                maxLines = 5,
            )
        }
        ClawSeedTextField(
            value = timeoutMs,
            onValueChange = { timeoutMs = it },
            modifier = Modifier.fillMaxWidth(),
            enabled = !busy,
            singleLine = true,
            label = { Text(stringResource(R.string.settings_mcp_timeout)) },
        )
        SettingsSwitchRow(
            title = stringResource(R.string.settings_mcp_fail_on_startup),
            checked = failOnStartup,
            onCheckedChange = { failOnStartup = it },
            enabled = !busy,
        )
        localError?.let { error ->
            val message = when {
                error == "invalid-name" -> stringResource(R.string.settings_mcp_invalid_name)
                error == "invalid-timeout" -> stringResource(R.string.settings_mcp_invalid_timeout)
                error.startsWith("env:") -> stringResource(
                    R.string.settings_mcp_invalid_line,
                    stringResource(R.string.settings_mcp_env),
                    error.removePrefix("env:").toIntOrNull() ?: 0,
                )
                error.startsWith("headers:") -> stringResource(
                    R.string.settings_mcp_invalid_line,
                    stringResource(R.string.settings_mcp_headers),
                    error.removePrefix("headers:").toIntOrNull() ?: 0,
                )
                else -> error
            }
            Text(message, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
        }
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            ClawSeedOutlinedButton(
                onClick = onCancel,
                enabled = !busy,
                modifier = Modifier.weight(1f),
            ) {
                Text(stringResource(R.string.common_cancel))
            }
            ClawSeedOutlinedButton(
                onClick = ::save,
                enabled = !busy,
                modifier = Modifier.weight(1f),
            ) {
                Text(stringResource(R.string.settings_mcp_save))
            }
        }
        Spacer(modifier = Modifier.height(20.dp))
    }
}
