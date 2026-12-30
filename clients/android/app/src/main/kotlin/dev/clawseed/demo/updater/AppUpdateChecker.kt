package dev.clawseed.demo.updater

import android.content.Context
import android.os.Build
import dev.clawseed.demo.BuildConfig
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import java.util.concurrent.TimeUnit

/**
 * Information about an available app update, published to OSS and mirrored by
 * a GitHub Release asset.
 */
@Serializable
data class UpdateInfo(
    val versionName: String,
    val versionCode: Int,
    val downloadUrl: String,
    val downloadSize: Long,
    val releaseNotes: String,
    val htmlUrl: String,
    val fallbackDownloadUrl: String = "",
)

@Serializable
internal data class GithubRelease(
    val tag_name: String = "",
    val body: String = "",
    val html_url: String = "",
    val assets: List<GithubAsset> = emptyList(),
    val draft: Boolean = false,
    val prerelease: Boolean = false,
)

@Serializable
internal data class GithubAsset(
    val name: String = "",
    val size: Long = 0,
    val browser_download_url: String = "",
)

internal fun isAndroidRelease(release: GithubRelease): Boolean =
    !release.draft && !release.prerelease && AppUpdateChecker.parseVersionCode(release.tag_name) != null

internal fun selectAndroidUpdate(
    releases: List<GithubRelease>,
    currentVersionName: String,
    abi: String,
): UpdateInfo? {
    val currentVersionCode = AppUpdateChecker.parseVersionCode(currentVersionName)
        ?: throw Exception("Cannot parse current version: $currentVersionName")
    val latest = releases
        .filter(::isAndroidRelease)
        .maxByOrNull { AppUpdateChecker.parseVersionCode(it.tag_name) ?: 0 }
        ?: return null
    val remoteVersionCode = AppUpdateChecker.parseVersionCode(latest.tag_name) ?: return null
    if (remoteVersionCode <= currentVersionCode) return null

    val versionName = AppUpdateChecker.parseVersionName(latest.tag_name)
    val expectedName = "${AppUpdateChecker.APK_PREFIX}$versionName-$abi${AppUpdateChecker.APK_SUFFIX}"
    val asset = latest.assets.find { it.name == expectedName }
        ?: latest.assets.find { it.name.endsWith("-$abi${AppUpdateChecker.APK_SUFFIX}") }
        ?: latest.assets.find { it.name.endsWith(AppUpdateChecker.APK_SUFFIX) }
        ?: throw Exception("No APK found for ABI $abi in release ${latest.tag_name}")
    return UpdateInfo(
        versionName = versionName,
        versionCode = remoteVersionCode,
        downloadUrl = asset.browser_download_url,
        downloadSize = asset.size,
        releaseNotes = latest.body,
        htmlUrl = latest.html_url,
    )
}

/**
 * Pick between the OSS and GitHub manifests. When both are valid, the higher
 * version wins and OSS wins a tie. If only GitHub is reachable, its fallback
 * URL becomes the primary download URL so a later OSS retry cannot keep the
 * downloader on the failed host.
 */
internal fun selectManifestUpdate(
    oss: UpdateInfo?,
    github: UpdateInfo?,
    currentVersionName: String,
): UpdateInfo? {
    val currentVersionCode = AppUpdateChecker.parseVersionCode(currentVersionName)
        ?: throw Exception("Cannot parse current version: $currentVersionName")
    val validOss = oss?.takeIf { AppUpdateChecker.parseVersionCode(it.versionName) != null }
    val validGithub = github?.takeIf { AppUpdateChecker.parseVersionCode(it.versionName) != null }
    val ossCode = validOss?.let { AppUpdateChecker.parseVersionCode(it.versionName) } ?: -1
    val githubCode = validGithub?.let { AppUpdateChecker.parseVersionCode(it.versionName) } ?: -1
    val useOss = validOss != null && ossCode >= githubCode
    val selected = if (useOss) validOss else validGithub ?: return null
    val selectedCode = if (useOss) ossCode else githubCode
    if (selectedCode <= currentVersionCode) return null
    return if (!useOss && ossCode < 0) {
        selected.copy(
            downloadUrl = selected.fallbackDownloadUrl.ifBlank { selected.downloadUrl },
        )
    } else {
        selected
    }
}

/**
 * Checks the OSS and GitHub update manifests in parallel and falls back to the
 * GitHub Releases API only when neither manifest is usable.
 *
 * APK naming convention: `clawseed-{version}-{abi}.apk`
 * where {abi} is arm64-v8a, x86_64, or armeabi-v7a.
 */
class AppUpdateChecker internal constructor(
    private val currentVersionName: String,
    private val abi: String,
    private val client: OkHttpClient,
    private val ossUpdateUrl: String,
    private val githubUpdateUrl: String,
    private val releasesApiUrl: String,
    manifestTimeoutMillis: Long = MANIFEST_TIMEOUT_MILLIS,
) {
    @Suppress("UNUSED_PARAMETER")
    constructor(context: Context) : this(
        currentVersionName = BuildConfig.VERSION_NAME,
        abi = preferredAbi(),
        client = defaultClient(),
        ossUpdateUrl = OSS_UPDATE_URL,
        githubUpdateUrl = GITHUB_UPDATE_URL,
        releasesApiUrl = RELEASES_API_URL,
    )

    companion object {
        private const val RELEASES_API_URL =
            "https://api.github.com/repos/lzx1413/clawseed/releases"
        private const val OSS_UPDATE_URL =
            "https://dl.clawseed.top/clawseed/update.json"
        private const val GITHUB_UPDATE_URL =
            "https://github.com/lzx1413/clawseed/releases/latest/download/update.json"
        private const val PAGE_SIZE = 100
        private const val MAX_PAGES = 5
        private const val MANIFEST_TIMEOUT_MILLIS = 6_000L
        internal const val APK_PREFIX = "clawseed-"
        internal const val APK_SUFFIX = ".apk"

        private fun defaultClient(): OkHttpClient = OkHttpClient.Builder()
            .connectTimeout(15, TimeUnit.SECONDS)
            .readTimeout(15, TimeUnit.SECONDS)
            .build()

        /** Map Android Build.SUPPORTED_ABIS to our APK ABI suffix. */
        fun preferredAbi(): String {
            val primaryAbi = Build.SUPPORTED_ABIS.firstOrNull() ?: "arm64-v8a"
            return when {
                primaryAbi.startsWith("arm64") -> "arm64-v8a"
                primaryAbi.startsWith("x86_64") -> "x86_64"
                primaryAbi.startsWith("armeabi") -> "armeabi-v7a"
                else -> "arm64-v8a"
            }
        }

        /**
         * Parse version code from a tag like "v1.9" or "1.9".
         * Returns null if the tag cannot be parsed.
         */
        fun parseVersionCode(tag: String): Int? {
            val digits = tag.removePrefix("v").removePrefix("V")
            if (digits.isEmpty()) return null
            val parts = digits.split(".")
            if (parts.size > 3) return null
            if (parts.any { part -> part.isEmpty() || part.any { !it.isDigit() } }) return null
            val major = parts[0].toIntOrNull() ?: return null
            val minor = parts.getOrNull(1)?.toIntOrNull() ?: 0
            val patch = parts.getOrNull(2)?.toIntOrNull() ?: 0
            return major * 10000 + minor * 100 + patch
        }

        /**
         * Parse version name from a tag like "v1.9" or "1.9.3".
         */
        fun parseVersionName(tag: String): String {
            return tag.removePrefix("v").removePrefix("V")
        }
    }

    private val json = Json { ignoreUnknownKeys = true }

    private val manifestClient = client.newBuilder()
        .callTimeout(manifestTimeoutMillis, TimeUnit.MILLISECONDS)
        .build()

    private fun validateHttpsUrl(value: String, field: String): HttpUrl {
        val url = value.toHttpUrlOrNull() ?: throw Exception("Invalid $field in update manifest")
        if (!url.isHttps) throw Exception("$field in update manifest must use HTTPS")
        return url
    }

    private fun validateManifest(info: UpdateInfo) {
        if (parseVersionCode(info.versionName) == null) {
            throw Exception("Invalid versionName in update manifest")
        }
        validateHttpsUrl(info.downloadUrl, "downloadUrl")
        if (info.fallbackDownloadUrl.isNotBlank()) {
            validateHttpsUrl(info.fallbackDownloadUrl, "fallbackDownloadUrl")
        }
    }

    private suspend fun fetchManifest(url: String): UpdateInfo = withContext(Dispatchers.IO) {
        val request = Request.Builder()
            .url(url)
            .header("Accept", "application/json")
            .header("User-Agent", "ClawSeed/$currentVersionName")
            .header("Cache-Control", "no-cache")
            .build()

        manifestClient.newCall(request).execute().use { response ->
            if (!response.isSuccessful) {
                throw Exception("Update manifest returned HTTP ${response.code}")
            }
            val body = response.body?.string() ?: throw Exception("Empty update manifest")
            val info = json.decodeFromString<UpdateInfo>(body)
            validateManifest(info)
            info
        }
    }

    private suspend fun fetchManifestOrNull(url: String): UpdateInfo? = try {
        fetchManifest(url)
    } catch (error: CancellationException) {
        throw error
    } catch (_: Exception) {
        null
    }

    private fun fetchReleases(page: Int): List<GithubRelease> {
        val separator = if ('?' in releasesApiUrl) '&' else '?'
        val request = Request.Builder()
            .url("${releasesApiUrl}${separator}per_page=$PAGE_SIZE&page=$page")
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "ClawSeed/$currentVersionName")
            .build()

        val response = client.newCall(request).execute()
        if (!response.isSuccessful) {
            val code = response.code
            response.close()
            throw Exception("GitHub API returned HTTP $code")
        }
        val body = response.body?.string() ?: throw Exception("Empty response body")
        return json.decodeFromString<List<GithubRelease>>(body)
    }

    private suspend fun fetchGitHubUpdate(): UpdateInfo? = withContext(Dispatchers.IO) {
        var page = 1
        val releases = mutableListOf<GithubRelease>()
        while (page <= MAX_PAGES) {
            val batch = fetchReleases(page)
            releases += batch
            // Releases are newest first. Once a page contains an Android
            // release, later pages only hold older releases.
            if (batch.any(::isAndroidRelease) || batch.size < PAGE_SIZE) break
            page++
        }
        selectAndroidUpdate(releases, currentVersionName, abi)
    }

    /**
     * Check OSS and GitHub for a newer release.
     *
     * @return [UpdateInfo] if a newer version is available, null if already up-to-date.
     * @throws Exception when all remote sources fail.
     */
    suspend fun checkUpdate(): UpdateInfo? = withContext(Dispatchers.IO) {
        val (oss, github) = coroutineScope {
            val ossManifest = async { fetchManifestOrNull(ossUpdateUrl) }
            val githubManifest = async { fetchManifestOrNull(githubUpdateUrl) }
            ossManifest.await() to githubManifest.await()
        }
        if (oss != null || github != null) {
            selectManifestUpdate(oss, github, currentVersionName)
        } else {
            fetchGitHubUpdate()
        }
    }
}
