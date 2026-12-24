package dev.clawseed.demo.ui.chat.components

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.List
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.chat.TodoItem
import dev.clawseed.demo.ui.chat.TodoStatus
import dev.clawseed.demo.ui.chat.TodoSummary
import dev.clawseed.demo.ui.components.GlassContainer
import dev.clawseed.demo.ui.components.GlassLevel
import dev.clawseed.demo.ui.feel.Haptic
import dev.clawseed.demo.ui.feel.LocalFeel
import dev.clawseed.demo.ui.theme.ClawSeedMotion
import dev.clawseed.demo.ui.theme.success
import kotlin.math.abs
import kotlin.math.roundToInt

private val DockShape = RoundedCornerShape(18.dp)
private val DockHeight = 36.dp
private val DockEdge = 8.dp
private val DockGlyph = 20.dp
private val DockGap = 12.dp
private val DockTrailingGap = 10.dp
private val DockProgressWidth = 28.dp
private val DockProgressHeight = 3.dp
private const val MAX_TODO_LIST_HEIGHT_DP = 196f
private const val MAX_TODO_LIST_SCREEN_SHARE = 0.30f

/**
 * Todo dock above the composer, matching dsh-Go's `conversation.input.dock#todo`:
 * a slim 36dp glass capsule while the session has a todo list, expanding in
 * place into the full checklist. Tapping toggles the list and scrolls the
 * current item into view.
 */
@Composable
internal fun TodoBar(
    todos: List<TodoItem>,
    running: Boolean,
    sessionId: String?,
    modifier: Modifier = Modifier,
) {
    if (todos.isEmpty()) return

    val summary = remember(todos, running) { TodoSummary(todos, running) }
    var expanded by rememberSaveable(sessionId) { mutableStateOf(false) }
    val feel = LocalFeel.current
    val colors = MaterialTheme.colorScheme
    val current = summary.current

    val label = when {
        summary.allDone -> stringResource(R.string.chat_todo_all_done)
        summary.currentInProgress && current != null ->
            stringResource(R.string.chat_todo_current, current.content)
        current != null -> stringResource(R.string.chat_todo_next, current.content)
        else -> stringResource(R.string.chat_todo_all_done)
    }
    val count = "${summary.completed}/${summary.total}"
    val toggleLabel = stringResource(if (expanded) R.string.chat_todo_collapse else R.string.chat_todo_expand)
    val summaryLabel = stringResource(R.string.chat_todo_summary, count, label)
    val progress by animateFloatAsState(
        targetValue = summary.fraction.coerceIn(0f, 1f),
        animationSpec = tween(ClawSeedMotion.State),
        label = "todoProgress",
    )

    val maxListHeight = (LocalConfiguration.current.screenHeightDp.dp * MAX_TODO_LIST_SCREEN_SHARE)
        .coerceAtMost(MAX_TODO_LIST_HEIGHT_DP.dp)
    val scrollState = rememberScrollState()
    val leadingScroll = with(LocalDensity.current) { DockEdge.toPx() }
    var viewportTop by remember { mutableFloatStateOf(Float.NaN) }
    var currentTop by remember { mutableFloatStateOf(Float.NaN) }

    LaunchedEffect(expanded, current?.content, viewportTop, currentTop) {
        if (!expanded || current == null) return@LaunchedEffect
        if (viewportTop.isNaN() || currentTop.isNaN()) return@LaunchedEffect
        val offset = currentTop - viewportTop - leadingScroll
        if (abs(offset) > 2f) {
            scrollState.scrollTo(
                (scrollState.value + offset).roundToInt().coerceIn(0, scrollState.maxValue),
            )
        }
    }

    val toggle = {
        feel.play(Haptic.Tick)
        expanded = !expanded
    }

    GlassContainer(
        modifier = modifier.fillMaxWidth().testTag("todo_bar"),
        level = GlassLevel.Chrome,
        shape = DockShape,
    ) {
        Column(Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = DockHeight)
                    .clip(DockShape)
                    .clickable(role = Role.Button, onClickLabel = toggleLabel, onClick = toggle)
                    .testTag("todo_bar_toggle")
                    .semantics {
                        contentDescription = summaryLabel
                        stateDescription = toggleLabel
                    }
                    .padding(horizontal = DockEdge),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(
                    modifier = Modifier.size(DockGlyph),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Filled.List,
                        contentDescription = null,
                        modifier = Modifier.size(18.dp),
                        tint = colors.onSurfaceVariant,
                    )
                }
                Spacer(Modifier.width(DockGap))
                Text(
                    text = buildAnnotatedString {
                        withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) { append(count) }
                        append(" · ")
                        append(label)
                    },
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f).testTag("todo_bar_label"),
                )
                Spacer(Modifier.width(DockTrailingGap))
                TodoProgressLine(fraction = progress, complete = summary.allDone)
                Spacer(Modifier.width(DockTrailingGap))
                Icon(
                    imageVector = Icons.Default.KeyboardArrowDown,
                    contentDescription = null,
                    modifier = Modifier
                        .size(18.dp)
                        .rotate(if (expanded) 180f else 0f),
                    tint = colors.onSurfaceVariant,
                )
            }

            AnimatedVisibility(
                visible = expanded,
                enter = expandVertically() + fadeIn(),
                exit = shrinkVertically() + fadeOut(),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = maxListHeight)
                        .onGloballyPositioned { viewportTop = it.positionInRoot().y }
                        .verticalScroll(scrollState)
                        .padding(start = DockEdge, end = DockEdge, bottom = DockEdge)
                        .testTag("todo_bar_list"),
                ) {
                    summary.items.forEach { item ->
                        TodoRow(
                            item = item,
                            isCurrent = item === current,
                            onCurrentPositioned = { currentTop = it },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun TodoProgressLine(fraction: Float, complete: Boolean) {
    val colors = MaterialTheme.colorScheme
    Canvas(
        modifier = Modifier
            .width(DockProgressWidth)
            .height(DockProgressHeight),
    ) {
        val radius = CornerRadius(size.height / 2f, size.height / 2f)
        drawRoundRect(
            color = colors.onSurface.copy(alpha = 0.10f),
            cornerRadius = radius,
        )
        if (fraction > 0f) {
            drawRoundRect(
                color = if (complete) colors.success else colors.primary,
                size = Size(size.width * fraction.coerceIn(0f, 1f), size.height),
                cornerRadius = radius,
            )
        }
    }
}

@Composable
private fun TodoRow(
    item: TodoItem,
    isCurrent: Boolean,
    onCurrentPositioned: (Float) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val stateLabel = stringResource(
        when (item.status) {
            TodoStatus.COMPLETED -> R.string.chat_todo_completed
            TodoStatus.IN_PROGRESS -> R.string.chat_todo_in_progress
            TodoStatus.PENDING -> R.string.chat_todo_pending
        },
    )
    val itemLabel = stringResource(R.string.chat_todo_item, stateLabel, item.content)
    val textStyle = MaterialTheme.typography.bodyMedium.copy(
        fontWeight = if (item.status == TodoStatus.IN_PROGRESS) FontWeight.SemiBold else FontWeight.Normal,
    )
    val textColor = when (item.status) {
        TodoStatus.COMPLETED -> colors.onSurfaceVariant.copy(alpha = 0.68f)
        TodoStatus.IN_PROGRESS -> colors.onSurface
        TodoStatus.PENDING -> colors.onSurface
    }

    var modifier = Modifier
        .fillMaxWidth()
        .clearAndSetSemantics { contentDescription = itemLabel }
    if (isCurrent) {
        modifier = modifier.onGloballyPositioned { onCurrentPositioned(it.positionInRoot().y) }
    }
    Row(
        modifier = modifier.padding(vertical = 4.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Box(
            modifier = Modifier.width(DockGlyph).height(22.dp),
            contentAlignment = Alignment.CenterStart,
        ) {
            TodoStatusGlyph(item.status)
        }
        Spacer(Modifier.width(DockGap))
        Text(
            text = item.content,
            style = textStyle,
            color = textColor,
            maxLines = 3,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
private fun TodoStatusGlyph(status: TodoStatus) {
    val colors = MaterialTheme.colorScheme
    when (status) {
        TodoStatus.COMPLETED -> Icon(
            imageVector = Icons.Default.Check,
            contentDescription = null,
            modifier = Modifier.size(16.dp),
            tint = colors.success,
        )
        TodoStatus.IN_PROGRESS -> {
            Canvas(Modifier.size(16.dp)) {
                val stroke = 1.8.dp.toPx()
                drawCircle(
                    color = colors.primary,
                    radius = (size.minDimension - stroke) / 2f,
                    style = Stroke(width = stroke),
                )
                drawCircle(color = colors.primary, radius = 2.4.dp.toPx())
            }
        }
        TodoStatus.PENDING -> {
            Canvas(Modifier.size(16.dp)) {
                val stroke = 1.6.dp.toPx()
                drawCircle(
                    color = colors.outline,
                    radius = (size.minDimension - stroke) / 2f,
                    style = Stroke(width = stroke),
                )
            }
        }
    }
}
