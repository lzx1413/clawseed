package dev.clawseed.demo.scheduled

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import android.util.Log
import dev.clawseed.demo.ClawseedService
import java.util.Calendar

object ScheduledTaskManager {

    private const val TAG = "ScheduledTaskManager"

    /**
     * Persist [ScheduledTask.nextTriggerAt] and register the alarm for [task].
     *
     * Persisting the exact trigger lets [ScheduledTask.claimRun] reject stale
     * pending intents (for example an alarm delivered after the task was edited).
     */
    suspend fun scheduleAlarm(context: Context, task: ScheduledTask) {
        if (!task.enabled) {
            cancelAlarm(context, task.id)
            return
        }
        val triggerMillis = runCatching { resolveTrigger(task, System.currentTimeMillis()) }.getOrNull()
        if (triggerMillis == null) {
            Log.w(TAG, "Task ${task.id} has an invalid schedule, cancelling alarm")
            cancelAlarm(context, task.id)
            return
        }
        val effective = ScheduledTaskStore(context).setNextTrigger(task.id, triggerMillis)
        if (effective == null) {
            cancelAlarm(context, task.id)
            return
        }
        install(context, effective, triggerMillis)
    }

    private fun resolveTrigger(task: ScheduledTask, nowMillis: Long): Long {
        val stored = task.nextTriggerAt
        if (stored != null && (task.isAi || stored > nowMillis)) return stored
        return nextTriggerMillis(task, nowMillis)
    }

    private fun install(context: Context, task: ScheduledTask, triggerMillis: Long) {
        if (!task.enabled) {
            cancelAlarm(context, task.id)
            return
        }

        val alarmManager = context.getSystemService(Context.ALARM_SERVICE) as AlarmManager
        val pendingIntent = createPendingIntent(context, task.id, triggerMillis)

        // Android 12+: check exact alarm permission
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            if (alarmManager.canScheduleExactAlarms()) {
                runCatching {
                    alarmManager.setExactAndAllowWhileIdle(
                        AlarmManager.RTC_WAKEUP,
                        triggerMillis,
                        pendingIntent,
                    )
                }.onFailure {
                    alarmManager.setAndAllowWhileIdle(
                        AlarmManager.RTC_WAKEUP,
                        triggerMillis,
                        pendingIntent,
                    )
                }
            } else {
                alarmManager.setAndAllowWhileIdle(
                    AlarmManager.RTC_WAKEUP,
                    triggerMillis,
                    pendingIntent,
                )
            }
        } else {
            alarmManager.setExactAndAllowWhileIdle(
                AlarmManager.RTC_WAKEUP,
                triggerMillis,
                pendingIntent,
            )
        }

        Log.i(TAG, "Scheduled alarm for task ${task.id} at $triggerMillis")
    }

    fun cancelAlarm(context: Context, taskId: String) {
        val alarmManager = context.getSystemService(Context.ALARM_SERVICE) as AlarmManager
        alarmManager.cancel(createPendingIntent(context, taskId))
    }

    suspend fun rescheduleAll(context: Context, recompute: Boolean = false) {
        val store = ScheduledTaskStore(context)
        val tasks = store.tasksAsList().filter { it.enabled }
        for (task in tasks) {
            try {
                scheduleAlarm(context, if (recompute) task.copy(nextTriggerAt = null) else task)
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                Log.w(TAG, "Failed to reschedule task ${task.id}", e)
            }
        }
        Log.i(TAG, "Rescheduled ${tasks.size} enabled tasks")
    }

    /**
     * Called after a task finishes. When [consumeOnce] is true the task was
     * triggered by its alarm, so a one-shot task is disabled and cleared;
     * a manual run leaves the existing schedule untouched.
     */
    suspend fun onTaskFired(context: Context, taskId: String, consumeOnce: Boolean = true) {
        val store = ScheduledTaskStore(context)

        if (!consumeOnce) {
            store.updateTaskById(taskId) { current ->
                current.copy(lastRunAt = System.currentTimeMillis())
            }
            return
        }

        var shouldReschedule = false
        store.updateTaskById(taskId) { current ->
            val updated = current.copy(lastRunAt = System.currentTimeMillis())
            if (current.repeat == TaskRepeat.ONCE) {
                shouldReschedule = false
                updated.copy(enabled = false, nextTriggerAt = null)
            } else {
                val now = System.currentTimeMillis()
                val next = if (current.isAi) current.nextTriggerAt?.takeIf { it > now } else null
                val cleaned = updated.copy(nextTriggerAt = next)
                shouldReschedule = cleaned.enabled
                cleaned
            }
        }

        val task = store.tasksAsList().find { it.id == taskId }
        if (shouldReschedule && task != null && task.enabled) {
            scheduleAlarm(context, task)
        } else {
            cancelAlarm(context, taskId)
        }
    }

    fun nextTriggerMillis(task: ScheduledTask, nowMillis: Long = System.currentTimeMillis()): Long {
        require(task.hour in 0..23 && task.minute in 0..59)
        val now = Calendar.getInstance().apply { timeInMillis = nowMillis }
        val target = (now.clone() as Calendar).apply {
            set(Calendar.HOUR_OF_DAY, task.hour)
            set(Calendar.MINUTE, task.minute)
            set(Calendar.SECOND, 0)
            set(Calendar.MILLISECOND, 0)
        }

        when (task.repeat) {
            TaskRepeat.ONCE, TaskRepeat.DAILY -> {
                if (target.before(now) || target == now) {
                    target.add(Calendar.DAY_OF_YEAR, 1)
                }
            }
            TaskRepeat.WEEKDAY -> {
                while (target.before(now) || target == now || isWeekend(target)) {
                    target.add(Calendar.DAY_OF_YEAR, 1)
                }
            }
            TaskRepeat.CUSTOM -> {
                require(task.repeatDays.isNotEmpty() && task.repeatDays.all { it in 1..7 })
                while (!target.after(now) || ((target.get(Calendar.DAY_OF_WEEK) + 5) % 7 + 1) !in task.repeatDays) {
                    target.add(Calendar.DAY_OF_YEAR, 1)
                }
            }
        }

        return target.timeInMillis
    }

    private fun isWeekend(cal: Calendar): Boolean {
        val day = cal.get(Calendar.DAY_OF_WEEK)
        return day == Calendar.SATURDAY || day == Calendar.SUNDAY
    }

    private fun createPendingIntent(context: Context, taskId: String, planned: Long = 0): PendingIntent {
        val intent = Intent(context, ClawseedService::class.java).apply {
            putExtra(ClawseedService.EXTRA_TASK_ID, taskId)
            putExtra(ClawseedService.EXTRA_PLANNED_AT, planned)
        }
        return PendingIntent.getService(
            context,
            taskId.hashCode(),
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }
}
