package dev.clawseed.demo.ui.chat.components

import androidx.compose.animation.Crossfade
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import dev.clawseed.demo.R
import dev.clawseed.demo.data.ToolCallInfo
import dev.clawseed.demo.data.ChatEntry
import dev.clawseed.demo.ui.theme.success

private val blankLines = Regex("""\n[ \t]*(?:\n[ \t]*)+""")

@Composable
internal fun ThinkingCard(entry: ChatEntry.Thinking, modifier: Modifier = Modifier) {
    var expanded by remember(entry.id, entry.active) { mutableStateOf(false) }
    val color = MaterialTheme.colorScheme.onSurfaceVariant
    Column(modifier.fillMaxWidth().padding(horizontal = 16.dp).animateContentSize()) {
        val preview = if (entry.active || expanded) null else
            entry.content.trimStart().lineSequence().firstOrNull()?.replace("**", "")
        ActivityHeader(
            label = stringResource(if (entry.active) R.string.msg_thinking_active else R.string.msg_thinking_process),
            preview = preview,
            expanded = expanded,
            onClick = { expanded = !expanded },
            glyph = { ThinkingOrbit(entry.active) },
        )
        if (expanded) {
            SelectionContainer {
                MarkdownContent(entry.content, contentColor = color, cacheDocument = false)
            }
        } else if (entry.active) {
            val style = MaterialTheme.typography.bodySmall
            val height = with(LocalDensity.current) { style.lineHeight.toDp() * 3 }
            // A reversed viewport starts at the newest line on its very first layout.
            // Animate the measured text height so the viewport follows each new line.
            val start = (entry.content.length / 1024 - 1).coerceAtLeast(0) * 1024
            val previewText = entry.content.substring(start).trim().replace("**", "")
                .replace(blankLines, "\n")
            Text(
                previewText,
                modifier = Modifier.padding(start = 24.dp).fillMaxWidth().height(height)
                    .verticalScroll(rememberScrollState(), reverseScrolling = true, enabled = false)
                    .animateContentSize(animationSpec = tween(140, easing = LinearEasing)),
                style = style,
                color = color,
            )
        }
    }
}

@Composable
private fun ThinkingOrbit(active: Boolean) {
    val color = if (active) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant
    val rotation = if (active) rememberInfiniteTransition(label = "thinking").animateFloat(
        initialValue = 0f, targetValue = 360f,
        animationSpec = infiniteRepeatable(tween(2400, easing = LinearEasing)),
        label = "orbit",
    ) else null
    Canvas(Modifier.size(16.dp)) {
        rotate(rotation?.value ?: 0f) {
            val oval = Size(size.width * 0.92f, size.height * 0.42f)
            val origin = Offset(center.x - oval.width / 2, center.y - oval.height / 2)
            for (angle in listOf(-40f, 40f)) {
                rotate(angle) { drawOval(color, origin, oval, style = Stroke(1.25.dp.toPx())) }
            }
            drawCircle(color, radius = 1.4.dp.toPx())
        }
    }
}

@Composable
internal fun ActivityHeader(
    label: String,
    preview: String?,
    expanded: Boolean,
    onClick: () -> Unit,
    statusText: String? = null,
    statusContent: (@Composable () -> Unit)? = null,
    glyph: @Composable () -> Unit,
) {
    val color = MaterialTheme.colorScheme.onSurfaceVariant
    val angle by animateFloatAsState(if (expanded) 180f else 0f, label = "disclosure")
    Row(
        Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = onClick)
            .heightIn(min = 32.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        glyph()
        Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Text(label, maxLines = 1, overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.labelLarge, color = color)
            if (!expanded && !preview.isNullOrBlank()) {
                Text(preview, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.bodySmall, color = color)
            }
        }
        if (statusContent != null) {
            statusContent()
        } else if (!statusText.isNullOrBlank()) {
            Text(statusText, maxLines = 1, style = MaterialTheme.typography.labelSmall, color = color)
        }
        Icon(Icons.Default.KeyboardArrowDown, null,
            Modifier.size(16.dp).graphicsLayer { rotationZ = angle }, tint = color)
    }
}

@Composable
internal fun toolLabel(call: ToolCallInfo): String {
    val (verb, field) = when (call.toolName) {
        "file_read", "pdf_read" -> R.string.msg_action_read to "path"
        "content_search", "glob_search" -> R.string.msg_action_search to "pattern"
        "web_search_tool" -> R.string.msg_action_search to "query"
        "shell", "background_run" -> R.string.msg_action_run to "command"
        else -> return call.toolName
    }
    val target = remember(field, call.toolArgs) {
        val args = runCatching { Json.parseToJsonElement(call.toolArgs) as? JsonObject }.getOrNull()
        (args?.get(field) as? JsonPrimitive)?.takeIf { it.isString }?.content
            ?.trim()?.lineSequence()?.firstOrNull()?.takeIf { it.isNotEmpty() }
    }
    return if (target == null) call.toolName else "${stringResource(verb)} · $target"
}

@Composable
internal fun failedToolCount(calls: List<ToolCallInfo>): String? {
    val count = calls.count { it.toolSuccess == false }
    return if (count > 0 && calls.size > 1) stringResource(R.string.msg_failed_count, count) else null
}

internal enum class ToolStatus(val description: Int) {
    Running(R.string.msg_calling), Succeeded(R.string.msg_tool_succeeded),
    Failed(R.string.msg_tool_failed), Completed(R.string.msg_tool_completed),
    Incomplete(R.string.msg_tool_incomplete),
}

internal fun toolStatus(calls: List<ToolCallInfo>): ToolStatus = when {
    calls.any { it.running } -> ToolStatus.Running
    calls.any { it.toolSuccess == false } -> ToolStatus.Failed
    calls.any { it.toolResult == null } -> ToolStatus.Incomplete
    calls.isNotEmpty() && calls.all { it.toolSuccess == true } -> ToolStatus.Succeeded
    else -> ToolStatus.Completed
}

@Composable
internal fun ToolStatusIcon(status: ToolStatus) {
    val description = stringResource(status.description)
    Crossfade(status, Modifier.size(16.dp).semantics { contentDescription = description },
        animationSpec = tween(160), label = "tool result") { state ->
        when (state) {
            ToolStatus.Running -> CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 1.5.dp)
            ToolStatus.Succeeded -> Icon(Icons.Default.Check, null, tint = MaterialTheme.colorScheme.success)
            ToolStatus.Failed -> Icon(Icons.Default.Close, null, tint = MaterialTheme.colorScheme.error)
            ToolStatus.Completed, ToolStatus.Incomplete -> {
                val color = MaterialTheme.colorScheme.onSurfaceVariant
                Canvas(Modifier.size(16.dp)) {
                    drawCircle(color, radius = size.minDimension * 0.35f, style = Stroke(1.5.dp.toPx()))
                    if (state == ToolStatus.Completed) drawCircle(color, radius = 2.dp.toPx())
                }
            }
        }
    }
}
