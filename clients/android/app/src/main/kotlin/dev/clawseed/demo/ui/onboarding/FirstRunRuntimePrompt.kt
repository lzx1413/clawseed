package dev.clawseed.demo.ui.onboarding

import android.content.Context
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Info
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.clawseed.demo.R
import dev.clawseed.demo.data.LocalStore
import dev.clawseed.demo.ui.components.ClawSeedFormDialog
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.settings.ProotRuntimeUiState
import dev.clawseed.demo.ui.settings.ProotRuntimeViewModel
import dev.clawseed.sdk.embedded.ProotRuntimeProgress
import dev.clawseed.sdk.embedded.ProotRuntimeState

/**
 * Offers to install the Linux runtime once, on a fresh install.
 *
 * Only the first launch after a clean install (no update history) and only builds
 * that ship or advertise a runtime source show this. The workspace is already
 * usable without it; the prompt exists because shell, Python, Node.js and the
 * other command-line tools fail until the runtime is installed.
 */
@Composable
fun FirstRunRuntimePrompt(localStore: LocalStore) {
    val context = LocalContext.current
    val viewModel: ProotRuntimeViewModel = viewModel()
    val state by viewModel.uiState.collectAsState()
    val shown by localStore.runtimePromptShown.collectAsState(initial = null)
    val freshInstall = remember(context) { isFreshInstall(context) }
    var visible by rememberSaveable { mutableStateOf(false) }

    LaunchedEffect(
        shown,
        freshInstall,
        state.statusLoaded,
        state.manifestConfigured,
        state.status.state,
    ) {
        if (shown != false || visible || !state.statusLoaded) return@LaunchedEffect
        val prompt = freshInstall &&
            state.manifestConfigured &&
            state.status.state != ProotRuntimeState.READY
        // One decision per install, even if the app dies while the dialog is up.
        // A failed write only means the prompt can reappear on a later launch.
        runCatching { localStore.setRuntimePromptShown(true) }
        visible = prompt
    }

    if (visible) {
        FirstRunRuntimeDialog(
            state = state,
            onInstall = viewModel::installOrRetry,
            onDismiss = { visible = false },
        )
    }
}

@Composable
private fun FirstRunRuntimeDialog(
    state: ProotRuntimeUiState,
    onInstall: () -> Unit,
    onDismiss: () -> Unit,
) {
    val ready = state.status.state == ProotRuntimeState.READY
    val failed = state.status.state == ProotRuntimeState.FAILED ||
        state.status.state == ProotRuntimeState.CORRUPTED
    LaunchedEffect(ready) {
        if (ready) onDismiss()
    }

    ClawSeedFormDialog(
        onDismissRequest = { if (!state.isBusy) onDismiss() },
        title = {
            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Default.Info, contentDescription = null)
                Text(stringResource(R.string.first_run_runtime_title))
            }
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    text = stringResource(R.string.first_run_runtime_desc),
                    style = MaterialTheme.typography.bodyMedium,
                )
                if (state.isBusy) {
                    Text(
                        text = stringResource(R.string.settings_proot_runtime_installing),
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
                state.progress?.let { RuntimeProgress(it) }
                state.status.error?.takeIf { it.isNotBlank() }?.let { error ->
                    Text(
                        text = stringResource(R.string.first_run_runtime_error, error),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
        },
        confirmButton = {
            ClawSeedTextButton(
                onClick = onInstall,
                enabled = !state.isBusy,
                loading = state.isBusy,
            ) {
                Text(
                    stringResource(
                        if (failed) R.string.settings_proot_runtime_retry
                        else R.string.first_run_runtime_install,
                    ),
                )
            }
        },
        dismissButton = {
            ClawSeedTextButton(onClick = onDismiss, enabled = !state.isBusy) {
                Text(stringResource(R.string.first_run_runtime_later))
            }
        },
    )
}

@Composable
private fun RuntimeProgress(progress: ProotRuntimeProgress) {
    val label = when (progress.phase) {
        "check" -> R.string.settings_proot_runtime_phase_check
        "verify" -> R.string.settings_proot_runtime_phase_verify
        "manifest" -> R.string.settings_proot_runtime_phase_manifest
        "download" -> R.string.settings_proot_runtime_phase_download
        "extract" -> R.string.settings_proot_runtime_phase_extract
        "ready" -> R.string.settings_proot_runtime_ready
        else -> null
    }
    if (label != null) {
        Text(
            text = stringResource(label),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    val total = progress.totalBytes
    val fraction = runtimeProgressFraction(progress.downloadedBytes, total)
    if (fraction != null && total != null) {
        LinearProgressIndicator(
            progress = { fraction },
            modifier = Modifier.fillMaxWidth(),
        )
        Text(
            text = stringResource(
                R.string.first_run_runtime_progress,
                formatBytes(progress.downloadedBytes),
                formatBytes(total),
            ),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    } else {
        LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
    }
}

/** Fraction of the runtime archive downloaded, or null while the total is unknown. */
internal fun runtimeProgressFraction(downloadedBytes: Long, totalBytes: Long?): Float? =
    totalBytes?.takeIf { it > 0L }?.let { total ->
        (downloadedBytes.toFloat() / total).coerceIn(0f, 1f)
    }

private fun formatBytes(bytes: Long): String = when {
    bytes >= 1_000_000_000 -> "${bytes / 1_000_000_000} GB"
    bytes >= 1_000_000 -> "%.1f MB".format(bytes / 1_000_000.0)
    bytes >= 1_000 -> "${bytes / 1_000} KB"
    else -> "$bytes B"
}

/** A clean install has no update history; an upgraded install has a newer [lastUpdateTime]. */
internal fun isFreshInstall(context: Context): Boolean {
    val info = try {
        @Suppress("DEPRECATION")
        context.packageManager.getPackageInfo(context.packageName, 0)
    } catch (_: Exception) {
        return false
    }
    return isFreshInstall(info.firstInstallTime, info.lastUpdateTime)
}

internal fun isFreshInstall(firstInstallTime: Long, lastUpdateTime: Long): Boolean =
    lastUpdateTime - firstInstallTime <= FRESH_INSTALL_TOLERANCE_MS

private const val FRESH_INSTALL_TOLERANCE_MS = 5 * 60 * 1000L
