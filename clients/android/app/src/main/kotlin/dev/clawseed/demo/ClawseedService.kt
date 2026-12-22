package dev.clawseed.demo

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.net.Uri
import android.content.Intent
import android.location.Geocoder
import android.location.Location
import android.location.LocationManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.MediaPlayer
import android.media.RingtoneManager
import android.os.Binder
import android.os.IBinder
import android.os.PowerManager
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import androidx.core.app.NotificationCompat
import dev.clawseed.demo.scheduled.ScheduledTask
import dev.clawseed.demo.scheduled.ScheduledTaskManager
import dev.clawseed.demo.R
import dev.clawseed.demo.scheduled.ScheduledTaskStore
import dev.clawseed.demo.scheduled.AlarmSchedule
import dev.clawseed.demo.scheduled.TaskStatus
import dev.clawseed.demo.scheduled.TaskRun
import dev.clawseed.demo.data.LocalStore
import dev.clawseed.demo.datatransfer.DataCategory
import dev.clawseed.demo.datatransfer.DataTransferManager
import dev.clawseed.demo.datatransfer.AutoBackupDestination
import dev.clawseed.demo.datatransfer.WebDavAutoBackupStore
import dev.clawseed.demo.datatransfer.WebDavSettingsStore
import dev.clawseed.demo.datatransfer.webDavRemoteBackupPath
import dev.clawseed.sdk.android.ClawSeedAndroid
import dev.clawseed.sdk.android.ChatSessionListener
import dev.clawseed.sdk.embedded.EmbeddedGateway
import dev.clawseed.sdk.embedded.EmbeddedGatewayConfig
import dev.clawseed.sdk.embedded.EmbeddingModelDownloader
import dev.clawseed.sdk.embedded.GatewayState
import dev.clawseed.sdk.embedded.ProotRuntimeConfig
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonPrimitive
import java.util.Calendar
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.selects.select
import kotlinx.coroutines.withContext

class ClawseedService : Service() {

    inner class LocalBinder : Binder() {
        val service: ClawseedService get() = this@ClawseedService
    }

    private val binder = LocalBinder()
    private val supervisorJob = SupervisorJob()
    private val scope = CoroutineScope(Dispatchers.IO + supervisorJob)

    val gateway = EmbeddedGateway(
        this,
        EmbeddedGatewayConfig(
            prootRuntime = ProotRuntimeConfig(
                manifestUrl = BuildConfig.PROOT_RUNTIME_MANIFEST_URL.takeIf { it.isNotBlank() },
                publisherKeys = BuildConfig.PROOT_RUNTIME_PUBLISHER_KEY
                    .takeIf { it.isNotBlank() }
                    ?.let { mapOf(BuildConfig.PROOT_RUNTIME_PUBLISHER_KEY_ID to it) }
                    ?: emptyMap(),
                allowUnsignedManifest = BuildConfig.PROOT_RUNTIME_ALLOW_UNSIGNED,
            ),
        ),
    )
    val embeddingModelDownloader = EmbeddingModelDownloader(this)
    val state: StateFlow<GatewayState> = gateway.state

    private val readyCallbacks = mutableListOf<() -> Unit>()
    private var isReady = false

    @Volatile private var isBound = false
    private var everStartedInteractively = false
    @Volatile private var taskChannel = Channel<Pair<String, Long?>>(Channel.UNLIMITED)
    private val unbindSignal = Channel<Unit>(capacity = 1)
    @Volatile private var serviceJob: Job? = null
    @Volatile private var gatewayFailed = false
    @Volatile private var latestStartId = 0
    private var alarmMediaPlayer: MediaPlayer? = null
    private var alarmVibrator: Vibrator? = null
    private val ringingAlarmIds = java.util.concurrent.ConcurrentHashMap.newKeySet<String>()
    private var workMonitorJob: Job? = null
    private val workLeases = WorkLeaseTracker()
    private var workWakeLock: PowerManager.WakeLock? = null
    @Volatile private var activeTaskLabel: String? = null
    @Volatile private var activeTaskLeaseToken: String? = null
    private var networkCallback: android.net.ConnectivityManager.NetworkCallback? = null

    override fun onBind(intent: Intent): IBinder {
        isBound = true
        return binder
    }

    override fun onUnbind(intent: Intent?): Boolean {
        isBound = false
        unbindSignal.trySend(Unit)
        return true
    }

    override fun onRebind(intent: Intent?) {
        super.onRebind(intent)
        isBound = true
    }

    override fun onCreate() {
        super.onCreate()
        // Model downloads are owned by Android so they can run before the gateway
        // has a valid local embedding model to start with.
        ClawSeedAndroid.setDownloadProgress(embeddingModelDownloader.progress)
        ClawSeedAndroid.setEmbeddingModelDownloadHandler {
            embeddingModelDownloader.downloadDefaultModel()
        }
        ClawSeedAndroid.setEmbeddingModelDeleteHandler {
            embeddingModelDownloader.deleteDefaultModel()
        }
        ClawSeedAndroid.setEmbeddingModelAvailabilityChecker {
            embeddingModelDownloader.isDefaultModelAvailable()
        }
        ClawSeedAndroid.setGatewayRestarter { restartGatewayForApp() }
        ClawSeedAndroid.chatSessionStore().listener = object : ChatSessionListener {
            override fun onTurnCompleted(sessionId: String, turnId: String?, runId: String?, response: String) {
                if (runId != null) return // scheduled tasks emit their own result notification
                BackgroundJobNotifier.notifyChatCompleted(this@ClawseedService, sessionId, response, turnId)
            }

            override fun onTurnFailed(sessionId: String, turnId: String?, runId: String?, error: String) {
                if (runId != null) return
                BackgroundJobNotifier.notifyChatFailed(this@ClawseedService, sessionId, error, turnId)
            }

            override fun onBackgroundJobCompleted(sessionId: String, event: dev.clawseed.sdk.core.model.ChatEvent.BackgroundJobCompleted) {
                BackgroundJobNotifier.notifyIfBackground(this@ClawseedService, event, sessionId)
            }

            override fun onA2aTaskUpdated(sessionId: String, event: dev.clawseed.sdk.core.model.ChatEvent.A2aTaskUpdated) {
                BackgroundJobNotifier.notifyA2aTask(this@ClawseedService, event)
            }
        }
        createNotificationChannel()
        registerBackgroundNetworkMonitor()
        startForeground(NOTIFICATION_ID, buildNotification(getString(R.string.svc_notification_starting)))
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        latestStartId = startId

        // Handle alarm dismiss action
        val alarmDismissId = intent?.getStringExtra(EXTRA_ALARM_DISMISS)
        if (alarmDismissId != null) {
            dismissAlarm(alarmDismissId)
            return START_NOT_STICKY
        }

        val taskId = intent?.getStringExtra(EXTRA_TASK_ID)
        val plannedAt = intent?.getLongExtra(EXTRA_PLANNED_AT, 0L)?.takeIf { it > 0 }

        if (taskId != null) {
            if (gatewayFailed) {
                scope.launch { failAndNotify(taskId, getString(R.string.svc_gateway_start_failed)) }
            } else {
                val result = taskChannel.trySend(taskId to plannedAt)
                if (result.isClosed) {
                    scope.launch { failAndNotify(taskId, getString(R.string.svc_gateway_start_failed)) }
                } else {
                    // Wake consumer loop in case it's suspended after calling stopSelf()
                    unbindSignal.trySend(Unit)
                }
            }
        } else {
            everStartedInteractively = true
        }

        if (serviceJob?.isActive != true) {
            gatewayFailed = false
            serviceJob = scope.launch {
                try {
                    ScheduledTaskStore(this@ClawseedService).resetInterruptedRuns()
                    // Register flows before starting so they're available during Starting state
                    gateway.start()
                    val gwState = gateway.state.value
                    if (gwState is GatewayState.Running) {
                        ClawSeedAndroid.init(
                            this@ClawseedService,
                            gateway.localConfig(),
                        )
                        startWorkLeaseMonitor()
                        isReady = true
                        withContext(Dispatchers.Main) {
                            readyCallbacks.forEach { it() }
                            readyCallbacks.clear()
                        }
                        updateNotification(getString(R.string.svc_notification_running, gwState.port))
                        taskConsumerLoop()
                    } else {
                        updateNotification(getString(R.string.svc_notification_start_failed))
                        gatewayFailed = true
                        val failedChannel = taskChannel
                        taskChannel = Channel(Channel.UNLIMITED)
                        failedChannel.close()
                        drainClosedChannel(failedChannel)
                        if (!isBound) stopSelf()
                    }
                } finally {
                    serviceJob = null
                }
            }
        }

        return if (everStartedInteractively) START_STICKY else START_NOT_STICKY
    }

    private suspend fun restartGatewayForApp() {
        gatewayFailed = false
        gateway.restart()
        val gwState = gateway.state.value
        if (gwState !is GatewayState.Running || isReady) return

        ClawSeedAndroid.init(this, gateway.localConfig())
        isReady = true
        startWorkLeaseMonitor()
        withContext(Dispatchers.Main) {
            readyCallbacks.forEach { it() }
            readyCallbacks.clear()
        }
        updateNotification(getString(R.string.svc_notification_running, gwState.port))
        if (serviceJob?.isActive != true) {
            serviceJob = scope.launch {
                try {
                    taskConsumerLoop()
                } finally {
                    serviceJob = null
                }
            }
        }
    }

    override fun onDestroy() {
        super.onDestroy()
        unregisterBackgroundNetworkMonitor()
        stopAlarmSound()
        ringingAlarmIds.clear()
        serviceJob?.cancel()
        workMonitorJob?.cancel()
        workMonitorJob = null
        activeTaskLabel = null
        activeTaskLeaseToken = null
        // Force-clean every lease and drop the WakeLock regardless of how the
        // service is being torn down (user stop, system reclaim or crash path).
        workLeases.clear(nowMs())
        releaseWorkWakeLock()
        // IMPORTANT: stop gateway BEFORE cancelling the coroutine scope.
        // The old code did supervisorJob.cancel() first, then scope.launch { gateway.stop() }
        // on a cancelled scope — so gateway.stop() never ran, leaving a zombie process
        // holding the port. Next launch would see "port occupied by stale process" and fail.
        scope.launch {
            try {
                gateway.stop()
            } catch (_: Exception) {
                // Best-effort cleanup — scope cancellation may interrupt waitFor
            } finally {
                supervisorJob.cancel()
            }
        }
        isReady = false
    }

    private fun registerBackgroundNetworkMonitor() {
        if (networkCallback != null) return
        val connectivity = getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager ?: return
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onBlockedStatusChanged(network: android.net.Network, blocked: Boolean) {
                android.util.Log.i("ClawseedService", "Background network blocked=$blocked")
                BackgroundPolicy.recordNetworkBlocked(blocked)
            }
        }
        runCatching {
            connectivity.registerDefaultNetworkCallback(callback)
            networkCallback = callback
        }.onFailure { error ->
            android.util.Log.w("ClawseedService", "Network restriction callback unavailable", error)
        }
    }

    private fun unregisterBackgroundNetworkMonitor() {
        val callback = networkCallback ?: return
        networkCallback = null
        val connectivity = getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
        runCatching { connectivity?.unregisterNetworkCallback(callback) }
    }

    @Synchronized
    fun dismissAlarm(taskId: String) {
        ringingAlarmIds.remove(taskId)
        releaseLease(WorkLeaseTracker.alarm(taskId))
        (getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager).cancel(taskId.hashCode())
        if (ringingAlarmIds.isEmpty()) stopAlarmSound()
        unbindSignal.trySend(Unit)
    }

    fun onReady(callback: () -> Unit) {
        if (isReady) callback() else readyCallbacks.add(callback)
    }

    fun isGatewayRunning(): Boolean = gateway.state.value is GatewayState.Running

    @OptIn(ExperimentalCoroutinesApi::class)
    private suspend fun taskConsumerLoop() {
        while (true) {
            select<Unit> {
                taskChannel.onReceive { (taskId, plannedAt) ->
                    executeScheduledTask(taskId, plannedAt)
                }
                unbindSignal.onReceive {
                    // Woken by unbind, fall through to shutdown check
                }
            }
            if (!isBound && taskChannel.isEmpty && ringingAlarmIds.isEmpty() && !hasActiveWork()) {
                val stopCandidateId = latestStartId
                delay(REBIND_GRACE_PERIOD_MS)
                if (isBound || !taskChannel.isEmpty || ringingAlarmIds.isNotEmpty() || hasActiveWork()) {
                    continue
                }
                // Signal intent to stop, but don't exit the loop.
                // A task might arrive between isEmpty and now; the next
                // select iteration will pick it up. stopSelfResult prevents
                // an old unbind from stopping a newer Activity start request.
                stopSelfResult(stopCandidateId)
            }
        }
    }

    private suspend fun executeScheduledTask(taskId: String, plannedAt: Long? = null) {
        val store = ScheduledTaskStore(this)
        val original = store.tasksAsList().find { it.id == taskId }
        if (original == null || (!original.enabled && plannedAt != null)) return

        if (original.isWebDavBackup) {
            executeWebDavBackup(taskId, original, consumeOnce = plannedAt != null)
            return
        }

        if (original.isAlarm) {
            showAlarmNotification(original)
            store.updateTaskById(taskId) { it.copy(
                lastRunAt = System.currentTimeMillis(),
                lastStatus = TaskStatus.SUCCESS,
                lastResult = getString(R.string.svc_alarm_fired),
            ) }
            ScheduledTaskManager.onTaskFired(this, taskId, consumeOnce = plannedAt != null)
            return
        }

        val leaseToken = WorkLeaseTracker.scheduledTask(taskId)
        activeTaskLeaseToken = leaseToken
        acquireLease(leaseToken, SCHEDULED_TASK_LEASE_MS)
        var session: dev.clawseed.sdk.core.ClawSeedSession? = null
        var responseJob: Job? = null
        try {
            val defaultPersona = LocalStore(this).defaultPersonaName.first() ?: "default"
            val claimed = store.claim(taskId, plannedAt, defaultPersona = defaultPersona)
            if (claimed == null) {
                val current = store.tasksAsList().find { it.id == taskId }
                if (current?.enabled == true) {
                    ScheduledTaskManager.scheduleAlarm(this, current)
                } else {
                    ScheduledTaskManager.cancelAlarm(this, taskId)
                }
                return
            }
            if (claimed.enabled && claimed.nextTriggerAt != null) {
                runCatching { ScheduledTaskManager.scheduleAlarm(this, claimed) }
            }
            val run = claimed.runs.last()
            val finalSessionId = run.sessionId
            activeTaskLabel = claimed.name
            updateNotification(getString(R.string.svc_notification_executing, claimed.name))

            try {
                val activeSession = dev.clawseed.sdk.core.ClawSeed.createSession(gateway.localConfig())
                session = activeSession
                ClawSeedAndroid.chatSessionStore().attach(finalSessionId, activeSession)
                registerServiceTools(activeSession)
                validateScheduledTarget(activeSession.gateway, run)
                activeSession.connect(finalSessionId, run.persona?.takeIf { it != "default" })
                runCatching { ClawSeedAndroid.externalToolBridge().attachToRegistry(activeSession.tools) }

                val connected = kotlinx.coroutines.withTimeoutOrNull(10_000L) {
                    while (activeSession.connectionState.value != dev.clawseed.sdk.core.model.ConnectionState.CONNECTED) {
                        kotlinx.coroutines.delay(200)
                    }
                    true
                } ?: false
                if (!connected) throw IllegalStateException(getString(R.string.svc_connection_timeout))

                val responseBuilder = StringBuilder()
                var error: String? = null
                responseJob = scope.launch {
                    activeSession.events.collect { event ->
                        when (event) {
                            is dev.clawseed.sdk.core.model.ChatEvent.Done -> {
                                if (event.runId == null || event.runId == run.id) {
                                    responseBuilder.clear()
                                    responseBuilder.append(event.fullResponse)
                                }
                            }
                            is dev.clawseed.sdk.core.model.ChatEvent.Error -> error = event.message
                            is dev.clawseed.sdk.core.model.ChatEvent.Aborted -> error = "Task aborted"
                            else -> Unit
                        }
                    }
                }
                activeSession.sendMessageWithRunId(claimed.message, run.id)
                store.markDispatched(taskId, run.id)
                val completed = kotlinx.coroutines.withTimeoutOrNull(300_000L) {
                    while (responseBuilder.isEmpty() && error == null) kotlinx.coroutines.delay(500)
                    responseBuilder.isNotEmpty() || error != null
                } ?: false
                if (!completed) {
                    // Never abandon a running turn locally: ask the gateway to
                    // abort, then wait briefly for the terminal acknowledgement.
                    runCatching {
                        kotlinx.coroutines.withTimeoutOrNull(5_000L) { activeSession.abort() }
                    }
                    kotlinx.coroutines.withTimeoutOrNull(5_000L) {
                        while (responseBuilder.isEmpty() && error == null) kotlinx.coroutines.delay(100)
                    }
                }
                responseJob.cancel()
                activeSession.disconnect()

                val response = responseBuilder.toString()
                if (completed && response.isNotBlank() && error == null) {
                    store.finishRun(taskId, run.id, TaskStatus.SUCCESS, response)
                    showTaskResultNotification(claimed, response, finalSessionId)
                } else {
                    val message = error ?: response.ifBlank { getString(R.string.svc_no_response) }
                    store.finishRun(taskId, run.id, TaskStatus.FAILED, message)
                    showTaskErrorNotification(claimed, message, finalSessionId)
                }
            } catch (e: CancellationException) {
                withContext(NonCancellable) {
                    runCatching {
                        kotlinx.coroutines.withTimeoutOrNull(2_000L) { session?.abort() }
                    }
                    runCatching {
                        store.finishRun(taskId, run.id, TaskStatus.FAILED, getString(R.string.task_error_interrupted))
                    }
                }
                throw e
            } catch (e: Exception) {
                val message = e.message ?: getString(R.string.svc_execution_failed)
                store.finishRun(
                    taskId,
                    run.id,
                    TaskStatus.FAILED,
                    message,
                    pause = e is ScheduledTargetUnavailable,
                )
                showTaskErrorNotification(claimed, message, finalSessionId)
            } finally {
                responseJob?.cancel()
                withContext(NonCancellable) {
                    runCatching {
                        session?.let {
                            ClawSeedAndroid.chatSessionStore().detach(finalSessionId, it)
                        }
                    }
                    runCatching { session?.disconnect() }
                    runCatching {
                        ScheduledTaskManager.onTaskFired(this@ClawseedService, taskId, consumeOnce = plannedAt != null)
                    }
                }
            }
        } finally {
            activeTaskLeaseToken = null
            activeTaskLabel = null
            releaseLease(leaseToken)
        }
    }

    private class ScheduledTargetUnavailable(message: String) : IllegalStateException(message)

    private suspend fun validateScheduledTarget(
        gateway: dev.clawseed.sdk.core.client.GatewayClient,
        run: TaskRun,
    ) {
        if (run.mode == dev.clawseed.demo.scheduled.TaskSessionMode.EXISTING) {
            val sessions = gateway.sessions().getOrElse { throw it }
            if (sessions.none { it.id == run.sessionId }) {
                throw ScheduledTargetUnavailable(getString(R.string.svc_task_session_missing))
            }
        }
        val persona = run.persona?.takeIf { it != "default" } ?: return
        val personas = gateway.personas().getOrElse { throw it }
        if (personas.none { it.name == persona }) {
            throw ScheduledTargetUnavailable(getString(R.string.svc_task_persona_missing, persona))
        }
    }

    private suspend fun executeWebDavBackup(taskId: String, task: ScheduledTask, consumeOnce: Boolean) {
        val autoStore = WebDavAutoBackupStore(this)
        val auto = autoStore.load().normalized()
        val store = ScheduledTaskStore(this)
        fun fail(message: String) {
            autoStore.recordFailure(message)
            showTaskErrorNotification(task, message)
        }
        activeTaskLeaseToken = WorkLeaseTracker.WEBDAV_BACKUP
        acquireLease(WorkLeaseTracker.WEBDAV_BACKUP, WEBDAV_BACKUP_LEASE_MS)
        activeTaskLabel = task.name
        try {
            if (!auto.enabled) return
            if (auto.wifiOnly && !isUnmeteredNetwork()) {
                val message = getString(R.string.svc_webdav_wifi_required)
                fail(message)
                store.updateTaskById(taskId) { it.copy(lastRunAt = System.currentTimeMillis(), lastStatus = TaskStatus.FAILED, lastError = message) }
                return
            }
            val settings = WebDavSettingsStore(this).load()
            val categories = DataCategory.entries.toSet()
            val manager = DataTransferManager(this)
            val messages = mutableListOf<String>()
            if (auto.destination != AutoBackupDestination.LOCAL) {
                require(settings.url.isNotBlank()) { getString(R.string.svc_webdav_missing_settings) }
                require(settings.encryptionPassword.length >= 8) { getString(R.string.svc_webdav_missing_encryption_password) }
            }
            if (auto.destination == AutoBackupDestination.LOCAL || auto.destination == AutoBackupDestination.LOCAL_AND_WEBDAV) {
                val localUri = requireNotNull(auto.localDirectoryUri?.takeIf(String::isNotBlank)?.let(Uri::parse)) {
                    getString(R.string.svc_local_backup_directory_missing)
                }
                val local = manager.backupToLocal(categories, directoryUri = localUri).getOrThrow()
                manager.pruneLocalBackups(localUri, auto.retainCount).getOrThrow()
                messages += getString(R.string.svc_local_backup_success, local.bytes)
            }
            if (auto.destination == AutoBackupDestination.WEBDAV || auto.destination == AutoBackupDestination.LOCAL_AND_WEBDAV) {
                val remotePath = webDavRemoteBackupPath(settings.remoteDirectory, categories)
                val remote = manager.backupToWebDav(
                    categories = categories,
                    url = settings.url,
                    remotePath = remotePath,
                    username = settings.username.takeIf(String::isNotBlank),
                    password = settings.password.takeIf(String::isNotBlank),
                    encryptionPassword = settings.encryptionPassword,
                ).getOrThrow()
                manager.pruneWebDavBackups(
                    settings.url,
                    settings.remoteDirectory,
                    settings.username.takeIf(String::isNotBlank),
                    settings.password.takeIf(String::isNotBlank),
                    auto.retainCount,
                ).getOrThrow()
                messages += getString(R.string.svc_webdav_backup_success, remote.bytes)
            }
            val summary = messages.joinToString(" ")
            autoStore.recordSuccess()
            store.updateTaskById(taskId) {
                it.copy(lastRunAt = System.currentTimeMillis(), lastStatus = TaskStatus.SUCCESS, lastResult = summary, lastError = null)
            }
            showTaskResultNotification(task, summary, null)
        } catch (error: Exception) {
            val message = error.message ?: getString(R.string.svc_webdav_backup_failed)
            fail(message)
            store.updateTaskById(taskId) { it.copy(lastRunAt = System.currentTimeMillis(), lastStatus = TaskStatus.FAILED, lastError = message.take(200)) }
        } finally {
            activeTaskLeaseToken = null
            activeTaskLabel = null
            releaseLease(WorkLeaseTracker.WEBDAV_BACKUP)
            ScheduledTaskManager.onTaskFired(this, taskId, consumeOnce = consumeOnce)
        }
    }

    private fun isUnmeteredNetwork(): Boolean {
        val manager = getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        val network = manager.activeNetwork ?: return false
        return manager.getNetworkCapabilities(network)?.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) == true
    }

    private fun registerServiceTools(session: dev.clawseed.sdk.core.ClawSeedSession) {
        session.tools.register(
            name = "device_info",
            description = "获取Android设备信息，包括型号、制造商、Android版本",
            parameters = """{"type":"object","properties":{},"required":[]}""",
        ) { _ ->
            val info = kotlinx.serialization.json.buildJsonObject {
                put("model", kotlinx.serialization.json.JsonPrimitive(android.os.Build.MODEL))
                put("manufacturer", kotlinx.serialization.json.JsonPrimitive(android.os.Build.MANUFACTURER))
                put("android_version", kotlinx.serialization.json.JsonPrimitive(android.os.Build.VERSION.RELEASE))
                put("sdk_int", kotlinx.serialization.json.JsonPrimitive(android.os.Build.VERSION.SDK_INT))
            }
            dev.clawseed.sdk.core.tool.ToolResult.Success(info.toString())
        }

        session.tools.register(
            name = "get_location",
            description = "获取用户当前的地理位置信息",
            parameters = """{"type":"object","properties":{},"required":[]}""",
        ) { _ ->
            handleGetLocation()
        }

        session.tools.register(
            name = "set_alarm",
            description = "在设备上设置应用内闹钟（会响铃和震动）。参数：hour（小时0-23）、minute（分钟0-59）、message（闹钟标签，可选）、repeat_days（重复的星期几1-7对应周一到周日，可选，空或null表示一次性闹钟）",
            parameters = """{"type":"object","properties":{"hour":{"type":"integer","description":"闹钟小时（0-23）","minimum":0,"maximum":23},"minute":{"type":"integer","description":"闹钟分钟（0-59）","minimum":0,"maximum":59},"message":{"type":"string","description":"闹钟标签/备注信息"},"repeat_days":{"type":"array","description":"重复的星期几（1=周一，2=周二，...7=周日），空数组或null表示一次性闹钟","items":{"type":"integer","minimum":1,"maximum":7}}},"required":["hour","minute"]}""",
        ) { args ->
            handleSetAlarm(args)
        }

        // Bridge CETP external tools
        runCatching { ClawSeedAndroid.externalToolBridge().attachToRegistry(session.tools) }
    }

    private fun handleGetLocation(): dev.clawseed.sdk.core.tool.ToolResult {
        if (!AppPermissions.hasLocation(this)) {
            return dev.clawseed.sdk.core.tool.ToolResult.Failure(getString(R.string.chat_tool_location_no_permission))
        }

        val locationManager = getSystemService(Context.LOCATION_SERVICE) as LocationManager
        val providers = listOf(
            LocationManager.GPS_PROVIDER,
            LocationManager.NETWORK_PROVIDER,
            LocationManager.PASSIVE_PROVIDER,
        )

        var bestLocation: Location? = null
        for (provider in providers) {
            if (!locationManager.isProviderEnabled(provider)) continue
            val loc = try { locationManager.getLastKnownLocation(provider) } catch (_: Exception) { null }
            if (loc != null && (bestLocation == null || loc.time > bestLocation.time)) {
                bestLocation = loc
            }
        }

        if (bestLocation == null) {
            return dev.clawseed.sdk.core.tool.ToolResult.Failure(getString(R.string.chat_tool_location_unavailable))
        }

        val gcj02 = CoordinateConverter.wgs84ToGcj02(bestLocation.latitude, bestLocation.longitude)
        val result = kotlinx.serialization.json.buildJsonObject {
            put("latitude", kotlinx.serialization.json.JsonPrimitive(gcj02.latitude))
            put("longitude", kotlinx.serialization.json.JsonPrimitive(gcj02.longitude))
            put("accuracy_meters", kotlinx.serialization.json.JsonPrimitive(bestLocation.accuracy.toDouble()))
            put("provider", kotlinx.serialization.json.JsonPrimitive(bestLocation.provider ?: ""))
        }

        try {
            val geocoder = Geocoder(this, java.util.Locale.getDefault())
            @Suppress("DEPRECATION")
            val addresses = geocoder.getFromLocation(bestLocation.latitude, bestLocation.longitude, 1)
            if (!addresses.isNullOrEmpty()) {
                val addr = addresses[0]
                val merged = kotlinx.serialization.json.buildJsonObject {
                    result.forEach { (k, v) -> put(k, v) }
                    addr.locality?.let { put("city", kotlinx.serialization.json.JsonPrimitive(it)) }
                    addr.adminArea?.let { put("province", kotlinx.serialization.json.JsonPrimitive(it)) }
                    addr.subLocality?.let { put("district", kotlinx.serialization.json.JsonPrimitive(it)) }
                    addr.getAddressLine(0)?.let { put("address", kotlinx.serialization.json.JsonPrimitive(it)) }
                }
                return dev.clawseed.sdk.core.tool.ToolResult.Success(merged.toString())
            }
        } catch (_: Exception) {}

        return dev.clawseed.sdk.core.tool.ToolResult.Success(result.toString())
    }

    private suspend fun handleSetAlarm(args: JsonObject): dev.clawseed.sdk.core.tool.ToolResult {
        val hour = args["hour"]?.jsonPrimitive?.intOrNull
        val minute = args["minute"]?.jsonPrimitive?.intOrNull

        if (hour == null || minute == null) {
            return dev.clawseed.sdk.core.tool.ToolResult.Failure(getString(R.string.chat_tool_alarm_missing_params))
        }
        if (hour < 0 || hour > 23 || minute < 0 || minute > 59) {
            return dev.clawseed.sdk.core.tool.ToolResult.Failure(getString(R.string.chat_tool_alarm_invalid_range))
        }

        val message = args["message"]?.jsonPrimitive?.content ?: ""
        val repeatDays = try {
            AlarmSchedule.parseDays(args["repeat_days"])
        } catch (e: IllegalArgumentException) {
            return dev.clawseed.sdk.core.tool.ToolResult.Failure(e.message ?: "Invalid repeat_days")
        }
        val repeat = AlarmSchedule.repeat(repeatDays)

        val taskName = if (message.isNotEmpty()) getString(R.string.svc_alarm_name_with_message, message) else getString(R.string.svc_alarm_name_with_time, String.format("%02d:%02d", hour, minute))
        val alarmMessage = if (message.isNotEmpty()) message else getString(R.string.svc_alarm_message)

        val store = ScheduledTaskStore(this)
        val task = ScheduledTask(
            name = taskName,
            message = alarmMessage,
            hour = hour,
            minute = minute,
            repeat = repeat,
            enabled = true,
            isAlarm = true,
            repeatDays = repeatDays,
        )
        store.addTask(task)
        ScheduledTaskManager.scheduleAlarm(this, task)

        val result = kotlinx.serialization.json.buildJsonObject {
            put("id", JsonPrimitive(task.id))
            put("name", JsonPrimitive(taskName))
            put("hour", JsonPrimitive(hour))
            put("minute", JsonPrimitive(minute))
            put("repeat", JsonPrimitive(repeat.name.lowercase()))
            put("is_alarm", JsonPrimitive(true))
            put("repeat_days", kotlinx.serialization.json.JsonArray(repeatDays.map { JsonPrimitive(it) }))
        }
        return dev.clawseed.sdk.core.tool.ToolResult.Success(result.toString())
    }

    private suspend fun drainClosedChannel(channel: Channel<Pair<String, Long?>>) {
        for ((taskId, _) in channel) {
            failAndNotify(taskId, getString(R.string.svc_gateway_start_failed))
        }
    }

    @Synchronized
    private fun showAlarmNotification(task: ScheduledTask) {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

        // Create a dedicated high-importance channel for alarm notifications
        val alarmChannel = NotificationChannel(
            CHANNEL_ID_ALARM, getString(R.string.svc_channel_alarm),
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = getString(R.string.svc_channel_alarm_desc)
            enableVibration(false)
            setSound(null, null)
        }
        nm.createNotificationChannel(alarmChannel)

        val dismissIntent = Intent(this, ClawseedService::class.java).apply {
            putExtra(EXTRA_ALARM_DISMISS, task.id)
        }
        val dismissPendingIntent = PendingIntent.getService(
            this, task.id.hashCode() + 1, dismissIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val contentIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
            putExtra(MainActivity.EXTRA_ALARM_DISMISS, task.id)
        }
        val contentPendingIntent = PendingIntent.getActivity(
            this, task.id.hashCode(), contentIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val fullScreenPendingIntent = PendingIntent.getActivity(
            this, task.id.hashCode(),
            Intent(this, MainActivity::class.java).apply {
                action = "dev.clawseed.demo.SHOW_ALARM"
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val notification = NotificationCompat.Builder(this, CHANNEL_ID_ALARM)
            .setContentTitle("⏰ ${task.name}")
            .setContentText(task.message)
            .setSmallIcon(android.R.drawable.ic_lock_idle_alarm)
            .setAutoCancel(false)
            .setOngoing(true)
            .setPriority(NotificationCompat.PRIORITY_MAX)
            .setCategory(NotificationCompat.CATEGORY_ALARM)
            .setFullScreenIntent(fullScreenPendingIntent, true)
            .addAction(android.R.drawable.ic_menu_close_clear_cancel, getString(R.string.svc_dismiss_alarm), dismissPendingIntent)
            .setContentIntent(contentPendingIntent)
            .build()

        nm.notify(task.id.hashCode(), notification)

        // Play alarm sound and vibration directly — bypasses notification channel restrictions
        ringingAlarmIds.add(task.id)
        acquireLease(WorkLeaseTracker.alarm(task.id), ALARM_LEASE_MS)
        startAlarmSound()
    }

    @Suppress("MissingPermission")
    private fun startAlarmSound() {
        stopAlarmSound()

        // Play alarm ringtone via MediaPlayer (USAGE_ALARM — audible even in DND)
        val alarmUri = RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM)
        if (alarmUri != null) {
            try {
                val mp = MediaPlayer()
                mp.setDataSource(this, alarmUri)
                mp.setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_ALARM)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                        .build(),
                )
                mp.isLooping = true
                mp.prepare()
                mp.start()
                alarmMediaPlayer = mp
            } catch (e: Exception) {
                // Fallback: try notification ringtone
                try {
                    val fallbackUri = RingtoneManager.getDefaultUri(RingtoneManager.TYPE_NOTIFICATION)
                    if (fallbackUri != null) {
                        val mp = MediaPlayer()
                        mp.setDataSource(this, fallbackUri)
                        mp.setAudioAttributes(
                            AudioAttributes.Builder()
                                .setUsage(AudioAttributes.USAGE_ALARM)
                                .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                                .build(),
                        )
                        mp.isLooping = true
                        mp.prepare()
                        mp.start()
                        alarmMediaPlayer = mp
                    }
                } catch (_: Exception) {}
            }
        }

        // Vibrate with alarm pattern
        val vibrator = if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.S) {
            (getSystemService(Context.VIBRATOR_MANAGER_SERVICE) as VibratorManager).defaultVibrator
        } else {
            @Suppress("DEPRECATION")
            getSystemService(Context.VIBRATOR_SERVICE) as Vibrator
        }
        if (vibrator.hasVibrator()) {
            alarmVibrator = vibrator
            val pattern = longArrayOf(0, 500, 500, 500, 500, 500, 500, 500) // 0=off, 500ms on/off repeats
            if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) {
                vibrator.vibrate(
                    VibrationEffect.createWaveform(pattern, 0), // repeat from index 0
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_ALARM)
                        .build(),
                )
            } else {
                @Suppress("DEPRECATION")
                vibrator.vibrate(pattern, 0)
            }
        }
    }

    private fun stopAlarmSound() {
        alarmMediaPlayer?.let { mp ->
            try { mp.stop() } catch (_: Exception) {}
            try { mp.release() } catch (_: Exception) {}
            alarmMediaPlayer = null
        }
        alarmVibrator?.let { vib ->
            vib.cancel()
            alarmVibrator = null
        }
    }

    private suspend fun failAndNotify(taskId: String, error: String) {
        val store = ScheduledTaskStore(this@ClawseedService)
        val task = store.tasksAsList().find { it.id == taskId }
        if (task != null && task.enabled) {
            store.updateTaskById(taskId) { current ->
                current.copy(
                    lastRunAt = System.currentTimeMillis(),
                    lastStatus = TaskStatus.FAILED,
                    lastError = error,
                )
            }
            showTaskErrorNotification(task, error)
        }
        ScheduledTaskManager.onTaskFired(this@ClawseedService, taskId)
    }

    private fun showTaskResultNotification(task: ScheduledTask, result: String, sessionId: String?) {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val intent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
            putExtra(MainActivity.EXTRA_SESSION_ID, sessionId)
        }
        val pendingIntent = PendingIntent.getActivity(
            this, task.id.hashCode(), intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notification = NotificationCompat.Builder(this, CHANNEL_ID_TASKS_REMINDER)
            .setContentTitle("⏰ ${task.name}")
            .setContentText(result.take(100))
            .setSmallIcon(android.R.drawable.ic_dialog_info)
            .setStyle(NotificationCompat.BigTextStyle().bigText(result.take(500)))
            .setAutoCancel(true)
            .setDefaults(NotificationCompat.DEFAULT_SOUND or NotificationCompat.DEFAULT_VIBRATE)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setContentIntent(pendingIntent)
            .build()
        nm.notify(task.id.hashCode(), notification)
    }

    private fun showTaskErrorNotification(task: ScheduledTask, error: String, sessionId: String? = null) {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val intent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
            putExtra(MainActivity.EXTRA_SESSION_ID, sessionId)
        }
        val pendingIntent = PendingIntent.getActivity(
            this, task.id.hashCode(), intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notification = NotificationCompat.Builder(this, CHANNEL_ID_TASKS_REMINDER)
            .setContentTitle("✗ ${task.name}")
            .setContentText(error.take(100))
            .setSmallIcon(android.R.drawable.ic_dialog_alert)
            .setAutoCancel(true)
            .setDefaults(NotificationCompat.DEFAULT_SOUND or NotificationCompat.DEFAULT_VIBRATE)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setContentIntent(pendingIntent)
            .build()
        nm.notify(task.id.hashCode(), notification)
    }

    private fun createNotificationChannel() {
        val gatewayChannel = NotificationChannel(
            CHANNEL_ID, "ClawSeed Gateway",
            NotificationManager.IMPORTANCE_LOW,
        ).apply { description = "ClawSeed gateway service" }

        val taskNotificationChannel = NotificationChannel(
            CHANNEL_ID_TASKS, getString(R.string.svc_channel_tasks),
            NotificationManager.IMPORTANCE_LOW,
        ).apply { description = getString(R.string.svc_channel_tasks_desc) }

        val reminderChannel = NotificationChannel(
            CHANNEL_ID_TASKS_REMINDER, getString(R.string.svc_channel_reminder),
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = getString(R.string.svc_channel_reminder_desc)
            enableVibration(true)
        }

        getSystemService(NotificationManager::class.java).run {
            createNotificationChannel(gatewayChannel)
            createNotificationChannel(taskNotificationChannel)
            createNotificationChannel(reminderChannel)
        }
    }

    private fun startWorkLeaseMonitor() {
        workMonitorJob?.cancel()
        val sessionManager = ClawSeedAndroid.sessionManager()
        workMonitorJob = scope.launch {
            // Register generation synchronously from the shared count so locking
            // the screen immediately after send/regenerate already holds a lease.
            val generationWatcher = launch {
                sessionManager.generatingSessionCount.collect { count ->
                    workLeases.update(
                        WorkLeaseTracker.CHAT_GENERATION,
                        count > 0,
                        CHAT_GENERATION_LEASE_MS,
                        nowMs(),
                    )
                    syncWorkWakeLock()
                    unbindSignal.trySend(Unit)
                }
            }
            var nextReconcileAt = 0L
            try {
                while (true) {
                    val running = gateway.state.value as? GatewayState.Running
                    val now = nowMs()
                    if (running == null) {
                        // No gateway means no in-flight turns or background commands.
                        workLeases.update(
                            WorkLeaseTracker.CHAT_GENERATION,
                            active = false,
                            ttlMs = CHAT_GENERATION_LEASE_MS,
                            nowMs = now,
                        )
                        workLeases.update(
                            WorkLeaseTracker.BACKGROUND_COMMAND,
                            active = false,
                            ttlMs = BACKGROUND_COMMAND_LEASE_MS,
                            nowMs = now,
                        )
                        workLeases.sweep(now)
                        syncWorkWakeLock()
                    } else {
                        // Transient HTTP failures keep the previous bounded lease.
                        val count = ClawSeedAndroid.gatewayClient().activeBackgroundJobCount().getOrNull()
                        workLeases.update(
                            WorkLeaseTracker.BACKGROUND_COMMAND,
                            count?.let { it > 0 },
                            BACKGROUND_COMMAND_LEASE_MS,
                            now,
                        )
                        val generating = sessionManager.generatingSessionCount.value > 0
                        if (generating) {
                            workLeases.update(
                                WorkLeaseTracker.CHAT_GENERATION,
                                active = true,
                                ttlMs = CHAT_GENERATION_LEASE_MS,
                                nowMs = now,
                            )
                        }
                        for (id in ringingAlarmIds) {
                            workLeases.update(
                                WorkLeaseTracker.alarm(id),
                                active = true,
                                ttlMs = ALARM_LEASE_MS,
                                nowMs = now,
                            )
                        }
                        if (generating && now >= nextReconcileAt) {
                            for (sessionId in sessionManager.generatingSessionIds.value) {
                                ClawSeedAndroid.chatSessionStore().reconcileNow(sessionId)
                            }
                            nextReconcileAt = now + 5_000L
                        }
                        // Long-running tasks/backups renew their lease while in flight.
                        activeTaskLeaseToken?.let { workLeases.renew(it, now) }
                        workLeases.sweep(now)
                        syncWorkWakeLock()
                        val activeTokens = workLeases.activeTokens(now)
                        updateNotification(when {
                            generating || WorkLeaseTracker.CHAT_GENERATION in activeTokens ->
                                getString(R.string.svc_notification_chat_generating)
                            activeTaskLabel != null ->
                                getString(R.string.svc_notification_executing, activeTaskLabel)
                            WorkLeaseTracker.BACKGROUND_COMMAND in activeTokens ->
                                getString(R.string.svc_notification_background_commands)
                            else -> getString(R.string.svc_notification_running, running.port)
                        })
                    }
                    unbindSignal.trySend(Unit)
                    delay(1_000)
                }
            } finally {
                generationWatcher.cancel()
                releaseWorkWakeLock()
            }
        }
    }

    private fun hasActiveChatGeneration(): Boolean =
        runCatching { ClawSeedAndroid.sessionManager().generatingSessionCount.value > 0 }
            .getOrDefault(false)

    private fun hasActiveWork(): Boolean =
        workLeases.isActive(nowMs()) || hasActiveChatGeneration()

    private fun nowMs(): Long = android.os.SystemClock.elapsedRealtime()

    private fun acquireLease(token: String, ttlMs: Long) {
        workLeases.acquire(token, ttlMs, nowMs())
        syncWorkWakeLock()
    }

    private fun releaseLease(token: String) {
        workLeases.release(token, nowMs())
        syncWorkWakeLock()
    }

    private fun syncWorkWakeLock() {
        if (workLeases.isActive(nowMs())) acquireWorkWakeLock() else releaseWorkWakeLock()
    }

    @Synchronized
    private fun acquireWorkWakeLock() {
        val lock = workWakeLock ?: getSystemService(PowerManager::class.java)
            ?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "clawseed:work_lease")
            ?.also {
                it.setReferenceCounted(false)
                workWakeLock = it
            } ?: return
        if (!lock.isHeld) runCatching { lock.acquire(WAKE_LOCK_TIMEOUT_MS) }
    }

    @Synchronized
    private fun releaseWorkWakeLock() {
        workWakeLock?.let { lock ->
            if (lock.isHeld) runCatching { lock.release() }
        }
    }

    private fun buildNotification(text: String): Notification {
        val contentIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or
                Intent.FLAG_ACTIVITY_CLEAR_TOP or
                Intent.FLAG_ACTIVITY_SINGLE_TOP
        }
        val contentPendingIntent = PendingIntent.getActivity(
            this,
            NOTIFICATION_ID,
            contentIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle("ClawSeed")
            .setContentText(text)
            .setSmallIcon(android.R.drawable.ic_dialog_info)
            .setOngoing(true)
            .setSilent(true)
            .setContentIntent(contentPendingIntent)
            .build()
    }

    private fun updateNotification(text: String) {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        nm.notify(NOTIFICATION_ID, buildNotification(text))
    }

    companion object {
        private const val REBIND_GRACE_PERIOD_MS = 1_000L
        private const val CHAT_GENERATION_LEASE_MS = WorkLeaseTracker.MAX_TTL_MS
        private const val BACKGROUND_COMMAND_LEASE_MS = WorkLeaseTracker.MAX_TTL_MS
        private const val SCHEDULED_TASK_LEASE_MS = 10 * 60 * 1000L
        private const val WEBDAV_BACKUP_LEASE_MS = 30 * 60 * 1000L
        private const val ALARM_LEASE_MS = 10 * 60 * 1000L
        private const val WAKE_LOCK_TIMEOUT_MS = WorkLeaseTracker.MAX_TTL_MS
        const val EXTRA_TASK_ID = "task_id"
        const val EXTRA_PLANNED_AT = "planned_at"
        const val EXTRA_ALARM_DISMISS = "alarm_dismiss"
        private const val CHANNEL_ID = "clawseed_gateway"
        private const val CHANNEL_ID_TASKS = "scheduled_tasks"
        private const val CHANNEL_ID_TASKS_REMINDER = "task_reminders"
        private const val CHANNEL_ID_ALARM = "alarm_ringing_v2"
        private const val NOTIFICATION_ID = 1001
    }
}
