package dev.clawseed.sdk.embedded

import android.content.Context
import android.util.Log
import dev.clawseed.sdk.core.model.EmbeddingDownloadProgress
import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** Downloads the Android embedding model into the directory consumed by the gateway. */
class EmbeddingModelDownloader(context: Context) {
    // Service instances are constructed before attachBaseContext. Keep the
    // Context reference and resolve its application context only when used.
    private val appContext = context
    private val configManager = GatewayConfigManager(appContext)
    private val downloadMutex = Mutex()
    private val _progress = MutableStateFlow<EmbeddingDownloadProgress?>(null)

    val progress: StateFlow<EmbeddingDownloadProgress?> = _progress.asStateFlow()

    fun isDefaultModelAvailable(): Boolean {
        val spec = MODEL_SPECS.getValue(DEFAULT_MODEL)
        val dir = configManager.modelDir(DEFAULT_MODEL)
        return isValid(File(dir, spec.onnxFile), spec.onnxSize, spec.onnxSha256) &&
            isValid(File(dir, spec.tokenizerFile), spec.tokenizerSize, spec.tokenizerSha256)
    }

    suspend fun downloadDefaultModel(): File = downloadModel(DEFAULT_MODEL)

    /** Remove the verified local model so the user can reclaim its storage. */
    fun deleteDefaultModel(): Boolean {
        val dir = configManager.modelDir(DEFAULT_MODEL)
        val removed = dir.deleteRecursively()
        _progress.value = null
        return removed
    }

    suspend fun downloadModel(modelName: String): File = withContext(Dispatchers.IO) {
        downloadMutex.withLock {
            val spec = MODEL_SPECS[modelName]
                ?: error("Unknown Android embedding model: $modelName")
            val modelDir = configManager.modelDir(modelName).apply { mkdirs() }

            downloadFile(modelDir, spec.onnxFile, spec.onnxUrl, spec.onnxSize, spec.onnxSha256)
            downloadFile(
                modelDir,
                spec.tokenizerFile,
                spec.tokenizerUrl,
                spec.tokenizerSize,
                spec.tokenizerSha256,
            )
            _progress.value = EmbeddingDownloadProgress(
                filename = spec.tokenizerFile,
                downloadedBytes = spec.tokenizerSize,
                totalBytes = spec.tokenizerSize,
                percent = 100,
                isComplete = true,
            )
            modelDir
        }
    }

    private fun downloadFile(
        modelDir: File,
        filename: String,
        url: String,
        expectedSize: Long,
        expectedSha256: String,
    ) {
        val destination = File(modelDir, filename)
        if (isValid(destination, expectedSize, expectedSha256)) {
            _progress.value = EmbeddingDownloadProgress(
                filename = filename,
                downloadedBytes = expectedSize,
                totalBytes = expectedSize,
                percent = 100,
                isComplete = true,
            )
            return
        }

        val partial = File(modelDir, ".$filename.part")
        var offset = partial.length().coerceAtMost(expectedSize)
        if (offset == expectedSize && !isValid(partial, expectedSize, expectedSha256)) {
            partial.delete()
            offset = 0
        }

        _progress.value = EmbeddingDownloadProgress(
            filename = filename,
            downloadedBytes = offset,
            totalBytes = expectedSize,
            percent = percent(offset, expectedSize),
            isComplete = false,
        )

        val connection = (URL(url).openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            connectTimeout = CONNECT_TIMEOUT_MS
            readTimeout = READ_TIMEOUT_MS
            instanceFollowRedirects = true
            if (offset > 0) setRequestProperty("Range", "bytes=$offset-")
        }

        try {
            val status = connection.responseCode
            if (status == 416 && offset == expectedSize) {
                verifyAndPromote(partial, destination, expectedSize, expectedSha256, filename)
                return
            }
            if (status !in 200..299) {
                throw java.io.IOException("HTTP $status while downloading $filename")
            }

            val append = offset > 0 && status == HttpURLConnection.HTTP_PARTIAL
            if (!append) {
                partial.delete()
                offset = 0
            }

            val total = if (append) expectedSize else {
                connection.contentLengthLong.takeIf { it > 0 }?.let { offset + it } ?: expectedSize
            }
            FileOutputStream(partial, append).use { output ->
                connection.inputStream.use { input ->
                    val buffer = ByteArray(BUFFER_SIZE)
                    var downloaded = offset
                    var lastReported = percent(downloaded, total)
                    while (true) {
                        val count = input.read(buffer)
                        if (count < 0) break
                        output.write(buffer, 0, count)
                        downloaded += count
                        val current = percent(downloaded, total)
                        if (current != lastReported || downloaded == total) {
                            lastReported = current
                            _progress.value = EmbeddingDownloadProgress(
                                filename = filename,
                                downloadedBytes = downloaded,
                                totalBytes = total,
                                percent = current,
                                isComplete = false,
                            )
                        }
                    }
                    output.fd.sync()
                }
            }
            verifyAndPromote(partial, destination, expectedSize, expectedSha256, filename)
        } finally {
            connection.disconnect()
        }
    }

    private fun verifyAndPromote(
        partial: File,
        destination: File,
        expectedSize: Long,
        expectedSha256: String,
        filename: String,
    ) {
        if (!isValid(partial, expectedSize, expectedSha256)) {
            throw java.io.IOException("Downloaded $filename failed size or SHA-256 verification")
        }
        if (destination.exists() && !destination.delete()) {
            throw java.io.IOException("Unable to replace existing $filename")
        }
        if (!partial.renameTo(destination)) {
            throw java.io.IOException("Unable to finalize downloaded $filename")
        }
        Log.i(TAG, "Downloaded $filename (${destination.length()} bytes)")
    }

    private fun isValid(file: File, expectedSize: Long, expectedSha256: String): Boolean {
        if (!file.isFile || file.length() != expectedSize) return false
        val digest = MessageDigest.getInstance("SHA-256")
        file.inputStream().use { input ->
            val buffer = ByteArray(BUFFER_SIZE)
            while (true) {
                val count = input.read(buffer)
                if (count < 0) break
                digest.update(buffer, 0, count)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it) } == expectedSha256
    }

    private fun percent(downloaded: Long, total: Long): Int =
        ((downloaded.coerceAtMost(total) * 100L) / total.coerceAtLeast(1L)).toInt()

    private data class ModelSpec(
        val onnxUrl: String,
        val tokenizerUrl: String,
        val onnxFile: String,
        val tokenizerFile: String,
        val onnxSize: Long,
        val onnxSha256: String,
        val tokenizerSize: Long,
        val tokenizerSha256: String,
    )

    companion object {
        private const val TAG = "EmbeddingModelDownloader"
        private const val DEFAULT_MODEL = "gte-multilingual-base"
        private const val CONNECT_TIMEOUT_MS = 30_000
        private const val READ_TIMEOUT_MS = 60_000
        private const val BUFFER_SIZE = 1024 * 1024

        val defaultModelBytes: Long get() = MODEL_SPECS.getValue(DEFAULT_MODEL).let { it.onnxSize + it.tokenizerSize }

        private val MODEL_SPECS = mapOf(
            DEFAULT_MODEL to ModelSpec(
                onnxUrl = "https://www.modelscope.cn/api/v1/models/onnx-community/gte-multilingual-base/repo?Revision=master&FilePath=onnx%2Fmodel_int8.onnx",
                tokenizerUrl = "https://www.modelscope.cn/api/v1/models/onnx-community/gte-multilingual-base/repo?Revision=master&FilePath=tokenizer.json",
                onnxFile = "model_int8.onnx",
                tokenizerFile = "tokenizer.json",
                onnxSize = 340_318_797L,
                onnxSha256 = "ab2bd164ebd8ca9003dc49a981b611e849b5d326f504c8873ba76e07fa6c0082",
                tokenizerSize = 17_082_734L,
                tokenizerSha256 = "3a56def25aa40facc030ea8b0b87f3688e4b3c39eb8b45d5702b3a1300fe2a20",
            ),
        )
    }
}
