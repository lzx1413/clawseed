package dev.clawseed.demo.ui.components

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.background
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.wrapContentSize
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Tab
import androidx.compose.material3.TabRow
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.ui.feel.Haptic
import dev.clawseed.demo.ui.feel.LocalFeel
import dev.clawseed.demo.ui.theme.ClawSeedMotion
import dev.clawseed.demo.ui.theme.ClawSeedShapes

/**
 * Local switch with the same motion tokens as the segmented pill: the thumb
 * settles on a spring while the track colours ease over the state duration.
 */
@Composable
fun ClawSeedSwitch(
    checked: Boolean,
    onCheckedChange: ((Boolean) -> Unit)?,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    val colors = MaterialTheme.colorScheme
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val progress by animateFloatAsState(
        targetValue = if (checked) 1f else 0f,
        animationSpec = ClawSeedMotion.thumbSpring(),
        label = "switchThumb",
    )
    val pressScale by animateFloatAsState(
        targetValue = if (pressed && enabled && onCheckedChange != null) 0.9f else 1f,
        animationSpec = ClawSeedMotion.pressSpring(),
        label = "switchPress",
    )
    fun enabledColor(color: androidx.compose.ui.graphics.Color): androidx.compose.ui.graphics.Color =
        if (enabled) color else color.copy(alpha = 0.38f)
    val trackColor by animateColorAsState(
        targetValue = enabledColor(if (checked) colors.primary else colors.surfaceContainerHighest),
        animationSpec = tween(ClawSeedMotion.State, easing = ClawSeedMotion.StandardEasing),
        label = "switchTrack",
    )
    val borderColor by animateColorAsState(
        targetValue = enabledColor(if (checked) colors.primary else colors.outline),
        animationSpec = tween(ClawSeedMotion.State, easing = ClawSeedMotion.StandardEasing),
        label = "switchBorder",
    )
    val thumbColor by animateColorAsState(
        targetValue = enabledColor(if (checked) colors.onPrimary else colors.outline),
        animationSpec = tween(ClawSeedMotion.State, easing = ClawSeedMotion.StandardEasing),
        label = "switchThumbColor",
    )
    val toggleModifier = if (onCheckedChange != null) {
        Modifier.toggleable(
            value = checked,
            interactionSource = interaction,
            indication = LocalIndication.current,
            enabled = enabled,
            role = Role.Switch,
            onValueChange = onCheckedChange,
        )
    } else {
        Modifier
    }
    Box(
        modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier
                .size(52.dp, 32.dp)
                .clip(ClawSeedShapes.Pill)
                .then(toggleModifier),
            contentAlignment = Alignment.Center,
        ) {
            Canvas(Modifier.size(52.dp, 32.dp)) {
                val trackRadius = size.height / 2f
                drawRoundRect(
                    color = trackColor,
                    cornerRadius = CornerRadius(trackRadius, trackRadius),
                )
                drawRoundRect(
                    color = borderColor,
                    cornerRadius = CornerRadius(trackRadius, trackRadius),
                    style = Stroke(width = 2.dp.toPx()),
                )
                val thumbRadius = (12.dp.toPx() + 2.dp.toPx() * progress) * pressScale
                val startX = 16.dp.toPx()
                val endX = size.width - 16.dp.toPx()
                val centerX = startX + (endX - startX) * progress
                drawCircle(
                    color = thumbColor,
                    radius = thumbRadius,
                    center = Offset(centerX, center.y),
                )
            }
        }
    }
}

@Composable
fun ClawSeedCheckbox(
    checked: Boolean,
    onCheckedChange: ((Boolean) -> Unit)?,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    val colors = MaterialTheme.colorScheme
    Checkbox(
        checked = checked,
        onCheckedChange = onCheckedChange,
        modifier = modifier,
        enabled = enabled,
        colors = CheckboxDefaults.colors(
            checkedColor = colors.primary,
            uncheckedColor = colors.onSurfaceVariant,
            checkmarkColor = colors.onPrimary,
            disabledCheckedColor = colors.onSurface.copy(alpha = 0.38f),
            disabledUncheckedColor = colors.onSurface.copy(alpha = 0.12f),
        ),
    )
}

@Composable
fun ClawSeedTabRow(
    selectedTabIndex: Int,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    TabRow(
        selectedTabIndex = selectedTabIndex,
        modifier = modifier,
        containerColor = colors.surface,
        contentColor = colors.onSurface,
        divider = { HorizontalDivider(color = colors.outlineVariant) },
        indicator = { tabPositions ->
            val position = tabPositions.getOrNull(selectedTabIndex)
            if (position != null) {
                val left by animateDpAsState(
                    targetValue = position.left,
                    animationSpec = ClawSeedMotion.thumbSpring(),
                    label = "tabIndicatorLeft",
                )
                val width by animateDpAsState(
                    targetValue = position.width,
                    animationSpec = ClawSeedMotion.thumbSpring(),
                    label = "tabIndicatorWidth",
                )
                Box(
                    Modifier
                        .fillMaxWidth()
                        .wrapContentSize(Alignment.BottomStart)
                        .offset { IntOffset(left.roundToPx(), 0) }
                        .width(width)
                        .height(3.dp)
                        .background(colors.primary, ClawSeedShapes.Pill)
                )
            }
        },
        tabs = content,
    )
}

@Composable
fun ClawSeedTab(
    selected: Boolean,
    onClick: () -> Unit,
    text: @Composable () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    val colors = MaterialTheme.colorScheme
    val feel = LocalFeel.current
    Tab(
        selected = selected,
        onClick = {
            feel.play(Haptic.Tick)
            onClick()
        },
        modifier = modifier,
        enabled = enabled,
        selectedContentColor = colors.primary,
        unselectedContentColor = colors.onSurfaceVariant,
        text = text,
    )
}
