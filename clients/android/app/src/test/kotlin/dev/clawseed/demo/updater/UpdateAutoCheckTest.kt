package dev.clawseed.demo.updater

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class UpdateAutoCheckTest {
    @Test
    fun checksWhenEnabledAndDue() {
        val hour = 60L * 60 * 1000
        assertTrue(UpdateAutoCheck.isCheckDue(true, 0L, 1_000L))
        assertTrue(UpdateAutoCheck.isCheckDue(true, 1_000L, 1_000L + 24 * hour))
        assertFalse(UpdateAutoCheck.isCheckDue(true, 1_000L, 1_000L + 23 * hour))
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
    }
}
