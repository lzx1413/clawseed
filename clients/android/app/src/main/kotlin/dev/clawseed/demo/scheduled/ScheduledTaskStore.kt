package dev.clawseed.demo.scheduled

import android.content.Context
import android.util.Log
import androidx.datastore.core.DataStore
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.edit
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.preferencesDataStore
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import dev.clawseed.demo.R
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.decodeFromJsonElement
import java.util.UUID

private val Context.taskDataStore: DataStore<Preferences> by preferencesDataStore(name = "scheduled_tasks_prefs")

class ScheduledTaskStore(private val context: Context) {

    private val store get() = context.taskDataStore
    private companion object {
        val mutex = Mutex()
        const val TAG = "ScheduledTaskStore"
    }
    private val json = Json {
        ignoreUnknownKeys = true
        coerceInputValues = true
    }

    private val KEY_TASKS = stringPreferencesKey("tasks_json")
    private val KEY_TASK_ORDER = stringPreferencesKey("task_order_json")

    private data class DecodedTasks(val tasks: List<ScheduledTask>, val complete: Boolean)

    private fun decode(raw: String): DecodedTasks {
        val root = runCatching { json.parseToJsonElement(raw) }.getOrNull()
            ?: return DecodedTasks(emptyList(), false)
        val array = root as? JsonArray ?: return DecodedTasks(emptyList(), false)
        var complete = true
        val tasks = array.mapNotNull { element ->
            runCatching { json.decodeFromJsonElement(ScheduledTask.serializer(), element) }
                .onFailure {
                    complete = false
                    Log.w(TAG, "Failed to decode a scheduled task", it)
                }
                .getOrNull()
        }.map { it.migrateBinding() }
        return DecodedTasks(tasks, complete)
    }

    val tasks: Flow<List<ScheduledTask>> = store.data.map { prefs ->
        val raw = prefs[KEY_TASKS] ?: "[]"
        decode(raw).tasks
    }

    suspend fun tasksAsList(): List<ScheduledTask> = tasks.first()

    /** User-defined display order for scheduled-task session groups (task IDs). */
    val taskOrder: Flow<List<String>> = store.data.map { prefs ->
        val raw = prefs[KEY_TASK_ORDER] ?: return@map emptyList()
        runCatching { json.decodeFromString<List<String>>(raw) }.getOrDefault(emptyList())
    }

    suspend fun saveTaskOrder(taskIds: List<String>) = mutex.withLock {
        store.edit { prefs ->
            prefs[KEY_TASK_ORDER] = json.encodeToString(taskIds.distinct())
        }
    }

    /** Read the current tasks while holding [mutex]; returns null if the stored JSON is damaged. */
    private suspend fun readLocked(): List<ScheduledTask>? {
        val raw = store.data.first()[KEY_TASKS] ?: "[]"
        val decoded = decode(raw)
        if (!decoded.complete) {
            Log.w(TAG, "Scheduled tasks JSON is partially invalid; refusing to overwrite it")
            return null
        }
        return decoded.tasks
    }

    /** Ensure built-in default tasks exist (idempotent — skips if already seeded). */
    suspend fun ensureDefaultTasks(context: android.content.Context) {
        var created: ScheduledTask? = null
        mutex.withLock {
            val current = readLocked() ?: return@withLock
            if (current.any { it.id == "memory_curator" }) return@withLock
            val task = ScheduledTask(
                id = "memory_curator",
                name = context.getString(R.string.task_default_curator_name),
                message = context.getString(R.string.task_default_curator_message),
                hour = 21,
                minute = 0,
                repeat = TaskRepeat.DAILY,
                enabled = true,
                persona = "default",
                sessionMode = TaskSessionMode.DEDICATED,
            )
            saveTasks(current + task)
            created = task
        }
        created?.let { ScheduledTaskManager.scheduleAlarm(context, it) }
    }

    suspend fun addTask(task: ScheduledTask) = mutex.withLock {
        val current = readLocked() ?: return@withLock
        saveTasks(current + task)
    }

    suspend fun deleteTask(taskId: String) = mutex.withLock {
        val current = readLocked() ?: return@withLock
        saveTasks(current.filter { it.id != taskId })
    }

    suspend fun updateTaskById(
        taskId: String,
        transform: (ScheduledTask) -> ScheduledTask?,
    ) = mutex.withLock {
        val current = readLocked() ?: return@withLock
        val updated = current.map { task ->
            if (task.id == taskId) transform(task) ?: task else task
        }
        saveTasks(updated)
    }

    /** Persist the next trigger for an enabled task. Returns null if it is missing or disabled. */
    suspend fun setNextTrigger(taskId: String, triggerMillis: Long): ScheduledTask? = mutex.withLock {
        val current = readLocked() ?: return@withLock null
        var scheduled: ScheduledTask? = null
        val updated = current.map { task ->
            if (task.id == taskId && task.enabled) {
                task.copy(nextTriggerAt = triggerMillis).also { scheduled = it }
            } else {
                task
            }
        }
        if (scheduled != null) saveTasks(updated)
        scheduled
    }

    /** Import a list of tasks, generating new IDs for any that collide with existing. */
    suspend fun importTasks(tasks: List<ScheduledTask>) = mutex.withLock {
        val existing = readLocked() ?: return@withLock
        val existingIds = existing.map { it.id }.toMutableSet()
        val merged = existing.toMutableList()
        for (raw in tasks) {
            // Built-in WebDAV automation is managed by its settings, never by a data import.
            if (raw.isWebDavBackup) continue
            val task = raw.sanitizeForImport() ?: continue
            val entry = if (existingIds.add(task.id)) {
                task
            } else {
                var newId: String
                do {
                    newId = UUID.randomUUID().toString()
                } while (!existingIds.add(newId))
                task.copy(
                    id = newId,
                    nextTriggerAt = null,
                    sessionId = if (task.sessionMode == TaskSessionMode.DEDICATED) null else task.sessionId,
                    sessionIds = emptyList(),
                    runs = emptyList(),
                    lastRunAt = null,
                    lastStatus = null,
                    lastResult = null,
                    lastError = null,
                )
            }
            merged.add(entry)
        }
        saveTasks(merged)
    }

    suspend fun claim(
        taskId: String,
        planned: Long?,
        sessionOverride: String? = null,
        defaultPersona: String = "default",
    ): ScheduledTask? = mutex.withLock {
        val current = readLocked() ?: return@withLock null
        var claimed: ScheduledTask? = null
        val updated = current.map { task ->
            if (task.id == taskId) {
                val next = task.claimRun(planned, System.currentTimeMillis(), sessionOverride, defaultPersona)
                if (next != null) {
                    claimed = next
                    next
                } else {
                    task
                }
            } else {
                task
            }
        }
        if (claimed != null) saveTasks(updated)
        claimed
    }

    suspend fun finishRun(taskId: String, id: String, status: TaskStatus, summary: String, pause: Boolean = false) =
        mutex.withLock {
            val current = readLocked() ?: return@withLock
            val updated = current.map { task ->
                if (task.id != taskId) return@map task
                val run = task.runs.find { it.id == id && it.finishedAt == null } ?: return@map task
                val finished = run.copy(status = status, summary = summary.take(500), finishedAt = System.currentTimeMillis())
                val latest = task.runs.last().id == id
                task.copy(
                    enabled = task.enabled && !pause,
                    runs = task.runs.map { if (it.id == id) finished else it },
                    lastStatus = if (latest) status else task.lastStatus,
                    lastResult = if (!latest) task.lastResult else finished.summary.takeIf { status == TaskStatus.SUCCESS },
                    lastError = if (!latest) task.lastError else finished.summary.takeUnless { status == TaskStatus.SUCCESS },
                )
            }
            saveTasks(updated)
        }

    suspend fun markDispatched(taskId: String, id: String) = mutex.withLock {
        val current = readLocked() ?: return@withLock
        val updated = current.map { task ->
            task.copy(runs = task.runs.map { run ->
                if (run.id == id && run.finishedAt == null) run.copy(dispatched = true) else run
            })
        }
        saveTasks(updated)
    }

    suspend fun resetInterruptedRuns() = mutex.withLock {
        val interrupted = context.getString(R.string.task_error_interrupted)
        val current = readLocked() ?: return@withLock
        val updated = current.map { task ->
            val runs = task.runs.map { run ->
                if (run.finishedAt == null && run.status == TaskStatus.RUNNING) {
                    run.copy(status = TaskStatus.FAILED, finishedAt = System.currentTimeMillis(), summary = interrupted)
                } else run
            }
            if (runs == task.runs) task else task.copy(
                runs = runs,
                lastStatus = if (task.lastStatus == TaskStatus.RUNNING) TaskStatus.FAILED else task.lastStatus,
                lastError = if (task.lastStatus == TaskStatus.RUNNING) interrupted else task.lastError,
            )
        }
        saveTasks(updated)
    }

    private suspend fun saveTasks(tasks: List<ScheduledTask>) {
        store.edit { prefs ->
            prefs[KEY_TASKS] = json.encodeToString(tasks)
        }
    }
}
