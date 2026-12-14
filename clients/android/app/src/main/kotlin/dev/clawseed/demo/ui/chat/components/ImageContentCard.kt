package dev.clawseed.demo.ui.chat.components

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import coil3.compose.AsyncImage
import coil3.compose.rememberAsyncImagePainter
import coil3.network.NetworkHeaders
import coil3.network.httpHeaders
import coil3.request.ImageRequest
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.chat.LocalSessionMedia
import dev.clawseed.demo.ui.chat.rememberRichMediaImageLoader
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import dev.clawseed.sdk.core.model.MediaReference

internal fun MediaReference.safeHttpsUrl(): String? = url?.takeIf { it.startsWith("https://") }

/** Longest height a chat image card may use before it is scaled down. */
private val MaxImageCardHeight = 260.dp

/** Fallback ratio used until the decoded image reports its real size. */
private const val FallbackImageAspectRatio = 4f / 3f

private fun MediaReference.aspectRatioOrNull(): Float? {
    val w = width ?: return null
    val h = height ?: return null
    return if (w > 0 && h > 0) w.toFloat() / h else null
}

internal data class MediaCardSize(val width: Dp, val height: Dp)

/**
 * Fits an image of [aspectRatio] (width / height) into [boxWidth] x [maxHeight]
 * without cropping: a height cap narrows the card instead of stretching it.
 */
internal fun mediaCardSize(
    boxWidth: Dp,
    aspectRatio: Float,
    maxHeight: Dp = MaxImageCardHeight,
): MediaCardSize {
    val ratio = aspectRatio.takeIf { it.isFinite() && it > 0f } ?: FallbackImageAspectRatio
    val naturalHeight = boxWidth / ratio
    val height = naturalHeight.coerceAtMost(maxHeight)
    val width = (height * ratio).coerceAtMost(boxWidth)
    return MediaCardSize(width, height)
}

@Composable
internal fun ImageContentCard(
    media: MediaReference,
    alt: String?,
    modifier: Modifier = Modifier,
) {
    val url = media.safeHttpsUrl()
    val assetId = media.assetId?.takeIf { it.isNotBlank() }
    val localPath = media.path?.takeIf { it.isNotBlank() }
    val host = LocalSessionMedia.current
    val location = remember(host, media) { host?.resolve(media) }
    val context = androidx.compose.ui.platform.LocalContext.current
    val resolvedImage = remember(location) {
        location?.let {
            ImageRequest.Builder(context).data(it.uri).httpHeaders(NetworkHeaders.Builder().apply {
                it.headers.forEach { (name, value) -> set(name, value) }
            }.build()).build()
        }
    }
    val imageLoader = rememberRichMediaImageLoader()
    var showPreview by remember(url, localPath, assetId) { mutableStateOf(false) }
    val colorScheme = MaterialTheme.colorScheme

    val imageModel: Any? = resolvedImage ?: url
    var loadFailed by remember(imageModel) { mutableStateOf(false) }
    val declaredAspect = media.aspectRatioOrNull()
    var aspectRatio by remember(imageModel, declaredAspect) {
        mutableFloatStateOf(declaredAspect ?: FallbackImageAspectRatio)
    }
    val contentDescription = alt?.takeIf { it.isNotBlank() }
        ?: stringResource(R.string.msg_image_attachment)

    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(ClawSeedShapes.Media)
            .background(colorScheme.surfaceVariant.copy(alpha = 0.45f))
            .padding(8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (imageModel == null) {
            Text(
                text = stringResource(R.string.msg_image_unavailable),
                style = MaterialTheme.typography.bodySmall,
                color = colorScheme.onSurfaceVariant,
            )
        } else {
            BoxWithConstraints(
                modifier = Modifier.fillMaxWidth(),
                contentAlignment = Alignment.Center,
            ) {
                // Coil fills a bounded box when both dimensions are constrained
                // (fixed width + height cap), which turned every card into a
                // portrait crop. Derive an explicit size from the image ratio.
                val size = mediaCardSize(boxWidth = maxWidth, aspectRatio = aspectRatio)
                AsyncImage(
                    model = imageModel,
                    onError = { loadFailed = true },
                    onSuccess = { success ->
                        loadFailed = false
                        if (declaredAspect == null) {
                            val image = success.result.image
                            if (image.width > 0 && image.height > 0) {
                                aspectRatio = image.width.toFloat() / image.height
                            }
                        }
                    },
                    imageLoader = imageLoader,
                    contentDescription = contentDescription,
                    contentScale = ContentScale.Fit,
                    modifier = Modifier
                        .width(size.width)
                        .height(size.height)
                        .clip(ClawSeedShapes.Content)
                        .clickable { showPreview = true },
                )
            }
            if (loadFailed) Text(stringResource(R.string.msg_image_unavailable))
        }
    }

    if (showPreview && imageModel != null) {
        Dialog(onDismissRequest = { showPreview = false }) {
            BoxWithConstraints(
                modifier = Modifier.fillMaxWidth(),
                contentAlignment = Alignment.Center,
            ) {
                val maxPreviewHeight = (LocalConfiguration.current.screenHeightDp.dp * 0.7f)
                    .coerceAtMost(520.dp)
                val size = mediaCardSize(
                    boxWidth = maxWidth,
                    aspectRatio = aspectRatio,
                    maxHeight = maxPreviewHeight,
                )
                Image(
                    painter = rememberAsyncImagePainter(
                        model = imageModel,
                        imageLoader = imageLoader,
                    ),
                    contentDescription = contentDescription,
                    contentScale = ContentScale.Fit,
                    modifier = Modifier.width(size.width).height(size.height),
                )
            }
        }
    }
}
