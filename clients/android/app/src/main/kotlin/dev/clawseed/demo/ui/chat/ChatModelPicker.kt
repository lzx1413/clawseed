package dev.clawseed.demo.ui.chat

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.components.SettingsRow
import dev.clawseed.sdk.android.ClawSeedAndroid
import dev.clawseed.sdk.core.model.ProviderInfo

@Composable
internal fun ChatModelPicker(onDismiss: () -> Unit, onSelect: (String, String) -> Unit) {
    var channels by remember { mutableStateOf<List<ProviderInfo>?>(null) }
    var selected by remember { mutableStateOf<ProviderInfo?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) {
        ClawSeedAndroid.gatewayClient().providers().onSuccess { channels = it }.onFailure { error = it.message }
    }
    AlertDialog(onDismissRequest = onDismiss,
        title = { Text(selected?.name ?: stringResource(R.string.persona_provider_label)) },
        text = {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())) {
                val channel = selected
                when {
                    error != null -> Text(error.orEmpty())
                    channels == null -> CircularProgressIndicator()
                    channel == null -> channels.orEmpty().forEach { item ->
                        SettingsRow(item.name, subtitle = item.model, onClick = { selected = item })
                    }
                    else -> (channel.models + listOfNotNull(channel.model)).distinct().forEach { model ->
                        SettingsRow(model, onClick = { onSelect(channel.id, model) })
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = { if (selected != null) selected = null else onDismiss() }) {
            Text(stringResource(R.string.common_back))
        } })
}
