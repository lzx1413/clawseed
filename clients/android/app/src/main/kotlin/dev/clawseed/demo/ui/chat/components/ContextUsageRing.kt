package dev.clawseed.demo.ui.chat.components

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.chat.formatPercent

/**
 * Context pressure at the composer's trailing edge: a small ring plus the
 * percentage. Tapping it opens the usage sheet, mirroring dsh-Go's
 * `ContextRing`. Primary below 60%, warning to 85%, error above.
 */
@Composable
internal fun ContextUsageRing(
    fraction: Float,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    val tone = contextTone(fraction)
    val fill by animateFloatAsState(
        targetValue = fraction.coerceIn(0f, 1f),
        label = "contextRingFill",
    )
    val percent = formatPercent(fraction)
    val description = stringResource(R.string.chat_usage_open, percent)

    Row(
        modifier = modifier
            .height(36.dp)
            .clip(CircleShape)
            .clickable(onClick = onClick)
            .clearAndSetSemantics {
                contentDescription = description
                role = Role.Button
                onClick { onClick(); true }
            }
            .padding(horizontal = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Canvas(Modifier.size(18.dp)) {
            val stroke = 2.dp.toPx()
            val arcSize = Size(size.width - stroke, size.height - stroke)
            val topLeft = Offset(stroke / 2f, stroke / 2f)
            drawArc(
                color = colors.onSurface.copy(alpha = 0.12f),
                startAngle = 0f,
                sweepAngle = 360f,
                useCenter = false,
                topLeft = topLeft,
                size = arcSize,
                style = Stroke(width = stroke, cap = StrokeCap.Round),
            )
            // A visible sliver even below 1%: the ring should say “in use”.
            drawArc(
                color = tone,
                startAngle = -90f,
                sweepAngle = maxOf(fill, 0.02f) * 360f,
                useCenter = false,
                topLeft = topLeft,
                size = arcSize,
                style = Stroke(width = stroke, cap = StrokeCap.Round),
            )
        }
        Spacer(Modifier.width(5.dp))
        Text(
            text = percent,
            style = MaterialTheme.typography.labelSmall,
            color = if (fraction >= 0.6f) tone else colors.onSurfaceVariant,
        )
    }
}

/** Context tone shared by the composer ring and the usage sheet. */
@Composable
internal fun contextTone(fraction: Float): Color {
    val colors = MaterialTheme.colorScheme
    val warning = if (colors.surface.luminance() < 0.5f) Color(0xFFE0A23A) else Color(0xFFB26B00)
    return when {
        fraction > 0.85f -> colors.error
        fraction >= 0.6f -> warning
        else -> colors.primary
    }
}
