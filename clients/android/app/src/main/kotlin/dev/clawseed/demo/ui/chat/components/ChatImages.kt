package dev.clawseed.demo.ui.chat.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.rememberTransformableState
import androidx.compose.foundation.gestures.transformable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import coil3.compose.AsyncImage
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.chat.ChatImageDraft
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import java.io.File

@Composable
internal fun DraftImageStrip(
    images: List<ChatImageDraft>,
    file: (String) -> File,
    onRemove: (String) -> Unit,
    onRetry: (String) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        images.forEach { image ->
            key(image.id) {
                DraftImageTile(
                    image = image,
                    file = file(image.id),
                    onRemove = { onRemove(image.id) },
                    onRetry = { onRetry(image.id) },
                )
            }
        }
    }
}

@Composable
private fun DraftImageTile(
    image: ChatImageDraft,
    file: File,
    onRemove: () -> Unit,
    onRetry: () -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }
    val failed = image.error != null || (!image.preparing && !image.uploading && image.mediaRef == null)
    val stateLabel = when {
        image.preparing -> stringResource(R.string.chat_image_processing)
        image.uploading -> stringResource(R.string.chat_image_uploading)
        else -> null
    }
    Box(
        modifier = Modifier
            .size(88.dp)
            .clip(ClawSeedShapes.Media)
            .semantics { if (stateLabel != null) stateDescription = stateLabel },
    ) {
        AsyncImage(
            model = file,
            contentDescription = stringResource(R.string.msg_image_attachment_expand),
            contentScale = ContentScale.Crop,
            modifier = Modifier
                .fillMaxSize()
                .clickable(enabled = !failed) { expanded = true },
        )
        if (image.preparing || image.uploading) {
            Box(
                modifier = Modifier.matchParentSize().background(Color.Black.copy(alpha = 0.35f)),
                contentAlignment = Alignment.Center,
            ) {
                CircularProgressIndicator(
                    modifier = Modifier.size(20.dp),
                    strokeWidth = 2.dp,
                    color = Color.White,
                )
            }
        } else if (failed) {
            Box(
                modifier = Modifier
                    .matchParentSize()
                    .background(Color.Black.copy(alpha = 0.45f))
                    .clickable(onClick = onRetry),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Default.Refresh,
                    contentDescription = stringResource(R.string.common_retry),
                    tint = Color.White,
                    modifier = Modifier.size(24.dp),
                )
            }
        }
        Surface(
            onClick = onRemove,
            modifier = Modifier.align(Alignment.TopEnd).padding(7.dp).size(24.dp),
            shape = CircleShape,
            color = Color.Black.copy(alpha = 0.35f),
            contentColor = Color.White,
            border = BorderStroke(2.dp, Color.White),
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = Icons.Default.Close,
                    contentDescription = stringResource(R.string.chat_remove_image),
                    modifier = Modifier.size(14.dp),
                )
            }
        }
    }
    if (expanded) {
        var scale by remember { mutableFloatStateOf(1f) }
        val gesture = rememberTransformableState { zoom, _, _ -> scale = (scale * zoom).coerceIn(1f, 5f) }
        Dialog(onDismissRequest = { expanded = false }) {
            Surface {
                Column {
                    AsyncImage(
                        model = file,
                        contentDescription = stringResource(R.string.msg_image_attachment),
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(480.dp)
                            .graphicsLayer(scaleX = scale, scaleY = scale)
                            .transformable(gesture),
                    )
                    ClawSeedTextButton(onClick = { expanded = false }) {
                        Text(stringResource(R.string.common_close))
                    }
                }
            }
        }
    }
}
