package dev.clawseed.demo.ui.chat.components

import android.Manifest
import android.content.ContentValues
import android.content.Context
import android.content.pm.PackageManager
import android.media.MediaScannerConnection
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import coil3.compose.AsyncImage
import coil3.network.NetworkHeaders
import coil3.network.httpHeaders
import coil3.request.ImageRequest
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.chat.LocalSessionMedia
import dev.clawseed.demo.ui.chat.rememberRichMediaImageLoader
import dev.clawseed.demo.ui.components.ClawSeedButton
import dev.clawseed.demo.ui.components.ClawSeedSheetHeader
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.components.GlassContainer
import dev.clawseed.demo.ui.components.GlassLevel
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import dev.clawseed.sdk.core.client.GatewayClient
import dev.clawseed.sdk.core.model.MediaRef
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Session media album (plan §12): a grid of the session's media objects, a
 * full-screen pager to swipe between images, and an explicit save-to-gallery
 * action. Nothing reaches the system album until the user asks for it.
 */
@Composable
internal fun MediaAlbumSheet(
    gateway: GatewayClient?,
    sessionId: String?,
    onDismiss: () -> Unit,
    maxBytes: Long = 5L * 1024 * 1024,
) {
    val context = LocalContext.current
    var items by remember { mutableStateOf<List<MediaRef>>(emptyList()) }
    var loading by remember { mutableStateOf(true) }
    var error by remember { mutableStateOf<String?>(null) }
    var viewerIndex by remember { mutableIntStateOf(-1) }
    var saving by remember { mutableStateOf(false) }
    var saveMessage by remember { mutableStateOf<String?>(null) }
    var pendingSave by remember { mutableStateOf<MediaRef?>(null) }
    val scope = rememberCoroutineScope()

    LaunchedEffect(gateway, sessionId) {
        loading = true
        error = null
        val result = if (gateway != null && sessionId != null) gateway.listMedia(sessionId) else null
        items = result?.getOrNull().orEmpty()
        error = result?.exceptionOrNull()?.message
        loading = false
    }

    val images = remember(items) { items.filter { it.isImage && !it.offloaded } }

    fun save(ref: MediaRef) {
        saving = true
        saveMessage = null
        scope.launch {
            val result = saveToGallery(context, gateway, sessionId, ref, maxBytes)
            saving = false
            saveMessage = result.fold(
                onSuccess = { context.getString(R.string.media_saved) },
                onFailure = { context.getString(R.string.media_save_failed, it.message ?: "") },
            )
        }
    }

    val writePermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted ->
        val ref = pendingSave
        pendingSave = null
        if (granted && ref != null) {
            save(ref)
        } else {
            saveMessage = context.getString(R.string.media_save_failed, "permission denied")
        }
    }

    BackHandler(onBack = { if (viewerIndex >= 0) viewerIndex = -1 else onDismiss() })

    if (viewerIndex >= 0 && images.isNotEmpty()) {
        val pagerState = rememberPagerState(initialPage = viewerIndex.coerceIn(0, images.lastIndex)) { images.size }
        Box(Modifier.fillMaxSize().background(Color.Black)) {
            HorizontalPager(state = pagerState, modifier = Modifier.fillMaxSize()) { page ->
                AlbumImage(images[page], Modifier.fillMaxSize(), ContentScale.Fit)
            }
            Row(
                Modifier.align(Alignment.TopCenter).statusBarsPadding().fillMaxWidth().padding(16.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Surface(shape = CircleShape, color = Color.Black.copy(alpha = 0.45f)) {
                    ClawSeedTextButton(onClick = { viewerIndex = -1 }) {
                        Text(stringResource(R.string.media_album_close), color = Color.White)
                    }
                }
                Text(
                    "${pagerState.currentPage + 1} / ${images.size}",
                    color = Color.White,
                    style = MaterialTheme.typography.labelLarge,
                )
            }
            Column(
                Modifier.align(Alignment.BottomCenter).navigationBarsPadding().padding(16.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                saveMessage?.let { Text(it, color = Color.White, style = MaterialTheme.typography.bodySmall) }
                ClawSeedButton(
                    onClick = {
                        val ref = images[pagerState.currentPage]
                        // API 29+ inserts through MediaStore without any permission.
                        val needsPermission = Build.VERSION.SDK_INT < Build.VERSION_CODES.Q &&
                            ContextCompat.checkSelfPermission(context, Manifest.permission.WRITE_EXTERNAL_STORAGE) !=
                            PackageManager.PERMISSION_GRANTED
                        if (needsPermission) {
                            pendingSave = ref
                            writePermissionLauncher.launch(Manifest.permission.WRITE_EXTERNAL_STORAGE)
                        } else {
                            save(ref)
                        }
                    },
                    enabled = !saving && gateway != null && sessionId != null,
                ) {
                    if (saving) CircularProgressIndicator(Modifier.size(18.dp), color = Color.White)
                    else Text(stringResource(R.string.media_save_to_album))
                }
            }
        }
        return
    }

    Box(Modifier.fillMaxSize()) {
        Box(
            Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.32f))
                .clickable(onClick = onDismiss),
        )
        GlassContainer(
            modifier = Modifier.align(Alignment.BottomCenter).statusBarsPadding().fillMaxWidth(),
            level = GlassLevel.FloatingInput,
            shape = ClawSeedShapes.Sheet,
        ) {
            Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(bottom = 24.dp)) {
                ClawSeedSheetHeader(
                    stringResource(R.string.media_album),
                    onDismiss,
                    Modifier.padding(horizontal = 20.dp),
                )
                when {
                    loading -> Box(Modifier.fillMaxWidth().height(160.dp), contentAlignment = Alignment.Center) {
                        CircularProgressIndicator(Modifier.size(28.dp))
                    }
                    error != null -> Text(
                        stringResource(R.string.media_load_failed, error ?: ""),
                        Modifier.padding(horizontal = 20.dp, vertical = 16.dp),
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    images.isEmpty() -> Text(
                        stringResource(R.string.media_album_empty),
                        Modifier.padding(horizontal = 20.dp, vertical = 24.dp),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    else -> LazyVerticalGrid(
                        columns = GridCells.Adaptive(minSize = 104.dp),
                        modifier = Modifier.fillMaxWidth().height(320.dp),
                        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 12.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        items(images, key = { it.mediaId }) { ref ->
                            Box(
                                Modifier.aspectRatio(1f).clip(ClawSeedShapes.Media)
                                    .clickable { viewerIndex = images.indexOf(ref) },
                            ) {
                                AlbumImage(ref, Modifier.fillMaxSize(), ContentScale.Crop)
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AlbumImage(ref: MediaRef, modifier: Modifier, scale: ContentScale) {
    val host = LocalSessionMedia.current
    val context = LocalContext.current
    val location = remember(host, ref) { host?.resolve(ref.asMediaReference()) }
    val request = remember(location) {
        location?.let {
            ImageRequest.Builder(context).data(it.uri).httpHeaders(
                NetworkHeaders.Builder().apply {
                    it.headers.forEach { (name, value) -> set(name, value) }
                }.build(),
            ).build()
        }
    }
    val loader = rememberRichMediaImageLoader()
    if (request == null) {
        Box(modifier.background(MaterialTheme.colorScheme.surfaceVariant), contentAlignment = Alignment.Center) {
            Text(stringResource(R.string.media_unavailable), style = MaterialTheme.typography.labelSmall)
        }
    } else {
        AsyncImage(
            model = request,
            imageLoader = loader,
            contentDescription = ref.name.takeIf { it.isNotBlank() } ?: stringResource(R.string.media_album),
            contentScale = scale,
            modifier = modifier,
        )
    }
}

/**
 * Copies a session image into the system gallery. API 29+ uses a pending
 * MediaStore insert so no storage permission is needed; older releases write to
 * the public pictures directory and require WRITE_EXTERNAL_STORAGE.
 */
private suspend fun saveToGallery(
    context: Context,
    gateway: GatewayClient?,
    sessionId: String?,
    ref: MediaRef,
    maxBytes: Long,
): Result<Unit> {
    if (gateway == null || sessionId == null) return Result.failure(IllegalStateException("session unavailable"))
    return withContext(Dispatchers.IO) {
        runCatching {
            val cache = File(context.cacheDir, "album-export").apply { mkdirs() }
            val extension = ref.mime.substringAfterLast('/', "png")
            val staged = File(cache, "${ref.mediaId}.$extension")
            gateway.downloadMedia(sessionId, ref.mediaId, staged, maxBytes).getOrThrow()
            try {
                val name = ref.name.takeIf { it.isNotBlank() } ?: "${ref.mediaId}.$extension"
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    val values = ContentValues().apply {
                        put(MediaStore.Images.Media.DISPLAY_NAME, name)
                        put(MediaStore.Images.Media.MIME_TYPE, ref.mime)
                        put(MediaStore.Images.Media.RELATIVE_PATH, "${Environment.DIRECTORY_PICTURES}/ClawSeed")
                        put(MediaStore.Images.Media.IS_PENDING, 1)
                    }
                    val resolver = context.contentResolver
                    val uri = resolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values)
                        ?: error("MediaStore insert failed")
                    resolver.openOutputStream(uri)?.use { output -> staged.inputStream().use { it.copyTo(output) } }
                        ?: error("MediaStore open failed")
                    values.clear()
                    values.put(MediaStore.Images.Media.IS_PENDING, 0)
                    resolver.update(uri, values, null, null)
                } else {
                    @Suppress("DEPRECATION")
                    val directory = File(
                        Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_PICTURES),
                        "ClawSeed",
                    ).apply { mkdirs() }
                    val target = File(directory, name)
                    staged.inputStream().use { input -> target.outputStream().use { input.copyTo(it) } }
                    MediaScannerConnection.scanFile(context, arrayOf(target.absolutePath), arrayOf(ref.mime), null)
                }
            } finally {
                staged.delete()
            }
            Unit
        }
    }
}