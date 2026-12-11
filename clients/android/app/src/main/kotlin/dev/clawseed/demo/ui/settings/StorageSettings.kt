package dev.clawseed.demo.ui.settings

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.Settings
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.components.SettingsGroup
import dev.clawseed.demo.ui.components.SettingsRow
import dev.clawseed.demo.ui.components.SettingsSwitchRow

/**
 * Storage access settings: the `[filesystem] phone_access` switch (applied by
 * restarting the gateway) plus the system "all files access" permission state.
 */
@Composable
internal fun StorageSettingsSection(
    phoneAccessEnabled: Boolean,
    isSaving: Boolean,
    onTogglePhoneAccess: (Boolean) -> Unit,
) {
    val context = LocalContext.current
    val supportsAllFiles = Build.VERSION.SDK_INT >= 30
    var granted by remember { mutableStateOf(hasAllFilesAccess()) }

    // The grant happens in system settings; re-check when the user returns.
    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) granted = hasAllFilesAccess()
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    SettingsGroup(Modifier.fillMaxWidth()) {
        Column(
            Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            SettingsSwitchRow(
                title = stringResource(R.string.settings_storage_phone_access),
                checked = phoneAccessEnabled,
                onCheckedChange = onTogglePhoneAccess,
                subtitle = stringResource(R.string.settings_storage_phone_access_desc),
                enabled = !isSaving,
            )
            if (supportsAllFiles) {
                SettingsRow(
                    title = stringResource(R.string.settings_storage_permission),
                    subtitle = stringResource(
                        if (granted) R.string.settings_storage_permission_granted
                        else R.string.settings_storage_permission_denied,
                    ),
                    trailing = {
                        if (!granted) {
                            ClawSeedTextButton(onClick = { requestAllFilesAccess(context) }) {
                                Text(stringResource(R.string.settings_storage_permission_open))
                            }
                        }
                    },
                )
            } else {
                Text(
                    stringResource(R.string.settings_storage_permission_legacy),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Text(
                stringResource(
                    if (granted && phoneAccessEnabled) R.string.settings_storage_paths_granted
                    else R.string.settings_storage_paths_limited,
                ),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

private fun hasAllFilesAccess(): Boolean =
    Build.VERSION.SDK_INT >= 30 && Environment.isExternalStorageManager()

private fun requestAllFilesAccess(context: Context) {
    val appIntent = Intent(
        Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
        Uri.parse("package:${context.packageName}"),
    )
    runCatching { context.startActivity(appIntent) }.onFailure {
        // Some devices do not resolve the per-app page; fall back to the global list.
        runCatching { context.startActivity(Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION)) }
    }
}