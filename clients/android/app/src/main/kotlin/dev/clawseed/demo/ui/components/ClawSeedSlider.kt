package dev.clawseed.demo.ui.components

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.ui.theme.ClawSeedMotion
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.coroutines.launch

/**
 * The shared slider for settings and media. The thumb follows the finger
 * directly while dragging and glides on tap/external changes with the same
 * motion tokens as the segmented pill.
 */
@Composable
fun ClawSeedSlider(
    value: Float,
    onValueChange: (Float) -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    valueRange: ClosedFloatingPointRange<Float> = 0f..1f,
    steps: Int = 0,
    onValueChangeFinished: (() -> Unit)? = null,
) {
    val colors = MaterialTheme.colorScheme
    val min = valueRange.start
    val max = valueRange.endInclusive
    val span = max - min
    val safeSpan = if (span > 0f) span else 1f
    val intervals = (steps + 1).coerceAtLeast(1)

    fun fractionOf(v: Float): Float = ((v - min) / safeSpan).coerceIn(0f, 1f)
    fun snapFraction(fraction: Float): Float =
        if (steps > 0) (fraction * intervals).roundToInt().coerceIn(0, intervals) / intervals.toFloat()
        else fraction
    fun valueAt(fraction: Float): Float = min + fraction * safeSpan

    val currentValue = rememberUpdatedState(value)
    val currentOnChange = rememberUpdatedState(onValueChange)
    val currentFinished = rememberUpdatedState(onValueChangeFinished)
    val scope = rememberCoroutineScope()
    val knob = remember { Animatable(fractionOf(value)) }
    var dragFraction by remember { mutableStateOf<Float?>(null) }
    val thumbScale by animateFloatAsState(
        targetValue = if (dragFraction != null) 1.16f else 1f,
        animationSpec = ClawSeedMotion.pressSpring(),
        label = "sliderThumbScale",
    )

    LaunchedEffect(enabled) {
        if (!enabled) dragFraction = null
    }

    LaunchedEffect(value, valueRange, steps, enabled, dragFraction) {
        if (dragFraction != null) return@LaunchedEffect
        val target = snapFraction(fractionOf(value))
        if (abs(knob.value - target) > 0.0005f && abs(knob.targetValue - target) > 0.0005f) {
            knob.animateTo(target, tween(ClawSeedMotion.Standard, easing = ClawSeedMotion.GlideEasing))
        }
    }

    val activeColor = if (enabled) colors.primary else colors.onSurface.copy(alpha = 0.38f)
    val inactiveColor = if (enabled) colors.surfaceContainerHighest else colors.onSurface.copy(alpha = 0.12f)
    val activeTickColor = if (enabled) colors.onPrimary else colors.onSurface.copy(alpha = 0.38f)
    val inactiveTickColor = if (enabled) colors.outline else colors.onSurface.copy(alpha = 0.38f)

    Canvas(
        modifier
            .fillMaxWidth()
            .height(48.dp)
            .pointerInput(enabled, min, max, steps) {
                if (!enabled) return@pointerInput
                val pad = 14.dp.toPx()
                fun fractionAt(x: Float, width: Float): Float =
                    ((x - pad) / (width - 2 * pad)).coerceIn(0f, 1f)

                detectTapGestures { offset ->
                    if (size.width <= 0) return@detectTapGestures
                    val target = snapFraction(fractionAt(offset.x, size.width.toFloat()))
                    scope.launch {
                        knob.animateTo(target, tween(ClawSeedMotion.Standard, easing = ClawSeedMotion.GlideEasing))
                    }
                    currentOnChange.value(valueAt(target))
                    currentFinished.value?.invoke()
                }
            }
            .pointerInput(enabled, min, max, steps) {
                if (!enabled) return@pointerInput
                val pad = 14.dp.toPx()
                fun fractionAt(x: Float, width: Float): Float =
                    ((x - pad) / (width - 2 * pad)).coerceIn(0f, 1f)

                detectHorizontalDragGestures(
                    onDragStart = { offset ->
                        if (size.width > 0) {
                            val target = snapFraction(fractionAt(offset.x, size.width.toFloat()))
                            dragFraction = target
                            currentOnChange.value(valueAt(target))
                        }
                    },
                    onDragEnd = {
                        val last = dragFraction
                        if (last != null) {
                            scope.launch {
                                knob.snapTo(last)
                                dragFraction = null
                            }
                            currentFinished.value?.invoke()
                        }
                    },
                    onDragCancel = {
                        val last = dragFraction
                        if (last != null) {
                            scope.launch {
                                knob.snapTo(last)
                                dragFraction = null
                            }
                        }
                    },
                ) { change, _ ->
                    change.consume()
                    if (size.width > 0) {
                        val target = snapFraction(fractionAt(change.position.x, size.width.toFloat()))
                        if (target != dragFraction) {
                            dragFraction = target
                            currentOnChange.value(valueAt(target))
                        }
                    }
                }
            }
            .semantics {
                if (!enabled) disabled()
                progressBarRangeInfo = ProgressBarRangeInfo(
                    currentValue.value.coerceIn(min, max),
                    valueRange,
                )
                setProgress { target ->
                    if (!enabled) return@setProgress false
                    val clamped = target.coerceIn(min, max)
                    val snapped = valueAt(snapFraction(fractionOf(clamped)))
                    currentOnChange.value(snapped)
                    currentFinished.value?.invoke()
                    true
                }
            },
    ) {
        val pad = 14.dp.toPx()
        val trackHeight = 8.dp.toPx()
        val left = pad
        val right = size.width - pad
        if (right <= left) return@Canvas
        val fraction = (dragFraction ?: knob.value).coerceIn(0f, 1f)
        val top = (size.height - trackHeight) / 2f
        val corner = CornerRadius(trackHeight / 2f, trackHeight / 2f)

        drawRoundRect(
            color = inactiveColor,
            topLeft = Offset(left, top),
            size = Size(right - left, trackHeight),
            cornerRadius = corner,
        )
        val thumbX = left + fraction * (right - left)
        val activeWidth = thumbX - left
        if (activeWidth > 0f) {
            drawRoundRect(
                color = activeColor,
                topLeft = Offset(left, top),
                size = Size(activeWidth, trackHeight),
                cornerRadius = corner,
            )
        }
        if (steps > 0) {
            val tickRadius = 1.5.dp.toPx()
            for (index in 0..intervals) {
                val position = index.toFloat() / intervals
                val tickX = left + position * (right - left)
                drawCircle(
                    color = if (position <= fraction + 0.0001f) activeTickColor else inactiveTickColor,
                    radius = tickRadius,
                    center = Offset(tickX, center.y),
                )
            }
        }
        drawCircle(
            color = activeColor,
            radius = 10.dp.toPx() * thumbScale,
            center = Offset(thumbX, center.y),
        )
    }
}
