package dev.clawseed.demo.ui.components

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.res.stringResource
import dev.clawseed.demo.R
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextAlign
import kotlin.math.roundToInt

@Composable
fun ReasoningEffortSlider(
    title: String,
    labels: List<String>,
    selectedIndex: Int,
    onSelect: (Int) -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    if (labels.isEmpty()) return

    val currentIndex = selectedIndex.coerceIn(labels.indices)
    var position by remember(currentIndex, labels) { mutableIntStateOf(currentIndex) }
    val currentLabel = labels[position]

    Column(modifier) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(title)
            Text(currentLabel, style = MaterialTheme.typography.labelLarge)
        }
        Slider(
            value = position.toFloat(),
            onValueChange = { position = it.roundToInt().coerceIn(labels.indices) },
            onValueChangeFinished = { if (position != currentIndex) onSelect(position) },
            valueRange = 0f..labels.lastIndex.toFloat(),
            steps = (labels.size - 2).coerceAtLeast(0),
            enabled = enabled,
            modifier = Modifier.fillMaxWidth().semantics {
                contentDescription = title
                stateDescription = currentLabel
            },
        )
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceEvenly,
        ) {
            labels.forEach { label ->
                Text(
                    text = label,
                    textAlign = TextAlign.Center,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

internal fun reasoningLevels(model: String): List<String> {
    val id = model.lowercase().substringAfterLast('/')
    return when {
        id.startsWith("minimax-m2") || id == "minimax-m3" -> listOf("auto", "none", "enabled")
        id.startsWith("minimax-m4") || id.startsWith("minimax-m3.1") ->
            listOf("auto", "low", "medium", "high", "xhigh", "max")
        id.startsWith("deepseek") -> listOf("auto", "none", "low", "high", "max")
        else -> listOf("auto", "none", "minimal", "low", "medium", "high", "xhigh")
    }
}

internal fun displayedEffort(model: String, value: String): String {
    val levels = reasoningLevels(model)
    return when {
        value in levels -> value
        "enabled" in levels -> "enabled"
        model.contains("deepseek", true) -> if (value == "minimal") "low" else "high"
        value == "minimal" -> "low"
        else -> "auto"
    }
}

@Composable
internal fun effortLabel(value: String): String = stringResource(when (value) {
    "auto" -> R.string.settings_reasoning_default
    "enabled" -> R.string.settings_vision_on
    "none" -> R.string.settings_reasoning_none
    "minimal" -> R.string.settings_reasoning_minimal
    "low" -> R.string.settings_reasoning_low
    "medium" -> R.string.settings_reasoning_medium
    "high" -> R.string.settings_reasoning_high
    "max" -> R.string.settings_reasoning_max
    else -> R.string.settings_reasoning_xhigh
})

@Composable
internal fun ModelReasoningSelector(model: String, value: String, onChange: (String) -> Unit) {
    val levels = reasoningLevels(model)
    ReasoningEffortSlider(
        title = stringResource(R.string.settings_reasoning_effort),
        labels = levels.map { effortLabel(it) },
        selectedIndex = levels.indexOf(displayedEffort(model, value)),
        onSelect = { onChange(levels[it]) },
        modifier = Modifier.fillMaxWidth(),
    )
    if (levels.contains("minimal") && !model.contains("gpt", true) && !model.contains("codex", true)) {
        Text(stringResource(R.string.settings_reasoning_compatibility), style = MaterialTheme.typography.bodySmall)
    }
}
