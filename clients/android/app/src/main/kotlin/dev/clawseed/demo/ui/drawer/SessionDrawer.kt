package dev.clawseed.demo.ui.drawer

import android.provider.Settings
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.activity.compose.BackHandler
import dev.clawseed.demo.ui.components.ClawSeedCheckbox
import dev.clawseed.demo.ui.components.ClawSeedButton
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.components.ClawSeedTextField
import dev.clawseed.demo.ui.components.ClawSeedIconButton
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.DateRange
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Star
import androidx.compose.material3.DrawerDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.Surface
import dev.clawseed.demo.ui.components.ClawSeedNavigationRow
import dev.clawseed.demo.ui.components.GlassContainer
import dev.clawseed.demo.ui.components.GlassLevel
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.persona.PersonaDot
import dev.clawseed.sdk.core.model.PersonaInfo
import dev.clawseed.sdk.core.model.SessionSummary
import dev.clawseed.demo.scheduled.ScheduledTaskStore
import dev.clawseed.demo.scheduled.isAi
import java.time.LocalDate
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle

private data class PersonaDeletionRequest(val persona: String?, val sessionIds: List<String>)

@Composable
fun SessionDrawer(
    currentSessionId: String?,
    onSelectSession: (String) -> Unit,
    onDeleteCurrentSession: () -> Unit = {},
    onSettings: () -> Unit,
    onAbout: () -> Unit,
    hasUpdate: Boolean = false,
    onScheduledTasks: () -> Unit = {},
    onPersonas: () -> Unit = {},
    onMemoryManagement: () -> Unit = {},
    isDrawerOpen: Boolean = false,
    permanent: Boolean = false,
    refreshKey: Int = 0,
    viewModel: SessionsViewModel = viewModel(),
) {
    val uiState by viewModel.uiState.collectAsState()
    val taskDefinitions by ScheduledTaskStore(LocalContext.current).tasks.collectAsState(initial = emptyList())
    val taskSessions = remember(taskDefinitions) {
        taskDefinitions
            .filter { it.isAi && it.sessionMode in setOf(
                dev.clawseed.demo.scheduled.TaskSessionMode.DEDICATED,
                dev.clawseed.demo.scheduled.TaskSessionMode.NEW,
            ) }
            .flatMap { task -> task.sessionIds.map { sessionId -> sessionId to ("task:${task.id}" to task.name) } }
            .toMap()
    }
    var query by rememberSaveable { mutableStateOf("") }
    val history = remember(uiState.sessions, query, uiState.pinnedSessionIds, taskSessions) {
        buildSessionHistory(uiState.sessions, query, uiState.pinnedSessionIds, taskSessions)
    }
    val groups = history.groups
    var deletionRequest by remember { mutableStateOf<PersonaDeletionRequest?>(null) }
    var selectionMode by remember { mutableStateOf(false) }
    var selectedIds by remember { mutableStateOf<Set<String>>(emptySet()) }
    var bulkDeleteIds by remember { mutableStateOf<List<String>?>(null) }
    val matchingIds = remember(history) {
        (history.pinned + history.groups.flatMap { it.sessions }).map { it.id }.toSet()
    }
    val deleting = uiState.deletingSessionIds.isNotEmpty()
    val latestSessionId by rememberUpdatedState(currentSessionId)
    val latestDeleteCurrent by rememberUpdatedState(onDeleteCurrentSession)
    // Searching expands matches without changing the saved browsing preference.
    var searchCollapsedKeys by rememberSaveable(query) { mutableStateOf(emptyList<String>()) }
    val searching = query.isNotBlank()
    val today = remember(isDrawerOpen) { LocalDate.now() }
    val dateFormatter = DateTimeFormatter.ofLocalizedDate(FormatStyle.MEDIUM)
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current

    fun dismissSearchInput() {
        focusManager.clearFocus(force = true)
        keyboardController?.hide()
    }
    fun toggleSelected(id: String) {
        selectedIds = if (id in selectedIds) selectedIds - id else selectedIds + id
    }
    BackHandler(enabled = isDrawerOpen && selectionMode && bulkDeleteIds == null && !deleting) {
        selectionMode = false
        selectedIds = emptySet()
    }

    LaunchedEffect(isDrawerOpen) {
        if (!isDrawerOpen) {
            dismissSearchInput()
            if (uiState.deletionError == null || selectedIds.isEmpty()) {
                selectionMode = false
                selectedIds = emptySet()
            }
            bulkDeleteIds = null
        }
    }

    // Refresh session list every time drawer opens
    LaunchedEffect(isDrawerOpen, refreshKey) {
        if (isDrawerOpen) viewModel.loadSessions()
    }

    // A permanent drawer has no "open" event to refresh on, so reload when the
    // app returns to the foreground instead.
    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(permanent, lifecycleOwner) {
        if (!permanent) return@DisposableEffect onDispose {}
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) viewModel.loadSessions()
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    deletionRequest?.let { request ->
        dev.clawseed.demo.ui.components.ClawSeedFormDialog(
            onDismissRequest = { deletionRequest = null },
            title = { Text(stringResource(R.string.drawer_delete_persona_sessions)) },
            text = {
                Text(stringResource(
                    R.string.drawer_delete_persona_confirm,
                    request.persona ?: stringResource(R.string.drawer_default_persona),
                    request.sessionIds.size,
                ))
            },
            confirmButton = {
                ClawSeedTextButton(
                    enabled = !deleting,
                    onClick = {
                        deletionRequest = null
                        viewModel.deleteSessions(request.sessionIds) { id ->
                            if (id == latestSessionId) latestDeleteCurrent()
                        }
                    },
                ) { Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = {
                ClawSeedTextButton(onClick = { deletionRequest = null }) { Text(stringResource(R.string.common_cancel)) }
            },
        )
    }

    bulkDeleteIds?.let { ids ->
        dev.clawseed.demo.ui.components.ClawSeedFormDialog(
            onDismissRequest = { bulkDeleteIds = null },
            title = { Text(stringResource(R.string.drawer_bulk_delete_title)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.drawer_bulk_delete_confirm, ids.size))
                    if (ids.any { it in uiState.pinnedSessionIds }) Text(stringResource(R.string.drawer_bulk_includes_pinned))
                    if (currentSessionId in ids) Text(stringResource(R.string.drawer_bulk_includes_current))
                }
            },
            confirmButton = {
                ClawSeedTextButton(dangerous = true, enabled = !deleting, onClick = {
                    bulkDeleteIds = null
                    viewModel.deleteSessions(ids, onComplete = { result ->
                        if (latestSessionId in result.deleted) latestDeleteCurrent()
                    }) { id ->
                        selectedIds = selectedIds - id
                    }
                }) { Text(stringResource(R.string.common_delete)) }
            },
            dismissButton = { ClawSeedTextButton(onClick = { bulkDeleteIds = null }) { Text(stringResource(R.string.common_cancel)) } },
        )
    }

    val renderSession: @Composable (SessionSummary, Boolean) -> Unit = { session, pinned ->
        SessionItem(
            session = session,
            dateLabel = when (val date = sessionHistoryDate(session)) {
                today -> stringResource(R.string.drawer_today)
                today.minusDays(1) -> stringResource(R.string.drawer_yesterday)
                null -> stringResource(R.string.drawer_older)
                else -> date.format(dateFormatter)
            },
            personaLabel = if (pinned) sessionPersona(session)
                ?: stringResource(R.string.drawer_default_persona) else null,
            // Older gateways report no workspace binding; the label stays hidden then.
            workspaceLabel = session.workspaceTitle?.takeIf { it.isNotBlank() },
            isSelected = if (selectionMode) session.id in selectedIds else session.id == currentSessionId,
            isPinned = pinned,
            isRunning = session.id in uiState.runningSessionIds,
            selectionMode = selectionMode,
            actionsEnabled = !deleting,
            onSelect = { if (selectionMode) toggleSelected(session.id) else onSelectSession(session.id) },
            onLongClick = { if (!deleting) { selectionMode = true; selectedIds = selectedIds + session.id; dismissSearchInput() } },
            onDelete = {
                viewModel.deleteSession(session.id) {
                    if (session.id == latestSessionId) latestDeleteCurrent()
                }
            },
            onRename = { name -> viewModel.renameSession(session.id, name) },
            onTogglePinned = { viewModel.togglePinned(session.id) },
        )
    }

    DrawerSheetContainer(permanent) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                // A persistent pane should not shrink when the IME opens in the
                // adjacent chat pane; only the modal drawer follows the keyboard.
                .then(if (permanent) Modifier else Modifier.imePadding()),
        ) {
            if (selectionMode) {
                Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(stringResource(R.string.drawer_selected_count, selectedIds.size), modifier = Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
                    ClawSeedTextButton(enabled = !deleting && matchingIds.isNotEmpty(), onClick = { selectedIds = selectedIds + matchingIds }) {
                        Text(stringResource(R.string.drawer_select_matches))
                    }
                    ClawSeedIconButton(enabled = !deleting && selectedIds.isNotEmpty(), onClick = { bulkDeleteIds = selectedIds.toList() }, dangerous = true) {
                        Icon(Icons.Default.Delete, contentDescription = stringResource(R.string.drawer_bulk_delete_title))
                    }
                    ClawSeedIconButton(enabled = !deleting, onClick = { selectionMode = false; selectedIds = emptySet() }) {
                        Icon(Icons.Default.Close, contentDescription = stringResource(R.string.common_cancel))
                    }
                }
            } else Text(
                text = stringResource(R.string.drawer_chat_history),
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(start = 16.dp, top = 16.dp, end = 16.dp, bottom = 8.dp),
            )

            HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
            ClawSeedTextField(
                value = query,
                shape = dev.clawseed.demo.ui.theme.ClawSeedShapes.Pill,
                onValueChange = { query = it },
                label = { Text(stringResource(R.string.drawer_search)) },
                singleLine = true,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { dismissSearchInput() }),
                leadingIcon = { Icon(Icons.Default.Search, contentDescription = null) },
                trailingIcon = {
                    if (query.isNotEmpty()) ClawSeedIconButton(onClick = { query = "" }) {
                        Icon(Icons.Default.Close, contentDescription = stringResource(R.string.drawer_clear_search))
                    }
                },
                modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
            )
            if (uiState.error != null) {
                Column(Modifier.padding(horizontal = 16.dp)) {
                    Text(uiState.error!!, color = MaterialTheme.colorScheme.error, maxLines = 3)
                    ClawSeedTextButton(onClick = viewModel::loadSessions) { Text(stringResource(R.string.common_retry)) }
                }
            }
            if (deleting) {
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                Text(
                    stringResource(R.string.drawer_deleting_sessions),
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
                    style = MaterialTheme.typography.bodySmall,
                )
            }
            if (uiState.deletionError != null) {
                Column(Modifier.padding(horizontal = 16.dp)) {
                    Text(uiState.deletionError!!, color = MaterialTheme.colorScheme.error)
                    ClawSeedTextButton(onClick = viewModel::dismissDeletionError) { Text(stringResource(R.string.common_close)) }
                }
            }
            Box(Modifier.weight(1f).fillMaxWidth()) {
                if (uiState.isLoading && uiState.sessions.isEmpty()) {
                    Text(
                        stringResource(R.string.common_loading),
                        modifier = Modifier.padding(16.dp),
                        style = MaterialTheme.typography.bodySmall,
                    )
                } else if (groups.isEmpty() && uiState.error == null) {
                    Text(
                        stringResource(if (query.isBlank()) R.string.drawer_no_conversations else R.string.drawer_no_matches),
                        modifier = Modifier.padding(16.dp),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    LazyColumn(modifier = Modifier.fillMaxWidth()) {
                        if (history.pinned.isNotEmpty()) {
                            item(key = "pinned-header", contentType = "pinned-header") {
                                Text(
                                    text = stringResource(R.string.drawer_pinned_section),
                                    style = MaterialTheme.typography.titleSmall,
                                    color = MaterialTheme.colorScheme.primary,
                                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                                )
                            }
                            items(history.pinned, key = { "session:${it.id}" }, contentType = { "session" }) {
                                renderSession(it, true)
                            }
                        }
                        groups.forEach { group ->
                            val groupKey = group.key
                            val expanded = if (searching) groupKey !in searchCollapsedKeys
                            else groupKey !in uiState.collapsedPersonaKeys
                            item(key = "persona:$groupKey", contentType = "persona") {
                                val deleteLabel = group.label ?: stringResource(R.string.drawer_default_persona)
                                PersonaGroupHeader(
                                    persona = group.label,
                                    isTaskGroup = group.taskId != null,
                                    personaVisuals = uiState.personaVisuals,
                                    expanded = expanded,
                                    sessionCount = group.sessions.size + group.pinnedCount,
                                    actionsEnabled = !deleting && !selectionMode,
                                    onDeleteAll = {
                                        deletionRequest = PersonaDeletionRequest(
                                            deleteLabel,
                                            if (group.taskId != null) {
                                                taskSessions.filterValues { it.first == "task:${group.taskId}" }.keys.toList()
                                            } else {
                                                personaSessionIds(uiState.sessions, group.persona)
                                            },
                                        )
                                    },
                                    onClick = {
                                        if (searching) {
                                            searchCollapsedKeys = if (expanded) searchCollapsedKeys + groupKey
                                            else searchCollapsedKeys - groupKey
                                        } else {
                                            viewModel.togglePersonaCollapsed(groupKey)
                                        }
                                    },
                                )
                            }
                            if (expanded) {
                                if (group.sessions.isEmpty() && group.pinnedCount > 0) {
                                    item(key = "pinned-only:$groupKey", contentType = "hint") {
                                        Text(
                                            stringResource(R.string.drawer_persona_all_pinned),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            modifier = Modifier.padding(start = 24.dp, end = 16.dp, bottom = 8.dp),
                                        )
                                    }
                                }
                                items(group.sessions, key = { "session:${it.id}" }, contentType = { "session" }) { session ->
                                    renderSession(session, false)
                                }
                            }
                        }
                    }
                }
            }

            HorizontalDivider()

            ClawSeedNavigationRow(
                label = { Text(stringResource(R.string.drawer_personas)) },
                selected = false,
                onClick = onPersonas,
                icon = { Icon(Icons.Default.Person, contentDescription = null) },
            )

            ClawSeedNavigationRow(
                label = { Text(stringResource(R.string.memory_management_title)) },
                selected = false,
                onClick = onMemoryManagement,
                icon = { Icon(Icons.Default.Star, contentDescription = null) },
            )

            ClawSeedNavigationRow(
                label = { Text(stringResource(R.string.drawer_scheduled_tasks)) },
                selected = false,
                onClick = onScheduledTasks,
                icon = { Icon(Icons.Default.DateRange, contentDescription = null) },
            )

            ClawSeedNavigationRow(
                label = { Text(stringResource(R.string.drawer_settings)) },
                selected = false,
                onClick = onSettings,
                icon = { Icon(Icons.Default.Settings, contentDescription = null) },
            )

            ClawSeedNavigationRow(
                label = {
                    val badgeDescription = stringResource(R.string.update_badge_desc)
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(stringResource(R.string.drawer_about))
                        if (hasUpdate) {
                            Spacer(Modifier.width(6.dp))
                            Box(
                                Modifier.size(8.dp)
                                    .background(MaterialTheme.colorScheme.error, CircleShape)
                                    .semantics { contentDescription = badgeDescription },
                            )
                        }
                    }
                },
                selected = false,
                onClick = onAbout,
                icon = { Icon(Icons.Default.Info, contentDescription = null) },
            )
        }
    }
}

/**
 * Hosts the session list either in a modal drawer sheet (phones and narrow
 * windows) or a fixed-width permanent sheet (tablet two-pane layout).
 */
/** Width of the permanent side pane on tablets. */
private val PermanentDrawerWidth = 340.dp

/** Matches the modal drawer's corner radius so both modes look the same. */
private val PermanentDrawerCornerRadius = 16.dp

@Composable
private fun DrawerSheetContainer(
    permanent: Boolean,
    content: @Composable ColumnScope.() -> Unit,
) {
    if (permanent) {
        // PermanentDrawerSheet forces a rectangular shape, so draw a rounded
        // panel inset below the status bar and above the navigation bar. The
        // outline doubles as the seam against the content pane.
        Surface(
            modifier = Modifier
                .requiredWidth(PermanentDrawerWidth)
                .fillMaxHeight()
                .windowInsetsPadding(
                    WindowInsets.systemBars.only(WindowInsetsSides.Vertical),
                )
                // The composer's surface sits 8dp above the navigation bar;
                // match it so the pane and the input field end on the same line.
                .padding(bottom = 8.dp),
            shape = RoundedCornerShape(PermanentDrawerCornerRadius),
            color = DrawerDefaults.standardContainerColor,
            border = BorderStroke(
                width = 1.dp,
                color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.4f),
            ),
        ) {
            Column(
                modifier = Modifier.fillMaxSize(),
                content = content,
            )
        }
    } else {
        ModalDrawerSheet { content() }
    }
}

@Composable
private fun PersonaGroupHeader(
    persona: String?,
    isTaskGroup: Boolean = false,
    personaVisuals: Map<String, PersonaInfo>,
    expanded: Boolean,
    sessionCount: Int,
    actionsEnabled: Boolean,
    onDeleteAll: () -> Unit,
    onClick: () -> Unit,
) {
    var showMenu by remember { mutableStateOf(false) }
    val visual = persona?.let(personaVisuals::get)
    val actionLabel = stringResource(if (expanded) R.string.drawer_collapse_persona else R.string.drawer_expand_persona)
    val expandedLabel = stringResource(if (expanded) R.string.drawer_group_expanded else R.string.drawer_group_collapsed)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .semantics { stateDescription = expandedLabel }
            .clickable(onClickLabel = actionLabel, role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (persona != null && !isTaskGroup) {
            PersonaDot(
                persona,
                Modifier.size(24.dp),
                showInitial = true,
                avatar = visual?.avatar,
                color = visual?.color,
            )
            Spacer(Modifier.width(8.dp))
        }
        Text(
            text = persona ?: stringResource(R.string.drawer_default_persona),
            style = MaterialTheme.typography.titleSmall,
            color = MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.weight(1f),
        )
        Text(
            text = sessionCount.toString(),
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = 8.dp),
        )
        Icon(
            imageVector = if (expanded) Icons.Default.KeyboardArrowDown else Icons.AutoMirrored.Filled.KeyboardArrowRight,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Box {
            ClawSeedIconButton(enabled = actionsEnabled, onClick = { showMenu = true }) {
                Icon(Icons.Default.MoreVert, contentDescription = stringResource(R.string.drawer_persona_actions))
            }
            DropdownMenu(expanded = showMenu, onDismissRequest = { showMenu = false },
                containerColor = androidx.compose.ui.graphics.Color.Transparent,
                shadowElevation = 0.dp,
                shape = ClawSeedShapes.Card,
            ) {
                GlassContainer(level = GlassLevel.FloatingInput, shape = ClawSeedShapes.Card) {
                    Column {
                        DropdownMenuItem(
                            enabled = actionsEnabled,
                            text = { Text(stringResource(R.string.drawer_delete_persona_sessions), color = MaterialTheme.colorScheme.error) },
                            leadingIcon = { Icon(Icons.Default.Delete, contentDescription = null, tint = MaterialTheme.colorScheme.error) },
                            onClick = { showMenu = false; onDeleteAll() },
                        )
                    }
                }
            }
        }
    }
}

/**
 * High-saturation breathing dot shown next to a conversation title while its
 * Agent turn is running. Uses the active theme accent so it follows the user's
 * selected color, and falls back to a static dot when animations are disabled.
 */
@Composable
private fun RunningPulseDot() {
    val color = MaterialTheme.colorScheme.primary
    val context = LocalContext.current
    val animationsEnabled = remember(context) {
        Settings.Global.getFloat(
            context.contentResolver,
            Settings.Global.ANIMATOR_DURATION_SCALE,
            1f,
        ) > 0f
    }
    val description = stringResource(R.string.drawer_session_running)

    if (!animationsEnabled) {
        RunningDot(color = color, alpha = 1f, scale = 1f, description = description)
        return
    }

    val transition = rememberInfiniteTransition(label = "session-running-pulse")
    val alpha by transition.animateFloat(
        initialValue = 0.35f,
        targetValue = 1f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 900, easing = FastOutSlowInEasing),
            repeatMode = RepeatMode.Reverse,
        ),
        label = "session-running-alpha",
    )
    val scale by transition.animateFloat(
        initialValue = 0.85f,
        targetValue = 1.15f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 900, easing = FastOutSlowInEasing),
            repeatMode = RepeatMode.Reverse,
        ),
        label = "session-running-scale",
    )
    RunningDot(color = color, alpha = alpha, scale = scale, description = description)
}

@Composable
private fun RunningDot(color: Color, alpha: Float, scale: Float, description: String) {
    Box(
        modifier = Modifier
            .size(18.dp)
            .graphicsLayer {
                this.alpha = alpha
                scaleX = scale
                scaleY = scale
            }
            .semantics(mergeDescendants = true) { contentDescription = description },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier
                .size(15.dp)
                .background(color.copy(alpha = 0.22f), CircleShape),
        )
        Box(
            Modifier
                .size(7.dp)
                .background(color, CircleShape),
        )
    }
}

@Composable
private fun SessionItem(
    session: SessionSummary,
    dateLabel: String,
    personaLabel: String?,
    workspaceLabel: String?,
    actionsEnabled: Boolean,
    isSelected: Boolean,
    isPinned: Boolean,
    isRunning: Boolean,
    selectionMode: Boolean,
    onSelect: () -> Unit,
    onLongClick: () -> Unit,
    onDelete: () -> Unit,
    onRename: (String) -> Unit,
    onTogglePinned: () -> Unit,
) {
    var showRenameDialog by remember { mutableStateOf(false) }
    var showMenu by remember { mutableStateOf(false) }
    var confirmDelete by remember { mutableStateOf(false) }

    if (confirmDelete) {
        dev.clawseed.demo.ui.components.ClawSeedFormDialog(
            onDismissRequest = { confirmDelete = false },
            title = { Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error) },
            text = { Text(stringResource(R.string.drawer_delete_confirm, session.name ?: session.id.take(8))) },
            confirmButton = {
                ClawSeedTextButton(dangerous = true, enabled = actionsEnabled, onClick = { confirmDelete = false; onDelete() }) { Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = {
                ClawSeedTextButton(onClick = { confirmDelete = false }) { Text(stringResource(R.string.common_cancel)) }
            },
        )
    }

    if (showRenameDialog) {
        RenameDialog(
            currentName = session.name ?: "",
            onConfirm = { onRename(it); showRenameDialog = false },
            onDismiss = { showRenameDialog = false },
        )
    }

    ClawSeedNavigationRow(
        label = {
            Column {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (isRunning) {
                        RunningPulseDot()
                        Spacer(Modifier.width(6.dp))
                    }
                    Text(
                        text = session.name ?: session.id.take(8),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    if (isPinned) {
                        Spacer(Modifier.width(4.dp))
                        Icon(
                            Icons.Default.Star,
                            contentDescription = stringResource(R.string.drawer_pinned),
                            tint = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
                if (personaLabel != null) {
                    Text(
                        text = personaLabel,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Text(
                    text = if (workspaceLabel != null) "$workspaceLabel · $dateLabel" else dateLabel,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(top = 3.dp),
                )
            }
        },
        selected = isSelected,
        enabled = actionsEnabled,
        onClick = onSelect,
        onLongClick = onLongClick,
        badge = {
            if (selectionMode) {
                ClawSeedCheckbox(checked = isSelected, onCheckedChange = null, enabled = actionsEnabled)
            } else {
            Box {
                ClawSeedIconButton(enabled = actionsEnabled, onClick = { showMenu = true }) {
                    Icon(Icons.Default.MoreVert, contentDescription = stringResource(R.string.drawer_session_actions))
                }
                DropdownMenu(expanded = showMenu, onDismissRequest = { showMenu = false },
                    containerColor = androidx.compose.ui.graphics.Color.Transparent,
                    shadowElevation = 0.dp,
                    shape = ClawSeedShapes.Card,
                ) {
                    GlassContainer(level = GlassLevel.FloatingInput, shape = ClawSeedShapes.Card) {
                        Column {
                            DropdownMenuItem(
                                enabled = actionsEnabled,
                                text = { Text(stringResource(if (isPinned) R.string.drawer_unpin else R.string.drawer_pin)) },
                                leadingIcon = { Icon(Icons.Default.Star, contentDescription = null) },
                                onClick = { showMenu = false; onTogglePinned() },
                            )
                            DropdownMenuItem(
                                enabled = actionsEnabled,
                                text = { Text(stringResource(R.string.drawer_rename)) },
                                leadingIcon = { Icon(Icons.Default.Edit, contentDescription = null) },
                                onClick = { showMenu = false; showRenameDialog = true },
                            )
                            DropdownMenuItem(
                                enabled = actionsEnabled,
                                text = { Text(stringResource(R.string.common_delete), color = MaterialTheme.colorScheme.error) },
                                leadingIcon = { Icon(Icons.Default.Delete, contentDescription = null, tint = MaterialTheme.colorScheme.error) },
                                onClick = { showMenu = false; confirmDelete = true },
                            )
                        }
                    }
                }
            }
            }
        },
    )
}

@Composable
private fun RenameDialog(
    currentName: String,
    onConfirm: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    var name by rememberSaveable(currentName) { mutableStateOf(currentName) }

    dev.clawseed.demo.ui.components.ClawSeedFormDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.drawer_rename_dialog_title)) },
        text = {
            ClawSeedTextField(
                value = name,
                onValueChange = { name = it },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
                label = { Text(stringResource(R.string.drawer_conversation_name)) },
            )
        },
        confirmButton = {
            ClawSeedButton(onClick = { onConfirm(name) }) { Text(stringResource(R.string.common_confirm)) }
        },
        dismissButton = {
            ClawSeedTextButton(onClick = onDismiss) { Text(stringResource(R.string.common_cancel)) }
        },
    )
}
