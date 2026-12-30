package dev.clawseed.demo.updater

import android.content.Context
import android.os.Build
import dev.clawseed.demo.BuildConfig
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.withContext
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import java.io.File
import java.io.FileOutputStream
import java.util.Properties
import java.util.concurrent.TimeUnit

/**
 * Download progress for APK update.
 */
data class ApkDownloadProgress(
    val downloadedBytes: Long,
    val totalBytes: Long,
    val percent: Int,  // 0-100
) {
    val isComplete: Boolean get() = percent >= 100
}

private data class PartialMeta(
    val url: String,
    val versionName: String,
    val totalBytes: Long,
    val etag: String?,
    val lastModified: String?,
) {
    val validator: String? get() = etag ?: lastModified
}

private data class ContentRange(
    val start: Long,
    val end: Long,
    val total: Long, // -1 when the server reports "*"
)

private val CONTENT_RANGE_REGEX = Regex("""bytes\s+(\d+)-(\d+)/(\d+|\*)""")

private fun parseContentRange(header: String?): ContentRange? {
    val match = CONTENT_RANGE_REGEX.matchEntire(header?.trim() ?: return null) ?: return null
    val start = match.groupValues[1].toLongOrNull() ?: return null
    val end = match.groupValues[2].toLongOrNull() ?: return null
    val total = match.groupValues[3].let { if (it == "*") -1L else it.toLongOrNull() ?: return null }
    return ContentRange(start, end, total)
}

private fun sanitizeVersion(versionName: String): String {
    val sanitized = versionName.map { ch ->
        if (ch.isLetterOrDigit() || ch == '.' || ch == '_' || ch == '-') ch else '_'
    }.joinToString("")
    return sanitized.ifBlank { "unknown" }
}

internal fun updateApkFile(dir: File, versionName: String): File =
    File(dir, "update-${sanitizeVersion(versionName)}.apk")

internal fun updatePartFile(dir: File, versionName: String): File =
    File(dir, "update-${sanitizeVersion(versionName)}.apk.part")

internal fun updateMetaFile(dir: File, versionName: String): File =
    File(dir, "update-${sanitizeVersion(versionName)}.apk.part.meta")

internal fun updateSourceUrls(info: UpdateInfo): List<String> =
    listOf(info.downloadUrl, info.fallbackDownloadUrl)
        .filter { it.isNotBlank() }
        .distinct()

private fun sourceLabel(url: String): String =
    url.toHttpUrlOrNull()?.let { "${it.host}${it.encodedPath}" } ?: url

/**
 * Downloads APK files for app updates with progress reporting.
 *
 * Files are stored in the app's cache directory under "updates/".
 * Partial downloads are kept in a per-version `.part` file alongside a `.meta`
 * sidecar recording the source URL and HTTP validators, so an interrupted
 * download can resume with an HTTP Range request.
 */
class ApkDownloader private constructor(
    private val context: Context?,
    private val updatesDir: File,
    private val client: OkHttpClient,
) {
    constructor(context: Context) : this(
        context,
        File(context.cacheDir, UPDATE_DIR),
        OkHttpClient.Builder()
            .connectTimeout(30, TimeUnit.SECONDS)
            .readTimeout(60, TimeUnit.SECONDS)
            .build(),
    )

    internal constructor(updatesDir: File, client: OkHttpClient = defaultClient()) :
        this(null, updatesDir, client)

    companion object {
        private const val UPDATE_DIR = "updates"
        private const val LEGACY_TARGET_NAME = "update.apk"
        private const val BUFFER_SIZE = 8192

        internal fun defaultClient(): OkHttpClient = OkHttpClient.Builder()
            .connectTimeout(30, TimeUnit.SECONDS)
            .readTimeout(60, TimeUnit.SECONDS)
            .build()
    }

    private fun ensureUpdateDir(): File {
        if (!updatesDir.exists()) updatesDir.mkdirs()
        return updatesDir
    }

    private fun targetFile(info: UpdateInfo): File = updateApkFile(updatesDir, info.versionName)

    /**
     * Progress of an existing partial download for [info], if it can be resumed.
     */
    fun resumeProgress(info: UpdateInfo): ApkDownloadProgress? {
        for (url in updateSourceUrls(info)) {
            val (existing, meta) = loadResumeState(info, url, deleteInvalid = false)
            if (existing <= 0) continue
            val total = info.downloadSize.takeIf { it > 0 }
                ?: meta?.totalBytes?.takeIf { it > 0 }
                ?: continue
            val percent = ((existing * 100) / total).toInt().coerceIn(0, 100)
            return ApkDownloadProgress(existing, total, percent)
        }
        return null
    }

    /**
     * Download an APK from the given update info, emitting progress updates.
     * Sources are tried in order (primary, then fallback). An interrupted
     * download resumes from its `.part` file with HTTP Range requests only for
     * the same URL; switching sources discards the old partial file.
     */
    fun download(info: UpdateInfo): Flow<ApkDownloadProgress> = flow {
        ensureUpdateDir()
        cleanupStaleFiles(info)

        val urls = updateSourceUrls(info)
        if (urls.isEmpty()) {
            throw Exception("No download URL available for version ${info.versionName}")
        }

        val failures = mutableListOf<String>()
        for ((index, url) in urls.withIndex()) {
            val hasFallback = index < urls.lastIndex
            try {
                downloadFromUrl(info, url)
                return@flow
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                failures += "${sourceLabel(url)}: ${error.message ?: error.javaClass.simpleName}"
                if (hasFallback) {
                    discardPartial(info)
                } else {
                    throw Exception(
                        "Download failed from all sources: ${failures.joinToString("; ")}",
                        error,
                    )
                }
            }
        }
    }.flowOn(Dispatchers.IO)

    private suspend fun FlowCollector<ApkDownloadProgress>.downloadFromUrl(
        info: UpdateInfo,
        url: String,
    ) {
        var (existing, meta) = loadResumeState(info, url)
        val expectedSize = info.downloadSize
        if (existing > 0 && expectedSize > 0 && existing == expectedSize) {
            finalizePart(info, existing, expectedSize)
            emit(ApkDownloadProgress(existing, expectedSize, 100))
            return
        }

        var restarted = false
        while (true) {
            val requestBuilder = Request.Builder()
                .url(url)
                .header("User-Agent", "ClawSeed/${BuildConfig.VERSION_NAME}")
            if (existing > 0) {
                requestBuilder.header("Range", "bytes=$existing-")
                meta?.validator?.let { requestBuilder.header("If-Range", it) }
            }

            val response = client.newCall(requestBuilder.build()).execute()
            val code = response.code
            val body = response.body

            when (code) {
                206 -> {
                    val range = parseContentRange(response.header("Content-Range"))
                    val staleRange = range == null ||
                        range.start != existing ||
                        (expectedSize > 0 && range.total > 0 && range.total != expectedSize)
                    if (staleRange) {
                        response.close()
                        if (!restarted) {
                            discardPartial(info)
                            existing = 0
                            meta = null
                            restarted = true
                            continue
                        }
                        throw Exception("Unexpected Content-Range from server")
                    }
                    if (body == null) {
                        response.close()
                        throw Exception("Empty response body")
                    }
                    val totalBytes = when {
                        expectedSize > 0 -> expectedSize
                        range.total > 0 -> range.total
                        else -> body.contentLength().takeIf { it > 0 }?.let { existing + it } ?: 0L
                    }
                    val updatedMeta = PartialMeta(
                        url = url,
                        versionName = info.versionName,
                        totalBytes = totalBytes,
                        etag = response.header("ETag") ?: meta?.etag,
                        lastModified = response.header("Last-Modified") ?: meta?.lastModified,
                    )
                    writeMeta(info, updatedMeta)
                    meta = updatedMeta

                    var downloadedBytes = existing
                    var lastPercent = -1
                    if (totalBytes > 0) {
                        val percent = ((downloadedBytes * 100) / totalBytes).toInt().coerceIn(0, 100)
                        lastPercent = percent
                        emit(ApkDownloadProgress(downloadedBytes, totalBytes, percent))
                    }
                    response.use {
                        body.byteStream().use { input ->
                            FileOutputStream(updatePartFile(updatesDir, info.versionName), true).use { output ->
                                val buffer = ByteArray(BUFFER_SIZE)
                                while (true) {
                                    currentCoroutineContext().ensureActive()
                                    val read = input.read(buffer)
                                    if (read == -1) break
                                    output.write(buffer, 0, read)
                                    downloadedBytes += read
                                    if (totalBytes > 0) {
                                        val percent = ((downloadedBytes * 100) / totalBytes).toInt().coerceIn(0, 100)
                                        if (percent != lastPercent) {
                                            lastPercent = percent
                                            emit(ApkDownloadProgress(downloadedBytes, totalBytes, percent))
                                        }
                                    }
                                }
                            }
                        }
                        if (totalBytes > 0 && downloadedBytes != totalBytes) {
                            throw Exception("Incomplete download: $downloadedBytes / $totalBytes")
                        }
                        finalizePart(info, downloadedBytes, totalBytes)
                        if (lastPercent < 100) {
                            emit(ApkDownloadProgress(downloadedBytes, totalBytes, 100))
                        }
                    }
                    return
                }

                200 -> {
                    if (body == null) {
                        response.close()
                        throw Exception("Empty response body")
                    }
                    // Server ignored Range or the asset changed: restart from zero.
                    val totalBytes = if (expectedSize > 0) expectedSize else body.contentLength().coerceAtLeast(1)
                    val updatedMeta = PartialMeta(
                        url = url,
                        versionName = info.versionName,
                        totalBytes = totalBytes,
                        etag = response.header("ETag"),
                        lastModified = response.header("Last-Modified"),
                    )
                    writeMeta(info, updatedMeta)
                    meta = updatedMeta
                    existing = 0

                    var downloadedBytes = 0L
                    var lastPercent = -1
                    emit(ApkDownloadProgress(0, totalBytes, 0))
                    lastPercent = 0
                    response.use {
                        body.byteStream().use { input ->
                            FileOutputStream(updatePartFile(updatesDir, info.versionName), false).use { output ->
                                val buffer = ByteArray(BUFFER_SIZE)
                                while (true) {
                                    currentCoroutineContext().ensureActive()
                                    val read = input.read(buffer)
                                    if (read == -1) break
                                    output.write(buffer, 0, read)
                                    downloadedBytes += read
                                    val percent = ((downloadedBytes * 100) / totalBytes).toInt().coerceIn(0, 100)
                                    if (percent != lastPercent) {
                                        lastPercent = percent
                                        emit(ApkDownloadProgress(downloadedBytes, totalBytes, percent))
                                    }
                                }
                            }
                        }
                        if (expectedSize > 0 && downloadedBytes != expectedSize) {
                            throw Exception("Incomplete download: $downloadedBytes / $expectedSize")
                        }
                        finalizePart(info, downloadedBytes, totalBytes)
                        if (lastPercent < 100) {
                            emit(ApkDownloadProgress(downloadedBytes, totalBytes, 100))
                        }
                    }
                    return
                }

                416 -> {
                    response.close()
                    if (expectedSize > 0 && existing == expectedSize) {
                        finalizePart(info, existing, expectedSize)
                        emit(ApkDownloadProgress(existing, expectedSize, 100))
                        return
                    }
                    if (!restarted) {
                        discardPartial(info)
                        existing = 0
                        meta = null
                        restarted = true
                        continue
                    }
                    throw Exception("Download failed: HTTP 416")
                }

                else -> {
                    val codeCopy = code
                    response.close()
                    throw Exception("Download failed: HTTP $codeCopy")
                }
            }
        }
    }

    private fun loadResumeState(
        info: UpdateInfo,
        url: String,
        deleteInvalid: Boolean = true,
    ): Pair<Long, PartialMeta?> {
        val partFile = updatePartFile(updatesDir, info.versionName)
        val metaFile = updateMetaFile(updatesDir, info.versionName)
        if (!partFile.exists()) {
            metaFile.delete()
            return 0L to null
        }
        val size = partFile.length()
        val meta = readMeta(metaFile)
        val valid = size > 0 &&
            meta != null &&
            meta.url == url &&
            meta.versionName == info.versionName &&
            (meta.totalBytes <= 0 || info.downloadSize <= 0 || meta.totalBytes == info.downloadSize) &&
            (info.downloadSize <= 0 || size <= info.downloadSize)
        if (!valid) {
            if (deleteInvalid) {
                partFile.delete()
                metaFile.delete()
            }
            return 0L to null
        }
        return size to meta
    }

    private fun readMeta(file: File): PartialMeta? {
        if (!file.exists()) return null
        return runCatching {
            val props = Properties()
            file.inputStream().use { props.load(it) }
            val url = props.getProperty("url") ?: return null
            val versionName = props.getProperty("versionName") ?: return null
            val totalBytes = props.getProperty("totalBytes")?.toLongOrNull() ?: 0L
            PartialMeta(
                url = url,
                versionName = versionName,
                totalBytes = totalBytes,
                etag = props.getProperty("etag")?.takeIf { it.isNotEmpty() },
                lastModified = props.getProperty("lastModified")?.takeIf { it.isNotEmpty() },
            )
        }.getOrNull()
    }

    private fun writeMeta(info: UpdateInfo, meta: PartialMeta) {
        runCatching {
            val props = Properties()
            props.setProperty("url", meta.url)
            props.setProperty("versionName", meta.versionName)
            props.setProperty("totalBytes", meta.totalBytes.toString())
            meta.etag?.let { props.setProperty("etag", it) }
            meta.lastModified?.let { props.setProperty("lastModified", it) }
            updateMetaFile(updatesDir, info.versionName).outputStream().use { props.store(it, null) }
        }
    }

    private fun discardPartial(info: UpdateInfo) {
        updatePartFile(updatesDir, info.versionName).delete()
        updateMetaFile(updatesDir, info.versionName).delete()
    }

    private fun cleanupStaleFiles(info: UpdateInfo) {
        val keep = setOf(
            updateApkFile(updatesDir, info.versionName).name,
            updatePartFile(updatesDir, info.versionName).name,
            updateMetaFile(updatesDir, info.versionName).name,
        )
        updatesDir.listFiles()?.forEach { file ->
            val name = file.name
            if (name == LEGACY_TARGET_NAME) {
                file.delete()
                return@forEach
            }
            val isManaged = name.startsWith("update-") && (
                name.endsWith(".apk") ||
                    name.endsWith(".apk.part") ||
                    name.endsWith(".apk.part.meta")
                )
            if (isManaged && name !in keep) file.delete()
        }
    }

    private fun finalizePart(info: UpdateInfo, downloadedBytes: Long, totalBytes: Long) {
        if (totalBytes > 0 && downloadedBytes != totalBytes) {
            throw Exception("Incomplete download: $downloadedBytes / $totalBytes")
        }
        val partFile = updatePartFile(updatesDir, info.versionName)
        if (partFile.length() != downloadedBytes) {
            throw Exception("Incomplete download: ${partFile.length()} / $downloadedBytes")
        }
        val target = targetFile(info)
        if (target.exists()) target.delete()
        if (!partFile.renameTo(target)) {
            target.delete()
            if (!partFile.renameTo(target)) {
                throw Exception("Failed to finalize downloaded APK")
            }
        }
        updateMetaFile(updatesDir, info.versionName).delete()
    }

    /**
     * Get the downloaded APK file for [info] if it exists.
     */
    fun getDownloadedApk(info: UpdateInfo): File? {
        val file = targetFile(info)
        return if (file.exists() && file.length() > 0) file else null
    }

    /** Only reuse a complete APK for this app and the selected release. */
    suspend fun getVerifiedApk(info: UpdateInfo): File? = withContext(Dispatchers.IO) {
        val ctx = context ?: return@withContext null
        val file = getDownloadedApk(info) ?: return@withContext null
        if (info.downloadSize > 0 && file.length() != info.downloadSize) return@withContext null
        @Suppress("DEPRECATION")
        val archive = runCatching { ctx.packageManager.getPackageArchiveInfo(file.absolutePath, 0) }.getOrNull()
            ?: return@withContext null
        @Suppress("DEPRECATION")
        val code = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) archive.longVersionCode else archive.versionCode.toLong()
        file.takeIf { matchesUpdateApk(archive.packageName, archive.versionName, code, ctx.packageName, info.versionName, BuildConfig.VERSION_CODE.toLong()) }
    }

    /**
     * Remove any previously downloaded APK files.
     */
    fun cleanup() {
        ensureUpdateDir().listFiles()?.forEach { it.delete() }
    }
}

internal fun matchesUpdateApk(packageName: String?, versionName: String?, versionCode: Long, expectedPackage: String, expectedVersion: String, installedVersionCode: Long): Boolean =
    packageName == expectedPackage && versionName == expectedVersion && versionCode > installedVersionCode
