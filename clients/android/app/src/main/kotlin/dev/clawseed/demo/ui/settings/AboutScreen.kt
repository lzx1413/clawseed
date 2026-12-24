package dev.clawseed.demo.ui.settings

import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import androidx.core.graphics.drawable.toBitmap
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.clawseed.demo.BuildConfig
import dev.clawseed.demo.data.LocalStore
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.chat.components.MarkdownContent
import dev.clawseed.demo.ui.components.ClawSeedButton
import dev.clawseed.demo.ui.components.ClawSeedOutlinedButton
import dev.clawseed.demo.ui.components.ClawSeedPageBar
import dev.clawseed.demo.ui.components.ClawSeedPageTitle
import dev.clawseed.demo.ui.components.pageScrollOffsetPx
import dev.clawseed.demo.ui.components.SettingsRow
import dev.clawseed.demo.ui.components.SettingsSwitchRow

@Composable
internal fun AboutScreen(onBack: () -> Unit) {
    val activity = checkNotNull(LocalActivity.current as? ComponentActivity)
    val viewModel: SettingsViewModel = viewModel(activity)
    val state by viewModel.uiState.collectAsState()
    val uriHandler = LocalUriHandler.current
    val store = remember { LocalStore(activity.applicationContext) }
    val autoCheckUpdates by store.autoCheckUpdates.collectAsState(initial = true)
    val scope = rememberCoroutineScope()
    val lifecycleOwner = LocalLifecycleOwner.current
    LaunchedEffect(Unit) {
        viewModel.refreshUpdateForAbout()
    }
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                viewModel.refreshUpdateForAbout()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }
    val icon = remember(activity) {
        activity.packageManager.getApplicationIcon(activity.applicationInfo).toBitmap().asImageBitmap()
    }
    val aboutScroll = rememberScrollState()
    Scaffold(
        containerColor = Color.Transparent,
        topBar = {
            ClawSeedPageBar(
                title = stringResource(R.string.drawer_about),
                scrollOffsetPx = { aboutScroll.pageScrollOffsetPx() },
                onBack = onBack,
            )
        },
    ) { insets ->
        Column(
            Modifier.fillMaxSize().padding(insets).verticalScroll(aboutScroll)
                .padding(horizontal = 16.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            ClawSeedPageTitle(
                stringResource(R.string.drawer_about),
                scrollOffsetPx = { aboutScroll.pageScrollOffsetPx() },
            )
            Column(
                Modifier.fillMaxWidth().padding(vertical = 12.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Image(icon, contentDescription = null, modifier = Modifier.size(76.dp))
                Spacer(Modifier.height(12.dp))
                Text("ClawSeed", style = MaterialTheme.typography.headlineSmall)
                DetailValue("v${BuildConfig.VERSION_NAME}")
            }
            GroupCard(R.string.about_version_info) {
                SettingsRow(stringResource(R.string.about_version), trailing = { DetailValue(BuildConfig.VERSION_NAME) })
                SettingsRow(stringResource(R.string.about_build_date), trailing = { DetailValue(BuildConfig.BUILD_DATE) })
                SettingsRow("Agent SDK", trailing = { DetailValue(BuildConfig.SDK_VERSION) })
            }
            GroupCard(R.string.about_links) {
                SettingsSwitchRow(
                    title = stringResource(R.string.update_auto_check),
                    checked = autoCheckUpdates,
                    onCheckedChange = { enabled -> scope.launch { store.setAutoCheckUpdates(enabled) } },
                )
                SettingsRow(
                    title = stringResource(R.string.update_check),
                    onClick = viewModel::checkForUpdate,
                    enabled = !state.isCheckingUpdate && !state.isDownloadingUpdate,
                    trailing = {
                        val result = state.updateCheckResult
                        when {
                            state.isCheckingUpdate -> CircularProgressIndicator(
                                Modifier.size(18.dp), strokeWidth = 2.dp,
                            )
                            state.updateInfo != null -> DetailValue("v${state.updateInfo?.versionName}")
                            result is UpdateCheckResult.Skipped ->
                                DetailValue(stringResource(R.string.update_skipped, result.version))
                            result == UpdateCheckResult.UpToDate ->
                                DetailValue(stringResource(R.string.update_up_to_date))
                            else -> Icon(Icons.Default.Refresh, null, Modifier.size(18.dp))
                        }
                    },
                )
                (state.updateCheckResult as? UpdateCheckResult.Error)?.let {
                    Text(stringResource(R.string.update_check_failed, it.message),
                        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                }
                (state.updateCheckResult as? UpdateCheckResult.Skipped)?.let { skipped ->
                    Row(
                        Modifier.fillMaxWidth().padding(top = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            stringResource(R.string.update_skipped_hint, skipped.version),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.weight(1f),
                        )
                        Text(
                            stringResource(R.string.update_unskip),
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.clickable { viewModel.unskipUpdateVersion() },
                        )
                    }
                }
                state.updateInstallError?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                }
                if (state.updateInfo != null) UpdateDetails(state, viewModel)
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                SettingsRow(
                    title = stringResource(R.string.about_repository),
                    onClick = { uriHandler.openUri("https://github.com/lzx1413/clawseed") },
                    trailing = { Icon(painterResource(R.drawable.ic_open_in_new), null, Modifier.size(18.dp)) },
                )
            }
        }
    }
}

@Composable
private fun DetailValue(value: String) {
    Text(value, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun UpdateDetails(uiState: SettingsUiState, viewModel: SettingsViewModel) {
    val context = LocalContext.current
    val uriHandler = LocalUriHandler.current
    val updateInfo = uiState.updateInfo ?: return
    Column(Modifier.fillMaxWidth().padding(bottom = 12.dp)) {
        // Release notes (collapsible, rendered as Markdown)
        if (updateInfo.releaseNotes.isNotBlank()) {
            Spacer(modifier = Modifier.height(8.dp))
            var notesExpanded by rememberSaveable(updateInfo.versionName) { mutableStateOf(false) }
            Column {
                Text(
                    text = stringResource(R.string.update_release_notes),
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.clickable { notesExpanded = !notesExpanded },
                )
                androidx.compose.animation.AnimatedVisibility(visible = notesExpanded) {
                    MarkdownContent(
                        content = updateInfo.releaseNotes,
                        modifier = Modifier.padding(top = 4.dp),
                        contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
                        cacheDocument = false,
                    )
                }
            }
        }

        // Link to the GitHub release page
        if (updateInfo.htmlUrl.isNotBlank()) {
            Spacer(modifier = Modifier.height(8.dp))
            Text(
                text = stringResource(R.string.update_view_release),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.primary,
                modifier = Modifier.clickable { uriHandler.openUri(updateInfo.htmlUrl) },
            )
        }

        Spacer(modifier = Modifier.height(8.dp))

        // Download progress
        val progress = uiState.updateDownloadProgress
        if (uiState.isDownloadingUpdate && progress != null) {
            LinearProgressIndicator(
                progress = { progress.percent.toFloat() / 100f },
                modifier = Modifier.fillMaxWidth(),
            )
            Spacer(modifier = Modifier.height(4.dp))
            Text(
                text = stringResource(
                    R.string.update_download_progress,
                    progress.percent,
                    formatBytes(progress.downloadedBytes),
                    formatBytes(progress.totalBytes),
                ),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        } else if (uiState.updateApkReady) {
            // APK downloaded and ready to install
            ClawSeedButton(
                onClick = {
                    if (dev.clawseed.demo.updater.ApkInstaller.canInstallPackages(context)) {
                        viewModel.installUpdate()
                    } else {
                        context.startActivity(viewModel.getInstallPermissionIntent())
                    }
                },
                modifier = Modifier.fillMaxWidth(),
            ) {
                Icon(Icons.Default.Check, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(modifier = Modifier.width(6.dp))
                Text(stringResource(R.string.update_install))
            }
        } else if (!uiState.isDownloadingUpdate) {
            // Download button
            ClawSeedButton(
                onClick = { viewModel.downloadUpdate() },
                modifier = Modifier.fillMaxWidth(),
            ) {
                Icon(Icons.Default.Refresh, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(modifier = Modifier.width(6.dp))
                val resumePercent = progress
                    ?.takeIf { it.downloadedBytes > 0 && it.percent > 0 }
                    ?.percent
                Text(
                    if (resumePercent != null) {
                        stringResource(R.string.update_resume, resumePercent)
                    } else {
                        stringResource(R.string.update_download)
                    }
                )
            }
        }

        // Skip this version (hidden while a download is in progress)
        if (!uiState.isDownloadingUpdate) {
            Spacer(modifier = Modifier.height(8.dp))
            ClawSeedOutlinedButton(
                onClick = { viewModel.skipUpdateVersion() },
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(stringResource(R.string.update_skip_version))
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
