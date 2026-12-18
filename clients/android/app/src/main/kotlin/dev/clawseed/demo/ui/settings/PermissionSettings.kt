package dev.clawseed.demo.ui.settings

import android.Manifest
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import dev.clawseed.demo.AppPermissions
import dev.clawseed.demo.BackgroundPolicy
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.components.SettingsGroup
import dev.clawseed.demo.ui.components.SettingsSwitchRow

@Composable
internal fun PermissionSettingsSection(
    phoneAccessEnabled: Boolean = false,
    isSaving: Boolean = false,
    onTogglePhoneAccess: (Boolean) -> Unit = {},
) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    var refresh by remember { mutableIntStateOf(0) }

    val locationLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions(),
    ) { refresh++ }
    val mediaLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions(),
    ) { refresh++ }
    val notificationLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { refresh++ }
    val nearbyWifiLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { refresh++ }

    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) refresh++
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    val locationGranted = remember(refresh) { AppPermissions.hasLocation(context) }
    val locationPrecise = remember(refresh) { AppPermissions.locationPrecise(context) }
    val mediaAccess = remember(refresh) { AppPermissions.mediaAccess(context) }
    val notificationsGranted = remember(refresh) { AppPermissions.hasNotifications(context) }
    val exactAlarmsGranted = remember(refresh) { AppPermissions.canScheduleExactAlarms(context) }
    val allFilesGranted = remember(refresh) { AppPermissions.hasAllFilesAccess(context) }
    val installGranted = remember(refresh) { AppPermissions.canInstallPackages(context) }
    val nearbyGranted = remember(refresh) { AppPermissions.hasNearbyWifiAccess(context) }
    val batteryOptimizationIgnored = remember(refresh) { BackgroundPolicy.isIgnoringBatteryOptimizations(context) }
    val backgroundRestriction = remember(refresh) { BackgroundPolicy.backgroundRestriction(context) }
    val vendorLabel = remember(refresh) { BackgroundPolicy.vendorLabel() }
    val networkBlocked by BackgroundPolicy.networkBlocked.collectAsState()
    val lastNetworkBlockedAt by BackgroundPolicy.lastNetworkBlockedAtMillis.collectAsState()

    val openSettings = { AppPermissions.openAppSettings(context) }

    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(
            text = stringResource(R.string.permission_page_intro),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = 4.dp),
        )

        PermissionCard(
            title = stringResource(R.string.permission_location_title),
            description = stringResource(R.string.permission_location_desc),
            status = stringResource(
                when {
                    !locationGranted -> R.string.permission_status_denied
                    locationPrecise -> R.string.permission_location_precise
                    else -> R.string.permission_location_approximate
                },
            ),
            granted = locationGranted,
            onRequest = if (locationGranted) null else {
                {
                    locationLauncher.launch(
                        arrayOf(
                            Manifest.permission.ACCESS_FINE_LOCATION,
                            Manifest.permission.ACCESS_COARSE_LOCATION,
                        ),
                    )
                }
            },
            onSettings = openSettings,
        )

        PermissionCard(
            title = stringResource(R.string.permission_photos_title),
            description = stringResource(R.string.permission_photos_desc),
            status = stringResource(
                when (mediaAccess) {
                    AppPermissions.MediaAccess.FULL -> R.string.permission_photos_full
                    AppPermissions.MediaAccess.PARTIAL -> R.string.permission_photos_partial
                    AppPermissions.MediaAccess.NONE -> R.string.permission_photos_none
                },
            ),
            granted = mediaAccess != AppPermissions.MediaAccess.NONE,
            onRequest = if (mediaAccess == AppPermissions.MediaAccess.FULL) null else {
                { mediaLauncher.launch(AppPermissions.mediaPermissions()) }
            },
            onSettings = openSettings,
        )

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            PermissionCard(
                title = stringResource(R.string.permission_notifications_title),
                description = stringResource(R.string.permission_notifications_desc),
                status = stringResource(
                    if (notificationsGranted) R.string.permission_notifications_on
                    else R.string.permission_notifications_off,
                ),
                granted = notificationsGranted,
                onRequest = if (notificationsGranted) null else {
                    { notificationLauncher.launch(Manifest.permission.POST_NOTIFICATIONS) }
                },
                onSettings = { AppPermissions.openNotificationSettings(context) },
            )
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            PermissionCard(
                title = stringResource(R.string.permission_exact_alarm_title),
                description = stringResource(R.string.permission_exact_alarm_desc),
                status = stringResource(
                    if (exactAlarmsGranted) R.string.permission_status_granted
                    else R.string.permission_status_denied,
                ),
                granted = exactAlarmsGranted,
                onSettings = if (exactAlarmsGranted) null else {
                    { AppPermissions.openExactAlarmSettings(context) }
                },
            )
        }

        StorageAccessCard(
            allFilesGranted = allFilesGranted,
            phoneAccessEnabled = phoneAccessEnabled,
            isSaving = isSaving,
            onTogglePhoneAccess = onTogglePhoneAccess,
            onGrant = { AppPermissions.openAllFilesAccessSettings(context) },
        )

        PermissionCard(
            title = stringResource(R.string.permission_install_title),
            description = stringResource(R.string.permission_install_desc),
            status = stringResource(
                if (installGranted) R.string.permission_status_granted
                else R.string.permission_status_denied,
            ),
            granted = installGranted,
            onSettings = if (installGranted) null else {
                { AppPermissions.openInstallPermissionSettings(context) }
            },
        )

        if (AppPermissions.requiresNearbyWifiPermission()) {
            PermissionCard(
                title = stringResource(R.string.permission_nearby_title),
                description = stringResource(R.string.permission_nearby_desc),
                status = stringResource(
                    if (nearbyGranted) R.string.permission_status_granted
                    else R.string.permission_status_denied,
                ),
                granted = nearbyGranted,
                onRequest = if (nearbyGranted) null else {
                    { nearbyWifiLauncher.launch(Manifest.permission.NEARBY_WIFI_DEVICES) }
                },
                onSettings = openSettings,
            )
        }

        Text(
            text = stringResource(R.string.permission_background_section),
            style = MaterialTheme.typography.titleSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = 4.dp, vertical = 4.dp),
        )

        PermissionCard(
            title = stringResource(R.string.permission_battery_opt_title),
            description = stringResource(R.string.permission_battery_opt_desc),
            status = stringResource(
                if (batteryOptimizationIgnored) R.string.permission_status_granted
                else R.string.permission_status_denied,
            ),
            granted = batteryOptimizationIgnored,
            onRequest = if (batteryOptimizationIgnored) null else {
                { BackgroundPolicy.openBatteryOptimizationSettings(context) }
            },
            onSettings = openSettings,
        )

        PermissionCard(
            title = stringResource(R.string.permission_background_vendor_title),
            description = stringResource(R.string.permission_background_vendor_desc, vendorLabel),
            status = stringResource(R.string.permission_status_system_settings),
            granted = true,
            onSettings = {
                if (!BackgroundPolicy.openVendorBackgroundSettings(context)) {
                    AppPermissions.openAppSettings(context)
                }
            },
        )

        val networkStatus = when {
            backgroundRestriction == BackgroundPolicy.BackgroundRestriction.RESTRICTED || networkBlocked ->
                R.string.permission_background_network_restricted
            backgroundRestriction == BackgroundPolicy.BackgroundRestriction.WHITELISTED ->
                R.string.permission_background_network_whitelisted
            backgroundRestriction == BackgroundPolicy.BackgroundRestriction.UNRESTRICTED ->
                R.string.permission_background_network_unrestricted
            else -> R.string.permission_status_unknown
        }
        val networkGranted = backgroundRestriction != BackgroundPolicy.BackgroundRestriction.RESTRICTED && !networkBlocked
        val networkDescription = if (lastNetworkBlockedAt != null) {
            stringResource(
                R.string.permission_background_network_last_blocked,
                formatBlockedTime(lastNetworkBlockedAt!!),
            )
        } else {
            stringResource(R.string.permission_background_network_desc)
        }
        PermissionCard(
            title = stringResource(R.string.permission_background_network_title),
            description = networkDescription,
            status = stringResource(networkStatus),
            granted = networkGranted,
            onSettings = { BackgroundPolicy.openBackgroundNetworkSettings(context) },
        )
    }
}

private fun formatBlockedTime(millis: Long): String =
    java.text.DateFormat.getTimeInstance(java.text.DateFormat.SHORT).format(java.util.Date(millis))

@Composable
private fun StorageAccessCard(
    allFilesGranted: Boolean,
    phoneAccessEnabled: Boolean,
    isSaving: Boolean,
    onTogglePhoneAccess: (Boolean) -> Unit,
    onGrant: () -> Unit,
) {
    val supportsAllFiles = Build.VERSION.SDK_INT >= 30
    val permissionGranted = supportsAllFiles && allFilesGranted
    val usable = if (supportsAllFiles) permissionGranted && phoneAccessEnabled else phoneAccessEnabled
    SettingsGroup(Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.permission_all_files_title),
                    style = MaterialTheme.typography.titleSmall,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = stringResource(
                        when {
                            !supportsAllFiles -> R.string.permission_status_not_required
                            permissionGranted -> R.string.permission_status_granted
                            else -> R.string.permission_status_denied
                        },
                    ),
                    style = MaterialTheme.typography.labelMedium,
                    color = if (!supportsAllFiles || permissionGranted) {
                        MaterialTheme.colorScheme.primary
                    } else {
                        MaterialTheme.colorScheme.error
                    },
                )
            }
            Text(
                text = stringResource(R.string.permission_all_files_desc),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (supportsAllFiles) {
                if (!permissionGranted) {
                    Row(modifier = Modifier.fillMaxWidth()) {
                        ClawSeedTextButton(onClick = onGrant) {
                            Text(stringResource(R.string.settings_storage_permission_open))
                        }
                    }
                }
            } else {
                Text(
                    text = stringResource(R.string.settings_storage_permission_legacy),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            SettingsSwitchRow(
                title = stringResource(R.string.settings_storage_phone_access),
                checked = phoneAccessEnabled,
                onCheckedChange = onTogglePhoneAccess,
                subtitle = stringResource(R.string.settings_storage_phone_access_desc),
                enabled = !isSaving,
            )
            Text(
                text = stringResource(
                    if (usable) R.string.settings_storage_paths_granted
                    else R.string.settings_storage_paths_limited,
                ),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun PermissionCard(
    title: String,
    description: String,
    status: String,
    granted: Boolean,
    onRequest: (() -> Unit)? = null,
    onSettings: (() -> Unit)? = null,
) {
    SettingsGroup(Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleSmall,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = status,
                    style = MaterialTheme.typography.labelMedium,
                    color = if (granted) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error,
                )
            }
            Text(
                text = description,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (onRequest != null || onSettings != null) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    if (onRequest != null) {
                        ClawSeedTextButton(onClick = onRequest) {
                            Text(stringResource(R.string.permission_request))
                        }
                    }
                    if (onSettings != null) {
                        ClawSeedTextButton(onClick = onSettings) {
                            Text(stringResource(R.string.permission_open_settings))
                        }
                    }
                }
            }
        }
    }
}
