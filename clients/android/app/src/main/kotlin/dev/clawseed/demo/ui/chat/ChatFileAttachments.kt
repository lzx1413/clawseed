package dev.clawseed.demo.ui.chat

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import android.util.AtomicFile
import dev.clawseed.sdk.core.model.MediaLimits as Limits
import dev.clawseed.sdk.core.model.MediaRef
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.File
import java.util.UUID

@Serializable
internal data class ChatFileDraft(
    val id: String,
    val name: String,
    val mime: String,
    val format: String,
    val size: Long = 0,
    val status: String = "importing",
    val error: String? = null,
    val source: String? = null,
    val referenced: Boolean = false,
    val sent: Boolean = false,
    val awaitingReply: Boolean = false,
    /** Media v2 identity once the original bytes are admitted by the gateway. */
    val mediaRef: MediaRef? = null,
)

/**
 * Local staging for document attachments.
 *
 * The original bytes are copied locally for crash recovery and retry, then
 * streamed to the session media endpoint. Excerpts and pagination are produced
 * by the gateway (`media_read`); the client no longer parses documents.
 */
internal class ChatFileAttachments(private val context: Context) {
    private val directory = File(context.filesDir, "chat-file-attachments")
    private val manifest = AtomicFile(File(directory, "manifest.json"))
    private val json = Json { ignoreUnknownKeys = true }
    private val mutex = Mutex()
    private val _entries = MutableStateFlow<Map<String, List<ChatFileDraft>>>(emptyMap())
    val entries = _entries.asStateFlow()
    private val _ready = MutableStateFlow(false)
    val ready = _ready.asStateFlow()

    suspend fun load() = withContext(Dispatchers.IO) { mutex.withLock {
        if (_ready.value) return@withLock
        directory.mkdirs()
        val loaded = if (manifest.baseFile.exists()) manifest.openRead().use {
            json.decodeFromString<Map<String, List<ChatFileDraft>>>(it.reader().readText())
        } else emptyMap()
        persist(loaded.mapValues { (_, list) -> list.map {
            if (it.status in setOf("importing", "parsing", "uploading")) it.copy(status = "failed", error = "导入被中断，请重试", awaitingReply = false)
            else it.copy(awaitingReply = false)
        } })
        _ready.value = true
    } }

    private fun original(id: String): File { checkId(id); return File(directory, "$id.original") }
    internal fun hasOriginal(id: String): Boolean = original(id).isFile
    private fun checkId(id: String) = require(Regex("file_[0-9a-f]{32}").matches(id)) { "附件 ID 无效" }
    private fun persist(value: Map<String, List<ChatFileDraft>>) {
        val stream = manifest.startWrite()
        try { stream.write(json.encodeToString(value).toByteArray()); manifest.finishWrite(stream) }
        catch (error: Exception) { manifest.failWrite(stream); throw error }
        _entries.value = value
    }

    private suspend fun change(key: String, block: (List<ChatFileDraft>) -> List<ChatFileDraft>) = withContext(Dispatchers.IO) {
        mutex.withLock { check(_ready.value) { "附件草稿尚未载入" }; persist(_entries.value + (key to block(_entries.value[key].orEmpty()))) }
    }

    suspend fun import(
        key: String,
        uri: Uri,
        attachmentId: String = "file_" + UUID.randomUUID().toString().replace("-", ""),
        upload: suspend (File, ChatFileDraft) -> MediaRef,
    ) = withContext(Dispatchers.IO) {
        checkId(attachmentId)
        if (entries.value[key].orEmpty().any { it.id == attachmentId }) return@withContext
        var name = uri.lastPathSegment?.substringAfterLast('/') ?: "文件"
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst()) name = it.getString(0) ?: name
        }
        require(name.length <= 255) { "文件名过长" }
        val format = name.substringAfterLast('.', "").lowercase()
        val mime = documentMime(format)
            ?: error("支持 PDF、DOCX 及 MD/TXT/CSV/JSON/YAML/代码等文本格式；旧 DOC 请另存为 DOCX")
        runCatching { context.contentResolver.takePersistableUriPermission(uri, android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION) }
        val draft = ChatFileDraft(attachmentId, name, mime, format, source = uri.toString())
        change(key) {
            require(it.count { item -> !item.sent } < Limits.MAX_MESSAGE_FILES) { "每条消息最多 4 个文件" }
            it + draft
        }
        prepare(key, draft, upload)
    }

    suspend fun retry(key: String, id: String, upload: suspend (File, ChatFileDraft) -> MediaRef) {
        val draft = entries.value[key].orEmpty().find { it.id == id && !it.sent } ?: error("当前会话没有此附件")
        prepare(key, draft, upload)
    }

    private suspend fun prepare(
        key: String,
        draft: ChatFileDraft,
        upload: suspend (File, ChatFileDraft) -> MediaRef,
    ) = withContext(Dispatchers.IO) {
        var current = draft.copy(error = null, status = "importing")
        try {
            change(key) { list -> list.map { if (it.id == draft.id) current else it } }
            if (!original(draft.id).exists()) {
                val uri = Uri.parse(checkNotNull(draft.source) { "原文件已丢失，请重新选择" })
                val temp = File(directory, "${draft.id}.copy")
                try {
                    context.contentResolver.openInputStream(uri).use { input ->
                        checkNotNull(input) { "无法打开文件，请重新选择" }
                        temp.outputStream().use { output ->
                            val buffer = ByteArray(8192)
                            var size = 0L
                            while (true) {
                                val n = input.read(buffer)
                                if (n < 0) break
                                size += n
                                require(size <= Limits.MAX_FILE_BYTES) { "单文件不能超过 200 MiB" }
                                val others = entries.value[key].orEmpty().filter { !it.sent && it.id != draft.id }.sumOf { it.size }
                                require(others + size <= Limits.MAX_MESSAGE_BYTES) { "本条消息媒体总量不能超过 400 MiB" }
                                output.write(buffer, 0, n)
                            }
                            require(size > 0) { "文件为空" }
                            output.fd.sync()
                        }
                    }
                    check(temp.renameTo(original(draft.id))) { "无法保存文件副本" }
                } finally { temp.delete() }
            }
            current = current.copy(size = original(draft.id).length(), status = "uploading")
            change(key) { list -> list.map { if (it.id == draft.id) current else it } }
            val ref = upload(original(draft.id), current)
            current = current.copy(status = "ready", mediaRef = ref)
        } catch (error: Exception) {
            if (error is kotlinx.coroutines.CancellationException) throw error
            current = current.copy(status = "failed", error = error.message ?: "上传失败")
        }
        change(key) { list -> list.map { if (it.id == draft.id) current else it } }
    }

    suspend fun remove(key: String, id: String) {
        // Retain all source copies conservatively; a crash may have happened after server acceptance.
        change(key) { list -> list.filterNot { it.id == id && !it.referenced }.map { if (it.id == id) it.copy(sent = true) else it } }
    }

    suspend fun markSending(key: String, ids: Set<String>) = change(key) { list ->
        list.map { if (it.id in ids) it.copy(referenced = true, awaitingReply = true) else it }
    }

    suspend fun finish(key: String, ids: Set<String>, success: Boolean) = change(key) { list ->
        list.map { if (it.id in ids) it.copy(awaitingReply = false, sent = success) else it }
    }

    /** Matches drafts against the media ids the gateway persisted for the turn. */
    suspend fun reconcile(key: String, sentMediaIds: Set<String>) = change(key) { list ->
        list.map {
            val id = it.mediaRef?.mediaId
            if (id != null && id in sentMediaIds && it.referenced) it.copy(sent = true, awaitingReply = false) else it
        }
    }

    /** Media identities of the documents staged for the next message. */
    suspend fun mediaRefs(key: String): List<MediaRef> = withContext(Dispatchers.IO) {
        entries.value[key].orEmpty().filter { !it.sent && !it.awaitingReply }.map { draft ->
            require(draft.status == "ready") { "请等待文件上传完成，或移除失败的附件" }
            checkNotNull(draft.mediaRef) { "附件尚未上传完成" }
        }
    }

    companion object {
        private val PLAIN_TEXT_FORMATS = setOf(
            "txt", "tsv", "log",
            "json", "jsonl", "yaml", "yml", "toml", "ini", "conf", "cfg", "properties", "sql", "rst",
            "py", "js", "ts", "tsx", "jsx", "dart", "kt", "java", "c", "cpp", "h", "hpp", "go", "rs",
            "sh", "bash", "css",
        )

        /** Gateway-detected MIME for an admitted file extension, or null when unsupported. */
        internal fun documentMime(format: String): String? = when (format.lowercase()) {
            "md", "markdown" -> "text/markdown"
            "csv" -> "text/csv"
            "pdf" -> "application/pdf"
            "docx" -> "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            in PLAIN_TEXT_FORMATS -> "text/plain"
            else -> null
        }
    }
}