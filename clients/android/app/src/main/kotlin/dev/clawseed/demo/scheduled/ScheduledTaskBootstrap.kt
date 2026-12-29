package dev.clawseed.demo.scheduled

import android.content.Context
import android.util.Log
import dev.clawseed.sdk.android.ClawSeedAndroid
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** One-time per-process scheduled-task initialization (safe across Activity recreation). */
object ScheduledTaskBootstrap {
    private const val TAG = "ScheduledTaskBootstrap"

    @Volatile private var started = false
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    fun ensureStarted(context: Context) {
        if (started) return
        synchronized(this) {
            if (started) return
            started = true
        }
        val appContext = context.applicationContext
        scope.launch {
            runCatching { ScheduledTaskManager.rescheduleAll(appContext) }
                .onFailure { Log.w(TAG, "Failed to reschedule scheduled tasks", it) }
            runCatching { ScheduledTaskStore(appContext).ensureDefaultTasks(appContext) }
                .onFailure { Log.w(TAG, "Failed to seed default scheduled tasks", it) }
            val ready = withTimeoutOrNull(15_000) { ClawSeedAndroid.awaitInit(); true } ?: false
            if (ready) {
                runCatching { TaskSessionSync.sync(appContext) }
                    .onFailure { Log.w(TAG, "Failed to sync task-bound sessions", it) }
            }
        }
    }
}
