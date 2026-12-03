package dev.clawseed.demo.ui.components

import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import dev.clawseed.sdk.core.model.ProviderInfo

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ProviderModelSelector(
    providerId: String,
    modelName: String,
    availableProviders: List<ProviderInfo>,
    availableModels: List<String>,
    isFetchingModels: Boolean,
    onFetchModels: () -> Unit,
    onProvider: (ProviderInfo) -> Unit,
    onModelEdit: (String) -> Unit,
    onModelSelect: (String) -> Unit,
) {
    var modelExpanded by remember { mutableStateOf(false) }
    var providerExpanded by remember { mutableStateOf(false) }
    ExposedDropdownMenuBox(
        expanded = providerExpanded,
        onExpandedChange = { providerExpanded = it },
    ) {
        ClawSeedTextField(
            value = availableProviders.firstOrNull { it.id == providerId }?.name
                ?.ifBlank { providerId } ?: providerId,
            onValueChange = {},
            modifier = Modifier
                .fillMaxWidth()
                .menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable),
            readOnly = true,
            singleLine = true,
            label = { Text(stringResource(R.string.persona_provider_label)) },
            trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded = providerExpanded) },
        )
        ClawSeedGlassExposedDropdownMenu(
            expanded = providerExpanded,
            onDismissRequest = { providerExpanded = false },
        ) {
            availableProviders.forEach { provider ->
                DropdownMenuItem(
                    text = { Text(provider.name.ifBlank { provider.id }) },
                    onClick = {
                        onProvider(provider)
                        providerExpanded = false
                    },
                )
            }
        }
    }
    Row(verticalAlignment = Alignment.CenterVertically) {
        ExposedDropdownMenuBox(
            expanded = modelExpanded,
            onExpandedChange = { modelExpanded = it },
            modifier = Modifier.weight(1f),
        ) {
            ClawSeedTextField(
                value = modelName,
                onValueChange = onModelEdit,
                modifier = Modifier
                    .fillMaxWidth()
                    .menuAnchor(ExposedDropdownMenuAnchorType.PrimaryEditable),
                singleLine = true,
                label = { Text(stringResource(R.string.persona_model_label)) },
                placeholder = { Text(stringResource(R.string.persona_model_placeholder)) },
                trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded = modelExpanded) },
            )
            ClawSeedGlassExposedDropdownMenu(
                expanded = modelExpanded,
                onDismissRequest = { modelExpanded = false },
            ) {
                val providerModels = availableProviders
                    .firstOrNull { it.id == providerId }
                    ?.models
                    ?.ifEmpty { listOfNotNull(availableProviders.firstOrNull { it.id == providerId }?.model) }
                    ?: availableModels
                providerModels.forEach { model ->
                    DropdownMenuItem(
                        text = { Text(model, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                        onClick = {
                            onModelSelect(model)
                            modelExpanded = false
                        },
                    )
                }
            }
        }
        ClawSeedIconButton(onClick = onFetchModels, enabled = providerId.isNotBlank() && !isFetchingModels) {
            if (isFetchingModels) {
                CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
            } else {
                Icon(Icons.Default.Refresh, contentDescription = stringResource(R.string.common_refresh))
            }
        }
    }
}
