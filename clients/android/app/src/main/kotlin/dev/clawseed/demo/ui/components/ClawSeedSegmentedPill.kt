package dev.clawseed.demo.ui.components

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.input.pointer.*
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.ui.feel.Feel
import dev.clawseed.demo.ui.feel.Haptic
import dev.clawseed.demo.ui.feel.LocalFeel
import dev.clawseed.demo.ui.theme.ClawSeedMotion
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import dev.clawseed.demo.ui.theme.ClawSeedSizes
import dev.clawseed.demo.ui.theme.ClawSeedSpacing
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.coroutines.launch

/** Equal-width segments; large text and narrow containers use a vertical group. */
@Composable
fun ClawSeedSegmentedPill(
    options: List<String>, selectedIndex: Int, onSelect: (Int) -> Unit,
    modifier: Modifier = Modifier, enabled: Boolean = true,
) {
    BoxWithConstraints(modifier.selectableGroup()) {
        val density = LocalDensity.current
        val measurer = rememberTextMeasurer()
        val textStyle = MaterialTheme.typography.labelLarge
        val widest = options.maxOfOrNull { measurer.measure(it, textStyle, maxLines = 1).size.width } ?: 0
        val segmentWidth = maxOf(ClawSeedSizes.TouchTarget, with(density) { widest.toDp() } + ClawSeedSpacing.Medium * 2)
        val vertical = maxWidth < segmentWidth * options.size + ClawSeedSpacing.Tiny * (options.size + 1) || density.fontScale > 1.3f
        val feel = LocalFeel.current
        val direction = LocalLayoutDirection.current
        Surface(shape = if (vertical) ClawSeedShapes.Card else ClawSeedShapes.Pill,
            color = MaterialTheme.colorScheme.surfaceContainer) {
            if (vertical) {
                VerticalSegments(options, selectedIndex, enabled, feel, onSelect)
            } else {
                HorizontalSegments(options, selectedIndex, enabled, direction, feel, onSelect)
            }
        }
    }
}

@Composable
private fun HorizontalSegments(
    options: List<String>,
    selectedIndex: Int,
    enabled: Boolean,
    direction: LayoutDirection,
    feel: Feel,
    onSelect: (Int) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val count = options.size
    val rtl = direction == LayoutDirection.Rtl
    val currentSelected = rememberUpdatedState(selectedIndex)
    val currentSelect = rememberUpdatedState(onSelect)
    val currentFeel = rememberUpdatedState(feel)
    val scope = rememberCoroutineScope()
    val thumbPos = remember { Animatable(0f) }
    val widthState = remember { mutableIntStateOf(0) }
    val settleToken = remember { intArrayOf(0) }
    var overridePos by remember { mutableStateOf<Float?>(null) }
    var dragging by remember { mutableStateOf(false) }
    var settling by remember { mutableStateOf(false) }
    var previewIndex by remember { mutableIntStateOf(selectedIndex) }
    var showingPreview by remember { mutableStateOf(false) }
    var initialized by remember { mutableStateOf(false) }
    var lastWidth by remember { mutableIntStateOf(0) }
    val interactions = remember(count) { List(count) { MutableInteractionSource() } }
    val activeIndex = if (dragging || showingPreview) previewIndex else selectedIndex

    LaunchedEffect(selectedIndex) {
        if (!dragging) {
            previewIndex = selectedIndex
            showingPreview = false
        }
    }

    LaunchedEffect(widthState.intValue, selectedIndex, count, settling, dragging) {
        val width = widthState.intValue
        if (width <= 0 || count <= 0 || dragging || settling) return@LaunchedEffect
        val segmentPx = width.toFloat() / count
        val target = selectedIndex.coerceIn(0, count - 1) * segmentPx
        if (!initialized || width != lastWidth) {
            thumbPos.snapTo(target)
            overridePos = null
            initialized = true
            lastWidth = width
        } else if (overridePos == null && abs(thumbPos.value - target) > 0.5f && !thumbPos.isRunning) {
            thumbPos.animateTo(target, ClawSeedMotion.thumbSpring())
        }
    }

    fun settleTo(from: Float, targetPx: Float, velocity: Float) {
        val token = ++settleToken[0]
        settling = true
        scope.launch {
            try {
                thumbPos.snapTo(from)
                overridePos = null
                thumbPos.animateTo(targetPx, ClawSeedMotion.thumbSpring(), initialVelocity = velocity)
            } finally {
                if (settleToken[0] == token) settling = false
            }
        }
    }

    Box(
        Modifier.fillMaxWidth()
            .padding(ClawSeedSpacing.Tiny)
            .onSizeChanged { widthState.intValue = it.width }
    ) {
        val thumbColor = if (enabled) colors.primary else colors.primary.copy(alpha = 0.38f)
        Canvas(Modifier.matchParentSize()) {
            val segment = size.width / count
            val logical = if (initialized) (overridePos ?: thumbPos.value)
            else selectedIndex.coerceIn(0, count - 1) * segment
            val visual = if (rtl) segment * (count - 1) - logical else logical
            drawRoundRect(
                color = thumbColor,
                topLeft = Offset(visual, 0f),
                size = Size(segment, size.height),
                cornerRadius = CornerRadius(size.height / 2f),
            )
        }
        Row(
            Modifier.fillMaxWidth().pointerInput(enabled, direction, count) {
                if (!enabled || count == 0) return@pointerInput
                val slop = viewConfiguration.touchSlop
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    val pointerId = down.id
                    val tracker = VelocityTracker()
                    tracker.addPosition(down.uptimeMillis, down.position)
                    var draggingNow = false
                    var startThumb = 0f
                    var cancelled = false
                    while (true) {
                        val event = awaitPointerEvent()
                        val change = event.changes.firstOrNull { it.id == pointerId }
                        if (change == null) {
                            cancelled = true
                            break
                        }
                        if (draggingNow) tracker.addPosition(change.uptimeMillis, change.position)
                        if (!change.pressed) break
                        val totalX = change.position.x - down.position.x
                        if (!draggingNow && abs(totalX) > slop) {
                            draggingNow = true
                            dragging = true
                            showingPreview = true
                            startThumb = overridePos ?: thumbPos.value
                            previewIndex = currentSelected.value
                        }
                        if (draggingNow) {
                            val width = widthState.intValue.toFloat()
                            val segment = width / count
                            val maxLogical = segment * (count - 1)
                            val logicalDelta = if (rtl) -totalX else totalX
                            val next = (startThumb + logicalDelta).coerceIn(0f, maxLogical)
                            overridePos = next
                            val index = (next / segment).roundToInt().coerceIn(0, count - 1)
                            if (index != previewIndex) {
                                previewIndex = index
                                currentFeel.value.play(Haptic.Tick)
                            }
                            change.consume()
                        }
                    }
                    if (draggingNow) {
                        dragging = false
                        val width = widthState.intValue
                        val segment = if (width > 0) width.toFloat() / count else 0f
                        val currentPos = overridePos ?: thumbPos.value
                        if (cancelled || width <= 0) {
                            showingPreview = false
                            settleTo(currentPos, currentSelected.value.coerceIn(0, count - 1) * segment, 0f)
                        } else {
                            val targetIndex = (currentPos / segment).roundToInt().coerceIn(0, count - 1)
                            val velocity = tracker.calculateVelocity().x
                            val logicalVelocity = if (rtl) -velocity else velocity
                            previewIndex = targetIndex
                            showingPreview = targetIndex != currentSelected.value
                            settleTo(currentPos, targetIndex * segment, logicalVelocity)
                            if (targetIndex != currentSelected.value) currentSelect.value(targetIndex)
                        }
                    }
                }
            }
        ) {
            options.forEachIndexed { index, label ->
                val active = activeIndex == index
                val targetColor = (if (active) colors.onPrimary else colors.onSurfaceVariant)
                    .let { if (enabled) it else it.copy(alpha = 0.38f) }
                val textColor by animateColorAsState(
                    targetValue = targetColor,
                    animationSpec = tween(ClawSeedMotion.Quick, easing = ClawSeedMotion.StandardEasing),
                    label = "segmentTextColor",
                )
                Box(
                    Modifier
                        .weight(1f)
                        .heightIn(min = ClawSeedSizes.TouchTarget)
                        .selectable(
                            selected = selectedIndex == index,
                            interactionSource = interactions[index],
                            indication = null,
                            enabled = enabled,
                            role = Role.RadioButton,
                            onClick = {
                                if (index != currentSelected.value) {
                                    currentFeel.value.play(Haptic.Tick)
                                    val width = widthState.intValue
                                    if (width > 0) {
                                        val segment = width.toFloat() / count
                                        previewIndex = index
                                        showingPreview = true
                                        settleTo(overridePos ?: thumbPos.value, index * segment, 0f)
                                    }
                                    currentSelect.value(index)
                                }
                            },
                        )
                        .padding(horizontal = ClawSeedSpacing.Medium, vertical = ClawSeedSpacing.Small),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        label,
                        style = MaterialTheme.typography.labelLarge,
                        color = textColor,
                        maxLines = 1,
                        textAlign = androidx.compose.ui.text.style.TextAlign.Center,
                    )
                }
            }
        }
    }
}

@Composable
private fun VerticalSegments(
    options: List<String>,
    selectedIndex: Int,
    enabled: Boolean,
    feel: Feel,
    onSelect: (Int) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val currentSelected = rememberUpdatedState(selectedIndex)
    val currentSelect = rememberUpdatedState(onSelect)
    val interactions = remember(options.size) { List(options.size) { MutableInteractionSource() } }
    Column(Modifier.padding(ClawSeedSpacing.Tiny), verticalArrangement = Arrangement.spacedBy(ClawSeedSpacing.Tiny)) {
        options.forEachIndexed { index, label ->
            val selected = index == selectedIndex
            val background by animateColorAsState(
                targetValue = if (selected) colors.primary else colors.surfaceContainer,
                animationSpec = tween(ClawSeedMotion.State, easing = ClawSeedMotion.StandardEasing),
                label = "segmentBackground",
            )
            val content by animateColorAsState(
                targetValue = (if (selected) colors.onPrimary else colors.onSurfaceVariant)
                    .let { if (enabled) it else it.copy(alpha = 0.38f) },
                animationSpec = tween(ClawSeedMotion.State, easing = ClawSeedMotion.StandardEasing),
                label = "segmentContent",
            )
            Surface(Modifier.fillMaxWidth(), shape = ClawSeedShapes.Pill, color = background, contentColor = content) {
                Box(
                    Modifier
                        .fillMaxWidth()
                        .selectable(
                            selected = selected,
                            interactionSource = interactions[index],
                            indication = null,
                            enabled = enabled,
                            role = Role.RadioButton,
                            onClick = {
                                if (index != currentSelected.value) {
                                    feel.play(Haptic.Tick)
                                    currentSelect.value(index)
                                }
                            },
                        )
                        .heightIn(min = ClawSeedSizes.TouchTarget)
                        .padding(horizontal = ClawSeedSpacing.Medium, vertical = ClawSeedSpacing.Small),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(label, style = MaterialTheme.typography.labelLarge, textAlign = androidx.compose.ui.text.style.TextAlign.Center)
                }
            }
        }
    }
}
