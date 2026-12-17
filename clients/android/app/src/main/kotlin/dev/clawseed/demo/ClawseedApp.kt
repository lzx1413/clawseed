package dev.clawseed.demo

import android.content.res.Configuration
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.PermanentNavigationDrawer
import androidx.compose.material3.rememberDrawerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.navigation.compose.rememberNavController
import dev.clawseed.demo.data.LocalStore
import dev.clawseed.demo.scheduled.ManualTaskRunRequest
import dev.clawseed.demo.scheduled.ScheduledTask
import dev.clawseed.demo.scheduled.TaskSessionMode
import dev.clawseed.demo.scheduled.isAi
import dev.clawseed.demo.ui.components.LocalTwoPaneLayout
import dev.clawseed.demo.ui.drawer.SessionDrawer
import dev.clawseed.demo.ui.navigation.ClawseedNavHost
import dev.clawseed.demo.ui.navigation.Routes
import dev.clawseed.demo.ui.onboarding.FirstRunRuntimePrompt
import dev.clawseed.demo.updater.UpdateAutoCheck
import kotlinx.coroutines.launch
import androidx.compose.ui.platform.LocalContext
import android.content.Intent
import androidx.core.content.ContextCompat

@Composable
fun ClawseedApp(localStore: LocalStore, notificationSessionId: androidx.compose.runtime.MutableState<String?> = remember { mutableStateOf(null) }) {
    val drawerState = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    val navController = rememberNavController()
    var currentSessionId by rememberSaveable { mutableStateOf<String?>(null) }
    var sessionVersion by rememberSaveable { mutableStateOf(0) }
    var pendingNewSessionPersona by rememberSaveable { mutableStateOf<String?>(null) }
    var hasPendingNewSessionPersona by rememberSaveable { mutableStateOf(false) }
    var pendingTaskRun by remember { mutableStateOf<ManualTaskRunRequest?>(null) }
    var refreshKey by remember { mutableStateOf(0) }

    val context = LocalContext.current
    val defaultPersonaName by localStore.defaultPersonaName.collectAsState(initial = null)
    val autoCheckUpdates by localStore.autoCheckUpdates.collectAsState(initial = true)
    val availableUpdateVersion by localStore.availableUpdateVersion.collectAsState(initial = null)
    val skippedUpdateVersion by localStore.skippedUpdateVersion.collectAsState(initial = null)
    val hasAvailableUpdate = UpdateAutoCheck.hasAvailableUpdate(
        autoCheckEnabled = autoCheckUpdates,
        availableVersion = availableUpdateVersion,
        skippedVersion = skippedUpdateVersion,
        currentVersion = BuildConfig.VERSION_NAME,
    )
    val lifecycleOwner = LocalLifecycleOwner.current
    LaunchedEffect(autoCheckUpdates) {
        if (autoCheckUpdates) UpdateAutoCheck.checkIfDue(context.applicationContext, localStore)
    }
    DisposableEffect(lifecycleOwner, autoCheckUpdates) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME && autoCheckUpdates) {
                scope.launch { UpdateAutoCheck.checkIfDue(context.applicationContext, localStore) }
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    // Navigate to session from notification tap
    val notifSessionId = notificationSessionId.value
    LaunchedEffect(notifSessionId) {
        val target = notifSessionId ?: return@LaunchedEffect
        notificationSessionId.value = null
        currentSessionId = target
        pendingNewSessionPersona = null
        hasPendingNewSessionPersona = false
        pendingTaskRun = null
        sessionVersion++
        refreshKey++
        localStore.setActiveSessionId(target)
        drawerState.close()
        navController.navigate(Routes.CHAT) {
            popUpTo(Routes.CHAT) { inclusive = true }
            launchSingleTop = true
        }
    }

    // Back key: close drawer if open
    BackHandler(enabled = drawerState.isOpen) {
        scope.launch { drawerState.close() }
    }

    fun switchSession(sessionId: String?, persona: String? = null, hasPersona: Boolean = false) {
        currentSessionId = sessionId
        pendingNewSessionPersona = persona
        hasPendingNewSessionPersona = hasPersona
        pendingTaskRun = null
        sessionVersion++
        refreshKey++
        scope.launch {
            localStore.setActiveSessionId(sessionId)
            drawerState.close()
            navController.navigate(Routes.CHAT) {
                popUpTo(Routes.CHAT) { inclusive = true }
                launchSingleTop = true
            }
        }
    }

    fun onRunTask(task: ScheduledTask) {
        if (!task.isAi) {
            val intent = Intent(context, ClawseedService::class.java)
                .putExtra(ClawseedService.EXTRA_TASK_ID, task.id)
            ContextCompat.startForegroundService(context, intent)
            return
        }
        val mode = task.sessionMode ?: TaskSessionMode.NEW
        val existingSessionId = task.sessionId?.takeIf { it.isNotBlank() }
        val targetSessionId = when (mode) {
            TaskSessionMode.NEW -> java.util.UUID.randomUUID().toString()
            TaskSessionMode.DEDICATED -> existingSessionId ?: java.util.UUID.randomUUID().toString()
            TaskSessionMode.EXISTING -> existingSessionId
        }
        if (targetSessionId == null) {
            // Legacy EXISTING task without a bound chat: let the service report the failure.
            val intent = Intent(context, ClawseedService::class.java)
                .putExtra(ClawseedService.EXTRA_TASK_ID, task.id)
            ContextCompat.startForegroundService(context, intent)
            return
        }
        val isNewSession = mode == TaskSessionMode.NEW ||
            (mode == TaskSessionMode.DEDICATED && existingSessionId == null)
        val resolvedPersona = task.persona?.takeIf { it.isNotBlank() && it != "default" }
            ?: defaultPersonaName ?: "default"
        switchSession(
            sessionId = targetSessionId,
            persona = if (isNewSession) resolvedPersona else null,
            hasPersona = isNewSession,
        )
        pendingTaskRun = ManualTaskRunRequest(
            taskId = task.id,
            sessionId = targetSessionId,
            persona = resolvedPersona,
        )
    }

    BoxWithConstraints(modifier = Modifier.fillMaxSize()) {
        // Only tablets in landscape get a persistent side pane; portrait and
        // narrow windows (phone, split-screen) keep the modal drawer so the
        // chat canvas is never squeezed.
        val configuration = LocalConfiguration.current
        val permanentDrawer = configuration.smallestScreenWidthDp >= 600 &&
            configuration.orientation == Configuration.ORIENTATION_LANDSCAPE &&
            maxWidth >= 720.dp
        LaunchedEffect(permanentDrawer) {
            if (permanentDrawer) drawerState.close()
        }

        val drawerContent: @Composable () -> Unit = {
            SessionDrawer(
                currentSessionId = currentSessionId,
                onSelectSession = { sessionId -> switchSession(sessionId) },
                onDeleteCurrentSession = { switchSession(null) },
                onSettings = {
                    scope.launch { drawerState.close() }
                    navController.navigate(Routes.SETTINGS)
                },
                onAbout = {
                    scope.launch { drawerState.close() }
                    navController.navigate(Routes.ABOUT) { launchSingleTop = true }
                },
                hasUpdate = hasAvailableUpdate,
                onScheduledTasks = {
                    scope.launch { drawerState.close() }
                    navController.navigate(Routes.SCHEDULED_TASKS)
                },
                onPersonas = {
                    scope.launch { drawerState.close() }
                    navController.navigate(Routes.PERSONAS)
                },
                onMemoryManagement = {
                    scope.launch { drawerState.close() }
                    navController.navigate(Routes.MEMORY_MANAGEMENT)
                },
                isDrawerOpen = permanentDrawer || drawerState.isOpen,
                permanent = permanentDrawer,
                refreshKey = refreshKey,
            )
        }

        val mainContent: @Composable () -> Unit = {
            // Page-level app bars need to know they render in the detail pane.
            CompositionLocalProvider(LocalTwoPaneLayout provides permanentDrawer) {
                ClawseedNavHost(
                    navController = navController,
                    onToggleDrawer = { scope.launch { drawerState.open() } },
                    showDrawerToggle = !permanentDrawer,
                    onNewSession = { persona ->
                        switchSession(null, persona, true)
                    },
                    defaultPersonaName = defaultPersonaName,
                    currentSessionId = currentSessionId,
                    onSessionIdChanged = { id ->
                        if (hasPendingNewSessionPersona && id != null) {
                            return@ClawseedNavHost
                        }
                        currentSessionId = id
                        refreshKey++
                        scope.launch { localStore.setActiveSessionId(id) }
                    },
                    onSessionEstablished = {
                        refreshKey++
                    },
                    sessionVersion = sessionVersion,
                    newSessionPersona = pendingNewSessionPersona,
                    hasNewSessionPersona = hasPendingNewSessionPersona,
                    onNewSessionPersonaConsumed = {
                        pendingNewSessionPersona = null
                        hasPendingNewSessionPersona = false
                    },
                    pendingTaskRun = pendingTaskRun,
                    onPendingTaskRunConsumed = { pendingTaskRun = null },
                    localStore = localStore,
                    onRunTask = { task -> onRunTask(task) },
                    onOpenTaskSession = { sessionId -> switchSession(sessionId) },
                )
            }
        }

        if (permanentDrawer) {
            PermanentNavigationDrawer(
                drawerContent = drawerContent,
                content = mainContent,
            )
        } else {
            ModalNavigationDrawer(
                drawerState = drawerState,
                drawerContent = drawerContent,
                content = mainContent,
            )
        }
    }

    // Fresh installs get one chance to set up the Linux runtime before the
    // command-line tools fail later in a conversation.
    FirstRunRuntimePrompt(localStore)
}
