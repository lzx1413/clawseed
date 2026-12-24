package dev.clawseed.demo.ui.chat.components

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.setValue
import androidx.compose.runtime.getValue
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import dev.clawseed.demo.ui.components.ClawSeedIconButton
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.PressInteraction
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.dp
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.components.GlassLevel
import dev.clawseed.demo.ui.components.GlassSurface
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.dropShadow
import dev.clawseed.demo.ui.theme.ClawSeedShadows
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import androidx.compose.ui.platform.testTag

@Composable
fun ChatBottomBar(
    input: String,
    onInputChange: (String) -> Unit,
    onSend: () -> Unit,
    onStop: () -> Unit,
    onLongPressSend: (() -> Unit)? = null,
    isLoading: Boolean,
    canSend: Boolean,
    modifier: Modifier = Modifier,
    hasImages: Boolean = false,
    attachmentsAvailable: Boolean = false,
    onOpenAttachments: () -> Unit = {},
    onInputFocused: () -> Unit = {},
    contextFraction: Float? = null,
    onOpenContextUsage: (() -> Unit)? = null,
    imageDrafts: @Composable () -> Unit = {},
) {
    var inputFocused by remember { mutableStateOf(false) }
    val keyboardController = LocalSoftwareKeyboardController.current
    val focusManager = LocalFocusManager.current
    val inputInteractionSource = remember { MutableInteractionSource() }
    val colorScheme = MaterialTheme.colorScheme
    val inputShape = ClawSeedShapes.Input

    // Tapping an already-focused field does not emit onFocusChanged; dismiss
    // overlays such as the attachment panel on every press instead.
    LaunchedEffect(inputInteractionSource) {
        inputInteractionSource.interactions.collect { interaction ->
            if (interaction is PressInteraction.Press) onInputFocused()
        }
    }

    fun submitQuestion() {
        if ((input.isNotBlank() || hasImages) && canSend) {
            onSend()
        }
    }

    Column(modifier = modifier) {
        imageDrafts()
        GlassSurface(
            modifier = Modifier
                .padding(horizontal = 12.dp, vertical = 8.dp)
                .fillMaxWidth()
                .dropShadow(inputShape, ClawSeedShadows.FloatingInput),
            level = GlassLevel.FloatingInput,
            shape = inputShape,
            interactive = inputFocused,
        ) {
            Row(
                modifier = Modifier
                    .heightIn(min = 56.dp, max = 136.dp)
                    .fillMaxWidth()
                    .padding(horizontal = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
            if (attachmentsAvailable) {
                ClawSeedIconButton(
                    onClick = {
                        keyboardController?.hide()
                        focusManager.clearFocus(force = true)
                        onOpenAttachments()
                    },
                    contentDescription = stringResource(R.string.chat_add_attachment),
                    enabled = canSend && !isLoading,
                ) {
                    Icon(
                        imageVector = AttachmentIcon,
                        contentDescription = null,
                        modifier = Modifier.size(24.dp),
                    )
                }
            }
            Box(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = 56.dp, max = 136.dp)
                    .padding(horizontal = 4.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                BasicTextField(
                    value = input,
                    onValueChange = onInputChange,
                    interactionSource = inputInteractionSource,
                    modifier = Modifier
                        .testTag("chat_input")
                        .fillMaxWidth()
                        .onFocusChanged {
                            val focused = it.isFocused
                            if (focused && !inputFocused) onInputFocused()
                            inputFocused = focused
                        },
                    textStyle = MaterialTheme.typography.bodyLarge.merge(
                        TextStyle(color = colorScheme.onSurface),
                    ),
                    cursorBrush = SolidColor(colorScheme.primary),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Default),
                    maxLines = 4,
                    decorationBox = { innerTextField ->
                        Box(
                            modifier = Modifier.fillMaxWidth(),
                            contentAlignment = Alignment.CenterStart,
                        ) {
                            if (input.isEmpty()) {
                                Text(
                                    stringResource(R.string.chat_input_placeholder),
                                    color = colorScheme.onSurfaceVariant,
                                    style = MaterialTheme.typography.bodyLarge,
                                )
                            }
                            innerTextField()
                        }
                    },
                )
            }
            // With text in the field the trailing action is send (while a turn
            // runs it steers by default); with an empty field it is stop.
            val showSend = (input.isNotBlank() || hasImages) && canSend
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = androidx.compose.foundation.layout.Arrangement.spacedBy(4.dp),
            ) {
                if (contextFraction != null && onOpenContextUsage != null && !showSend) {
                    ContextUsageRing(fraction = contextFraction, onClick = onOpenContextUsage)
                }
                if (isLoading && !showSend) {
                    ComposerCircleButton(
                        icon = StopIcon,
                        onClick = onStop,
                        contentDescription = stringResource(R.string.chat_stop_generating),
                        testTag = "chat_stop",
                        isBreathing = true,
                    )
                } else if (showSend) {
                    ComposerCircleButton(
                        icon = SendIcon,
                        onClick = { submitQuestion() },
                        onLongClick = if (isLoading) onLongPressSend else null,
                        contentDescription = stringResource(R.string.chat_send),
                        testTag = "chat_send",
                        // Sending has its own swell-then-click pattern.
                        haptic = false,
                    )
                }
            }
        }
        }

    }

}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ComposerCircleButton(
    icon: ImageVector,
    onClick: () -> Unit,
    contentDescription: String,
    modifier: Modifier = Modifier,
    testTag: String? = null,
    isBreathing: Boolean = false,
    haptic: Boolean = true,
    onLongClick: (() -> Unit)? = null,
) {
    if (onLongClick != null) {
        Box(
            modifier = modifier
                .size(40.dp)
                .clip(CircleShape)
                .background(MaterialTheme.colorScheme.primary)
                .then(testTag?.let { Modifier.testTag(it) } ?: Modifier)
                .combinedClickable(onClick = onClick, onLongClick = onLongClick),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                icon,
                contentDescription = contentDescription,
                tint = MaterialTheme.colorScheme.onPrimary,
                modifier = Modifier.size(28.dp),
            )
        }
        return
    }
    val breathingModifier = if (isBreathing) {
        val transition = rememberInfiniteTransition(label = "composerBreathing")
        val progress by transition.animateFloat(
            initialValue = 0f,
            targetValue = 1f,
            animationSpec = infiniteRepeatable(
                animation = tween(durationMillis = 1200, easing = FastOutSlowInEasing),
                repeatMode = RepeatMode.Reverse,
            ),
            label = "composerBreathingProgress",
        )
        // Animate the drawing layer without changing the button's layout size.
        Modifier.graphicsLayer {
            val breath = progress
            scaleX = 1f + 0.05f * breath
            scaleY = scaleX
            alpha = 1f - 0.18f * breath
        }
    } else {
        Modifier
    }
    ClawSeedIconButton(
        onClick = onClick,
        modifier = modifier
            .then(testTag?.let { Modifier.testTag(it) } ?: Modifier)
            .then(breathingModifier),
        contentDescription = contentDescription,
        filled = true,
        haptic = haptic,
    ) {
        Icon(
            icon,
            contentDescription = null,
            modifier = Modifier.size(28.dp),
        )
    }
}

internal val AttachmentIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "Attachment",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        path(
            stroke = SolidColor(Color.Black),
            strokeLineWidth = 2f,
            strokeLineCap = androidx.compose.ui.graphics.StrokeCap.Round,
            strokeLineJoin = androidx.compose.ui.graphics.StrokeJoin.Round,
        ) {
            moveTo(21.44f, 11.05f)
            lineTo(12.25f, 20.24f)
            curveTo(9.91f, 22.58f, 6.11f, 22.58f, 3.77f, 20.24f)
            curveTo(1.43f, 17.9f, 1.43f, 14.1f, 3.77f, 11.76f)
            lineTo(12.96f, 2.57f)
            curveTo(14.52f, 1.01f, 17.06f, 1.01f, 18.62f, 2.57f)
            curveTo(20.18f, 4.13f, 20.18f, 6.67f, 18.62f, 8.23f)
            lineTo(9.42f, 17.42f)
            curveTo(8.64f, 18.2f, 7.38f, 18.2f, 6.6f, 17.42f)
            curveTo(5.82f, 16.64f, 5.82f, 15.38f, 6.6f, 14.6f)
            lineTo(15.09f, 6.12f)
        }
    }.build()
}

private val SendIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "ArrowUp",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        // Thin stroke-style up arrow: stem
        path(
            fill = SolidColor(Color.Transparent),
            stroke = SolidColor(Color.Black),
            strokeLineWidth = 2.5f,
            strokeLineCap = androidx.compose.ui.graphics.StrokeCap.Round,
        ) {
            moveTo(12f, 19f)
            lineTo(12f, 5f)
        }
        // Chevron head
        path(
            fill = SolidColor(Color.Transparent),
            stroke = SolidColor(Color.Black),
            strokeLineWidth = 2.5f,
            strokeLineCap = androidx.compose.ui.graphics.StrokeCap.Round,
            strokeLineJoin = androidx.compose.ui.graphics.StrokeJoin.Round,
        ) {
            moveTo(6f, 11f)
            lineTo(12f, 5f)
            lineTo(18f, 11f)
        }
    }.build()
}

private val StopIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "StopRounded",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        // Rounded rectangle stop icon (rx/ry = 2.5)
        path(fill = SolidColor(Color.Black)) {
            moveTo(8f, 6f)
            lineTo(16f, 6f)
            arcTo(2.5f, 2.5f, 0f, false, true, 18f, 8f)
            lineTo(18f, 16f)
            arcTo(2.5f, 2.5f, 0f, false, true, 16f, 18f)
            lineTo(8f, 18f)
            arcTo(2.5f, 2.5f, 0f, false, true, 6f, 16f)
            lineTo(6f, 8f)
            arcTo(2.5f, 2.5f, 0f, false, true, 8f, 6f)
            close()
        }
    }.build()
}
