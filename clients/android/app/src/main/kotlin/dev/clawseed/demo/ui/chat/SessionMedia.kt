package dev.clawseed.demo.ui.chat

import android.content.Context
import android.graphics.BitmapFactory
import android.media.MediaMetadataRetriever
import android.os.ParcelFileDescriptor
import android.system.Os
import android.net.Uri
import androidx.compose.runtime.staticCompositionLocalOf
import dev.clawseed.sdk.core.client.GatewayClient
import dev.clawseed.sdk.core.model.MediaKinds
import dev.clawseed.sdk.core.model.MediaMaxBytes
import dev.clawseed.sdk.core.model.MediaRef
import dev.clawseed.sdk.core.model.MediaReference
import dev.clawseed.sdk.embedded.EmbeddedGatewayConfig
import dev.clawseed.sdk.embedded.GatewayConfigManager
import java.io.File

internal val LocalSessionMedia = staticCompositionLocalOf<SessionMedia?> { null }
internal class MediaLocation(val uri: Uri, val headers: Map<String, String> = emptyMap())

/** Resolve a workspace-relative media path under [root] without escaping it. */
internal fun resolveWorkspaceFile(root: File, path: String, protectedPath: File? = null): File {
    val relative = File(path)
    require(!relative.isAbsolute && path.split('/').none { it == ".." }) { "媒体路径无效" }
    val canonicalRoot = root.canonicalFile
    val requested = File(canonicalRoot, path)
    val file = requested.canonicalFile
    require(file == requested.absoluteFile.toPath().normalize().toFile() &&
        file.toPath().startsWith(canonicalRoot.toPath()) &&
        (protectedPath == null || !file.toPath().startsWith(protectedPath.canonicalFile.toPath())) &&
        file.isFile) { "媒体文件不可用" }
    return file
}

internal fun workspaceRootsFor(sessionWorkspace: String?, anchor: File): List<File> {
    val session = sessionWorkspace?.takeIf { it.isNotBlank() }?.let(::File)?.takeIf { file ->
        runCatching { file.canonicalFile != anchor.canonicalFile }.getOrDefault(true)
    }
    return listOfNotNull(session) + anchor
}

internal fun resolveWorkspaceFileInRoots(path: String, anchor: File, sessionWorkspace: String?): File {
    var failure: IllegalArgumentException? = null
    for (root in workspaceRootsFor(sessionWorkspace, anchor)) {
        val protectedPath = File(anchor, "gateway").takeIf {
            runCatching { root.canonicalFile == anchor.canonicalFile }.getOrDefault(false)
        }
        try {
            return resolveWorkspaceFile(root, path, protectedPath)
        } catch (error: IllegalArgumentException) {
            if (failure == null) failure = error
        }
    }
    throw failure ?: IllegalArgumentException("媒体文件不可用")
}

internal class SessionMedia(
    context: Context,
    private val gateway: GatewayClient,
    private val sessionId: String,
    sessionWorkspace: String? = null,
) {
    private val anchorWorkspace = GatewayConfigManager(context).workspaceDir()
    // Session workspace binding is resolved by the gateway (persona/custom
    // workspace cwd) and echoed in session_start. Fall back to the embedded
    // anchor both for older gateways without cwd and for callers that still
    // pass an anchor-relative path such as personas/<name-...>/file.png.
    private val workspaceRoot = sessionWorkspace?.takeIf { it.isNotBlank() }
    private val directory = File(context.filesDir, "session-media/${ChatImageDrafts.key(gateway, sessionId)}")

    fun resolve(media: MediaReference): MediaLocation? {
        // Media v2 objects are immutable and fetched over authenticated HTTP; the
        // player's data source adds Range headers itself when seeking. Remote-tool
        // v1 blocks may carry the opaque id in assetId after the host rewrite.
        val id = media.mediaId ?: media.assetId
        if (id != null && (id.startsWith("med_") || id.startsWith("wm_"))) {
            val auth = gateway.authTokenProvider()?.let { mapOf("Authorization" to "Bearer $it") }.orEmpty()
            val url = if (id.startsWith("wm_")) gateway.workspaceMediaUrl(sessionId, id) else gateway.mediaUrl(sessionId, id)
            return MediaLocation(Uri.parse(url), auth)
        }
        media.url?.takeIf { it.startsWith("https://") }?.let { return MediaLocation(Uri.parse(it)) }
        return media.path?.let { path -> runCatching { MediaLocation(Uri.fromFile(workspaceFile(path))) }.getOrNull() }
    }

    private fun workspaceFile(path: String): File {
        require(gateway.baseUrl.trimEnd('/') == "http://127.0.0.1:${EmbeddedGatewayConfig().port}") { "无法确定媒体工作区" }
        return resolveWorkspaceFileInRoots(path, anchorWorkspace, workspaceRoot)
    }

    private fun detectMediaType(file: File, name: String): Pair<String, String>? {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.path, options)
        options.outMimeType?.takeIf { it.startsWith("${MediaKinds.IMAGE}/", ignoreCase = true) }
            ?.let { return MediaKinds.IMAGE to it.lowercase() }

        val reader = MediaMetadataRetriever()
        val mime = try {
            reader.setDataSource(file.path)
            reader.extractMetadata(MediaMetadataRetriever.METADATA_KEY_MIMETYPE)
        } catch (_: Exception) {
            null
        } finally {
            reader.release()
        }
        if (mime != null) {
            val normalized = mime.lowercase()
            when {
                normalized.startsWith("${MediaKinds.IMAGE}/") -> return MediaKinds.IMAGE to normalized
                normalized.startsWith("${MediaKinds.AUDIO}/") -> return MediaKinds.AUDIO to normalized
                normalized.startsWith("${MediaKinds.VIDEO}/") -> return MediaKinds.VIDEO to normalized
            }
        }

        val documentMime = when (name.substringAfterLast('.', "").lowercase()) {
            "pdf" -> "application/pdf"
            "docx" -> "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            "txt" -> "text/plain"
            "md", "markdown" -> "text/markdown"
            "csv" -> "text/csv"
            else -> null
        }
        return documentMime?.let { MediaKinds.DOCUMENT to it }
    }

    /**
     * Admit a workspace file into the session media store and return its opaque
     * reference. The safe copy guards against the file changing mid-read; the
     * gateway re-detects the kind and enforces its own per-kind ceiling.
     */
    suspend fun upload(
        path: String,
        declaredMime: String?,
        limits: MediaMaxBytes?,
    ): MediaRef {
        val source = workspaceFile(path)
        val size = source.length()
        val upperBound = limits?.let { maxOf(it.image, it.file, it.video) } ?: (200L * 1024 * 1024)
        require(size in 1..upperBound) { "媒体文件大小无效" }
        directory.mkdirs()
        val temp = File.createTempFile("import-", ".tmp", directory)
        try {
            val handle = ParcelFileDescriptor.open(source, ParcelFileDescriptor.MODE_READ_ONLY)
            ParcelFileDescriptor.AutoCloseInputStream(handle).use { input ->
                require(Os.readlink("/proc/self/fd/${handle.fd}") == source.path) { "媒体路径已更改" }
                temp.outputStream().use { output ->
                    val buffer = ByteArray(DEFAULT_BUFFER_SIZE)
                    var written = 0L
                    while (true) {
                        val n = input.read(buffer)
                        if (n < 0) break
                        written += n
                        require(written <= size) { "媒体文件已更改" }
                        output.write(buffer, 0, n)
                    }
                    require(written == size) { "媒体文件已更改" }
                    output.fd.sync()
                }
            }
            val declaredMimeBase = declaredMime?.substringBefore(';')?.trim()?.lowercase()?.takeIf { it.isNotEmpty() }
            val detected = detectMediaType(temp, source.name) ?: declaredMimeBase?.let { mime ->
                when {
                    mime.startsWith("${MediaKinds.IMAGE}/") -> MediaKinds.IMAGE to mime
                    mime.startsWith("${MediaKinds.AUDIO}/") -> MediaKinds.AUDIO to mime
                    mime.startsWith("${MediaKinds.VIDEO}/") -> MediaKinds.VIDEO to mime
                    else -> MediaKinds.DOCUMENT to mime
                }
            } ?: error("媒体类型不匹配")
            val (kind, mime) = detected
            val maxBytes = limits?.limitFor(kind) ?: (200L * 1024 * 1024)
            require(size in 1..maxBytes) { "媒体文件大小无效" }
            return temp.inputStream().use { input ->
                gateway.uploadMediaStream(sessionId, input, source.name, mime, maxBytes).getOrThrow()
            }
        } finally {
            temp.delete()
        }
    }

    fun delete() = directory.deleteRecursively()
}
