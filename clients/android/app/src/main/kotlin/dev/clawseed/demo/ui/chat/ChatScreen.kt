package dev.clawseed.demo.ui.chat

import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.scheduled.ManualTaskRunRequest
import dev.clawseed.demo.ui.feel.Haptic
import dev.clawseed.demo.ui.feel.LocalFeel
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.core.content.FileProvider
import java.io.File
import androidx.compose.material.icons.filled.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.BackHandler
import androidx.activity.result.IntentSenderRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material.icons.filled.KeyboardArrowDown
import dev.clawseed.demo.ui.components.ClawSeedAddAction
import dev.clawseed.demo.ui.components.ClawSeedFormDialog
import dev.clawseed.demo.ui.components.ClawSeedFloatingIconButton
import dev.clawseed.demo.ui.components.ClawSeedFloatingSurface
import dev.clawseed.demo.ui.components.GlassBackdropHost
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.snapshotFlow
import androidx.compose.foundation.interaction.DragInteraction
import androidx.compose.foundation.clickable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.background
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.isTraversalGroup
import dev.clawseed.demo.ui.components.GlassContainer
import dev.clawseed.demo.ui.components.GlassLevel
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import dev.clawseed.demo.ui.theme.ClawSeedSizes
import kotlinx.coroutines.launch
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivity
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.compose.ui.res.stringResource
import dev.clawseed.demo.R
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import dev.clawseed.sdk.core.model.ConnectionState
import dev.clawseed.sdk.core.model.PendingPrompt
import dev.clawseed.sdk.core.model.SendMode
import dev.clawseed.demo.data.ChatEntry
import dev.clawseed.demo.ui.chat.components.ChatBottomBar
import dev.clawseed.demo.ui.chat.components.ChatErrorDialog
import dev.clawseed.demo.ui.chat.components.ApprovalAutoApprovePill
import dev.clawseed.demo.ui.chat.components.ApprovalPrompt
import dev.clawseed.demo.ui.chat.components.AskUserPrompt
import dev.clawseed.demo.ui.chat.components.EmptyChatState
import dev.clawseed.demo.ui.chat.components.MessageBubble
import dev.clawseed.demo.ui.chat.components.PendingPromptBubble
import dev.clawseed.demo.ui.chat.components.TodoBar
import dev.clawseed.demo.ui.chat.components.appendQuote
import dev.clawseed.demo.ui.components.ClawSeedButton
import dev.clawseed.demo.ui.components.ClawSeedTextField
import dev.clawseed.demo.ui.persona.PersonaDot

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChatScreen(
    onToggleDrawer: () -> Unit,
    showDrawerToggle: Boolean = true,
    onNewSession: (String?) -> Unit = {},
    defaultPersonaName: String? = null,
    sessionId: String? = null,
    onSessionIdChanged: (String?) -> Unit = {},
    onSessionEstablished: () -> Unit = {},
    sessionVersion: Int = 0,
    newSessionPersona: String? = null,
    hasNewSessionPersona: Boolean = false,
    onNewSessionPersonaConsumed: () -> Unit = {},
    pendingTaskRun: ManualTaskRunRequest? = null,
    onPendingTaskRunConsumed: () -> Unit = {},
    onOpenPersona: (String) -> Unit = {},
) {
    val activity = checkNotNull(LocalActivity.current as? ComponentActivity)
    val viewModel: ChatViewModel = viewModel(activity)
    val uiState by viewModel.uiState.collectAsState()
    val feel = LocalFeel.current
    var wasGenerating by remember { mutableStateOf(false) }
    LaunchedEffect(uiState.isGenerating, uiState.error) {
        if (wasGenerating && !uiState.isGenerating) {
            feel.play(if (uiState.error != null) Haptic.Fail else Haptic.Done)
        }
        wasGenerating = uiState.isGenerating
    }
    LaunchedEffect(uiState.pendingQuestion) {
        if (uiState.pendingQuestion != null) feel.play(Haptic.Waiting)
    }
    LaunchedEffect(uiState.pendingApproval?.requestId) {
        if (uiState.pendingApproval != null) feel.play(Haptic.Waiting)
    }
    val drafts by viewModel.drafts.collectAsState()
    val imageDrafts by viewModel.imageDrafts.collectAsState()
    val imageDraftsReady by viewModel.imageDraftsReady.collectAsState()
    val fileDrafts by viewModel.fileDrafts.collectAsState()
    val fileDraftsReady by viewModel.fileDraftsReady.collectAsState()
    val imageTarget = viewModel.imageDraftTarget()
    val selectedImages = imageDrafts[imageTarget?.key].orEmpty().filterNot { it.awaitingReply }
    val selectedFiles = fileDrafts[imageTarget?.key].orEmpty().filter { !it.sent && !it.awaitingReply }
    var filePickerTarget by remember { mutableStateOf<ImageDraftTarget?>(null) }
    val filePicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        filePickerTarget?.let { target -> if (uris.isNotEmpty()) viewModel.addFiles(target, uris) }
        filePickerTarget = null
    }
    var pickerTarget by remember { mutableStateOf<ImageDraftTarget?>(null) }
    val imagePicker = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(4)) { uris ->
        pickerTarget?.let { target -> if (uris.isNotEmpty()) viewModel.addImages(target, uris) }
        pickerTarget = null
    }
    var cameraFileName by rememberSaveable { mutableStateOf<String?>(null) }
    var cameraTargetKey by rememberSaveable { mutableStateOf<String?>(null) }
    var cameraResultReady by rememberSaveable { mutableStateOf(false) }
    val cameraPicker = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { success ->
        if (success) cameraResultReady = true
        else {
            cameraFileName?.let { File(activity.cacheDir, "chat-camera/$it").delete() }
            cameraFileName = null
            cameraTargetKey = null
            cameraResultReady = false
        }
    }
    // A camera activity can recreate this screen. Wait for the original session and
    // its image capability to reconnect before importing the saved capture.
    LaunchedEffect(cameraResultReady, imageTarget?.key, uiState.mediaV2, imageDraftsReady) {
        val target = imageTarget
        if (cameraResultReady && target != null && target.key == cameraTargetKey &&
            uiState.mediaV2 && imageDraftsReady) {
            val file = cameraFileName?.let { File(activity.cacheDir, "chat-camera/$it") }
            cameraResultReady = false
            cameraFileName = null
            cameraTargetKey = null
            if (file != null) {
                val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.fileprovider", file)
                viewModel.addImages(target, listOf(uri)) { file.delete() }
            }
        }
    }
    val lifecycleOwner = LocalLifecycleOwner.current
    val draftKey = uiState.currentSessionId ?: sessionId ?: "__new__"
    val input = drafts[draftKey] ?: imageTarget?.let { viewModel.imageDraftText(it.key) }.orEmpty()
    val density = LocalDensity.current
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current
    val coroutineScope = rememberCoroutineScope()
    val windowInsetsController = remember(activity) {
        WindowCompat.getInsetsController(activity.window, activity.window.decorView)
    }
    var areSystemBarsVisible by remember(sessionVersion) { mutableStateOf(true) }
    val stableSystemInsets = remember(activity, density) {
        val rootInsets = activity.window.decorView.rootWindowInsets?.let {
            WindowInsetsCompat.toWindowInsetsCompat(it)
        }
        val statusResource = activity.resources.getIdentifier(
            "status_bar_height", "dimen", "android",
        )
        val navigationResource = activity.resources.getIdentifier(
            "navigation_bar_height", "dimen", "android",
        )
        val fallbackStatusPx = if (statusResource != 0) {
            activity.resources.getDimensionPixelSize(statusResource)
        } else {
            with(density) { 24.dp.toPx().toInt() }
        }
        val fallbackNavigationPx = if (navigationResource != 0) {
            activity.resources.getDimensionPixelSize(navigationResource)
        } else {
            with(density) { 24.dp.toPx().toInt() }
        }
        val statusPx = maxOf(
            rootInsets?.getInsetsIgnoringVisibility(WindowInsetsCompat.Type.statusBars())?.top ?: 0,
            fallbackStatusPx,
        )
        val navigationPx = maxOf(
            rootInsets?.getInsetsIgnoringVisibility(WindowInsetsCompat.Type.navigationBars())?.bottom ?: 0,
            fallbackNavigationPx,
        )
        with(density) { statusPx.toDp() to navigationPx.toDp() }
    }
    val topSystemInset = stableSystemInsets.first
    val bottomSystemInset = stableSystemInsets.second
    val chatTopContentPadding = topSystemInset + 72.dp
    var bottomBarTopPx by remember { mutableStateOf<Float?>(null) }
    var chatRootHeightPx by remember { mutableStateOf(0) }
    var showPersonaSheet by remember { mutableStateOf(false) }
    var showAttachmentPanel by remember { mutableStateOf(false) }
    var showAlbumSheet by remember { mutableStateOf(false) }
    var showUsageSheet by remember { mutableStateOf(false) }
    var showSendModeDialog by remember { mutableStateOf(false) }
    var showRenameDialog by remember { mutableStateOf(false) }

    // Context pressure and token totals come from metrics already attached to
    // assistant messages; the window is reported once at session start.
    val usage = remember(uiState.messages, uiState.contextWindowTokens) {
        chatUsage(uiState.messages, uiState.contextWindowTokens)
    }
    LaunchedEffect(uiState.currentSessionId) {
        showUsageSheet = false
    }

    // Keep the background behind the fixed composer for the glass effect, but
    // give the message list enough trailing space to scroll its last item
    // completely above the prompt and composer.
    val bottomBarContentPadding = bottomBarTopPx?.let { topPx ->
        val rootHeightPx = chatRootHeightPx.toFloat()
        if (rootHeightPx > topPx) {
            with(density) { (rootHeightPx - topPx).toDp() } + 8.dp
        } else {
            96.dp
        }
    } ?: 96.dp

    DisposableEffect(windowInsetsController) {
        WindowCompat.setDecorFitsSystemWindows(activity.window, false)
        activity.window.statusBarColor = android.graphics.Color.TRANSPARENT
        activity.window.navigationBarColor = android.graphics.Color.TRANSPARENT
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.Q) {
            activity.window.isNavigationBarContrastEnforced = false
        }
        windowInsetsController.systemBarsBehavior =
            WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        windowInsetsController.show(WindowInsetsCompat.Type.systemBars())
        onDispose {
            windowInsetsController.show(WindowInsetsCompat.Type.systemBars())
            WindowCompat.setDecorFitsSystemWindows(activity.window, true)
        }
    }

    LaunchedEffect(sessionVersion) {
        areSystemBarsVisible = true
        windowInsetsController.show(WindowInsetsCompat.Type.systemBars())
    }

    val systemBarScrollConnection = remember(windowInsetsController) {
        object : NestedScrollConnection {
            override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
                if (source != NestedScrollSource.UserInput) return Offset.Zero
                when {
                    available.y < 0f && areSystemBarsVisible -> {
                        areSystemBarsVisible = false
                        windowInsetsController.hide(WindowInsetsCompat.Type.systemBars())
                    }
                    available.y > 0f && !areSystemBarsVisible -> {
                        areSystemBarsVisible = true
                        windowInsetsController.show(WindowInsetsCompat.Type.systemBars())
                    }
                }
                return Offset.Zero
            }
        }
    }

    fun dismissInput() {
        focusManager.clearFocus(force = true)
        keyboardController?.hide()
    }

    fun sendDraft(mode: SendMode = SendMode.NOW) {
        val text = input
        dismissInput()
        if ((selectedImages.isNotEmpty() || selectedFiles.isNotEmpty()) && imageTarget != null) {
            if (viewModel.sendImageDraft(text, imageTarget)) {
                showAttachmentPanel = false
                feel.play(Haptic.Send)
            }
        } else if (viewModel.sendMessage(text, uiState.currentSessionId, mode = mode)) {
            showAttachmentPanel = false
            feel.play(Haptic.Send)
            viewModel.updateDraft(draftKey, "")
        }
    }

    val providerActionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.StartIntentSenderForResult(),
    ) {
        viewModel.completeProviderAction()
    }

    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                viewModel.refreshPersonaVisuals()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }

    val listState = rememberLazyListState()
    val showScrollToBottom by remember {
        derivedStateOf { listState.canScrollForward }
    }
    val displayedItemCount = uiState.messages.size +
        (if (uiState.streamingContent.isNotEmpty()) 1 else 0)
    val bottomAnchorIndex = displayedItemCount
    val isLoading = uiState.isGenerating
    val imeInsets = WindowInsets.ime
    // Visibility is used for scroll behavior; the composer reads animated insets during layout.
    val isImeVisible by remember(imeInsets, density) {
        derivedStateOf { imeInsets.getBottom(density) > 0 }
    }
    val context = androidx.compose.ui.platform.LocalContext.current
    val mediaGateway = viewModel.mediaGateway(uiState.currentSessionId)
    val sessionMedia = remember(mediaGateway, uiState.currentSessionId, uiState.currentWorkspaceCwd) {
        val id = uiState.currentSessionId
        if (id != null && mediaGateway != null) {
            SessionMedia(context, mediaGateway, id, uiState.currentWorkspaceCwd)
        } else null
    }
    val lastAssistantId = remember(uiState.messages) {
        val last = uiState.messages.lastOrNull()
        if (last is ChatEntry.AssistantMessage || last is ChatEntry.ToolInvocations || last is ChatEntry.Thinking) {
            uiState.messages.lastOrNull { it is ChatEntry.AssistantMessage }?.id
        } else null
    }

    var followLatest by remember(sessionVersion) { mutableStateOf(true) }
    LaunchedEffect(listState, sessionVersion) {
        launch {
            listState.interactionSource.interactions.collect {
                if (it is DragInteraction.Start) {
                    followLatest = false
                }
            }
        }
        // Follow measured content growth, including background Markdown parsing.
        // A drag suspends following until the user returns to the bottom.
        snapshotFlow {
            val layout = listState.layoutInfo
            listOf(
                layout.totalItemsCount, layout.viewportEndOffset,
                layout.visibleItemsInfo.lastOrNull()?.size ?: 0,
                if (listState.canScrollForward) 1 else 0,
                if (listState.isScrollInProgress) 1 else 0,
            )
        }.collect {
            if (!listState.canScrollForward && !listState.isScrollInProgress) followLatest = true
            if (followLatest && !listState.isScrollInProgress && listState.canScrollForward) {
                val lastIndex = listState.layoutInfo.totalItemsCount - 1
                if (lastIndex >= 0) listState.scrollToItem(lastIndex)
            }
        }
    }

    // Switch session only on explicit user action (version bump).
    // When starting a new session, App may carry a one-shot persona request.
    // Resume from the drawer leaves hasNewSessionPersona=false so the gateway's
    // stored binding is authoritative.
    var scrollToLatestAfterSessionSwitch by remember { mutableStateOf(false) }
    var switchedVersion by remember { mutableStateOf<Int?>(null) }
    val sessionSwitchReady = switchedVersion == sessionVersion &&
        uiState.connState == ConnectionState.CONNECTED && uiState.currentSessionId != null &&
        (sessionId == null || uiState.currentSessionId == sessionId)
    LaunchedEffect(sessionVersion) {
        switchedVersion = null
        scrollToLatestAfterSessionSwitch = true
        val persona = if (hasNewSessionPersona) newSessionPersona else null
        viewModel.switchToSession(sessionId, persona, sessionVersion)
        switchedVersion = sessionVersion
        if (hasNewSessionPersona) onNewSessionPersonaConsumed()
        val ready = kotlinx.coroutines.withTimeoutOrNull(20_000) {
            viewModel.awaitSessionReady(sessionId)
            true
        } ?: false
        if (!ready) {
            viewModel.reportConnectionTimeout()
        }
    }

    LaunchedEffect(sessionSwitchReady, pendingTaskRun?.requestId) {
        val request = pendingTaskRun ?: return@LaunchedEffect
        if (!sessionSwitchReady || uiState.connState != ConnectionState.CONNECTED ||
            uiState.currentSessionId != request.sessionId
        ) return@LaunchedEffect
        viewModel.startManualTaskRun(request)
        onPendingTaskRunConsumed()
    }

    LaunchedEffect(sessionSwitchReady, imageTarget?.key, imageDraftsReady, fileDraftsReady) {
        if (sessionSwitchReady && imageDraftsReady && fileDraftsReady && imageTarget != null) {
            viewModel.importSharedDraft(imageTarget)
        }
    }

    // Propagate session ID changes
    LaunchedEffect(uiState.currentSessionId, sessionSwitchReady) {
        if (sessionSwitchReady && uiState.currentSessionId != null && uiState.currentSessionId != sessionId) {
            onSessionIdChanged(uiState.currentSessionId)
            onSessionEstablished()
        }
    }

    // Opening a stored session should land on the latest reply even though the
    // list state starts at the top before history messages are measured.
    val isSessionContentReadyForInitialScroll = if (sessionId == null) {
        uiState.currentSessionId == null
    } else {
        uiState.currentSessionId == sessionId
    }
    LaunchedEffect(
        sessionVersion,
        displayedItemCount,
        isSessionContentReadyForInitialScroll,
    ) {
        if (
            scrollToLatestAfterSessionSwitch &&
            isSessionContentReadyForInitialScroll &&
            displayedItemCount > 0
        ) {
            listState.scrollToItem(bottomAnchorIndex)
            scrollToLatestAfterSessionSwitch = false
        }
    }

    LaunchedEffect(isImeVisible) {
        if (!followLatest || !isImeVisible) {
            return@LaunchedEffect
        }

        if (displayedItemCount > 0) {
            listState.scrollToItem(bottomAnchorIndex)
        }
    }

    GlassBackdropHost(
        modifier = Modifier.fillMaxSize(),
        background = {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .onGloballyPositioned { coordinates ->
                        chatRootHeightPx = coordinates.size.height
                    },
            ) {
                LazyColumn(
                    state = listState,
                    modifier = Modifier
                        .nestedScroll(systemBarScrollConnection)
                        .weight(1f)
                        .fillMaxWidth(),
                    contentPadding = PaddingValues(
                        top = chatTopContentPadding,
                        bottom = bottomBarContentPadding,
                    ),
                ) {
                    val messages = uiState.messages
                    if (
                        sessionSwitchReady &&
                        uiState.messages.isEmpty() &&
                        uiState.thinkingContent.isEmpty() &&
                        uiState.streamingContent.isEmpty()
                    ) {
                        item(key = "__empty_chat_state__", contentType = "empty_chat_state") {
                            EmptyChatState(
                                modifier = Modifier.padding(bottom = 8.dp).heightIn(min = 360.dp),
                                persona = uiState.currentPersona?.takeIf { it.isNotEmpty() },
                                onSuggestion = { prompt ->
                                    if (viewModel.sendMessage(prompt, uiState.currentSessionId)) feel.play(Haptic.Send)
                                },
                            )
                        }
                    }
                    itemsIndexed(
                        items = messages,
                        key = { _, entry -> entry.id },
                        contentType = { _, entry -> entry.javaClass },
                    ) { index, entry ->
                        val next = messages.getOrNull(index + 1)
                        val spacing = if (entry.isProcessRow() && next?.isProcessRow() == true) 0.dp else 8.dp
                        val isLastAssistant = entry is ChatEntry.AssistantMessage
                            && !entry.isStreaming
                            && entry.id == lastAssistantId
                        val canSpeak = entry is ChatEntry.AssistantMessage && !entry.isStreaming
                        androidx.compose.runtime.CompositionLocalProvider(LocalSessionMedia provides sessionMedia) {
                            MessageBubble(
                                modifier = Modifier.padding(bottom = spacing),
                                entry = if (entry is ChatEntry.AssistantMessage && !uiState.showDebugInfo)
                                    entry.copy(
                                        metrics = null,
                                        estimatedTokens = null,
                                        estimatedToolTokens = null,
                                    ) else entry,
                                onRegenerate = if (isLastAssistant && !isLoading) ({ viewModel.regenerateLastResponse() }) else null,
                                onSpeak = if (canSpeak) ({ viewModel.speakMessage(entry.content, entry.id) }) else null,
                                onStop = if (canSpeak) ({ viewModel.stopSpeech() }) else null,
                                onPresentationAction = if (!isLoading) ({ command ->
                                    if (viewModel.sendMessage(command, uiState.currentSessionId)) feel.play(Haptic.Send)
                                }) else null,
                                isSpeakingThis = canSpeak && uiState.speakingMessageId == entry.id,
                                onQuote = { quoted ->
                                    viewModel.updateDraft(draftKey, appendQuote(input, quoted))
                                },
                                elapsedMs = (entry as? ChatEntry.AssistantMessage)?.metrics?.elapsedMs,
                            )
                        }
                    }
                    if (uiState.streamingContent.isNotEmpty()) {
                        item(key = STREAMING_ENTRY_ID, contentType = ChatEntry.AssistantMessage::class.java) {
                            val streamingSpeaking = uiState.isSpeaking &&
                                uiState.speakingMessageId == STREAMING_ENTRY_ID
                            MessageBubble(
                                modifier = Modifier.padding(bottom = 8.dp),
                                entry = ChatEntry.AssistantMessage(
                                    id = STREAMING_ENTRY_ID,
                                    timestamp = System.currentTimeMillis(),
                                    content = uiState.streamingContent,
                                    isStreaming = true,
                                ),
                                // While the reply is being read aloud, the streaming bubble
                                // offers the same stop control as a finished message.
                                onSpeak = if (streamingSpeaking) ({}) else null,
                                onStop = if (streamingSpeaking) ({ viewModel.stopSpeech() }) else null,
                                isSpeakingThis = streamingSpeaking,
                            )
                        }
                    }
                    item(key = "__bottom_anchor__", contentType = "anchor") {
                        Spacer(Modifier.size(1.dp))
                    }
                }
            }

        },
        content = {
            // Keep the prompt and composer in one foreground stack so neither
            // can cover the other's actions, and both sample the chat backdrop.
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(top = chatTopContentPadding)
                    .windowInsetsPadding(
                        imeInsets.union(WindowInsets(0.dp, 0.dp, 0.dp, bottomSystemInset)),
                    ),
            ) {
                Column(
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .onGloballyPositioned { coordinates ->
                            bottomBarTopPx = coordinates.positionInRoot().y
                        },
                ) {
                    uiState.pendingApproval?.let { request ->
                        ApprovalPrompt(
                            request = request,
                            enabled = uiState.connState == ConnectionState.CONNECTED,
                            onRespond = viewModel::respondApproval,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                    }
                    uiState.pendingQuestion?.let { request ->
                        AskUserPrompt(
                            request = request,
                            submitting = uiState.questionSubmitting,
                            enabled = uiState.connState == ConnectionState.CONNECTED,
                            onAnswer = viewModel::answerQuestion,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                    }
                    if (uiState.approvalAutoApprove) {
                        ApprovalAutoApprovePill(
                            onDisable = { viewModel.setApprovalAutoApprove(false) },
                            modifier = Modifier
                                .padding(horizontal = 12.dp)
                                .padding(bottom = 4.dp)
                                .align(Alignment.Start),
                        )
                    }
                    uiState.todos?.takeIf { it.isNotEmpty() }?.let { todos ->
                        TodoBar(
                            todos = todos,
                            running = uiState.isGenerating,
                            sessionId = uiState.currentSessionId,
                            modifier = Modifier.padding(horizontal = 12.dp),
                        )
                    }
                    // Waiting prompts live in the fixed bottom dock rather than
                    // the scrolling list, so streaming text growth above cannot
                    // push or bounce the steer/queue bubbles.
                    for (prompt in uiState.pendingPrompts) {
                        PendingPromptBubble(
                            prompt = prompt,
                            isGenerating = isLoading,
                            onSendNow = { viewModel.sendQueuedPromptNow(prompt) },
                            onSteer = { viewModel.updateQueuedPrompt(prompt, "steer") },
                            onWithdraw = {
                                if (viewModel.updateQueuedPrompt(prompt, "remove")) {
                                    if (input.isEmpty()) viewModel.updateDraft(draftKey, prompt.content)
                                }
                            },
                        )
                    }
                    ChatBottomBar(
                        input = input,
                        onInputChange = { viewModel.updateDraft(draftKey, it) },
                        onSend = { sendDraft() },
                        onStop = { viewModel.abortGeneration() },
                        onLongPressSend = { showSendModeDialog = true },
                        isLoading = isLoading,
                        canSend = sessionSwitchReady && imageDraftsReady && fileDraftsReady,
                        hasImages = selectedImages.isNotEmpty() || selectedFiles.isNotEmpty(),
                        attachmentsAvailable = imageTarget != null,
                        onOpenAttachments = { showAttachmentPanel = !showAttachmentPanel },
                        onInputFocused = { showAttachmentPanel = false },
                        contextFraction = usage?.contextFraction,
                        onOpenContextUsage = usage?.contextFraction?.let {
                            { dismissInput(); showUsageSheet = true }
                        },
                        imageDrafts = {
                            if (imageTarget != null) dev.clawseed.demo.ui.chat.components.DraftFileList(selectedFiles,
                                { viewModel.changeFile(imageTarget, it, false) }, { viewModel.changeFile(imageTarget, it, true) })
                            if (imageTarget != null) dev.clawseed.demo.ui.chat.components.DraftImageStrip(
                                selectedImages, viewModel::imageDraftFile,
                                { viewModel.removeImage(imageTarget, it) }, { viewModel.retryImage(imageTarget, it) },
                            )
                        },
                    )
                    val panelTarget = imageTarget
                    if (showAttachmentPanel && panelTarget != null) {
                        dev.clawseed.demo.ui.chat.components.ChatAttachmentPanel(
                            onDismiss = { showAttachmentPanel = false },
                            canPickFiles = sessionSwitchReady && imageDraftsReady && fileDraftsReady && !isLoading && uiState.mediaV2,
                            onPickFiles = {
                                filePickerTarget = panelTarget
                                filePicker.launch(arrayOf("*/*"))
                            },
                            canPickImages = sessionSwitchReady && imageDraftsReady && fileDraftsReady && !isLoading &&
                                uiState.mediaV2 && uiState.imageModelSupport == "supported",
                            imageSlots = (4 - selectedImages.size).coerceAtLeast(0),
                            stagedRecent = selectedImages.mapIndexedNotNull { index, draft ->
                                draft.sourceUri?.let { it to index + 1 }
                            }.toMap(),
                            onToggleRecent = { uri -> viewModel.toggleRecentImage(panelTarget, uri) },
                            onTakePhoto = {
                                try {
                                    val directory = File(activity.cacheDir, "chat-camera").apply { mkdirs() }
                                    val file = File.createTempFile("capture-", ".jpg", directory)
                                    cameraFileName = file.name
                                    cameraTargetKey = panelTarget.key
                                    cameraPicker.launch(FileProvider.getUriForFile(activity, "${activity.packageName}.fileprovider", file))
                                } catch (_: Exception) {
                                    cameraFileName?.let { File(activity.cacheDir, "chat-camera/$it").delete() }
                                    cameraFileName = null
                                    cameraTargetKey = null
                                    android.widget.Toast.makeText(
                                        activity,
                                        activity.getString(R.string.chat_camera_unavailable),
                                        android.widget.Toast.LENGTH_LONG,
                                    ).show()
                                }
                            },
                            onPickImages = {
                                pickerTarget = panelTarget
                                imagePicker.launch(
                                    androidx.activity.result.PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly),
                                )
                            },
                            onOpenAlbum = if (viewModel.mediaV2Enabled(uiState.currentSessionId)) {
                                { showAlbumSheet = true }
                            } else {
                                null
                            },
                        )
                    }
                }
            }
            val personaAction: @Composable () -> Unit = {
                uiState.currentPersona?.takeIf { it.isNotEmpty() }?.let { personaName ->
                    val visual = uiState.personaVisuals[personaName]
                    // Same frosted glass surface as the title pill, with the gradient
                    // dot composited over it so both themes share the glass material.
                    ClawSeedFloatingSurface(
                        Modifier
                            .size(ClawSeedSizes.TouchTarget)
                            .clip(CircleShape)
                            .semantics { contentDescription = personaName }
                            .clickable(onClick = { onOpenPersona(personaName) }),
                        showBorder = false,
                    ) {
                        PersonaDot(
                            name = personaName,
                            modifier = Modifier.fillMaxSize(),
                            showInitial = true,
                            avatar = visual?.avatar,
                            color = visual?.color,
                            // Match the session-title text size so the persona initial
                            // scales with the title across font-scale settings.
                            initialFontSize = MaterialTheme.typography.titleMedium.fontSize,
                            backgroundAlpha = 0.82f,
                        )
                    }
                }
            }
            Row(
                modifier = Modifier
                    .align(Alignment.TopCenter)
                    .padding(top = topSystemInset, start = 12.dp, end = 12.dp, bottom = 8.dp)
                    .fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                    if (showDrawerToggle) {
                        ClawSeedFloatingIconButton(
                            onClick = { dismissInput(); onToggleDrawer() },
                            contentDescription = stringResource(R.string.chat_menu),
                        ) { Icon(Icons.Default.Menu, null) }
                    } else {
                        // Two-pane mode: mirror the add button on the right so
                        // the title pill stays centred between them.
                        personaAction()
                    }
                    ClawSeedFloatingSurface(
                        Modifier
                            .weight(1f)
                            .clickable(
                                enabled = uiState.currentSessionId != null && !uiState.isRenamingSession,
                                onClick = { dismissInput(); showRenameDialog = true },
                            )
                    ) {
                        Box(Modifier.fillMaxSize().padding(horizontal = 12.dp), contentAlignment = Alignment.Center) {
                            Text(
                                uiState.sessionName ?: stringResource(R.string.chat_new_conversation),
                                style = MaterialTheme.typography.titleMedium,
                                maxLines = 1, overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                    if (showDrawerToggle) {
                        personaAction()
                    }
                    ClawSeedAddAction(
                        onClick = { dismissInput(); showPersonaSheet = true },
                        contentDescription = stringResource(R.string.chat_new_session),
                    )
            }
            if (showScrollToBottom) {
                BoxWithConstraints(
                    modifier = Modifier.fillMaxSize(),
                ) {
                    val bottomPadding = bottomBarTopPx?.let { topPx ->
                        with(density) { (maxHeight.toPx() - topPx).toDp() + 8.dp }
                    } ?: 96.dp
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(end = 16.dp, bottom = bottomPadding),
                    ) {
                        ClawSeedFloatingIconButton(
                            onClick = {
                                followLatest = true
                                coroutineScope.launch {
                                    listState.animateScrollToItem(bottomAnchorIndex)
                                }
                            },
                            contentDescription = stringResource(R.string.chat_scroll_to_bottom),
                            modifier = Modifier.align(Alignment.BottomEnd),
                        ) {
                            Icon(Icons.Default.KeyboardArrowDown, contentDescription = null)
                        }
                    }
                }
            }
            if (uiState.error != null) {
                ChatErrorDialog(
                    message = uiState.error!!,
                    onDismiss = viewModel::clearError,
                    onRetry = viewModel::retryLastRequest,
                )
            }
            if (showRenameDialog) {
                RenameChatDialog(
                    currentName = uiState.sessionName.orEmpty(),
                    error = uiState.renameError,
                    saving = uiState.isRenamingSession,
                    onConfirm = { name -> viewModel.renameCurrentSession(name) { showRenameDialog = false } },
                    onValueChanged = viewModel::clearRenameError,
                    onDismiss = {
                        if (!uiState.isRenamingSession) {
                            showRenameDialog = false
                            viewModel.clearRenameError()
                        }
                    },
                )
            }
            if (showAlbumSheet) {
                // The album lives outside the message list, so it needs its own
                // media resolver scope to build authenticated image URLs.
                androidx.compose.runtime.CompositionLocalProvider(LocalSessionMedia provides sessionMedia) {
                    dev.clawseed.demo.ui.chat.components.MediaAlbumSheet(
                        gateway = viewModel.mediaGateway(uiState.currentSessionId),
                        sessionId = uiState.currentSessionId,
                        onDismiss = { showAlbumSheet = false },
                        maxBytes = viewModel.mediaSession(uiState.currentSessionId)?.sessionInfo?.value
                            ?.mediaMaxBytes?.limitFor(dev.clawseed.sdk.core.model.MediaKinds.IMAGE)
                            ?: (5L * 1024 * 1024),
                    )
                }
            }
            if (showUsageSheet && usage != null) {
                dev.clawseed.demo.ui.chat.components.ChatUsageSheet(
                    usage = usage,
                    onDismiss = { showUsageSheet = false },
                )
            }
            if (showPersonaSheet) {
                PersonaPickerSheet(
                    onDismiss = { showPersonaSheet = false },
                    defaultPersonaName = defaultPersonaName,
                    onStart = { persona ->
                        showPersonaSheet = false
                        onNewSession(persona)
                    },
                )
            }
        },
    )

    uiState.authPrompt?.let { prompt ->
        ClawSeedFormDialog(
            onDismissRequest = viewModel::dismissAuthPrompt,
            title = { Text(stringResource(R.string.chat_provider_action_title)) },
            text = { Text(prompt.hint) },
            confirmButton = {
                ClawSeedTextButton(onClick = {
                    val resolution = prompt.resolution
                    val requestId = prompt.requestId
                    if (resolution != null && requestId != null) {
                        val launched = runCatching {
                            viewModel.markProviderActionStarted(requestId)
                            providerActionLauncher.launch(
                                IntentSenderRequest.Builder(resolution.intentSender).build(),
                            )
                        }.isSuccess
                        if (!launched) {
                            viewModel.failProviderAction(requestId)
                        }
                    } else {
                        viewModel.handleAuthAction()
                    }
                }) {
                    Text(stringResource(R.string.chat_provider_action_open))
                }
            },
            dismissButton = {
                ClawSeedTextButton(onClick = viewModel::dismissAuthPrompt) {
                    Text(stringResource(R.string.common_cancel))
                }
            },
        )
    }

    if (showSendModeDialog) {
        AlertDialog(
            onDismissRequest = { showSendModeDialog = false },
            title = { Text(stringResource(R.string.chat_send_mode)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    for ((mode, label, hint) in listOf(
                        Triple(SendMode.STEER, R.string.chat_mode_steer, R.string.chat_mode_steer_hint),
                        Triple(SendMode.QUEUE, R.string.chat_mode_queue, R.string.chat_mode_queue_hint),
                        Triple(SendMode.INTERRUPT, R.string.chat_mode_interrupt, R.string.chat_mode_interrupt_hint),
                    )) {
                        TextButton(
                            onClick = {
                                showSendModeDialog = false
                                sendDraft(mode)
                            },
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Column(Modifier.fillMaxWidth()) {
                                Text(stringResource(label))
                                Text(
                                    stringResource(hint),
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                    }
                }
            },
            confirmButton = {},
            dismissButton = {
                TextButton(onClick = { showSendModeDialog = false }) {
                    Text(stringResource(R.string.common_cancel))
                }
            },
        )
    }
}

@Composable
private fun RenameChatDialog(
    currentName: String,
    error: String?,
    saving: Boolean,
    onConfirm: (String) -> Unit,
    onValueChanged: () -> Unit,
    onDismiss: () -> Unit,
) {
    var name by rememberSaveable(currentName) { mutableStateOf(currentName) }
    val empty = name.trim().isEmpty()
    BackHandler { onDismiss() }
    Box(Modifier.fillMaxSize().semantics { isTraversalGroup = true }) {
        Box(
            Modifier.fillMaxSize()
                .background(Color.Black.copy(alpha = 0.32f))
                .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null, onClick = onDismiss)
                .clearAndSetSemantics {},
        )
        Box(
            Modifier.fillMaxSize().safeDrawingPadding().imePadding().padding(24.dp),
            contentAlignment = Alignment.Center,
        ) {
            GlassContainer(
                modifier = Modifier.widthIn(max = 400.dp).fillMaxWidth(),
                level = GlassLevel.FloatingInput,
                shape = ClawSeedShapes.Card,
            ) {
                Column(
                    Modifier.verticalScroll(rememberScrollState()).padding(20.dp),
                    verticalArrangement = Arrangement.spacedBy(16.dp),
                ) {
                    Text(stringResource(R.string.chat_title_dialog_title), style = MaterialTheme.typography.titleLarge)
                    ClawSeedTextField(
                        value = name,
                        onValueChange = {
                            name = it
                            onValueChanged()
                        },
                        enabled = !saving,
                        singleLine = true,
                        glass = true,
                        modifier = Modifier.fillMaxWidth(),
                        label = { Text(stringResource(R.string.drawer_conversation_name)) },
                        isError = empty || error != null,
                        supportingText = error?.let { message -> { Text(message) } },
                    )
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End, verticalAlignment = Alignment.CenterVertically) {
                        ClawSeedTextButton(onClick = onDismiss, enabled = !saving) {
                            Text(stringResource(R.string.common_cancel))
                        }
                        ClawSeedButton(onClick = { onConfirm(name) }, enabled = !empty && !saving, loading = saving) {
                            Text(stringResource(R.string.common_confirm))
                        }
                    }
                }
            }
        }
    }
}

private fun ChatEntry.isProcessRow() =
    this is ChatEntry.Thinking || this is ChatEntry.ToolInvocations || this is ChatEntry.TurnActivity
