package dev.clawseed.demo.ui.chat.components

import android.Manifest
import android.content.ContentUris
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.dropShadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import coil3.compose.AsyncImage
import dev.clawseed.demo.R
import dev.clawseed.demo.ui.components.ClawSeedTextButton
import dev.clawseed.demo.ui.components.GlassContainer
import dev.clawseed.demo.ui.components.GlassLevel
import dev.clawseed.demo.ui.theme.ClawSeedShapes
import dev.clawseed.demo.ui.theme.ClawSeedShadows
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * Attachment panel docked under the composer. Recent thumbnails stage images
 * immediately; this is an accessory of the input bar, not a modal sheet.
 */
@Composable
internal fun ChatAttachmentPanel(
    onDismiss: () -> Unit,
    canPickImages: Boolean,
    canPickFiles: Boolean,
    imageSlots: Int,
    stagedRecent: Map<String, Int>,
    onToggleRecent: (Uri) -> Unit,
    onPickImages: (() -> Unit)?,
    onPickFiles: (() -> Unit)?,
    onTakePhoto: (() -> Unit)?,
    onOpenAlbum: (() -> Unit)? = null,
) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    var refresh by remember { mutableIntStateOf(0) }
    var recent by remember { mutableStateOf<List<Uri>>(emptyList()) }
    var loading by remember { mutableStateOf(true) }
    var canRead by remember { mutableStateOf(false) }
    var fullAccess by remember { mutableStateOf(false) }
    val permissions = remember {
        when {
            Build.VERSION.SDK_INT >= 34 -> arrayOf(Manifest.permission.READ_MEDIA_IMAGES, Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED)
            Build.VERSION.SDK_INT >= 33 -> arrayOf(Manifest.permission.READ_MEDIA_IMAGES)
            else -> arrayOf(Manifest.permission.READ_EXTERNAL_STORAGE)
        }
    }
    val permissionLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { refresh++ }
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event -> if (event == Lifecycle.Event.ON_RESUME) refresh++ }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }
    LaunchedEffect(refresh) {
        loading = true
        fullAccess = ContextCompat.checkSelfPermission(context, permissions.first()) == PackageManager.PERMISSION_GRANTED
        canRead = permissions.any { ContextCompat.checkSelfPermission(context, it) == PackageManager.PERMISSION_GRANTED }
        recent = if (canRead) withContext(Dispatchers.IO) {
            try {
                val collection = MediaStore.Images.Media.EXTERNAL_CONTENT_URI
                context.contentResolver.query(
                    collection,
                    arrayOf(MediaStore.Images.Media._ID),
                    null, null,
                    "${MediaStore.Images.Media.DATE_ADDED} DESC, ${MediaStore.Images.Media._ID} DESC",
                )?.use { cursor ->
                    buildList {
                        while (size < 30 && cursor.moveToNext()) add(ContentUris.withAppendedId(collection, cursor.getLong(0)))
                    }
                }.orEmpty()
            } catch (_: SecurityException) {
                emptyList()
            } catch (_: IllegalArgumentException) {
                emptyList()
            }
        } else emptyList()
        loading = false
    }

    fun launch(action: (() -> Unit)?) {
        onDismiss()
        action?.invoke()
    }

    BackHandler(onBack = onDismiss)
    var dragDistance by remember { mutableFloatStateOf(0f) }
    val panelTitle = stringResource(R.string.chat_attachments_title)
    GlassContainer(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp)
            .padding(bottom = 8.dp)
            .semantics { paneTitle = panelTitle }
            .pointerInput(onDismiss) {
                detectVerticalDragGestures(
                    onDragEnd = { if (dragDistance > 80.dp.toPx()) onDismiss(); dragDistance = 0f },
                    onDragCancel = { dragDistance = 0f },
                    onVerticalDrag = { _, amount -> dragDistance += amount },
                )
            }
            .dropShadow(ClawSeedShapes.Card, ClawSeedShadows.FloatingInput),
        level = GlassLevel.FloatingInput,
        shape = ClawSeedShapes.Card,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (recent.isNotEmpty()) {
                LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    itemsIndexed(recent, key = { _, uri -> uri.toString() }) { index, uri ->
                        val source = uri.toString()
                        val checked = source in stagedRecent
                        Box(
                            Modifier.size(88.dp).clip(ClawSeedShapes.Media)
                                .toggleable(
                                    value = checked,
                                    enabled = canPickImages && (checked || imageSlots > 0),
                                    role = Role.Checkbox,
                                    onValueChange = { onToggleRecent(uri) },
                                ),
                        ) {
                            AsyncImage(
                                model = uri,
                                contentDescription = stringResource(R.string.chat_recent_image, index + 1),
                                contentScale = ContentScale.Crop,
                                modifier = Modifier.fillMaxSize(),
                            )
                            Surface(
                                modifier = Modifier.align(Alignment.TopEnd).padding(7.dp).size(24.dp),
                                shape = CircleShape,
                                color = if (checked) MaterialTheme.colorScheme.primary else Color.Black.copy(alpha = 0.35f),
                                border = BorderStroke(2.dp, Color.White),
                            ) {
                                if (checked) Box(contentAlignment = Alignment.Center) {
                                    Text(
                                        stagedRecent[source]?.toString().orEmpty(),
                                        color = MaterialTheme.colorScheme.onPrimary,
                                        style = MaterialTheme.typography.labelSmall,
                                    )
                                }
                            }
                        }
                    }
                }
            } else {
                Box(
                    Modifier.fillMaxWidth().heightIn(min = 88.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    if (loading) CircularProgressIndicator(Modifier.size(24.dp))
                    else if (!canRead) ClawSeedTextButton(
                        onClick = { permissionLauncher.launch(permissions) },
                        enabled = canPickImages,
                    ) {
                        Text(stringResource(R.string.chat_photos_permission))
                    } else Text(
                        stringResource(R.string.chat_photos_empty),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (canRead && !fullAccess) {
                ClawSeedTextButton(
                    onClick = { permissionLauncher.launch(permissions) },
                    modifier = Modifier.align(Alignment.End),
                ) {
                    Text(stringResource(R.string.chat_manage_photos))
                }
            }
            val showCamera = canPickImages && imageSlots > 0 && onTakePhoto != null
            val showGallery = canPickImages && imageSlots > 0 && onPickImages != null
            val showFile = canPickFiles && onPickFiles != null
            val showAlbum = onOpenAlbum != null
            if (showCamera || showGallery || showFile || showAlbum) {
                BoxWithConstraints(Modifier.fillMaxWidth()) {
                    val stacked = maxWidth < 320.dp || LocalDensity.current.fontScale >= 1.3f
                    val actions: @Composable (Modifier) -> Unit = { actionModifier ->
                        if (showCamera) {
                            AttachmentAction(
                                label = stringResource(R.string.chat_take_photo), icon = CameraIcon,
                                enabled = true,
                                onClick = { launch(onTakePhoto) }, modifier = actionModifier, stacked = stacked,
                            )
                        }
                        if (showGallery) {
                            AttachmentAction(
                                label = stringResource(R.string.chat_choose_photo), icon = GalleryIcon,
                                enabled = true,
                                onClick = { launch(onPickImages) }, modifier = actionModifier, stacked = stacked,
                            )
                        }
                        if (showFile) {
                            AttachmentAction(
                                label = stringResource(R.string.chat_choose_file), icon = AttachmentIcon,
                                enabled = true,
                                onClick = { launch(onPickFiles) }, modifier = actionModifier, stacked = stacked,
                            )
                        }
                        if (showAlbum) {
                            AttachmentAction(
                                label = stringResource(R.string.media_album), icon = AlbumIcon,
                                enabled = true,
                                onClick = { launch(onOpenAlbum) }, modifier = actionModifier, stacked = stacked,
                            )
                        }
                    }
                    if (stacked) {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            actions(Modifier.fillMaxWidth())
                        }
                    } else {
                        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            actions(Modifier.weight(1f))
                        }
                    }
                }
            }
            if (!canPickFiles) Text(
                stringResource(R.string.chat_files_unavailable),
                style = MaterialTheme.typography.bodySmall,
            )
            if (imageSlots <= 0) Text(
                stringResource(R.string.chat_image_limit),
                style = MaterialTheme.typography.bodySmall,
            )
        }
    }
}

@Composable
private fun AttachmentAction(
    label: String, icon: ImageVector, enabled: Boolean, onClick: () -> Unit,
    modifier: Modifier, stacked: Boolean,
) {
    val colors = MaterialTheme.colorScheme
    GlassContainer(
        modifier = modifier.heightIn(min = if (stacked) 64.dp else 92.dp),
        level = GlassLevel.Surface,
        shape = ClawSeedShapes.Card,
    ) {
        Surface(
            onClick = onClick,
            enabled = enabled,
            modifier = Modifier.fillMaxWidth(),
            shape = ClawSeedShapes.Card,
            color = Color.Transparent,
            contentColor = colors.onSurface.copy(alpha = if (enabled) 1f else 0.38f),
        ) {
            if (stacked) {
                Row(Modifier.padding(16.dp), horizontalArrangement = Arrangement.spacedBy(16.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Icon(icon, contentDescription = null, modifier = Modifier.size(28.dp))
                    Text(label, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                }
            } else {
                Column(Modifier.padding(12.dp), horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically)) {
                    Icon(icon, contentDescription = null, modifier = Modifier.size(28.dp))
                    Text(label, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
                }
            }
        }
    }
}

private val CameraIcon = ImageVector.Builder("Camera", 24.dp, 24.dp, 24f, 24f).apply {
    path(stroke = SolidColor(Color.Black), strokeLineWidth = 1.8f, strokeLineCap = StrokeCap.Round, strokeLineJoin = StrokeJoin.Round) {
        moveTo(8f, 5f); lineTo(9.5f, 3f); lineTo(14.5f, 3f); lineTo(16f, 5f); lineTo(19f, 5f)
        curveTo(20.7f, 5f, 22f, 6.3f, 22f, 8f); lineTo(22f, 18f); curveTo(22f, 19.7f, 20.7f, 21f, 19f, 21f)
        lineTo(5f, 21f); curveTo(3.3f, 21f, 2f, 19.7f, 2f, 18f); lineTo(2f, 8f); curveTo(2f, 6.3f, 3.3f, 5f, 5f, 5f); close()
        moveTo(16f, 13f); arcTo(4f, 4f, 0f, true, true, 8f, 13f); arcTo(4f, 4f, 0f, true, true, 16f, 13f); close()
    }
}.build()

private val GalleryIcon = ImageVector.Builder("Gallery", 24.dp, 24.dp, 24f, 24f).apply {
    path(stroke = SolidColor(Color.Black), strokeLineWidth = 1.8f, strokeLineCap = StrokeCap.Round, strokeLineJoin = StrokeJoin.Round) {
        moveTo(6f, 3f); lineTo(18f, 3f); curveTo(20f, 3f, 21f, 4f, 21f, 6f); lineTo(21f, 18f); curveTo(21f, 20f, 20f, 21f, 18f, 21f)
        lineTo(6f, 21f); curveTo(4f, 21f, 3f, 20f, 3f, 18f); lineTo(3f, 6f); curveTo(3f, 4f, 4f, 3f, 6f, 3f); close()
        moveTo(3f, 16f); lineTo(9f, 10f); lineTo(20f, 21f)
        moveTo(18f, 8f); arcTo(2f, 2f, 0f, true, true, 14f, 8f); arcTo(2f, 2f, 0f, true, true, 18f, 8f); close()
    }
}.build()

private val AlbumIcon = ImageVector.Builder("Album", 24.dp, 24.dp, 24f, 24f).apply {
    path(stroke = SolidColor(Color.Black), strokeLineWidth = 1.8f, strokeLineCap = StrokeCap.Round, strokeLineJoin = StrokeJoin.Round) {
        // Back frame: only the top and right edges stay visible behind the front card.
        moveTo(8.5f, 3f); lineTo(19f, 3f); curveTo(20.1f, 3f, 21f, 3.9f, 21f, 5f)
        lineTo(21f, 15f); curveTo(21f, 16.1f, 20.1f, 17f, 19f, 17f); lineTo(17.5f, 17f)
        // Front frame.
        moveTo(5f, 7f); lineTo(15f, 7f); curveTo(16.1f, 7f, 17f, 7.9f, 17f, 9f); lineTo(17f, 19f)
        curveTo(17f, 20.1f, 16.1f, 21f, 15f, 21f); lineTo(5f, 21f); curveTo(3.9f, 21f, 3f, 20.1f, 3f, 19f)
        lineTo(3f, 9f); curveTo(3f, 7.9f, 3.9f, 7f, 5f, 7f); close()
        // Landscape and sun inside the front frame.
        moveTo(4.5f, 17.5f); lineTo(8.5f, 13.5f); lineTo(14.5f, 19.5f)
        moveTo(13.45f, 11.3f); arcTo(1.15f, 1.15f, 0f, true, true, 11.15f, 11.3f); arcTo(1.15f, 1.15f, 0f, true, true, 13.45f, 11.3f); close()
    }
}.build()
