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

internal fun reasoningLevels(model: String, protocol: String? = null): List<String> {
    val id = model.trim().lowercase().substringAfterLast('/')
    val wire = protocol?.trim()?.lowercase().orEmpty()
    if (NON_REASONING_MODEL_PREFIXES.any { id.startsWith(it) }) return emptyList()
    return when {
        id.startsWith("minimax-m2") || id == "minimax-m3" -> listOf("auto", "none", "enabled")
        id.startsWith("minimax-m4") || id.startsWith("minimax-m3.1") ->
            listOf("auto", "low", "medium", "high", "xhigh", "max")
        id.startsWith("deepseek") -> listOf("auto", "none", "low", "high", "max")
        id.contains("claude") || wire == "anthropic" -> listOf("auto", "none", "low", "medium", "high")
        id.contains("gemini-2.5") -> listOf("auto", "none", "low", "medium", "high")
        id.contains("gemini") -> listOf("auto", "minimal", "low", "medium", "high")
        id.contains("gpt-5") || id.contains("codex") ||
            id.startsWith("o1") || id.startsWith("o3") || id.startsWith("o4") ->
            listOf("auto", "none", "minimal", "low", "medium", "high")
        else -> listOf("auto", "none", "low", "medium", "high")
    }
}

private val NON_REASONING_MODEL_PREFIXES = listOf(
    "llama", "mistral", "mixtral", "gemma", "phi-", "phi3", "phi4",
    "yi-", "falcon", "vicuna", "wizard", "orca", "command-r", "solar",
)

/** Clamp a stored or inherited effort value to the model's supported levels. */
internal fun normalizeReasoningEffort(model: String, value: String, protocol: String? = null): String {
    val levels = reasoningLevels(model, protocol)
    val normalized = value.trim().lowercase()
    if (levels.isEmpty()) return "auto"
    if (normalized in levels) return normalized
    if ("enabled" in levels) {
        return if (normalized in setOf("none", "off", "disabled")) "none" else "enabled"
    }
    val alias = when (normalized) {
        "off", "disabled" -> "none"
        "min" -> "minimal"
        "balanced" -> "medium"
        "extra_high", "extra-high" -> "xhigh"
        "enabled" -> "medium"
        else -> normalized
    }
    if (alias in levels) return alias
    return when (alias) {
        "none" -> if ("none" in levels) "none" else if ("minimal" in levels) "minimal" else "auto"
        "minimal" -> if ("minimal" in levels) "minimal" else if ("low" in levels) "low" else "auto"
        "low" -> if ("low" in levels) "low" else if ("minimal" in levels) "minimal" else "auto"
        "medium" -> if ("medium" in levels) "medium" else if ("high" in levels) "high" else if ("low" in levels) "low" else "auto"
        "high" -> if ("high" in levels) "high" else if ("xhigh" in levels) "xhigh" else if ("medium" in levels) "medium" else "auto"
        "xhigh" -> if ("xhigh" in levels) "xhigh" else if ("high" in levels) "high" else "auto"
        "max" -> if ("max" in levels) "max" else if ("xhigh" in levels) "xhigh" else if ("high" in levels) "high" else "auto"
        else -> "auto"
    }
}

internal fun displayedEffort(model: String, value: String, protocol: String? = null): String =
    normalizeReasoningEffort(model, value, protocol)

@Composable
internal fun effortLabel(value: String): String {
    val res = when (value) {
        "auto" -> R.string.settings_reasoning_default
        "enabled" -> R.string.settings_reasoning_enabled
        "none" -> R.string.settings_reasoning_none
        "minimal" -> R.string.settings_reasoning_minimal
        "low" -> R.string.settings_reasoning_low
        "medium" -> R.string.settings_reasoning_medium
        "high" -> R.string.settings_reasoning_high
        "xhigh" -> R.string.settings_reasoning_xhigh
        "max" -> R.string.settings_reasoning_max
        else -> null
    }
    return if (res != null) stringResource(res) else value
}

@Composable
internal fun ModelReasoningSelector(
    model: String,
    value: String,
    onChange: (String) -> Unit,
    protocol: String? = null,
) {
    val levels = reasoningLevels(model, protocol)
    if (levels.isEmpty()) return
    ReasoningEffortSlider(
        title = stringResource(R.string.settings_reasoning_effort),
        labels = levels.map { effortLabel(it) },
        selectedIndex = levels.indexOf(displayedEffort(model, value, protocol)).coerceAtLeast(0),
        onSelect = { onChange(levels[it]) },
        modifier = Modifier.fillMaxWidth(),
    )
    if (levels.contains("minimal") && !model.contains("gpt", true) && !model.contains("codex", true)) {
        Text(stringResource(R.string.settings_reasoning_compatibility), style = MaterialTheme.typography.bodySmall)
    }
}
