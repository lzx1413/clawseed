package dev.clawseed.demo.scheduled

import android.content.Context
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

private val Context.taskDataStore: DataStore<Preferences> by preferencesDataStore(name = "scheduled_tasks_prefs")

class ScheduledTaskStore(private val context: Context) {

    private val store get() = context.taskDataStore
    private companion object { val mutex = Mutex() }
    private val json = Json { ignoreUnknownKeys = true }

    private val KEY_TASKS = stringPreferencesKey("tasks_json")

    val tasks: Flow<List<ScheduledTask>> = store.data.map { prefs ->
        val raw = prefs[KEY_TASKS] ?: "[]"
        runCatching {
            json.decodeFromString<List<ScheduledTask>>(raw).map { it.migrateBinding() }
        }.getOrDefault(emptyList())
    }

    suspend fun tasksAsList(): List<ScheduledTask> = tasks.first()

    /** Ensure built-in default tasks exist (idempotent — skips if already seeded). */
    suspend fun ensureDefaultTasks(context: android.content.Context) {
        val current = tasksAsList()
        val curatorExists = current.any { it.id == "memory_curator" }
        if (!curatorExists) {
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
            addTask(task)
            ScheduledTaskManager.scheduleAlarm(context, task)
        }
    }

    suspend fun addTask(task: ScheduledTask) = mutex.withLock {
        val current = tasksAsList().toMutableList()
        current.add(task)
        saveTasks(current)
    }

    suspend fun deleteTask(taskId: String) = mutex.withLock {
        val current = tasksAsList().filter { it.id != taskId }
        saveTasks(current)
    }

    suspend fun updateTaskById(
        taskId: String,
        transform: (ScheduledTask) -> ScheduledTask?,
    ) = mutex.withLock {
        val current = tasksAsList()
        val updated = current.map { task ->
            if (task.id == taskId) transform(task) ?: task else task
        }
        saveTasks(updated)
    }

    /** Import a list of tasks, generating new IDs for any that collide with existing. */
    suspend fun importTasks(tasks: List<ScheduledTask>) = mutex.withLock {
        val existing = tasksAsList()
        val existingIds = existing.map { it.id }.toMutableSet()
        val merged = existing.toMutableList()
        for (task in tasks) {
            // Built-in WebDAV automation is managed by its settings, never by a data import.
            if (task.isWebDavBackup) continue
            if (!existingIds.add(task.id)) {
                // Generate a new ID to avoid collision
                merged.add(task.copy(id = java.util.UUID.randomUUID().toString(), nextTriggerAt = null,
                    sessionId = if (task.sessionMode == TaskSessionMode.DEDICATED) null else task.sessionId,
                    sessionIds = emptyList(), runs = emptyList()).migrateBinding())
            } else {
                merged.add(task.migrateBinding())
            }
        }
        saveTasks(merged)
    }

    suspend fun claim(taskId: String, planned: Long?): ScheduledTask? {
        var claimed: ScheduledTask? = null
        updateTaskById(taskId) { current ->
            claimed = current.claimRun(planned, System.currentTimeMillis())
            claimed ?: current
        }
        return claimed
    }

    suspend fun finishRun(taskId: String, id: String, status: TaskStatus, summary: String, pause: Boolean = false) {
        updateTaskById(taskId) { task ->
            val run = task.runs.find { it.id == id && it.finishedAt == null } ?: return@updateTaskById task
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
    }

    suspend fun markDispatched(taskId: String, id: String) {
        updateTaskById(taskId) { task ->
            task.copy(runs = task.runs.map { run ->
                if (run.id == id && run.finishedAt == null) run.copy(dispatched = true) else run
            })
        }
    }

    suspend fun resetInterruptedRuns() = mutex.withLock {
        val interrupted = context.getString(R.string.task_error_interrupted)
        val current = tasksAsList()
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
