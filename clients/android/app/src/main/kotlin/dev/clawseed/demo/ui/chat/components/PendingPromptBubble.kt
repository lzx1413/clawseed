package dev.clawseed.demo.ui.chat.components

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import dev.clawseed.sdk.core.model.PendingPrompt

@Composable
fun PendingPromptBubble(
    prompt: PendingPrompt,
    isGenerating: Boolean,
    onSendNow: () -> Unit,
    onSteer: () -> Unit,
    onWithdraw: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val statusLabel = when {
        prompt.status == "failed" -> stringResource(R.string.chat_pending_failed)
        prompt.status == "sending" -> stringResource(R.string.chat_pending_sending)
        prompt.mode == "interrupt" || prompt.status == "stopping" -> stringResource(R.string.chat_pending_stopping)
        prompt.mode == "steer" || prompt.slot == "next-step" -> stringResource(R.string.chat_pending_steering)
        else -> stringResource(R.string.chat_pending_queued)
    }
    Surface(
        modifier = modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
        shape = MaterialTheme.shapes.large,
        tonalElevation = 1.dp,
        color = MaterialTheme.colorScheme.surfaceVariant,
    ) {
        Column(Modifier.padding(horizontal = 12.dp, vertical = 8.dp)) {
            Text(
                prompt.content,
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurface,
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    statusLabel,
                    style = MaterialTheme.typography.labelSmall,
                    color = if (prompt.status == "failed") {
                        MaterialTheme.colorScheme.error
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    },
                )
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (prompt.status == "failed" || (prompt.itemId != null && prompt.status != "stopping" && prompt.status != "sending")) {
                        TextButton(onClick = onSendNow) {
                            Text(
                                stringResource(
                                    if (prompt.status == "failed") R.string.chat_pending_retry
                                    else R.string.chat_send_now,
                                )
                            )
                        }
                    }
                    if (isGenerating && prompt.itemId != null && prompt.slot == "next-turn" && prompt.mode != "interrupt") {
                        TextButton(onClick = onSteer) {
                            Text(stringResource(R.string.chat_steer_instead))
                        }
                    }
                    if (prompt.itemId != null) {
                        TextButton(onClick = onWithdraw) {
                            Text(stringResource(R.string.chat_withdraw))
                        }
                    }
                }
            }
        }
    }
}
