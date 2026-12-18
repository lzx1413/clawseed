package dev.clawseed.demo

/**
 * Tracks independent background-execution leases (chat generation, scheduled
 * tasks, WebDAV backup, background commands, alarms) with bounded TTLs.
 *
 * This is pure JVM logic: callers pass a monotonic clock timestamp so tests can
 * drive time deterministically. The tracker decides *whether* work is active;
 * the Android service owns the single `PARTIAL_WAKE_LOCK` that mirrors it.
 */
internal class WorkLeaseTracker(
    private val onActiveChanged: (Boolean) -> Unit = {},
    private val maxTtlMs: Long = MAX_TTL_MS,
) {
    data class Lease(
        val token: String,
        val acquiredAtMs: Long,
        val expiresAtMs: Long,
        val ttlMs: Long,
    )

    private val lock = Any()
    private val leases = LinkedHashMap<String, Lease>()

    init {
        require(maxTtlMs > 0) { "maxTtlMs must be positive" }
    }

    /**
     * Acquires (or refreshes) a lease for [token]. Re-acquiring an active token
     * restarts its TTL and updates the stored acquisition timestamp.
     */
    fun acquire(token: String, ttlMs: Long, nowMs: Long): Lease {
        require(token.isNotBlank()) { "lease token must not be blank" }
        require(ttlMs > 0) { "lease ttl must be positive" }
        val boundedTtl = ttlMs.coerceAtMost(maxTtlMs)
        var activated = false
        val lease: Lease
        synchronized(lock) {
            val wasActive = pruneLocked(nowMs)
            lease = Lease(
                token = token,
                acquiredAtMs = nowMs,
                expiresAtMs = saturatingAdd(nowMs, boundedTtl),
                ttlMs = boundedTtl,
            )
            leases[token] = lease
            activated = !wasActive
        }
        if (activated) notifyActiveChanged(true)
        return lease
    }

    /**
     * Extends a live lease. Expired or unknown tokens return false and are not
     * resurrected; callers that still have work should [acquire] again.
     */
    fun renew(token: String, nowMs: Long, ttlMs: Long? = null): Boolean {
        val renewed: Boolean
        synchronized(lock) {
            pruneLocked(nowMs)
            val current = leases[token]
            renewed = if (current == null) {
                false
            } else {
                val boundedTtl = (ttlMs ?: current.ttlMs).coerceAtMost(maxTtlMs)
                leases[token] = current.copy(
                    expiresAtMs = saturatingAdd(nowMs, boundedTtl),
                    ttlMs = boundedTtl,
                )
                true
            }
        }
        if (!renewed) sweep(nowMs)
        return renewed
    }

    /** Releases [token] if present. Partial releases keep other leases active. */
    fun release(token: String, nowMs: Long): Boolean {
        var deactivated = false
        val removed: Boolean
        synchronized(lock) {
            val wasActive = pruneLocked(nowMs)
            removed = leases.remove(token) != null
            if (wasActive && leases.isEmpty()) deactivated = true
        }
        if (deactivated) notifyActiveChanged(false)
        return removed
    }

    /**
     * Applies a polled active flag: `true` acquires/refreshes, `false` releases,
     * and `null` (transient poll failure) leaves the existing bounded lease
     * untouched so it expires at its original deadline.
     */
    fun update(token: String, active: Boolean?, ttlMs: Long, nowMs: Long) {
        when (active) {
            true -> acquire(token, ttlMs, nowMs)
            false -> release(token, nowMs)
            null -> sweep(nowMs)
        }
    }

    /** Removes expired leases and returns their tokens. */
    fun sweep(nowMs: Long): List<String> {
        var deactivated = false
        val expired = mutableListOf<String>()
        synchronized(lock) {
            val wasActive = leases.isNotEmpty()
            val iterator = leases.entries.iterator()
            while (iterator.hasNext()) {
                val entry = iterator.next()
                if (entry.value.expiresAtMs <= nowMs) {
                    expired += entry.key
                    iterator.remove()
                }
            }
            if (wasActive && leases.isEmpty()) deactivated = true
        }
        if (deactivated) notifyActiveChanged(false)
        return expired
    }

    fun isActive(nowMs: Long): Boolean = synchronized(lock) { pruneLocked(nowMs) }

    fun activeTokens(nowMs: Long): Set<String> = synchronized(lock) {
        pruneLocked(nowMs)
        leases.keys.toSet()
    }

    fun lease(token: String, nowMs: Long): Lease? = synchronized(lock) {
        pruneLocked(nowMs)
        leases[token]
    }

    fun nextExpiryMs(nowMs: Long): Long? = synchronized(lock) {
        pruneLocked(nowMs)
        leases.values.minOfOrNull { it.expiresAtMs }
    }

    /** Releases every lease, e.g. when the hosting service is destroyed. */
    fun clear(nowMs: Long): List<String> {
        var deactivated = false
        val removed: List<String>
        synchronized(lock) {
            val wasActive = pruneLocked(nowMs)
            removed = leases.keys.toList()
            leases.clear()
            if (wasActive && removed.isNotEmpty()) deactivated = true
        }
        if (deactivated) notifyActiveChanged(false)
        return removed
    }

    private fun pruneLocked(nowMs: Long): Boolean {
        val iterator = leases.entries.iterator()
        while (iterator.hasNext()) {
            if (iterator.next().value.expiresAtMs <= nowMs) iterator.remove()
        }
        return leases.isNotEmpty()
    }

    private fun notifyActiveChanged(active: Boolean) {
        runCatching { onActiveChanged(active) }
    }

    companion object {
        /** Hard ceiling for a single lease before it must be refreshed. */
        const val MAX_TTL_MS = 65 * 60 * 1000L

        const val CHAT_GENERATION = "chat-generation"
        const val WEBDAV_BACKUP = "webdav-backup"
        const val BACKGROUND_COMMAND = "background-command"

        fun scheduledTask(taskId: String): String = "scheduled-task:$taskId"
        fun alarm(taskId: String): String = "alarm:$taskId"

        private fun saturatingAdd(base: Long, delta: Long): Long =
            if (base > Long.MAX_VALUE - delta) Long.MAX_VALUE else base + delta
    }
}
