package dev.clawseed.demo.ui.scheduled

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import dev.clawseed.demo.data.LocalStore
import dev.clawseed.demo.scheduled.ScheduledTask
import dev.clawseed.demo.scheduled.ScheduledTaskManager
import dev.clawseed.demo.scheduled.ScheduledTaskStore
import dev.clawseed.demo.scheduled.TaskSessionMode
import dev.clawseed.demo.scheduled.TaskSessionSync
import dev.clawseed.sdk.android.ClawSeedAndroid
import dev.clawseed.sdk.core.model.PersonaInfo
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

class ScheduledTasksViewModel(application: Application) : AndroidViewModel(application) {

    private val store = ScheduledTaskStore(application)
    private val localStore = LocalStore(application)

    val tasks: StateFlow<List<ScheduledTask>> = store.tasks
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5000), emptyList())

    val defaultPersonaName: StateFlow<String?> = localStore.defaultPersonaName
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5000), null)

    private val _personas = MutableStateFlow<List<PersonaInfo>>(emptyList())
    val personas: StateFlow<List<PersonaInfo>> = _personas.asStateFlow()

    private val _canScheduleExactAlarms = MutableStateFlow(true)
    val canScheduleExactAlarms: StateFlow<Boolean> = _canScheduleExactAlarms.asStateFlow()

    fun loadPersonas() {
        viewModelScope.launch {
            if (!ClawSeedAndroid.isInitialized) return@launch
            val loaded = runCatching {
                ClawSeedAndroid.gatewayClient().personas().getOrThrow().filter { it.isPersona }
            }.getOrNull() ?: return@launch
            _personas.value = loaded
        }
    }

    fun checkExactAlarmPermission() {
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.S) {
            val alarmManager = getApplication<Application>().getSystemService(android.content.Context.ALARM_SERVICE) as android.app.AlarmManager
            _canScheduleExactAlarms.value = alarmManager.canScheduleExactAlarms()
        }
    }

    fun addTask(task: ScheduledTask) {
        viewModelScope.launch {
            withContext(NonCancellable) {
                store.addTask(task)
                ScheduledTaskManager.scheduleAlarm(getApplication(), task)
                TaskSessionSync.sync(getApplication())
            }
        }
    }

    fun deleteTask(taskId: String) {
        viewModelScope.launch {
            withContext(NonCancellable) {
                ScheduledTaskManager.cancelAlarm(getApplication(), taskId)
                store.deleteTask(taskId)
                TaskSessionSync.sync(getApplication())
            }
        }
    }

    fun updateTask(taskId: String, updated: ScheduledTask) {
        viewModelScope.launch {
            withContext(NonCancellable) {
                store.updateTaskById(taskId) { current ->
                    val mode = updated.sessionMode ?: TaskSessionMode.NEW
                    val currentPersona = current.persona?.takeIf { it.isNotBlank() } ?: "default"
                    val nextPersona = updated.persona?.takeIf { it.isNotBlank() } ?: "default"
                    val personaChanged = currentPersona != nextPersona
                    val sessionId = when (mode) {
                        TaskSessionMode.NEW -> null
                        TaskSessionMode.DEDICATED ->
                            if (current.sessionMode == TaskSessionMode.DEDICATED && !personaChanged) {
                                current.sessionId
                            } else {
                                null
                            }
                        TaskSessionMode.EXISTING -> updated.sessionId
                    }
                    current.copy(
                        name = updated.name,
                        message = updated.message,
                        hour = updated.hour,
                        minute = updated.minute,
                        repeat = updated.repeat,
                        repeatDays = updated.repeatDays,
                        persona = nextPersona,
                        sessionMode = mode,
                        sessionId = sessionId,
                        nextTriggerAt = null,
                    )
                }
                val task = store.tasksAsList().find { it.id == taskId }
                if (task != null && task.enabled) {
                    ScheduledTaskManager.scheduleAlarm(getApplication(), task)
                } else {
                    ScheduledTaskManager.cancelAlarm(getApplication(), taskId)
                }
                TaskSessionSync.sync(getApplication())
            }
        }
    }

    fun toggleTask(taskId: String, enabled: Boolean) {
        viewModelScope.launch {
            withContext(NonCancellable) {
                store.updateTaskById(taskId) { it.copy(enabled = enabled, nextTriggerAt = null) }
                val task = store.tasksAsList().find { it.id == taskId }
                if (task != null) {
                    if (task.enabled) {
                        ScheduledTaskManager.scheduleAlarm(getApplication(), task)
                    } else {
                        ScheduledTaskManager.cancelAlarm(getApplication(), taskId)
                    }
                }
                TaskSessionSync.sync(getApplication())
            }
        }
    }
}