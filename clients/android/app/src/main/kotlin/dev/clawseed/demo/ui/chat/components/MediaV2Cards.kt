package dev.clawseed.demo.ui.chat.components

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import coil3.compose.AsyncImage
import coil3.network.NetworkHeaders
import coil3.network.httpHeaders
import coil3.request.ImageRequest
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.chat.LocalSessionMedia
import dev.clawseed.demo.ui.chat.rememberRichMediaImageLoader
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import dev.clawseed.sdk.core.model.ContentBlock
import dev.clawseed.sdk.core.model.MediaReference
import dev.clawseed.sdk.core.model.MediaRef
import dev.clawseed.sdk.core.model.PresentationMediaItem
import java.util.Locale

/**
 * Media v2 cards. Items carry opaque ids only; the existing image/audio/video
 * cards resolve them through [dev.clawseed.demo.ui.chat.SessionMedia], so no
 * filesystem path ever reaches the UI.
 */
internal fun PresentationMediaItem.asMediaReference(): MediaReference = MediaReference(
    path = null,
    assetId = null,
    url = null,
    mimeType = mime,
    thumbnailUrl = null,
    width = width,
    height = height,
    durationMs = durationMs,
    mediaId = mediaId,
)

private fun mediaIdReference(id: String): MediaReference = MediaReference(
    path = null,
    assetId = null,
    url = null,
    mimeType = null,
    thumbnailUrl = null,
    width = null,
    height = null,
    durationMs = null,
    mediaId = id,
)

internal fun formatMediaBytes(bytes: Long?): String? {
    if (bytes == null || bytes < 0) return null
    val units = listOf("B", "KB", "MB", "GB")
    var value = bytes.toDouble()
    var unit = 0
    while (value >= 1024 && unit < units.lastIndex) {
        value /= 1024
        unit++
    }
    return if (unit == 0) "$bytes B" else String.format(Locale.US, "%.1f %s", value, units[unit])
}

@Composable
internal fun MediaV2Card(
    block: ContentBlock.Media,
    onReadImage: (suspend (String) -> Result<ByteArray>)?,
    modifier: Modifier = Modifier,
) {
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        block.prompt?.takeIf { it.isNotBlank() }?.let { prompt ->
            Text(
                text = prompt,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        when (block.status) {
            "running" -> Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                CircularProgressIndicator(modifier = Modifier.size(18.dp))
                Text(
                    text = stringResource(R.string.media_generating),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            "failed" -> Text(
                text = block.error?.takeIf { it.isNotBlank() }
                    ?: stringResource(R.string.media_generation_failed),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
            )
        }
        block.items.forEach { item ->
            if (!item.isRenderable) {
                Text(
                    text = stringResource(R.string.media_load_failed),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                when (block.kind) {
                    "image" -> ImageContentCard(item.asMediaReference(), item.name, onReadImage)
                    "audio" -> AudioContentCard(item.asMediaReference(), item.name)
                    "video" -> VideoWithPoster(item)
                    else -> FileV2Row(item)
                }
            }
        }
    }
}

@Composable
internal fun FileV2Card(block: ContentBlock.File, modifier: Modifier = Modifier) {
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        block.items.forEach { item -> FileV2Row(item) }
    }
}

@Composable
private fun FileV2Row(item: PresentationMediaItem) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(ClawSeedShapes.Media)
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
            .padding(10.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(
            text = item.name?.takeIf { it.isNotBlank() } ?: stringResource(R.string.msg_file),
            style = MaterialTheme.typography.bodyMedium,
        )
        val details = listOfNotNull(item.mime, formatMediaBytes(item.bytes)).joinToString(" · ")
        if (details.isNotEmpty()) {
            Text(
                text = details,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (!item.isRenderable) {
            Text(
                text = stringResource(R.string.media_load_failed),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

/** Sent media shown inside the user bubble, resolved by id like assistant cards. */
internal fun MediaRef.asMediaReference(): MediaReference = MediaReference(
    path = null,
    assetId = null,
    url = null,
    mimeType = mime,
    thumbnailUrl = null,
    width = width,
    height = height,
    durationMs = durationMs,
    mediaId = mediaId,
)

internal fun MediaRef.asPresentationItem(): PresentationMediaItem = PresentationMediaItem(
    mediaId = mediaId,
    mediaKey = null,
    mime = mime,
    bytes = bytes,
    width = width,
    height = height,
    durationMs = durationMs,
    posterMediaId = null,
    name = name,
)

@Composable
internal fun MessageMediaV2Strip(media: List<MediaRef>, modifier: Modifier = Modifier) {
    Row(
        modifier = modifier.horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        media.forEach { ref ->
            key(ref.mediaId) {
                if (ref.isImage) {
                    ImageContentCard(ref.asMediaReference(), ref.name, null, Modifier.width(140.dp))
                } else {
                    Box(Modifier.width(180.dp)) { FileV2Row(ref.asPresentationItem()) }
                }
            }
        }
    }
}

/** Shows the poster until the user taps play, then hands over to the Range-capable player. */
@Composable
private fun VideoWithPoster(item: PresentationMediaItem) {
    var playing by remember(item.mediaId) { mutableStateOf(false) }
    val poster = item.posterMediaId
    if (playing || poster == null) {
        VideoContentCard(item.asMediaReference(), item.name)
        return
    }
    val host = LocalSessionMedia.current
    val reference = remember(poster) { mediaIdReference(poster) }
    val location = remember(host, reference) { host?.resolve(reference) }
    val context = LocalContext.current
    val model = remember(location) {
        location?.let {
            ImageRequest.Builder(context).data(it.uri).httpHeaders(
                NetworkHeaders.Builder().apply {
                    it.headers.forEach { (name, value) -> set(name, value) }
                }.build(),
            ).build()
        }
    }
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .aspectRatio(16f / 9f)
            .clip(ClawSeedShapes.Media)
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
            .clickable { playing = true },
    ) {
        if (model != null) {
            AsyncImage(
                model = model,
                contentDescription = stringResource(R.string.media_play),
                imageLoader = rememberRichMediaImageLoader(),
                contentScale = ContentScale.Crop,
                modifier = Modifier.matchParentSize(),
            )
        }
        Icon(
            imageVector = Icons.Filled.PlayArrow,
            contentDescription = stringResource(R.string.media_play),
            modifier = Modifier
                .align(Alignment.Center)
                .size(48.dp),
        )
    }
}