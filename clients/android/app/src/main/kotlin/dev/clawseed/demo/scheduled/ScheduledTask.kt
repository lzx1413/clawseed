package dev.clawseed.demo.scheduled

import androidx.annotation.StringRes
import dev.clawseed.demo.R
import kotlinx.serialization.Serializable
import java.util.UUID

@Serializable
data class ScheduledTask(
    val id: String = UUID.randomUUID().toString(),
    val name: String,
    val message: String,
    val hour: Int,
    val minute: Int,
    val repeat: TaskRepeat = TaskRepeat.DAILY,
    val enabled: Boolean = true,
    val sessionId: String? = null,
    val lastRunAt: Long? = null,
    val lastStatus: TaskStatus? = null,
    val lastResult: String? = null,
    val lastError: String? = null,
    val isAlarm: Boolean = false,
    val isWebDavBackup: Boolean = false,
    val repeatDays: List<Int> = emptyList(),
    val persona: String? = null,
    val sessionMode: TaskSessionMode? = null,
    val nextTriggerAt: Long? = null,
    val sessionIds: List<String> = emptyList(),
    val runs: List<TaskRun> = emptyList(),
)

@Serializable
enum class TaskRepeat(@StringRes val labelRes: Int) {
    ONCE(R.string.enum_task_repeat_once),
    DAILY(R.string.enum_task_repeat_daily),
    WEEKDAY(R.string.enum_task_repeat_weekday),
    CUSTOM(R.string.enum_task_repeat_custom),
}

@Serializable
enum class TaskStatus { RUNNING, SUCCESS, FAILED }

@Serializable
enum class TaskSessionMode(@StringRes val labelRes: Int) {
    NEW(R.string.task_mode_new),
    DEDICATED(R.string.task_mode_dedicated),
    EXISTING(R.string.task_mode_existing),
}

@Serializable
data class TaskRun(
    val id: String = UUID.randomUUID().toString(),
    val scheduledAt: Long?,
    val startedAt: Long,
    val finishedAt: Long? = null,
    val sessionId: String,
    val persona: String?,
    val message: String,
    val mode: TaskSessionMode,
    val status: TaskStatus = TaskStatus.RUNNING,
    val summary: String? = null,
    val dispatched: Boolean = false,
)

val ScheduledTask.isAi: Boolean get() = !isAlarm && !isWebDavBackup

/** Session IDs owned by scheduled tasks; they can never be archived. */
fun List<ScheduledTask>.taskSessionIds(): Set<String> =
    filter { it.isAi && it.sessionMode in setOf(TaskSessionMode.DEDICATED, TaskSessionMode.NEW) }
        .flatMap { it.sessionIds }
        .toSet()

fun ScheduledTask.migrateBinding(): ScheduledTask {
    if (!isAi || sessionMode != null) return this
    return if (sessionId.isNullOrBlank()) {
        copy(sessionMode = TaskSessionMode.DEDICATED, persona = "default", sessionId = null)
    } else {
        // The gateway owns the binding of an existing session.
        copy(sessionMode = TaskSessionMode.EXISTING)
    }
}

fun ScheduledTask.claimRun(
    planned: Long?,
    now: Long,
    sessionOverride: String? = null,
    defaultPersona: String = "default",
): ScheduledTask? {
    if (!isAi || planned != null && (!enabled || nextTriggerAt != null && planned != nextTriggerAt)) return null
    val task = migrateBinding()
    val mode = requireNotNull(task.sessionMode)
    val target = when (mode) {
        TaskSessionMode.NEW -> sessionOverride?.takeIf { it.isNotBlank() } ?: UUID.randomUUID().toString()
        TaskSessionMode.DEDICATED -> task.sessionId?.takeIf { it.isNotBlank() }
            ?: sessionOverride?.takeIf { it.isNotBlank() }
            ?: UUID.randomUUID().toString()
        TaskSessionMode.EXISTING -> task.sessionId?.takeIf { it.isNotBlank() } ?: return null
    }
    val resolvedPersona = task.persona?.takeIf { it.isNotBlank() && it != "default" }
        ?: defaultPersona.takeIf { it.isNotBlank() } ?: "default"
    val run = TaskRun(scheduledAt = planned, startedAt = now, sessionId = target,
        persona = resolvedPersona, message = task.message, mode = mode)
    return task.copy(
        sessionId = if (mode == TaskSessionMode.NEW) null else target,
        sessionIds = (task.sessionIds + target).distinct().takeLast(50),
        enabled = task.enabled && (planned == null || repeat != TaskRepeat.ONCE),
        nextTriggerAt = when {
            planned == null -> nextTriggerAt
            repeat == TaskRepeat.ONCE -> null
            else -> ScheduledTaskManager.nextTriggerMillis(task, now)
        },
        runs = (task.runs + run).takeLast(50), lastRunAt = now, lastStatus = run.status,
        lastResult = null, lastError = null,
    )
}

/** Prepare a backed-up task for import without inheriting another device's schedule state. */
fun ScheduledTask.sanitizeForImport(): ScheduledTask? {
    if (hour !in 0..23 || minute !in 0..59) return null
    val days = repeatDays.filter { it in 1..7 }.distinct().sorted()
    if (repeat == TaskRepeat.CUSTOM && days.isEmpty()) return null
    val migrated = migrateBinding().copy(
        repeatDays = if (repeat == TaskRepeat.CUSTOM) days else emptyList(),
        nextTriggerAt = null,
        runs = runs.filter { it.finishedAt != null }.takeLast(50),
    )
    return if (migrated.lastStatus == TaskStatus.RUNNING) {
        migrated.copy(lastStatus = null, lastResult = null, lastError = null)
    } else {
        migrated
    }
}
