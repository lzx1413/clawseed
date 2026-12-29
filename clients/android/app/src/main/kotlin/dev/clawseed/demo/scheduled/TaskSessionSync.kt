package dev.clawseed.demo.scheduled

import android.content.Context
import android.util.Log
import dev.clawseed.demo.data.LocalStore
import dev.clawseed.sdk.android.ClawSeedAndroid
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/**
 * Synchronizes which sessions are owned by scheduled tasks to the gateway so
 * they can be excluded from archiving (manual and auto-archive).
 */
object TaskSessionSync {
    private const val TAG = "TaskSessionSync"
    private val mutex = Mutex()

    suspend fun sync(context: Context) {
        if (!ClawSeedAndroid.isInitialized) return
        val appContext = context.applicationContext
        mutex.withLock {
            try {
                val current = ScheduledTaskStore(appContext).tasksAsList().taskSessionIds()
                val localStore = LocalStore(appContext)
                val previous = localStore.taskBoundSessionIds.first()
                val toMark = current - previous
                val toUnmark = previous - current
                if (toMark.isEmpty() && toUnmark.isEmpty()) return@withLock

                val gateway = ClawSeedAndroid.gatewayClient()
                val marked = mutableSetOf<String>()
                for (id in toMark) {
                    // Task sessions are never archived; restore one if an older
                    // build or auto-archive sweep archived it before marking.
                    if (gateway.updateSession(id, archived = false, taskBound = true).isSuccess) {
                        marked += id
                    }
                }
                val unmarked = mutableSetOf<String>()
                for (id in toUnmark) {
                    if (gateway.updateSession(id, taskBound = false).isSuccess) {
                        unmarked += id
                    }
                }
                val next = (previous - unmarked) + marked
                if (next != previous) localStore.setTaskBoundSessionIds(next)
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                Log.w(TAG, "Failed to sync task-bound sessions", e)
            }
        }
    }
}
