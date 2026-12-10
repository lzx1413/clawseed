package dev.clawseed.demo.ui.chat.components

import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import dev.clawseed.demo.ui.components.ClawSeedButton
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import android.content.Intent
import android.net.Uri
import android.widget.Toast
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.text.selection.TextSelectionColors
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.theme.clawSeed
import dev.clawseed.demo.ui.theme.success
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import dev.clawseed.demo.data.ChatEntry
import dev.clawseed.demo.data.ToolCallInfo
import dev.clawseed.demo.data.ToolGroupPhrase
import dev.clawseed.demo.data.toolCallsGroupable
import dev.clawseed.demo.data.toolDiffOf
import dev.clawseed.demo.data.toolGroupCounts
import dev.clawseed.demo.data.toolGroupLiveCalls
import dev.clawseed.sdk.core.model.ContentBlock
import dev.clawseed.sdk.core.model.ToolPresentation
import androidx.compose.ui.window.Dialog
import kotlinx.coroutines.delay

@Composable
fun MessageBubble(
    entry: ChatEntry,
    modifier: Modifier = Modifier,
    onRegenerate: (() -> Unit)? = null,
    onSpeak: ((String) -> Unit)? = null,
    onStop: (() -> Unit)? = null,
    onPresentationAction: ((String) -> Unit)? = null,
    isSpeakingThis: Boolean = false,
    onReadImage: (suspend (String) -> Result<ByteArray>)? = null,
    onQuote: ((String) -> Unit)? = null,
) {
    when (entry) {
        is ChatEntry.UserMessage -> Column(
            modifier = modifier.fillMaxWidth(),
            horizontalAlignment = Alignment.End,
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (entry.attachments.isNotEmpty()) {
                Box(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
                    contentAlignment = Alignment.TopEnd,
                ) {
                    MessageImageStrip(entry.attachments, onReadImage)
                }
            }
            MessageFileList(entry.files)
            if (entry.content.isNotBlank()) UserBubble(entry.content)
        }
        is ChatEntry.AssistantMessage -> AssistantBubble(
            content = entry.content,
            metrics = entry.metrics,
            estimatedTokens = entry.estimatedTokens,
            estimatedToolTokens = entry.estimatedToolTokens,
            stepCount = entry.stepCount,
            isStreaming = entry.isStreaming,
            presentation = entry.presentation,
            onRegenerate = onRegenerate,
            onSpeak = onSpeak,
            onStop = onStop,
            onPresentationAction = onPresentationAction,
            isSpeakingThis = isSpeakingThis,
            onReadImage = onReadImage,
            onQuote = onQuote,
            modifier = modifier,
        )
        is ChatEntry.ToolInvocations -> ToolInvocationsCard(entry, onReadImage, modifier)
        is ChatEntry.Thinking -> ThinkingCard(entry, modifier)
        is ChatEntry.TurnActivity -> TurnActivityCard(entry, onReadImage, modifier)
        is ChatEntry.ChangedFiles -> ChangedFilesCard(entry.files, modifier)
        is ChatEntry.SystemMessage -> SystemBubble(entry.content, modifier)
        is ChatEntry.DebugInfo -> DebugInfoCard(entry, modifier)
        is ChatEntry.ContextCompactionStatus -> ContextCompactionBubble(entry, modifier)
    }
}

@Composable
private fun TurnActivityCard(
    entry: ChatEntry.TurnActivity,
    onReadImage: (suspend (String) -> Result<ByteArray>)?,
    modifier: Modifier = Modifier,
) {
    val onlyThinking = entry.activities.singleOrNull() as? ChatEntry.Thinking
    if (onlyThinking != null) {
        ThinkingCard(onlyThinking, modifier)
        return
    }
    var expanded by remember(entry.id) { mutableStateOf(false) }
    val calls = entry.activities.filterIsInstance<ChatEntry.ToolInvocations>().flatMap { it.invocations }
    val messageCount = entry.activities
        .filterIsInstance<ChatEntry.AssistantMessage>()
        .count { it.content.isNotBlank() }
    val summary = when {
        entry.toolCount > 0 && messageCount > 0 ->
            stringResource(R.string.msg_turn_summary_both, entry.toolCount, messageCount)
        entry.toolCount > 0 -> stringResource(R.string.msg_turn_tool_summary, entry.toolCount)
        messageCount > 0 -> stringResource(R.string.msg_turn_summary_messages, messageCount)
        else -> stringResource(R.string.msg_thinking_process)
    }
    Column(
        modifier = modifier.fillMaxWidth().testTag("turn_activity_${entry.id}").padding(horizontal = 16.dp),
    ) {
        ActivityHeader(
            label = summary,
            preview = null,
            statusText = failedToolCount(calls),
            expanded = expanded,
            onClick = { expanded = !expanded },
            glyph = { ToolStatusIcon(toolStatus(calls)) },
        )
        AnimatedVisibility(visible = expanded) {
            Column {
                entry.activities.forEach { activity ->
                    MessageBubble(entry = activity, onReadImage = onReadImage)
                }
            }
        }
    }
}

@Composable
private fun UserBubble(content: String, modifier: Modifier = Modifier) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp),
        horizontalArrangement = Arrangement.End,
    ) {
        Box(
            modifier = Modifier
                .clip(ClawSeedShapes.UserBubble)
                .background(MaterialTheme.clawSeed.userBubble)
                .padding(horizontal = 16.dp, vertical = 10.dp),
        ) {
            val selectionColors = TextSelectionColors(
                handleColor = MaterialTheme.colorScheme.primary,
                backgroundColor = MaterialTheme.colorScheme.primary.copy(alpha = 0.3f),
            )
            CompositionLocalProvider(LocalTextSelectionColors provides selectionColors) {
                SelectionContainer {
                    Text(
                        text = content,
                        color = MaterialTheme.colorScheme.onSurface,
                        style = MaterialTheme.typography.bodyLarge,
                    )
                }
            }
        }
    }
}

@Composable
private fun AssistantBubble(
    content: String,
    metrics: dev.clawseed.sdk.core.model.ResponseMetrics?,
    estimatedTokens: Int?,
    estimatedToolTokens: Int?,
    stepCount: Int?,
    isStreaming: Boolean,
    presentation: dev.clawseed.sdk.core.model.ToolPresentation?,
    onRegenerate: (() -> Unit)?,
    onSpeak: ((String) -> Unit)?,
    onStop: (() -> Unit)?,
    onPresentationAction: ((String) -> Unit)?,
    isSpeakingThis: Boolean,
    onReadImage: (suspend (String) -> Result<ByteArray>)?,
    onQuote: ((String) -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val clipboardManager = LocalClipboardManager.current
    val context = LocalContext.current
    val copiedText = stringResource(R.string.common_copied)

    Column(modifier = modifier.fillMaxWidth()) {
        SelectionContainer(modifier = Modifier.quoteContextMenuItem(onQuote)) {
            Column(modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp)) {
                MarkdownContent(content = content, cacheDocument = !isStreaming, streaming = isStreaming)
                presentation?.let { RichContentBlocks(it, onPresentationAction, onReadImage) }
            }
        }
        if (!isStreaming && (metrics != null || estimatedTokens != null || estimatedToolTokens != null)) {
            val unavailable = stringResource(R.string.metrics_unavailable)
            val locale = java.util.Locale.getDefault()
            // One quiet footnote, close to dsh-Go's: time · steps · tokens · cache · speed.
            val parts = buildList {
                metrics?.elapsedMs?.takeIf { it >= 0 }?.let {
                    add(String.format(locale, "%.2f s", it / 1000.0))
                }
                stepCount?.takeIf { it > 0 }?.let {
                    add(stringResource(R.string.msg_footnote_steps, it))
                }
                if (metrics != null) {
                    add(
                        stringResource(
                            R.string.msg_footnote_tokens,
                            tokenCount(metrics.inputTokens),
                            tokenCount(metrics.outputTokens),
                        ),
                    )
                    metrics.cacheHitRatio?.takeIf { it.isFinite() && it in 0.0..1.0 }?.let {
                        add(
                            stringResource(
                                R.string.msg_footnote_cache,
                                String.format(locale, "%.1f%%", it * 100),
                            ),
                        )
                    }
                    metrics.outputTokensPerSecond?.takeIf { it.isFinite() && it >= 0 }?.let {
                        add(
                            stringResource(
                                R.string.msg_footnote_speed,
                                String.format(locale, "%.1f", it),
                            ),
                        )
                    }
                }
            }
            if (parts.isNotEmpty()) {
                Text(
                    text = parts.joinToString(" · "),
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (estimatedTokens != null || estimatedToolTokens != null) {
                Text(
                    text = stringResource(
                        R.string.msg_response_estimates,
                        estimatedTokens?.toString() ?: unavailable,
                        estimatedToolTokens?.toString() ?: unavailable,
                    ),
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 1.dp),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        if (!isStreaming && content.isNotBlank()) {
            Row(
                modifier = Modifier.padding(start = 16.dp, top = 2.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (onSpeak != null && onStop != null) {
                    SpeakButton(
                        content = content,
                        isSpeaking = isSpeakingThis,
                        onSpeak = onSpeak,
                        onStop = onStop,
                    )
                }
                CopyButton(
                    onClick = {
                        clipboardManager.setText(AnnotatedString(content))
                        Toast.makeText(context, copiedText, Toast.LENGTH_SHORT).show()
                    },
                )
                if (onRegenerate != null) {
                    RegenerateButton(onClick = onRegenerate)
                }
                MessageMenuButton(
                    onCopy = {
                        clipboardManager.setText(AnnotatedString(content))
                        Toast.makeText(context, copiedText, Toast.LENGTH_SHORT).show()
                    },
                    onQuote = onQuote?.let { quote -> { quote(content) } },
                    onSpeak = onSpeak?.let { speak -> { speak(content) } },
                    onRegenerate = onRegenerate,
                )
            }
        }
    }
}

/** The reply's overflow menu: copy, quote, read aloud, regenerate (no branching yet). */
@Composable
private fun MessageMenuButton(
    onCopy: () -> Unit,
    onQuote: (() -> Unit)?,
    onSpeak: (() -> Unit)?,
    onRegenerate: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    var open by remember { mutableStateOf(false) }
    Box(modifier) {
        Row(
            modifier = Modifier
                .clip(ClawSeedShapes.Micro)
                .clickable { open = true }
                .padding(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = Icons.Default.MoreVert,
                contentDescription = stringResource(R.string.msg_more_actions),
                modifier = Modifier.size(14.dp),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            DropdownMenuItem(
                text = { Text(stringResource(R.string.msg_copy)) },
                onClick = {
                    onCopy()
                    open = false
                },
            )
            onQuote?.let { quote ->
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.msg_quote)) },
                    onClick = {
                        quote()
                        open = false
                    },
                )
            }
            onSpeak?.let { speak ->
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.msg_speak)) },
                    onClick = {
                        speak()
                        open = false
                    },
                )
            }
            onRegenerate?.let { regenerate ->
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.msg_regenerate)) },
                    onClick = {
                        regenerate()
                        open = false
                    },
                )
            }
        }
    }
}

/** Compact token counts for the turn footnote: `812`, `12.4k`, `—`. */
private fun tokenCount(value: Long?): String {
    if (value == null) return "—"
    return if (value >= 10_000) {
        String.format(java.util.Locale.getDefault(), "%.1fk", value / 1000.0)
    } else {
        value.toString()
    }
}

@Composable
private fun SpeakButton(
    content: String,
    isSpeaking: Boolean,
    onSpeak: (String) -> Unit,
    onStop: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier = modifier
            .clip(ClawSeedShapes.Micro)
            .clickable { if (isSpeaking) onStop() else onSpeak(content) }
            .padding(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = if (isSpeaking) SpeakerStopIcon else SpeakerPlayIcon,
            contentDescription = stringResource(if (isSpeaking) R.string.msg_stop_speaking else R.string.msg_speak),
            modifier = Modifier.size(14.dp),
            tint = if (isSpeaking) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun CopyButton(onClick: () -> Unit, modifier: Modifier = Modifier) {
    var copied by remember { mutableStateOf(false) }

    LaunchedEffect(copied) {
        if (copied) {
            delay(2000)
            copied = false
        }
    }

    Row(
        modifier = modifier
            .clip(ClawSeedShapes.Micro)
            .clickable {
                if (!copied) {
                    copied = true
                    onClick()
                }
            }
            .padding(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = if (copied) Icons.Default.Check else CopyIcon,
            contentDescription = stringResource(if (copied) R.string.msg_copied else R.string.msg_copy),
            modifier = Modifier.size(14.dp),
            tint = if (copied) MaterialTheme.colorScheme.success
                   else MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun RegenerateButton(onClick: () -> Unit, modifier: Modifier = Modifier) {
    Row(
        modifier = modifier
            .clip(ClawSeedShapes.Micro)
            .clickable(onClick = onClick)
            .padding(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = RefreshIcon,
            contentDescription = stringResource(R.string.msg_regenerate),
            modifier = Modifier.size(14.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

private val RefreshIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "Refresh",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        path(fill = SolidColor(Color.Black)) {
            moveTo(17.65f, 6.35f)
            curveTo(16.2f, 4.9f, 14.21f, 4f, 12f, 4f)
            curveTo(7.58f, 4f, 4.01f, 7.58f, 4.01f, 12f)
            curveTo(4.01f, 16.42f, 7.58f, 20f, 12f, 20f)
            curveTo(15.73f, 20f, 18.84f, 17.45f, 19.73f, 14f)
            horizontalLineTo(17.65f)
            curveTo(16.83f, 16.33f, 14.61f, 18f, 12f, 18f)
            curveTo(8.69f, 18f, 6f, 15.31f, 6f, 12f)
            curveTo(6f, 8.69f, 8.69f, 6f, 12f, 6f)
            curveTo(13.66f, 6f, 15.14f, 6.69f, 16.22f, 7.78f)
            lineTo(13f, 11f)
            horizontalLineTo(20f)
            verticalLineTo(4f)
            close()
        }
    }.build()
}

private val CopyIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "ContentCopy",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        path(fill = SolidColor(Color.Black)) {
            moveTo(16f, 1f)
            horizontalLineTo(4f)
            curveTo(2.9f, 1f, 2f, 1.9f, 2f, 3f)
            verticalLineTo(17f)
            horizontalLineTo(4f)
            verticalLineTo(3f)
            horizontalLineTo(16f)
            close()
            moveTo(19f, 5f)
            horizontalLineTo(8f)
            curveTo(6.9f, 5f, 6f, 5.9f, 6f, 7f)
            verticalLineTo(21f)
            curveTo(6f, 22.1f, 6.9f, 23f, 8f, 23f)
            horizontalLineTo(19f)
            curveTo(20.1f, 23f, 21f, 22.1f, 21f, 21f)
            verticalLineTo(7f)
            curveTo(21f, 5.9f, 20.1f, 5f, 19f, 5f)
            close()
            moveTo(19f, 21f)
            horizontalLineTo(8f)
            verticalLineTo(7f)
            horizontalLineTo(19f)
            verticalLineTo(21f)
            close()
        }
    }.build()
}

val SpeakerPlayIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "SpeakerPlay",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        path(fill = SolidColor(Color.Black)) {
            // Speaker cone + three sound waves
            moveTo(3f, 9f)
            verticalLineTo(15f)
            horizontalLineTo(7f)
            lineTo(12f, 20f)
            verticalLineTo(4f)
            lineTo(7f, 9f)
            close()
            moveTo(16f, 3f)
            curveTo(18.3f, 4.7f, 19.5f, 7.3f, 19.5f, 12f)
            curveTo(19.5f, 16.7f, 18.3f, 19.3f, 16f, 21f)
            lineTo(15f, 20f)
            curveTo(17f, 18.5f, 17.8f, 16.2f, 17.8f, 12f)
            curveTo(17.8f, 7.8f, 17f, 5.5f, 15f, 4f)
            close()
            moveTo(20f, 1f)
            curveTo(22.5f, 3.5f, 24f, 7.3f, 24f, 12f)
            curveTo(24f, 16.7f, 22.5f, 20.5f, 20f, 23f)
            lineTo(19f, 22f)
            curveTo(21.2f, 19.8f, 22.5f, 16.3f, 22.5f, 12f)
            curveTo(22.5f, 7.7f, 21.2f, 4.2f, 19f, 2f)
            close()
        }
    }.build()
}

val SpeakerStopIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "SpeakerStop",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        path(fill = SolidColor(Color.Black)) {
            // Speaker cone (no waves) + a square "stop" mark
            moveTo(3f, 9f)
            verticalLineTo(15f)
            horizontalLineTo(7f)
            lineTo(12f, 20f)
            verticalLineTo(4f)
            lineTo(7f, 9f)
            close()
            moveTo(16f, 10f)
            horizontalLineTo(22f)
            verticalLineTo(14f)
            horizontalLineTo(16f)
            close()
        }
    }.build()
}

/** Speaker with a slash — speech output disabled. */
val SpeakerOffIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "SpeakerOff",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        path(fill = SolidColor(Color.Black)) {
            moveTo(3f, 9f)
            verticalLineTo(15f)
            horizontalLineTo(7f)
            lineTo(12f, 20f)
            verticalLineTo(4f)
            lineTo(7f, 9f)
            close()
            // Slash through the speaker
            moveTo(14f, 9.2f)
            lineTo(15.5f, 8f)
            lineTo(21f, 16.8f)
            lineTo(19.5f, 18f)
            close()
        }
    }.build()
}

@Composable
private fun ToolInvocationsCard(
    entry: ChatEntry.ToolInvocations,
    onReadImage: (suspend (String) -> Result<ByteArray>)?,
    modifier: Modifier = Modifier,
) {
    var expanded by remember(entry.id) { mutableStateOf(false) }
    val calls = entry.invocations
    if (toolCallsGroupable(calls)) {
        ToolCallGroup(
            calls = calls,
            expanded = expanded,
            onToggle = { expanded = !expanded },
            onReadImage = onReadImage,
            modifier = modifier,
        )
        return
    }
    val running = calls.firstOrNull { it.running }
    val completed = calls.count { it.toolResult != null }
    val current = running ?: calls.singleOrNull()
    val progress = if (calls.size > 1 && running != null) "$completed/${calls.size}" else null
    val status = listOfNotNull(progress, failedToolCount(calls)).joinToString(" · ")
    Column(modifier.fillMaxWidth().padding(horizontal = 16.dp)) {
        ActivityHeader(
            label = current?.let { toolLabel(it) }
                ?: stringResource(R.string.msg_tool_calls, calls.size),
            preview = null,
            statusText = status,
            expanded = expanded,
            onClick = { expanded = !expanded },
            glyph = { ToolStatusIcon(toolStatus(calls)) },
        )
        AnimatedVisibility(visible = expanded) {
            if (calls.size == 1) {
                ToolDetails(calls.single(), onReadImage)
            } else {
                Column {
                    for (inv in calls) ToolCallRow(inv, onReadImage)
                }
            }
        }
    }
}

/**
 * Folds three or more calls into one summary row. Running calls stay visible below the
 * summary so live progress is never hidden; expanding lists every call under a thin rule.
 */
@Composable
private fun ToolCallGroup(
    calls: List<ToolCallInfo>,
    expanded: Boolean,
    onToggle: () -> Unit,
    onReadImage: (suspend (String) -> Result<ByteArray>)?,
    modifier: Modifier = Modifier,
) {
    val running = toolGroupLiveCalls(calls)
    val completed = calls.count { it.toolResult != null }
    val progress = if (running.isNotEmpty()) "$completed/${calls.size}" else null
    val status = listOfNotNull(progress, failedToolCount(calls)).joinToString(" · ")
    val resources = LocalContext.current.resources
    val label = toolGroupCounts(calls).joinToString(" · ") { group ->
        resources.getQuantityString(group.phrase.labelRes(), group.count, group.count)
    }
    val lineColor = MaterialTheme.colorScheme.outlineVariant
    Column(modifier.fillMaxWidth().padding(horizontal = 16.dp)) {
        ActivityHeader(
            label = label,
            preview = null,
            statusText = status,
            expanded = expanded,
            onClick = onToggle,
            glyph = { ToolStatusIcon(toolStatus(calls)) },
        )
        AnimatedVisibility(visible = expanded) {
            Column(
                modifier = Modifier
                    .drawBehind {
                        val stroke = 1.dp.toPx()
                        drawLine(
                            color = lineColor,
                            start = Offset(stroke / 2f, 0f),
                            end = Offset(stroke / 2f, size.height),
                            strokeWidth = stroke,
                        )
                    }
                    .padding(start = 10.dp),
            ) {
                for (inv in calls) ToolCallRow(inv, onReadImage)
            }
        }
        AnimatedVisibility(visible = !expanded && running.isNotEmpty()) {
            Column {
                for (inv in running) ToolCallRow(inv, onReadImage)
            }
        }
    }
}

private fun ToolGroupPhrase.labelRes(): Int = when (this) {
    ToolGroupPhrase.Command -> R.plurals.msg_group_command
    ToolGroupPhrase.Read -> R.plurals.msg_group_read
    ToolGroupPhrase.Edit -> R.plurals.msg_group_edit
    ToolGroupPhrase.Write -> R.plurals.msg_group_write
    ToolGroupPhrase.Search -> R.plurals.msg_group_search
    ToolGroupPhrase.Other -> R.plurals.msg_group_other
}

@Composable
private fun RichContentBlocks(
    presentation: ToolPresentation,
    onAction: ((String) -> Unit)?,
    onReadImage: (suspend (String) -> Result<ByteArray>)?,
    modifier: Modifier = Modifier,
) {
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        presentation.blocks.forEach { block ->
            when (block) {
                is ContentBlock.Markdown -> MarkdownContent(block.text)
                is ContentBlock.SearchResults -> SearchResultsCard(block)
                is ContentBlock.Image -> ImageContentCard(block.media, block.alt, onReadImage)
                is ContentBlock.Audio -> AudioContentCard(block.media, block.title)
                is ContentBlock.Video -> VideoContentCard(block.media, block.title)
                is ContentBlock.Link -> LinkContentCard(block)
                is ContentBlock.Profile -> ProfileContentCard(block, onAction)
                is ContentBlock.Unsupported -> Unit
            }
        }
    }
}

@Composable
private fun ProfileContentCard(
    block: ContentBlock.Profile,
    onAction: ((String) -> Unit)?,
    modifier: Modifier = Modifier,
) {
    Card(
        modifier = modifier.fillMaxWidth(),
        shape = ClawSeedShapes.Content,
        colors = CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
        ),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(block.title, style = MaterialTheme.typography.titleSmall)
            Text(block.summary, style = MaterialTheme.typography.bodyMedium)
            block.items.take(8).forEach { item ->
                Column {
                    Text(
                        item.key,
                        style = MaterialTheme.typography.labelMedium,
                        fontFamily = FontFamily.Monospace,
                    )
                    val before = item.before?.toString()?.take(160)
                    val after = item.after?.toString()?.take(160)
                    if (before != null) Text(before, style = MaterialTheme.typography.bodySmall)
                    if (after != null && after != before) {
                        Text("→ $after", style = MaterialTheme.typography.bodySmall)
                    }
                }
            }
            if (block.items.size > 8) {
                Text("+${block.items.size - 8}", style = MaterialTheme.typography.labelSmall)
            }
            if (onAction != null && block.actions.isNotEmpty()) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    block.actions.forEach { action ->
                        if (action.destructive) {
                            ClawSeedButton(onClick = { onAction(action.command) }) { Text(action.label) }
                        } else {
                            ClawSeedTextButton(onClick = { onAction(action.command) }) { Text(action.label) }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun LinkContentCard(block: ContentBlock.Link, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    val safeUrl = block.url.takeIf { it.startsWith("https://") }
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(top = 8.dp)
            .clip(ClawSeedShapes.Media)
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
            .then(if (safeUrl != null) Modifier.clickable {
                runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(safeUrl))) }
            } else Modifier)
            .padding(12.dp),
    ) {
        Text(block.title, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.primary)
        block.source?.let { Text(it, style = MaterialTheme.typography.labelSmall) }
        block.description?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
    }
}

private fun formatDuration(durationMs: Long): String {
    val totalSeconds = (durationMs / 1000).coerceAtLeast(0)
    return "%d:%02d".format(totalSeconds / 60, totalSeconds % 60)
}

/** Compact renderer for structured search tool results. */
@Composable
private fun SearchResultsCard(block: ContentBlock.SearchResults, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    val colorScheme = MaterialTheme.colorScheme

    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(top = 8.dp)
            .clip(ClawSeedShapes.Media)
            .background(colorScheme.surfaceVariant.copy(alpha = 0.45f))
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = stringResource(R.string.msg_search_results, block.query),
            style = MaterialTheme.typography.titleSmall,
            color = colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        block.items.take(3).forEach { item ->
            val isSafeExternalUrl = item.url.startsWith("https://")
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(ClawSeedShapes.Content)
                    .then(
                        if (isSafeExternalUrl) {
                            Modifier.clickable {
                                runCatching {
                                    context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(item.url)))
                                }
                            }
                        } else {
                            Modifier
                        },
                    )
                    .padding(vertical = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = item.title,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colorScheme.primary,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                    item.source?.let { source ->
                        Text(
                            text = source,
                            style = MaterialTheme.typography.labelSmall,
                            color = colorScheme.onSurfaceVariant,
                        )
                    }
                    item.description?.let { description ->
                        Text(
                            text = description,
                            style = MaterialTheme.typography.bodySmall,
                            color = colorScheme.onSurfaceVariant,
                            maxLines = 3,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
        }
        if (block.items.size > 3) {
            Text(
                text = stringResource(R.string.msg_more_search_results, block.items.size - 3),
                style = MaterialTheme.typography.labelSmall,
                color = colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun ToolCallRow(
    inv: ToolCallInfo,
    onReadImage: (suspend (String) -> Result<ByteArray>)?,
    modifier: Modifier = Modifier,
) {
    var detailExpanded by remember { mutableStateOf(false) }
    val diff = remember(inv.toolCallId, inv.toolArgs, inv.toolSuccess) {
        if (inv.toolSuccess == false) null else toolDiffOf(inv)
    }
    Column(
        modifier = modifier.fillMaxWidth().clip(ClawSeedShapes.Content)
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.3f))
            .padding(horizontal = 12.dp),
    ) {
        ActivityHeader(
            label = toolLabel(inv),
            preview = inv.toolResult?.let { stripAnsi(it).lineSequence().firstOrNull()?.take(100) },
            expanded = detailExpanded,
            onClick = { detailExpanded = !detailExpanded },
            statusContent = if (diff != null) {
                { ToolDiffCounts(diff) }
            } else {
                null
            },
            glyph = { ToolStatusIcon(toolStatus(listOf(inv))) },
        )
        AnimatedVisibility(visible = detailExpanded) {
            ToolDetails(inv, onReadImage)
        }
    }
}

@Composable
private fun ToolDetails(inv: ToolCallInfo, onReadImage: (suspend (String) -> Result<ByteArray>)?) {
    Column(modifier = Modifier.padding(top = 6.dp)) {
        // Per-tool rendering: commands keep terminal colours, reads get line numbers,
        // edits become a diff, writes highlight their content.
        ToolDetailContent(inv)
        inv.presentation?.let { presentation ->
            Spacer(modifier = Modifier.height(8.dp))
            RichContentBlocks(
                presentation = presentation,
                onAction = null,
                onReadImage = onReadImage,
            )
        }
    }
}

@Composable
private fun SystemBubble(content: String, modifier: Modifier = Modifier) {
    Row(
        modifier = modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.Center,
    ) {
        Box(
            modifier = Modifier
                .clip(ClawSeedShapes.Pill)
                .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f))
                .padding(horizontal = 12.dp, vertical = 6.dp),
        ) {
            Text(
                text = content,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun ContextCompactionBubble(
    entry: ChatEntry.ContextCompactionStatus,
    modifier: Modifier = Modifier,
) {
    val progress = if (entry.totalChunks > 0) {
        (entry.completedChunks.toFloat() / entry.totalChunks.toFloat()).coerceIn(0f, 1f)
    } else {
        0f
    }
    val completed = entry.afterTokens != null
    val failed = entry.error != null
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        Text(
            text = if (completed) {
                stringResource(R.string.chat_compaction_divider_complete)
            } else if (failed) {
                stringResource(R.string.chat_compaction_divider_failed)
            } else {
                stringResource(R.string.chat_compaction_divider)
            },
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.primary,
        )
        if (completed) {
            Text(
                text = stringResource(
                    R.string.chat_compaction_completed,
                    entry.beforeTokens,
                    entry.afterTokens ?: 0,
                    entry.summaryTokens ?: 0,
                ),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        } else if (failed) {
            Text(
                text = stringResource(
                    R.string.chat_compaction_failed,
                    entry.error.orEmpty(),
                ),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.error,
            )
        } else {
            LinearProgressIndicator(
                progress = { progress },
                modifier = Modifier.fillMaxWidth(0.72f),
            )
            Text(
                text = stringResource(
                    R.string.chat_compaction_progress,
                    entry.completedChunks,
                    entry.totalChunks,
                    entry.beforeTokens,
                ),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun DebugInfoCard(entry: ChatEntry.DebugInfo, modifier: Modifier = Modifier) {
    var expanded by remember { mutableStateOf(false) }
    val messages = remember(entry.messagesJson) { debugPromptMessages(entry.messagesJson) }
    var toolsExpanded by remember { mutableStateOf(false) }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(ClawSeedShapes.Media)
            .background(MaterialTheme.colorScheme.secondaryContainer)
            .clickable { expanded = !expanded }
            .padding(12.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                text = if (expanded) "▼" else "▶",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSecondaryContainer,
            )
            Text(
                text = stringResource(R.string.debug_prompt_token_estimates, entry.estimatedTokens, entry.estimatedToolTokens),
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSecondaryContainer,
            )
        }
        AnimatedVisibility(visible = expanded) {
            SelectionContainer {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 8.dp)) {
                    Text(
                        text = stringResource(R.string.debug_prompt_context_hint),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSecondaryContainer,
                    )
                    if (messages == null) {
                        Text(text = formatJson(entry.messagesJson), style = MaterialTheme.typography.bodySmall)
                    } else {
                        messages.forEach { message ->
                            val scope = stringResource(when (message.scope) {
                                DebugPromptScope.System -> R.string.debug_prompt_system
                                DebugPromptScope.History -> R.string.debug_prompt_history
                                DebugPromptScope.Current -> R.string.debug_prompt_current
                            })
                            Text(
                                text = "$scope · ${message.role}",
                                style = MaterialTheme.typography.labelLarge,
                                color = MaterialTheme.colorScheme.onSecondaryContainer,
                            )
                            Text(
                                text = message.json,
                                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.onSecondaryContainer.copy(alpha = 0.8f),
                            )
                        }
                    }
                    if (entry.toolsJson != null) {
                        ClawSeedTextButton(onClick = { toolsExpanded = !toolsExpanded }) {
                            Text(stringResource(R.string.debug_prompt_native_tools))
                        }
                        if (toolsExpanded) {
                            Text(
                                text = formatJson(entry.toolsJson),
                                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            )
                        }
                    }
                }
            }
        }
    }
}

private fun formatJson(json: String): String {
    return try {
        val obj = org.json.JSONObject(json)
        obj.toString(2)
    } catch (_: Exception) {
        try {
            val arr = org.json.JSONArray(json)
            arr.toString(2)
        } catch (_: Exception) {
            json
        }
    }
}
