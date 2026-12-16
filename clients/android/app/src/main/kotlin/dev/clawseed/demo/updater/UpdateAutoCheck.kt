package dev.clawseed.demo.updater

import android.content.Context
import dev.clawseed.demo.data.LocalStore
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** Background update checks shared by app startup and the About screen badge. */
object UpdateAutoCheck {
    const val INTERVAL_MILLIS = 24L * 60 * 60 * 1000

    private val mutex = Mutex()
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

    /** Checks GitHub at most once per interval when automatic checks are enabled. */
    suspend fun checkIfDue(context: Context, store: LocalStore) = mutex.withLock {
        val appContext = context.applicationContext
        if (!isCheckDue(store.autoCheckUpdates.first(), store.lastUpdateCheckAt.first(), System.currentTimeMillis())) {
            return@withLock
        }
        val now = System.currentTimeMillis()
        try {
            val info = AppUpdateChecker(appContext).checkUpdate()
            store.setLastUpdateCheckAt(now)
            store.setAvailableUpdateVersion(info?.versionName)
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            // Automatic checks stay quiet on network/API failures and still
            // respect the daily throttle before trying again.
            runCatching { store.setLastUpdateCheckAt(now) }
        }
    }
}
