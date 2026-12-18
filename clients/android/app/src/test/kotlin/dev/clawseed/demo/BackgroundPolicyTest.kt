package dev.clawseed.demo

import android.net.ConnectivityManager
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class BackgroundPolicyTest {
    @Test
    fun mapsKnownManufacturersToVendorSettingsPages() {
        assertTrue(BackgroundPolicy.vendorSettingTargets("vivo", "vivo").any { it.first == "com.iqoo.secure" })
        assertTrue(BackgroundPolicy.vendorSettingTargets("iQOO", "iQOO").isNotEmpty())
        assertEquals(
            "com.miui.securitycenter" to "com.miui.permcenter.autostart.AutoStartManagementActivity",
            BackgroundPolicy.vendorSettingTargets("Xiaomi", "Redmi").first(),
        )
        assertTrue(BackgroundPolicy.vendorSettingTargets("HUAWEI", "HONOR").any { it.first == "com.huawei.systemmanager" })
        assertTrue(BackgroundPolicy.vendorSettingTargets("OPPO", "realme").any { it.first.startsWith("com.coloros") || it.first.startsWith("com.oplus") })
        assertTrue(BackgroundPolicy.vendorSettingTargets("samsung", "samsung").any { it.first == "com.samsung.android.lool" })
        assertEquals("Xiaomi / Redmi / POCO", BackgroundPolicy.vendorLabel("Xiaomi", "POCO"))
        assertEquals("Android", BackgroundPolicy.vendorLabel("Google", "google"))
        assertTrue(BackgroundPolicy.vendorSettingTargets("Google", "google").isEmpty())
    }

    @Test
    fun mapsBackgroundRestrictionStatuses() {
        assertEquals(
            BackgroundPolicy.BackgroundRestriction.UNRESTRICTED,
            BackgroundPolicy.restrictionFromStatus(ConnectivityManager.RESTRICT_BACKGROUND_STATUS_DISABLED),
        )
        assertEquals(
            BackgroundPolicy.BackgroundRestriction.WHITELISTED,
            BackgroundPolicy.restrictionFromStatus(ConnectivityManager.RESTRICT_BACKGROUND_STATUS_WHITELISTED),
        )
        assertEquals(
            BackgroundPolicy.BackgroundRestriction.RESTRICTED,
            BackgroundPolicy.restrictionFromStatus(ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED),
        )
        assertEquals(
            BackgroundPolicy.BackgroundRestriction.UNKNOWN,
            BackgroundPolicy.restrictionFromStatus(-1),
        )
    }

    @Test
    fun blockedNetworkWhileBackgroundQueuesOneForegroundHint() {
        BackgroundPolicy.consumeBackgroundNetworkHint()
        BackgroundPolicy.setAppInForeground(false)
        BackgroundPolicy.recordNetworkBlocked(true, nowMillis = 1234L)
        assertEquals(true, BackgroundPolicy.networkBlocked.value)
        assertEquals(1234L, BackgroundPolicy.lastNetworkBlockedAtMillis.value)
        assertEquals(true, BackgroundPolicy.consumeBackgroundNetworkHint())
        assertEquals(false, BackgroundPolicy.consumeBackgroundNetworkHint())
        BackgroundPolicy.recordNetworkBlocked(false)
        assertEquals(false, BackgroundPolicy.networkBlocked.value)
    }
}
