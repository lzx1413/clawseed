package dev.clawseed.demo.ui.chat

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.components.ClawSeedButton
import dev.clawseed.demo.ui.components.ClawSeedFormDialog
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.components.ClawSeedTextField
import dev.clawseed.sdk.android.ClawSeedAndroid
import dev.clawseed.sdk.core.model.DirectoryListing
import dev.clawseed.sdk.core.model.WorkspaceInfo
import kotlinx.coroutines.launch

/** Chooses the workspace a new conversation binds to; can open the directory browser. */
@Composable
internal fun WorkspacePickerDialog(
    workspaces: List<WorkspaceInfo>,
    selectedId: String?,
    onSelect: (WorkspaceInfo) -> Unit,
    onRegister: () -> Unit,
    onDismiss: () -> Unit,
) {
    ClawSeedFormDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.workspace_picker_title)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                workspaces.forEach { workspace ->
                    Row(
                        modifier = Modifier.fillMaxWidth().clickable { onSelect(workspace) }
                            .padding(vertical = 10.dp, horizontal = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Column(Modifier.weight(1f)) {
                            Text(
                                workspace.title.ifBlank { workspace.path },
                                style = MaterialTheme.typography.bodyLarge,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                workspace.path,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        if (workspace.id == selectedId) {
                            Icon(Icons.Default.Check, null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
                        }
                    }
                }
            }
        },
        confirmButton = {
            ClawSeedButton(onClick = onRegister) {
                Icon(Icons.Default.Add, null, Modifier.size(18.dp))
                Text(stringResource(R.string.workspace_register_new), Modifier.padding(start = 6.dp))
            }
        },
        dismissButton = {
            ClawSeedTextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) }
        },
    )
}

/**
 * Browses gateway-host directories level by level and registers the current
 * directory as a workspace. [onRegistered] receives the created (or existing)
 * workspace entry.
 */
@Composable
internal fun DirectoryBrowserDialog(
    onRegistered: (WorkspaceInfo) -> Unit,
    onDismiss: () -> Unit,
) {
    var currentPath by remember { mutableStateOf<String?>(null) }
    var listing by remember { mutableStateOf<DirectoryListing?>(null) }
    var loading by remember { mutableStateOf(true) }
    var loadError by remember { mutableStateOf<String?>(null) }
    var title by remember { mutableStateOf("") }
    var registering by remember { mutableStateOf(false) }
    var registerError by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()

    LaunchedEffect(currentPath) {
        loading = true
        loadError = null
        ClawSeedAndroid.gatewayClient().directories(currentPath)
            .onSuccess { listing = it; loading = false }
            .onFailure { e -> loadError = e.message; loading = false }
    }

    val shownPath = listing?.path ?: currentPath
    val parent = shownPath?.let { parentPath(it) }

    ClawSeedFormDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.workspace_browser_title)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    shownPath ?: stringResource(R.string.workspace_default),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                when {
                    loading -> CircularProgressIndicator(Modifier.padding(12.dp).size(24.dp))
                    loadError != null -> Text(
                        stringResource(R.string.workspace_load_failed, loadError.orEmpty()),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                    else -> Column(
                        Modifier.heightIn(max = 280.dp).verticalScroll(rememberScrollState()),
                    ) {
                        if (parent != null) {
                            BrowserRow(
                                label = stringResource(R.string.workspace_browser_up),
                                icon = { Icon(Icons.Default.KeyboardArrowUp, null, Modifier.size(18.dp)) },
                                onClick = { currentPath = parent },
                            )
                        }
                        val directories = listing?.directories.orEmpty()
                        if (directories.isEmpty()) {
                            Text(
                                stringResource(R.string.workspace_browser_empty),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(vertical = 8.dp),
                            )
                        }
                        directories.forEach { entry ->
                            BrowserRow(
                                label = entry.name,
                                icon = {
                                    Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, Modifier.size(18.dp),
                                        tint = MaterialTheme.colorScheme.onSurfaceVariant)
                                },
                                onClick = { currentPath = entry.path },
                            )
                        }
                    }
                }
                ClawSeedTextField(
                    value = title,
                    onValueChange = { title = it },
                    modifier = Modifier.fillMaxWidth(),
                    singleLine = true,
                    label = { Text(stringResource(R.string.workspace_title_label)) },
                    placeholder = { Text(stringResource(R.string.workspace_title_placeholder)) },
                )
                registerError?.let {
                    Text(
                        stringResource(R.string.workspace_register_failed, it),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
        },
        confirmButton = {
            ClawSeedButton(
                onClick = {
                    val path = listing?.path ?: return@ClawSeedButton
                    if (!registering) {
                        registering = true
                        registerError = null
                        scope.launch {
                            ClawSeedAndroid.gatewayClient()
                                .createWorkspace(path, title.trim().takeIf { it.isNotEmpty() })
                                .onSuccess { workspace ->
                                    registering = false
                                    onRegistered(workspace)
                                }
                                .onFailure { e ->
                                    registering = false
                                    registerError = e.message
                                }
                        }
                    }
                },
                enabled = listing != null && !registering,
            ) { Text(stringResource(R.string.workspace_browser_register)) }
        },
        dismissButton = {
            ClawSeedTextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) }
        },
    )
}

@Composable
private fun BrowserRow(label: String, icon: @Composable () -> Unit, onClick: () -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth().clickable(onClick = onClick).padding(vertical = 10.dp, horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        icon()
        Text(label, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/** Parent of an absolute POSIX path, or null at the filesystem root. */
internal fun parentPath(path: String): String? {
    val trimmed = path.trimEnd('/')
    if (trimmed.isEmpty()) return null
    val idx = trimmed.lastIndexOf('/')
    return when {
        idx < 0 -> null
        idx == 0 -> "/"
        else -> trimmed.substring(0, idx)
    }
}