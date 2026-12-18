package dev.clawseed.demo

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Background execution policy helpers: battery optimization, background data
 * restrictions, vendor keep-alive pages and network callback diagnostics.
 */
object BackgroundPolicy {

    enum class BackgroundRestriction {
        UNRESTRICTED,
        RESTRICTED,
        WHITELISTED,
        UNKNOWN,
    }

    data class BackgroundStatus(
        val batteryOptimizationIgnored: Boolean,
        val restriction: BackgroundRestriction,
        val notificationsEnabled: Boolean,
        val networkBlocked: Boolean,
        val lastNetworkBlockedAtMillis: Long?,
    )

    private val _networkBlocked = MutableStateFlow(false)
    val networkBlocked: StateFlow<Boolean> = _networkBlocked.asStateFlow()
    private val _lastNetworkBlockedAtMillis = MutableStateFlow<Long?>(null)
    val lastNetworkBlockedAtMillis: StateFlow<Long?> = _lastNetworkBlockedAtMillis.asStateFlow()

    @Volatile
    private var appInForeground = false
    private val pendingForegroundHint = AtomicBoolean(false)

    fun status(context: Context): BackgroundStatus = BackgroundStatus(
        batteryOptimizationIgnored = isIgnoringBatteryOptimizations(context),
        restriction = backgroundRestriction(context),
        notificationsEnabled = AppPermissions.hasNotifications(context),
        networkBlocked = _networkBlocked.value,
        lastNetworkBlockedAtMillis = _lastNetworkBlockedAtMillis.value,
    )

    fun isIgnoringBatteryOptimizations(context: Context): Boolean {
        val power = context.getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return false
        return power.isIgnoringBatteryOptimizations(context.packageName)
    }

    fun backgroundRestriction(context: Context): BackgroundRestriction {
        val connectivity = context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
            ?: return BackgroundRestriction.UNKNOWN
        return restrictionFromStatus(connectivity.restrictBackgroundStatus)
    }

    internal fun restrictionFromStatus(status: Int): BackgroundRestriction = when (status) {
        ConnectivityManager.RESTRICT_BACKGROUND_STATUS_DISABLED -> BackgroundRestriction.UNRESTRICTED
        ConnectivityManager.RESTRICT_BACKGROUND_STATUS_WHITELISTED -> BackgroundRestriction.WHITELISTED
        ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED -> BackgroundRestriction.RESTRICTED
        else -> BackgroundRestriction.UNKNOWN
    }

    fun setAppInForeground(foreground: Boolean) {
        appInForeground = foreground
    }

    /** Called from the service's default network callback. */
    fun recordNetworkBlocked(blocked: Boolean, nowMillis: Long = System.currentTimeMillis()) {
        _networkBlocked.value = blocked
        if (blocked) {
            _lastNetworkBlockedAtMillis.value = nowMillis
            if (!appInForeground) {
                pendingForegroundHint.set(true)
            }
        }
    }

    /** Returns true once if background network was blocked while the app was in background. */
    fun consumeBackgroundNetworkHint(): Boolean = pendingForegroundHint.getAndSet(false)

    fun openBatteryOptimizationSettings(context: Context) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            val request = Intent(
                Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                Uri.parse("package:${context.packageName}"),
            ).apply { addFlags(Intent.FLAG_ACTIVITY_NEW_TASK) }
            if (request.resolveActivity(context.packageManager) != null &&
                runCatching { context.startActivity(request) }.isSuccess
            ) {
                return
            }
            val list = Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
                .apply { addFlags(Intent.FLAG_ACTIVITY_NEW_TASK) }
            if (list.resolveActivity(context.packageManager) != null &&
                runCatching { context.startActivity(list) }.isSuccess
            ) {
                return
            }
        }
        AppPermissions.openAppSettings(context)
    }

    fun vendorLabel(manufacturer: String = Build.MANUFACTURER, brand: String = Build.BRAND): String {
        val joined = "${manufacturer.lowercase()} ${brand.lowercase()}"
        return when {
            joined.contains("vivo") || joined.contains("iqoo") -> "vivo / iQOO"
            joined.contains("xiaomi") || joined.contains("redmi") || joined.contains("poco") -> "Xiaomi / Redmi / POCO"
            joined.contains("huawei") || joined.contains("honor") -> "Huawei / Honor"
            joined.contains("oppo") || joined.contains("realme") || joined.contains("oneplus") -> "OPPO / realme / OnePlus"
            joined.contains("samsung") -> "Samsung"
            else -> "Android"
        }
    }

    /**
     * Candidate vendor background-management activities, most specific first.
     * Pure mapping so it can be unit tested on the JVM.
     */
    internal fun vendorSettingTargets(
        manufacturer: String = Build.MANUFACTURER,
        brand: String = Build.BRAND,
    ): List<Pair<String, String>> {
        val joined = "${manufacturer.lowercase()} ${brand.lowercase()}"
        return when {
            joined.contains("vivo") || joined.contains("iqoo") -> listOf(
                "com.iqoo.secure" to "com.iqoo.secure.ui.phoneoptimize.BgStartUpManager",
                "com.iqoo.secure" to "com.iqoo.secure.safeguard.PurviewTabActivity",
                "com.vivo.permissionmanager" to "com.vivo.permissionmanager.activity.BgStartUpManagerActivity",
            )
            joined.contains("xiaomi") || joined.contains("redmi") || joined.contains("poco") -> listOf(
                "com.miui.securitycenter" to "com.miui.permcenter.autostart.AutoStartManagementActivity",
                "com.miui.powerkeeper" to "com.miui.powerkeeper.ui.HiddenAppsConfigActivity",
            )
            joined.contains("huawei") || joined.contains("honor") -> listOf(
                "com.huawei.systemmanager" to "com.huawei.systemmanager.startupmgr.ui.StartupNormalAppListActivity",
                "com.huawei.systemmanager" to "com.huawei.systemmanager.optimize.process.ProtectActivity",
                "com.hihonor.systemmanager" to "com.hihonor.systemmanager.startupmgr.ui.StartupNormalAppListActivity",
            )
            joined.contains("oppo") || joined.contains("realme") || joined.contains("oneplus") -> listOf(
                "com.coloros.safecenter" to "com.coloros.safecenter.permission.startup.StartupAppListActivity",
                "com.coloros.safecenter" to "com.coloros.safecenter.startupapp.StartupAppListActivity",
                "com.oplus.safecenter" to "com.oplus.safecenter.permission.startup.StartupAppListActivity",
                "com.oplus.battery" to "com.oplus.battery.ui.BatteryActivity",
            )
            joined.contains("samsung") -> listOf(
                "com.samsung.android.lool" to "com.samsung.android.sm.ui.battery.BatteryActivity",
                "com.samsung.android.sm_cn" to "com.samsung.android.sm_cn.ui.battery.BatteryActivity",
                "com.samsung.android.sm" to "com.samsung.android.sm.ui.battery.BatteryActivity",
            )
            else -> emptyList()
        }
    }

    /**
     * Opens the vendor background/battery settings page for the current device.
     * Returns false (and does not navigate) when no vendor page is available so
     * the caller can show a guide/fallback.
     */
    fun openVendorBackgroundSettings(context: Context): Boolean {
        for ((pkg, cls) in vendorSettingTargets()) {
            val intent = Intent().setComponent(ComponentName(pkg, cls)).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                putExtra("package_label", context.applicationInfo.loadLabel(context.packageManager).toString())
                putExtra("package_name", context.packageName)
            }
            if (intent.resolveActivity(context.packageManager) == null) continue
            if (runCatching { context.startActivity(intent) }.isSuccess) return true
        }
        return false
    }

    fun openBackgroundNetworkSettings(context: Context) {
        val dataSaver = Intent(Settings.ACTION_DATA_USAGE_SETTINGS)
            .apply { addFlags(Intent.FLAG_ACTIVITY_NEW_TASK) }
        if (dataSaver.resolveActivity(context.packageManager) != null &&
            runCatching { context.startActivity(dataSaver) }.isSuccess
        ) {
            return
        }
        AppPermissions.openAppSettings(context)
    }
}
