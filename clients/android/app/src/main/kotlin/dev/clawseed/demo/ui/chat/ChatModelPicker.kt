package dev.clawseed.demo.ui.chat

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.components.SettingsRow
import dev.clawseed.sdk.android.ClawSeedAndroid
import dev.clawseed.sdk.core.model.ProviderInfo

@Composable
internal fun ChatModelPicker(
    onDismiss: () -> Unit,
    onSelect: (String, String) -> Unit,
    currentProvider: String? = null,
    currentModel: String? = null,
) {
    var channels by remember { mutableStateOf<List<ProviderInfo>?>(null) }
    var selected by remember { mutableStateOf<ProviderInfo?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) {
        ClawSeedAndroid.gatewayClient().providers().onSuccess { channels = it }.onFailure { error = it.message }
    }
    // Without a session-level override the gateway's active channel is current.
    val effectiveProvider = currentProvider ?: channels.orEmpty().firstOrNull { it.active }?.id
    val effectiveModel = currentModel
        ?: channels.orEmpty().firstOrNull { it.id == effectiveProvider }?.model
    val currentLabel = stringResource(R.string.chat_model_picker_current)
    val currentTrailing: (@Composable () -> Unit)? = {
        Icon(Icons.Default.Check, contentDescription = currentLabel, tint = MaterialTheme.colorScheme.primary)
    }
    AlertDialog(onDismissRequest = onDismiss,
        title = { Text(selected?.name ?: stringResource(R.string.chat_model_picker_title)) },
        text = {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())) {
                val channel = selected
                when {
                    error != null -> Text(error.orEmpty())
                    channels == null -> CircularProgressIndicator()
                    channel == null -> {
                        Text(
                            stringResource(R.string.chat_model_picker_provider),
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(bottom = 4.dp),
                        )
                        channels.orEmpty().forEach { item ->
                            val isCurrent = item.id == effectiveProvider
                            SettingsRow(item.name, subtitle = item.model,
                                modifier = if (isCurrent) Modifier.semantics { stateDescription = currentLabel } else Modifier,
                                onClick = { selected = item },
                                trailing = if (isCurrent) currentTrailing else null)
                        }
                    }
                    else -> (channel.models + listOfNotNull(channel.model)).distinct().forEach { model ->
                        val isCurrent = channel.id == effectiveProvider && model == effectiveModel
                        SettingsRow(model,
                            modifier = if (isCurrent) Modifier.semantics { stateDescription = currentLabel } else Modifier,
                            onClick = { onSelect(channel.id, model) },
                            trailing = if (isCurrent) currentTrailing else null)
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_close)) } },
        dismissButton = if (selected != null) {
            { TextButton(onClick = { selected = null }) { Text(stringResource(R.string.common_back)) } }
        } else null)
}