package dev.clawseed.demo

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class WorkLeaseTrackerTest {
    @Test
    fun multipleSourcesKeepWorkAliveUntilAllRelease() {
        val transitions = mutableListOf<Boolean>()
        val tracker = WorkLeaseTracker(onActiveChanged = { transitions += it })
        val chat = WorkLeaseTracker.CHAT_GENERATION
        val task = WorkLeaseTracker.scheduledTask("t1")

        tracker.acquire(chat, 10_000, nowMs = 0)
        tracker.acquire(task, 10_000, nowMs = 100)
        assertTrue(tracker.isActive(200))
        assertEquals(setOf(chat, task), tracker.activeTokens(200))

        assertTrue(tracker.release(chat, nowMs = 300))
        assertTrue(tracker.isActive(300))
        assertEquals(setOf(task), tracker.activeTokens(300))

        assertTrue(tracker.release(task, nowMs = 400))
        assertFalse(tracker.isActive(400))
        assertEquals(listOf(true, false), transitions)
    }

    @Test
    fun duplicateAcquireAndReleaseAreIdempotent() {
        val transitions = mutableListOf<Boolean>()
        val tracker = WorkLeaseTracker(onActiveChanged = { transitions += it })
        val token = WorkLeaseTracker.WEBDAV_BACKUP

        tracker.acquire(token, 10_000, nowMs = 0)
        tracker.acquire(token, 10_000, nowMs = 100)
        assertTrue(tracker.release(token, nowMs = 200))
        assertFalse(tracker.release(token, nowMs = 300))
        assertFalse(tracker.isActive(300))
        assertTrue(tracker.activeTokens(300).isEmpty())
        assertEquals(listOf(true, false), transitions)
    }

    @Test
    fun leasesExpireAtTheirDeadlineAndCanBeSwept() {
        val transitions = mutableListOf<Boolean>()
        val tracker = WorkLeaseTracker(onActiveChanged = { transitions += it })
        val token = WorkLeaseTracker.BACKGROUND_COMMAND

        tracker.acquire(token, 5_000, nowMs = 0)
        assertTrue(tracker.isActive(4_999))
        assertFalse(tracker.isActive(5_000))
        assertNull(tracker.lease(token, 5_000))

        val expired = tracker.sweep(5_000)
        assertTrue(expired.isEmpty())
        assertFalse(tracker.renew(token, nowMs = 5_001))

        tracker.acquire(token, 5_000, nowMs = 10_000)
        assertTrue(tracker.sweep(15_000).contains(token))
        assertFalse(tracker.isActive(15_000))
        assertTrue(transitions.isNotEmpty())
    }

    @Test
    fun renewExtendsOnlyLiveLeasesAndSweepsExpiredOnes() {
        val tracker = WorkLeaseTracker()
        val token = WorkLeaseTracker.CHAT_GENERATION
        val stale = WorkLeaseTracker.scheduledTask("stale")

        tracker.acquire(token, 1_000, nowMs = 0)
        tracker.acquire(stale, 1_000, nowMs = 0)
        assertTrue(tracker.renew(token, nowMs = 800, ttlMs = 2_000))
        assertEquals(2_800, tracker.lease(token, 800)!!.expiresAtMs)
        assertTrue(tracker.isActive(2_799))
        assertNull(tracker.lease(stale, 2_799))
        assertTrue(tracker.renew(token, nowMs = 2_000))
        assertTrue(tracker.isActive(3_999))
        assertFalse(tracker.isActive(4_000))
    }

    @Test
    fun ttlIsClampedAndOverflowIsSaturated() {
        val tracker = WorkLeaseTracker(maxTtlMs = 10_000)
        val token = WorkLeaseTracker.CHAT_GENERATION
        val lease = tracker.acquire(token, 60_000, nowMs = 0)
        assertEquals(10_000, lease.ttlMs)
        assertEquals(10_000, lease.expiresAtMs)

        val nearOverflow = tracker.acquire(token, 10_000, nowMs = Long.MAX_VALUE - 5)
        assertEquals(Long.MAX_VALUE, nearOverflow.expiresAtMs)
    }

    @Test
    fun transientPollFailurePreservesLeaseUntilOriginalDeadline() {
        val tracker = WorkLeaseTracker()
        val token = WorkLeaseTracker.BACKGROUND_COMMAND

        // Successful poll with active jobs starts the lease.
        tracker.update(token, active = true, ttlMs = 10_000, nowMs = 100)
        // Poll failure (null) must not release or extend the existing lease.
        tracker.update(token, active = null, ttlMs = 10_000, nowMs = 1_000)
        assertTrue(tracker.isActive(10_099))
        assertFalse(tracker.isActive(10_100))

        // A later successful poll confirms idle and releases immediately.
        tracker.acquire(token, 10_000, nowMs = 200)
        tracker.update(token, active = false, ttlMs = 10_000, nowMs = 300)
        assertFalse(tracker.isActive(300))
    }

    @Test
    fun clearReleasesEverythingAndNotifiesOnce() {
        val transitions = mutableListOf<Boolean>()
        val tracker = WorkLeaseTracker(onActiveChanged = { transitions += it })
        tracker.acquire(WorkLeaseTracker.CHAT_GENERATION, 10_000, nowMs = 0)
        tracker.acquire(WorkLeaseTracker.scheduledTask("t"), 10_000, nowMs = 0)

        val removed = tracker.clear(nowMs = 1_000)
        assertEquals(2, removed.size)
        assertFalse(tracker.isActive(1_000))
        assertEquals(listOf(true, false), transitions)
    }

    @Test
    fun nextExpiryTracksEarliestLiveLease() {
        val tracker = WorkLeaseTracker()
        tracker.acquire(WorkLeaseTracker.CHAT_GENERATION, 5_000, nowMs = 0)
        tracker.acquire(WorkLeaseTracker.WEBDAV_BACKUP, 3_000, nowMs = 0)
        assertEquals(3_000L, tracker.nextExpiryMs(100))
        assertEquals(5_000L, tracker.nextExpiryMs(3_000))
        assertNull(tracker.nextExpiryMs(5_000))
    }
}
