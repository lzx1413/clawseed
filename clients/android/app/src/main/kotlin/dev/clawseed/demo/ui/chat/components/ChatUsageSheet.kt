package dev.clawseed.demo.ui.chat.components

import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.chat.ChatUsage
import dev.clawseed.demo.ui.chat.formatPercent
import dev.clawseed.demo.ui.chat.formatSpeed
import dev.clawseed.demo.ui.chat.formatTokenCount
import dev.clawseed.demo.ui.components.ClawSeedSheetHeader
import dev.clawseed.demo.ui.components.GlassContainer
import dev.clawseed.demo.ui.components.GlassLevel
import dev.clawseed.demo.ui.components.SettingsGroup
import dev.clawseed.demo.ui.theme.ClawSeedShapes

/**
 * Context pressure and conversation token totals, opened from the composer's
 * [ContextUsageRing]. Follows the attachment sheet's glass overlay style.
 */
@Composable
internal fun ChatUsageSheet(usage: ChatUsage, onDismiss: () -> Unit) {
    BackHandler(onBack = onDismiss)
    Box(Modifier.fillMaxSize()) {
        Box(
            Modifier
                .fillMaxSize()
                .background(Color.Black.copy(alpha = 0.32f))
                .clickable(
                    interactionSource = remember { MutableInteractionSource() },
                    indication = null,
                    onClick = onDismiss,
                )
                .clearAndSetSemantics {},
        )
        GlassContainer(
            modifier = Modifier
                .align(Alignment.BottomCenter)
                .statusBarsPadding()
                .fillMaxWidth(),
            level = GlassLevel.FloatingInput,
            shape = ClawSeedShapes.Sheet,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .navigationBarsPadding()
                    .verticalScroll(rememberScrollState())
                    .padding(start = 20.dp, end = 20.dp, bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                var dragDistance by remember { mutableFloatStateOf(0f) }
                Box(
                    Modifier
                        .fillMaxWidth()
                        .pointerInput(onDismiss) {
                            detectVerticalDragGestures(
                                onDragEnd = {
                                    if (dragDistance > 80.dp.toPx()) onDismiss()
                                    dragDistance = 0f
                                },
                                onDragCancel = { dragDistance = 0f },
                                onVerticalDrag = { _, amount -> dragDistance += amount },
                            )
                        },
                ) {
                    ClawSeedSheetHeader(stringResource(R.string.chat_usage_title), onDismiss)
                }
                UsageSection(stringResource(R.string.chat_usage_context)) {
                    ContextBody(usage)
                }
                UsageSection(stringResource(R.string.chat_usage_conversation)) {
                    TokenBody(usage)
                }
            }
        }
    }
}

@Composable
private fun UsageSection(title: String, content: @Composable ColumnScope.() -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.titleSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        SettingsGroup {
            Column(
                modifier = Modifier.fillMaxWidth().padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
                content = content,
            )
        }
    }
}

@Composable
private fun ContextBody(usage: ChatUsage) {
    val colors = MaterialTheme.colorScheme
    val fraction = usage.contextFraction
    val window = usage.contextWindowTokens
    val tokens = usage.contextTokens
    if (fraction == null || window == null || tokens == null) {
        Text(
            text = stringResource(R.string.chat_usage_context_waiting),
            style = MaterialTheme.typography.bodyMedium,
            color = colors.onSurfaceVariant,
        )
        return
    }
    val tone = contextTone(fraction)
    Row(verticalAlignment = Alignment.Bottom) {
        Text(
            text = formatPercent(fraction),
            style = MaterialTheme.typography.headlineMedium,
            color = if (fraction >= 0.6f) tone else colors.onSurface,
        )
        Spacer(Modifier.weight(1f))
        Text(
            text = stringResource(
                R.string.chat_usage_tokens,
                formatTokenCount(tokens),
                formatTokenCount(window.toLong()),
            ),
            style = MaterialTheme.typography.bodySmall,
            color = colors.onSurfaceVariant,
        )
    }
    UsageBar(fraction = fraction, color = tone)
    if (fraction > 0.85f) {
        Text(
            text = stringResource(R.string.chat_usage_context_near_full),
            style = MaterialTheme.typography.bodySmall,
            color = colors.error,
        )
    }
}

@Composable
private fun TokenBody(usage: ChatUsage) {
    val colors = MaterialTheme.colorScheme
    val unavailable = stringResource(R.string.chat_usage_unavailable)
    val input = usage.cumulativeInput?.let { formatTokenCount(it) } ?: unavailable
    val output = usage.cumulativeOutput?.let { formatTokenCount(it) } ?: unavailable
    val cacheHit = usage.cacheHitRate?.let { formatPercent(it.toFloat()) } ?: unavailable
    val speed = formatSpeed(usage.outputTokensPerSecond) ?: unavailable

    Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
        StatCell(
            label = stringResource(R.string.chat_usage_input),
            value = input,
            modifier = Modifier.weight(1f),
        )
        StatCell(
            label = stringResource(R.string.chat_usage_output),
            value = output,
            modifier = Modifier.weight(1f),
        )
    }
    Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
        StatCell(
            label = stringResource(R.string.chat_usage_cache_hit),
            value = cacheHit,
            modifier = Modifier.weight(1f),
        )
        StatCell(
            label = stringResource(R.string.chat_usage_speed),
            value = speed,
            modifier = Modifier.weight(1f),
        )
    }
    val notes = buildList {
        if (usage.turns > 0) add(stringResource(R.string.chat_usage_turns, usage.turns))
        if (usage.cumulativeInput != null) add(stringResource(R.string.chat_usage_input_includes_cache))
    }
    Text(
        text = notes.joinToString(" · "),
        style = MaterialTheme.typography.bodySmall,
        color = colors.onSurfaceVariant,
    )
}

@Composable
private fun StatCell(label: String, value: String, modifier: Modifier = Modifier) {
    Column(modifier) {
        Text(
            text = value,
            style = MaterialTheme.typography.headlineSmall,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun UsageBar(fraction: Float, color: Color) {
    val fill by animateFloatAsState(
        targetValue = fraction.coerceIn(0f, 1f),
        label = "usageBarFill",
    )
    Box(
        Modifier
            .fillMaxWidth()
            .height(6.dp)
            .clip(CircleShape)
            .background(MaterialTheme.colorScheme.onSurface.copy(alpha = 0.08f)),
    ) {
        Box(
            Modifier
                .fillMaxHeight()
                .fillMaxWidth(fill)
                .clip(CircleShape)
                .background(color),
        )
    }
}
