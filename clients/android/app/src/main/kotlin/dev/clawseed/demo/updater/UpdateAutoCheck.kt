package dev.clawseed.demo.updater

import android.content.Context
import dev.clawseed.demo.data.LocalStore
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** Background update checks shared by app startup and the About screen badge. */
object UpdateAutoCheck {
    /** Foreground checks are cheap enough to run after a short cooldown, so a
     *  freshly published release is noticed the next time the app is opened. */
    const val INTERVAL_MILLIS = 2L * 60 * 1000
    const val FAILURE_RETRY_MILLIS = 60L * 1000
    private const val MIN_ATTEMPT_GAP_MILLIS = 30L * 1000

    private val mutex = Mutex()
    private var attemptedInProcess = false
    private var lastAttemptFailed = false
    private var lastAttemptAt = 0L

    fun isCheckDue(
        autoCheckEnabled: Boolean,
        lastCheckAt: Long,
        now: Long,
        intervalMillis: Long = INTERVAL_MILLIS,
    ): Boolean = autoCheckEnabled && (lastCheckAt <= 0L || now - lastCheckAt >= intervalMillis)

    fun hasAvailableUpdate(
        autoCheckEnabled: Boolean,
        availableVersion: String?,
        skippedVersion: String?,
        currentVersion: String,
    ): Boolean {
        if (!autoCheckEnabled || availableVersion.isNullOrBlank() || availableVersion == skippedVersion) {
            return false
        }
        val availableCode = AppUpdateChecker.parseVersionCode(availableVersion) ?: return false
        val currentCode = AppUpdateChecker.parseVersionCode(currentVersion) ?: return false
        return availableCode > currentCode
    }

    /** Checks OSS/GitHub update manifests (with GitHub Releases API fallback)
     *  on process start and thereafter at most once per short foreground
     *  interval; failures retry sooner without clearing the last persisted
     *  update. */
    suspend fun checkIfDue(context: Context, store: LocalStore) = mutex.withLock {
        val appContext = context.applicationContext
        if (!store.autoCheckUpdates.first()) {
            return@withLock
        }
        val now = System.currentTimeMillis()
        if (attemptedInProcess) {
            val gap = if (lastAttemptFailed) FAILURE_RETRY_MILLIS else MIN_ATTEMPT_GAP_MILLIS
            if (now - lastAttemptAt < gap) {
                return@withLock
            }
            if (!lastAttemptFailed &&
                !isCheckDue(true, store.lastUpdateCheckAt.first(), now)
            ) {
                return@withLock
            }
        }
        attemptedInProcess = true
        lastAttemptAt = now
        try {
            val info = AppUpdateChecker(appContext).checkUpdate()
            UpdateStorage.persist(store, info)
            store.setLastUpdateCheckAt(now)
            lastAttemptFailed = false
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            // Keep any previously persisted update and retry shortly instead of
            // suppressing automatic checks for a whole interval.
            lastAttemptFailed = true
        }
    }
}
