package dev.clawseed.demo.ui.settings

import android.app.Application
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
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
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.components.ClawSeedBarIconButton
import dev.clawseed.demo.ui.components.ClawSeedCard
import dev.clawseed.demo.ui.components.ClawSeedPageBar
import dev.clawseed.demo.ui.components.ClawSeedPageTitle
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.components.ClawSeedTextField
import dev.clawseed.demo.ui.components.SettingsSwitchRow
import dev.clawseed.demo.ui.components.pageScrollOffsetPx
import dev.clawseed.sdk.android.ClawSeedAndroid
import dev.clawseed.sdk.core.client.GatewayClient
import dev.clawseed.sdk.core.model.McpPromptInfo
import dev.clawseed.sdk.core.model.McpPromptResult
import dev.clawseed.sdk.core.model.McpResourceContent
import dev.clawseed.sdk.core.model.McpResourceInfo
import dev.clawseed.sdk.core.model.McpResourceTemplateInfo
import dev.clawseed.sdk.core.model.McpServerInfo
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

data class McpResourcePreview(val title: String, val contents: List<McpResourceContent>)

data class McpPromptPreview(val title: String, val result: McpPromptResult)

data class McpDetailUiState(
    val server: McpServerInfo? = null,
    val resources: List<McpResourceInfo> = emptyList(),
    val templates: List<McpResourceTemplateInfo> = emptyList(),
    val prompts: List<McpPromptInfo> = emptyList(),
    val loading: Boolean = true,
    val resourcesLoading: Boolean = false,
    val promptsLoading: Boolean = false,
    val resourcesError: String? = null,
    val promptsError: String? = null,
    val busy: Boolean = false,
    val error: String? = null,
    val resourcePreview: McpResourcePreview? = null,
    val promptPreview: McpPromptPreview? = null,
)

class McpServerDetailViewModel(application: Application) : AndroidViewModel(application) {
    private val _uiState = MutableStateFlow(McpDetailUiState())
    val uiState: StateFlow<McpDetailUiState> = _uiState.asStateFlow()
    private var serverName: String = ""

    private fun client(): GatewayClient = ClawSeedAndroid.gatewayClient()

    fun bind(name: String) {
        if (serverName == name) return
        serverName = name
        refresh()
    }

    fun refresh() {
        val name = serverName
        if (name.isBlank()) return
        viewModelScope.launch {
            _uiState.value = _uiState.value.copy(
                loading = true,
                error = null,
                resourcesError = null,
                promptsError = null,
                resourcePreview = null,
                promptPreview = null,
            )
            if (!ClawSeedAndroid.isInitialized) {
                _uiState.value = _uiState.value.copy(
                    loading = false,
                    error = getApplication<Application>().getString(R.string.settings_mcp_gateway_unavailable),
                )
                return@launch
            }
            val result = client().mcpServers()
            val server = result.getOrNull()?.servers?.firstOrNull { it.name == name }
            if (server == null) {
                _uiState.value = _uiState.value.copy(
                    loading = false,
                    error = errorMessage(
                        result.exceptionOrNull()
                            ?: IllegalStateException(getApplication<Application>().getString(R.string.settings_mcp_not_found)),
                    ),
                )
                return@launch
            }
            _uiState.value = _uiState.value.copy(
                server = server,
                loading = false,
                resources = if (server.supportsResources) _uiState.value.resources else emptyList(),
                templates = if (server.supportsResources) _uiState.value.templates else emptyList(),
                prompts = if (server.supportsPrompts) _uiState.value.prompts else emptyList(),
            )
            if (server.supportsResources) loadResources() else _uiState.value = _uiState.value.copy(
                resourcesLoading = false,
                resourcesError = null,
                resources = emptyList(),
                templates = emptyList(),
            )
            if (server.supportsPrompts) loadPrompts() else _uiState.value = _uiState.value.copy(
                promptsLoading = false,
                promptsError = null,
                prompts = emptyList(),
            )
        }
    }

    fun loadResources() {
        val name = serverName
        viewModelScope.launch {
            _uiState.value = _uiState.value.copy(resourcesLoading = true, resourcesError = null)
            client().mcpResources(name)
                .onSuccess { resources ->
                    _uiState.value = _uiState.value.copy(
                        resourcesLoading = false,
                        resources = resources.resources,
                        templates = resources.resourceTemplates,
                    )
                }
                .onFailure { error ->
                    _uiState.value = _uiState.value.copy(
                        resourcesLoading = false,
                        resourcesError = errorMessage(error),
                    )
                }
        }
    }

    fun loadPrompts() {
        val name = serverName
        viewModelScope.launch {
            _uiState.value = _uiState.value.copy(promptsLoading = true, promptsError = null)
            client().mcpPrompts(name)
                .onSuccess { list ->
                    _uiState.value = _uiState.value.copy(
                        promptsLoading = false,
                        prompts = list.prompts,
                    )
                }
                .onFailure { error ->
                    _uiState.value = _uiState.value.copy(
                        promptsLoading = false,
                        promptsError = errorMessage(error),
                    )
                }
        }
    }

    fun toggleTool(toolName: String, enabled: Boolean) {
        val name = serverName
        viewModelScope.launch {
            _uiState.value = _uiState.value.copy(busy = true, error = null)
            client().toggleMcpTool(name, toolName, enabled)
                .onSuccess { updated ->
                    _uiState.value = _uiState.value.copy(busy = false, server = updated)
                }
                .onFailure { error ->
                    _uiState.value = _uiState.value.copy(busy = false, error = errorMessage(error))
                }
        }
    }

    fun readResource(resource: McpResourceInfo) {
        val name = serverName
        viewModelScope.launch {
            _uiState.value = _uiState.value.copy(busy = true, error = null)
            client().readMcpResource(name, resource.uri)
                .onSuccess { result ->
                    _uiState.value = _uiState.value.copy(
                        busy = false,
                        resourcePreview = McpResourcePreview(
                            resource.name.ifBlank { resource.uri },
                            result.contents,
                        ),
                    )
                }
                .onFailure { error ->
                    _uiState.value = _uiState.value.copy(busy = false, error = errorMessage(error))
                }
        }
    }

    fun runPrompt(prompt: McpPromptInfo, arguments: Map<String, String>) {
        val name = serverName
        viewModelScope.launch {
            _uiState.value = _uiState.value.copy(busy = true, error = null)
            client().getMcpPrompt(name, prompt.name, arguments)
                .onSuccess { result ->
                    _uiState.value = _uiState.value.copy(
                        busy = false,
                        promptPreview = McpPromptPreview(prompt.name, result),
                    )
                }
                .onFailure { error ->
                    _uiState.value = _uiState.value.copy(busy = false, error = errorMessage(error))
                }
        }
    }

    fun clearPreview() {
        _uiState.value = _uiState.value.copy(resourcePreview = null, promptPreview = null)
    }

    fun clearError() {
        _uiState.value = _uiState.value.copy(error = null)
    }

    private fun errorMessage(error: Throwable): String {
        val message = error.message.orEmpty()
        return if (message.isBlank()) {
            getApplication<Application>().getString(R.string.settings_mcp_failed)
        } else {
            message.take(300)
        }
    }
}

@Composable
fun McpServerDetailScreen(serverName: String, onBack: () -> Unit) {
    val viewModel: McpServerDetailViewModel = viewModel()
    val state by viewModel.uiState.collectAsState()
    val snackbarHostState = remember { SnackbarHostState() }
    val listState = rememberLazyListState()
    var promptTarget by remember { mutableStateOf<McpPromptInfo?>(null) }

    LaunchedEffect(serverName) { viewModel.bind(serverName) }
    LaunchedEffect(state.error) {
        state.error?.let {
            snackbarHostState.showSnackbar(it)
            viewModel.clearError()
        }
    }

    Scaffold(
        containerColor = androidx.compose.ui.graphics.Color.Transparent,
        topBar = {
            ClawSeedPageBar(
                title = serverName.ifBlank { stringResource(R.string.settings_mcp_detail_title) },
                scrollOffsetPx = { listState.pageScrollOffsetPx() },
                onBack = onBack,
                actions = {
                    ClawSeedBarIconButton(
                        onClick = viewModel::refresh,
                        contentDescription = stringResource(R.string.common_refresh),
                        enabled = !state.loading && !state.busy,
                    ) {
                        if (state.loading || state.busy) {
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
        LazyColumn(
            state = listState,
            modifier = Modifier.fillMaxSize().padding(padding).padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            item {
                ClawSeedPageTitle(
                    serverName.ifBlank { stringResource(R.string.settings_mcp_detail_title) },
                    scrollOffsetPx = { listState.pageScrollOffsetPx() },
                )
            }
            val server = state.server
            if (state.loading && server == null) {
                item {
                    Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center) {
                        CircularProgressIndicator(modifier = Modifier.size(28.dp))
                    }
                }
            }
            if (server != null) {
                item { McpDetailSummaryCard(server) }
                item { SectionTitle(stringResource(R.string.settings_mcp_tools_section)) }
                if (server.tools.isEmpty()) {
                    item { EmptyHint(stringResource(R.string.settings_mcp_no_tools)) }
                } else {
                    items(server.tools, key = { "tool:${it.name}" }) { tool ->
                        val prefix = "mcp__${server.name}__"
                        ClawSeedCard(modifier = Modifier.fillMaxWidth()) {
                            Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 4.dp)) {
                                SettingsSwitchRow(
                                    title = tool.name.removePrefix(prefix),
                                    subtitle = tool.description.takeIf { it.isNotBlank() }?.take(240),
                                    checked = tool.enabled,
                                    onCheckedChange = { enabled ->
                                        viewModel.toggleTool(tool.name, enabled)
                                    },
                                    enabled = !state.busy,
                                )
                            }
                        }
                    }
                }
                if (server.supportsResources) {
                    item { SectionTitle(stringResource(R.string.settings_mcp_resources_section)) }
                    when {
                        state.resourcesLoading -> item { LoadingRow() }
                        state.resourcesError != null -> item {
                            Text(
                                state.resourcesError ?: "",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.error,
                            )
                        }
                        state.resources.isEmpty() -> item {
                            EmptyHint(stringResource(R.string.settings_mcp_no_resources))
                        }
                        else -> {
                            items(state.resources, key = { "res:${it.uri}" }) { resource ->
                                McpResourceCard(
                                    resource = resource,
                                    enabled = !state.busy,
                                    onClick = { viewModel.readResource(resource) },
                                )
                            }
                        }
                    }
                    if (state.templates.isNotEmpty()) {
                        item { SectionTitle(stringResource(R.string.settings_mcp_templates_section)) }
                        items(state.templates, key = { "tpl:${it.uriTemplate}" }) { template ->
                            ClawSeedCard(modifier = Modifier.fillMaxWidth(), muted = true) {
                                Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                    Text(itLabel(template.name, template.uriTemplate), style = MaterialTheme.typography.titleSmall)
                                    Text(
                                        template.uriTemplate,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                    template.description?.takeIf { it.isNotBlank() }?.let { description ->
                                        Text(
                                            description,
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            maxLines = 3,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
                if (server.supportsPrompts) {
                    item { SectionTitle(stringResource(R.string.settings_mcp_prompts_section)) }
                    when {
                        state.promptsLoading -> item { LoadingRow() }
                        state.promptsError != null -> item {
                            Text(
                                state.promptsError ?: "",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.error,
                            )
                        }
                        state.prompts.isEmpty() -> item {
                            EmptyHint(stringResource(R.string.settings_mcp_no_prompts))
                        }
                        else -> {
                            items(state.prompts, key = { "prompt:${it.name}" }) { prompt ->
                                McpPromptCard(
                                    prompt = prompt,
                                    enabled = !state.busy,
                                    onClick = {
                                        if (prompt.arguments.isEmpty()) {
                                            viewModel.runPrompt(prompt, emptyMap())
                                        } else {
                                            promptTarget = prompt
                                        }
                                    },
                                )
                            }
                        }
                    }
                }
            }
            item { Spacer(modifier = Modifier.height(20.dp)) }
        }
    }

    val resourcePreview = state.resourcePreview
    if (resourcePreview != null) {
        ResourcePreviewDialog(
            preview = resourcePreview,
            onClose = viewModel::clearPreview,
        )
    }
    val promptPreview = state.promptPreview
    if (promptPreview != null) {
        PromptPreviewDialog(
            preview = promptPreview,
            onClose = viewModel::clearPreview,
        )
    }
    promptTarget?.let { prompt ->
        PromptArgumentsDialog(
            prompt = prompt,
            onDismiss = { promptTarget = null },
            onRun = { arguments ->
                promptTarget = null
                viewModel.runPrompt(prompt, arguments)
            },
        )
    }
}

private fun itLabel(name: String, fallback: String): String = name.ifBlank { fallback }

@Composable
private fun SectionTitle(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(start = 4.dp, top = 8.dp),
    )
}

@Composable
private fun EmptyHint(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(horizontal = 4.dp, vertical = 4.dp),
    )
}

@Composable
private fun LoadingRow() {
    Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center) {
        CircularProgressIndicator(modifier = Modifier.size(22.dp))
    }
}

@Composable
private fun McpDetailSummaryCard(server: McpServerInfo) {
    ClawSeedCard(modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(server.name, style = MaterialTheme.typography.titleMedium)
            Text(
                "${mcpTransportLabel(server.transport)} · ${mcpStatusLabel(server.status)}",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    stringResource(R.string.settings_mcp_tool_count, server.toolCount),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                if (server.supportsResources) {
                    Text(
                        stringResource(R.string.settings_mcp_resources),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
                if (server.supportsPrompts) {
                    Text(
                        stringResource(R.string.settings_mcp_prompts),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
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
        }
    }
}

@Composable
private fun McpResourceCard(
    resource: McpResourceInfo,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    ClawSeedCard(
        modifier = Modifier.fillMaxWidth(),
        onClick = if (enabled) onClick else null,
    ) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(
                resource.name.ifBlank { resource.uri },
                style = MaterialTheme.typography.titleSmall,
            )
            Text(
                resource.uri,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            resource.mimeType?.takeIf { it.isNotBlank() }?.let { mime ->
                Text(
                    mime,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
            resource.description?.takeIf { it.isNotBlank() }?.let { description ->
                Text(
                    description,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
private fun McpPromptCard(
    prompt: McpPromptInfo,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    ClawSeedCard(
        modifier = Modifier.fillMaxWidth(),
        onClick = if (enabled) onClick else null,
    ) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(prompt.name, style = MaterialTheme.typography.titleSmall)
            prompt.description?.takeIf { it.isNotBlank() }?.let { description ->
                Text(
                    description,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (prompt.arguments.isNotEmpty()) {
                Text(
                    prompt.arguments.joinToString(", ") { argument ->
                        if (argument.required) "${argument.name} *" else argument.name
                    },
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
        }
    }
}

@Composable
private fun ResourcePreviewDialog(
    preview: McpResourcePreview,
    onClose: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(preview.title) },
        text = {
            Column(
                modifier = Modifier.heightIn(max = 420.dp).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (preview.contents.isEmpty()) {
                    Text(stringResource(R.string.settings_mcp_resource_empty))
                }
                preview.contents.forEach { content ->
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(
                            "${content.uri}${content.mimeType.takeIf { it.isNotBlank() }?.let { " · $it" }.orEmpty()}",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        when {
                            content.text != null -> Text(
                                content.text + if (content.truncated) {
                                    "\n\n" + stringResource(R.string.settings_mcp_truncated)
                                } else {
                                    ""
                                },
                                style = MaterialTheme.typography.bodySmall,
                            )
                            content.blobBytes != null -> {
                                val blobBytes = content.blobBytes ?: 0L
                                Text(
                                    stringResource(
                                        R.string.settings_mcp_binary_preview,
                                        content.mimeType.ifBlank { "application/octet-stream" },
                                        blobBytes,
                                    ),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                            else -> Text(
                                stringResource(R.string.settings_mcp_resource_empty),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = onClose) {
                Text(stringResource(R.string.common_close))
            }
        },
    )
}

@Composable
private fun PromptPreviewDialog(
    preview: McpPromptPreview,
    onClose: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(preview.title) },
        text = {
            Column(
                modifier = Modifier.heightIn(max = 420.dp).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                preview.result.description?.takeIf { it.isNotBlank() }?.let { description ->
                    Text(
                        description,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (preview.result.messages.isEmpty()) {
                    Text(
                        stringResource(R.string.settings_mcp_prompt_empty),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                preview.result.messages.forEach { message ->
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(
                            message.role,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.primary,
                        )
                        Text(
                            message.text + if (message.truncated) {
                                "\n\n" + stringResource(R.string.settings_mcp_truncated)
                            } else {
                                ""
                            },
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = onClose) {
                Text(stringResource(R.string.common_close))
            }
        },
    )
}

@Composable
private fun PromptArgumentsDialog(
    prompt: McpPromptInfo,
    onDismiss: () -> Unit,
    onRun: (Map<String, String>) -> Unit,
) {
    val values = remember(prompt.name) {
        mutableStateMapOf<String, String>()
    }
    var missingRequired by remember(prompt.name) { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.settings_mcp_prompt_args, prompt.name)) },
        text = {
            Column(
                modifier = Modifier.heightIn(max = 420.dp).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                prompt.description?.takeIf { it.isNotBlank() }?.let { description ->
                    Text(
                        description,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                prompt.arguments.forEach { argument ->
                    ClawSeedTextField(
                        value = values[argument.name].orEmpty(),
                        onValueChange = {
                            values[argument.name] = it
                            missingRequired = false
                        },
                        modifier = Modifier.fillMaxWidth(),
                        singleLine = true,
                        label = {
                            Text(
                                if (argument.required) {
                                    "${argument.name} *"
                                } else {
                                    argument.name
                                }
                            )
                        },
                        supportingText = argument.description?.takeIf { it.isNotBlank() }?.let { description ->
                            { Text(description) }
                        },
                        isError = missingRequired &&
                            argument.required &&
                            values[argument.name].isNullOrBlank(),
                    )
                }
                if (missingRequired) {
                    Text(
                        stringResource(R.string.settings_mcp_prompt_args_missing),
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
            }
        },
        confirmButton = {
            TextButton(onClick = {
                if (prompt.arguments.any { it.required && values[it.name].isNullOrBlank() }) {
                    missingRequired = true
                } else {
                    onRun(prompt.arguments.associate { it.name to values[it.name].orEmpty() })
                }
            }) {
                Text(stringResource(R.string.settings_mcp_prompt_run))
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text(stringResource(R.string.common_cancel))
            }
        },
    )
}
