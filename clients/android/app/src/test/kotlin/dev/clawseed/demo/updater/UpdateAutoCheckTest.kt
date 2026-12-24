package dev.clawseed.demo.updater

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class UpdateAutoCheckTest {
    @Test
    fun checksWhenEnabledAndDue() {
        val minute = 60L * 1000
        assertTrue(UpdateAutoCheck.isCheckDue(true, 0L, 1_000L))
        assertTrue(UpdateAutoCheck.isCheckDue(true, 1_000L, 1_000L + 2 * minute))
        assertFalse(UpdateAutoCheck.isCheckDue(true, 1_000L, 1_000L + minute))
        assertFalse(UpdateAutoCheck.isCheckDue(false, 0L, 1_000L))
    }

    @Test
    fun badgeRequiresNewerUnskippedVersionAndEnabledAutoCheck() {
        assertTrue(UpdateAutoCheck.hasAvailableUpdate(true, "2.4.5", null, "2.4.4"))
        assertTrue(UpdateAutoCheck.hasAvailableUpdate(true, "v2.4.5", "2.4.4", "2.4.4"))
        assertFalse(UpdateAutoCheck.hasAvailableUpdate(false, "2.4.5", null, "2.4.4"))
        assertFalse(UpdateAutoCheck.hasAvailableUpdate(true, "2.4.4", null, "2.4.4"))
        assertFalse(UpdateAutoCheck.hasAvailableUpdate(true, "2.4.3", null, "2.4.4"))
        assertFalse(UpdateAutoCheck.hasAvailableUpdate(true, "2.4.5", "2.4.5", "2.4.4"))
        assertFalse(UpdateAutoCheck.hasAvailableUpdate(true, null, null, "2.4.4"))
        assertFalse(UpdateAutoCheck.hasAvailableUpdate(true, " ", null, "2.4.4"))
        assertFalse(UpdateAutoCheck.hasAvailableUpdate(true, "windows-v0.7.6", null, "2.4.4"))
    }
}
