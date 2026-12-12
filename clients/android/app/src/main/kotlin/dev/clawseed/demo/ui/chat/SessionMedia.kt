package dev.clawseed.demo.ui.chat

import android.content.Context
import android.graphics.BitmapFactory
import android.media.MediaMetadataRetriever
import android.os.ParcelFileDescriptor
import android.system.Os
import android.net.Uri
import androidx.compose.runtime.staticCompositionLocalOf
import dev.clawseed.sdk.core.client.GatewayClient
import dev.clawseed.sdk.core.model.MediaRef
import dev.clawseed.sdk.core.model.MediaReference
import dev.clawseed.sdk.embedded.EmbeddedGatewayConfig
import dev.clawseed.sdk.embedded.GatewayConfigManager
import java.io.File

internal val LocalSessionMedia = staticCompositionLocalOf<SessionMedia?> { null }
internal class MediaLocation(val uri: Uri, val headers: Map<String, String> = emptyMap())

internal class SessionMedia(context: Context, private val gateway: GatewayClient, private val sessionId: String) {
    private val workspace = GatewayConfigManager(context).workspaceDir()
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
        val relative = File(path)
        require(!relative.isAbsolute && path.split('/').none { it == ".." }) { "媒体路径无效" }
        val root = workspace.canonicalFile
        val requested = File(root, path)
        val file = requested.canonicalFile
        require(file == requested.absoluteFile.toPath().normalize().toFile() && file.toPath().startsWith(root.toPath()) &&
            !file.toPath().startsWith(File(root, "gateway").toPath()) && file.isFile) { "媒体文件不可用" }
        return file
    }

    /**
     * Admit a workspace file into the session media store and return its opaque
     * reference. The safe copy guards against the file changing mid-read; the
     * gateway re-detects the kind and enforces its own per-kind ceiling.
     */
    suspend fun upload(path: String, kind: String, declared: String?, maxBytes: Long): MediaRef {
        val source = workspaceFile(path)
        val size = source.length()
        require(size in 1..maxBytes) { "媒体文件大小无效" }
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
            val mime = if (kind == "image") {
                val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                BitmapFactory.decodeFile(temp.path, options)
                options.outMimeType
            } else {
                val reader = MediaMetadataRetriever()
                try {
                    reader.setDataSource(temp.path)
                    reader.extractMetadata(MediaMetadataRetriever.METADATA_KEY_MIMETYPE)
                } finally {
                    reader.release()
                }
            }
            require(mime != null && mime.startsWith("$kind/") && (declared == null || declared == mime)) { "媒体类型不匹配" }
            return temp.inputStream().use { input ->
                gateway.uploadMediaStream(sessionId, input, source.name, mime, maxBytes).getOrThrow()
            }
        } finally {
            temp.delete()
        }
    }

    fun delete() = directory.deleteRecursively()
}
