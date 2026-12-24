package dev.clawseed.demo.ui.chat.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.dropShadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.components.ClawSeedButton
import dev.clawseed.demo.ui.components.ClawSeedFormDialog
import dev.clawseed.demo.ui.components.ClawSeedOutlinedButton
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.components.GlassLevel
import dev.clawseed.demo.ui.components.GlassSurface
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import dev.clawseed.demo.ui.theme.ClawSeedShadows
import dev.clawseed.demo.ui.theme.ClawSeedSpacing
import dev.clawseed.sdk.core.model.ChatEvent
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull

/**
 * Tool permission card docked above the composer, matching dsh-Go's approval
 * card: warning title, command/file well, reason and allow-once/reject choices
 * plus a once-per-conversation "allow all" confirmation.
 */
@Composable
internal fun ApprovalPrompt(
    request: ChatEvent.ApprovalRequested,
    enabled: Boolean,
    onRespond: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    var confirmAllowSession by remember(request.requestId) { mutableStateOf(false) }
    val colors = MaterialTheme.colorScheme
    val warning = approvalWarningColor()
    val title = approvalTitle(request.toolName)
    val code = approvalCode(request)
    val description = stringArgument(request.args, "description")
    val isCommand = request.toolName in COMMAND_TOOLS
    val mono = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace)

    GlassSurface(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = ClawSeedSpacing.Medium, vertical = ClawSeedSpacing.Small)
            .dropShadow(ClawSeedShapes.Card, ClawSeedShadows.FloatingControl),
        shape = ClawSeedShapes.Card,
        level = GlassLevel.FloatingInput,
    ) {
        Column(
            modifier = Modifier.padding(ClawSeedSpacing.Page),
            verticalArrangement = Arrangement.spacedBy(ClawSeedSpacing.Medium),
        ) {
            Row(verticalAlignment = Alignment.Top) {
                Icon(
                    imageVector = Icons.Default.Warning,
                    contentDescription = null,
                    modifier = Modifier.size(22.dp),
                    tint = warning,
                )
                Spacer(Modifier.width(ClawSeedSpacing.Small))
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        text = title,
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                        color = colors.onSurface,
                    )
                    description?.let {
                        Text(
                            text = it,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.onSurfaceVariant,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = ClawSeedShapes.Content,
                color = colors.surfaceVariant.copy(alpha = 0.35f),
                border = BorderStroke(1.dp, colors.outlineVariant.copy(alpha = 0.55f)),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 148.dp)
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                ) {
                    SelectionContainer {
                        Text(
                            text = if (isCommand) "$ $code" else code,
                            style = mono,
                            color = colors.onSurface,
                            modifier = Modifier.testTag("approval_args"),
                        )
                    }
                }
            }
            Text(
                text = stringResource(R.string.chat_approval_reason),
                style = MaterialTheme.typography.bodySmall,
                color = colors.onSurfaceVariant,
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(ClawSeedSpacing.Small),
            ) {
                ClawSeedOutlinedButton(
                    onClick = { onRespond("reject") },
                    enabled = enabled,
                    modifier = Modifier.weight(1f).testTag("approval_reject"),
                ) {
                    Text(stringResource(R.string.chat_approval_reject))
                }
                ClawSeedButton(
                    onClick = { onRespond("allow_once") },
                    enabled = enabled,
                    modifier = Modifier.weight(1f).testTag("approval_allow_once"),
                ) {
                    Text(stringResource(R.string.chat_approval_allow_once))
                }
            }
            ClawSeedTextButton(
                onClick = { confirmAllowSession = true },
                enabled = enabled,
                modifier = Modifier.align(Alignment.CenterHorizontally).testTag("approval_allow_session"),
            ) {
                Text(stringResource(R.string.chat_approval_allow_session))
            }
        }
    }

    if (confirmAllowSession) {
        ClawSeedFormDialog(
            onDismissRequest = { confirmAllowSession = false },
            title = { Text(stringResource(R.string.chat_approval_allow_session_title)) },
            text = { Text(stringResource(R.string.chat_approval_allow_session_message)) },
            confirmButton = {
                ClawSeedTextButton(onClick = {
                    confirmAllowSession = false
                    onRespond("allow_session")
                }) {
                    Text(stringResource(R.string.common_confirm))
                }
            },
            dismissButton = {
                ClawSeedTextButton(onClick = { confirmAllowSession = false }) {
                    Text(stringResource(R.string.common_cancel))
                }
            },
        )
    }
}

@Composable
internal fun ApprovalAutoApprovePill(
    onDisable: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val warning = approvalWarningColor()
    Surface(
        modifier = modifier
            .heightIn(min = 34.dp)
            .clickable(role = Role.Button, onClick = onDisable)
            .testTag("approval_auto_approve"),
        shape = ClawSeedShapes.Pill,
        color = warning.copy(alpha = 0.16f),
        contentColor = warning,
        border = BorderStroke(1.dp, warning.copy(alpha = 0.35f)),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = Icons.Default.Warning,
                contentDescription = null,
                modifier = Modifier.size(16.dp),
                tint = warning,
            )
            Spacer(Modifier.width(6.dp))
            Text(
                text = stringResource(R.string.chat_approval_auto_approve),
                style = MaterialTheme.typography.labelMedium,
                color = warning,
            )
            Spacer(Modifier.width(8.dp))
            Icon(
                imageVector = Icons.Default.Close,
                contentDescription = stringResource(R.string.chat_approval_auto_approve_close),
                modifier = Modifier.size(14.dp),
                tint = warning,
            )
        }
    }
}

@Composable
private fun approvalWarningColor(): Color {
    val colors = MaterialTheme.colorScheme
    return if (colors.surface.luminance() < 0.5f) Color(0xFFE0A23A) else Color(0xFFB26B00)
}

@Composable
private fun approvalTitle(toolName: String): String = when (toolName) {
    in COMMAND_TOOLS -> stringResource(R.string.chat_approval_title_command)
    "file_write", "file_edit" -> stringResource(R.string.chat_approval_title_edit)
    "web_fetch" -> stringResource(R.string.chat_approval_title_web_fetch)
    "web_search_tool", "web_search" -> stringResource(R.string.chat_approval_title_web_search)
    else -> stringResource(R.string.chat_approval_title_tool, toolName)
}

private val COMMAND_TOOLS = setOf("shell", "linux_exec", "background_run")

private fun approvalCode(request: ChatEvent.ApprovalRequested): String {
    val args = request.args
    val preferred = when (request.toolName) {
        in COMMAND_TOOLS -> stringArgument(args, "command")
        "file_write", "file_edit", "file_read" -> stringArgument(args, "path")
        "web_fetch", "http_request" -> stringArgument(args, "url")
        "web_search_tool", "web_search" -> stringArgument(args, "query")
        else -> null
    }
    val raw = preferred ?: args.toString()
    return raw.take(4_000)
}

private fun stringArgument(args: JsonObject, key: String): String? =
    (args[key] as? JsonPrimitive)
        ?.takeIf { it.isString }
        ?.contentOrNull
        ?.trim()
        ?.takeIf { it.isNotEmpty() }
