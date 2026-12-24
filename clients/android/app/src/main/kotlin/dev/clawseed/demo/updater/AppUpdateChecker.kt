package dev.clawseed.demo.updater

import android.content.Context
import android.os.Build
import dev.clawseed.demo.BuildConfig
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import okhttp3.OkHttpClient
import okhttp3.Request
import java.util.concurrent.TimeUnit

/**
 * Information about an available app update from GitHub Release.
 */
@Serializable
data class UpdateInfo(
    val versionName: String,
    val versionCode: Int,
    val downloadUrl: String,
    val downloadSize: Long,
    val releaseNotes: String,
    val htmlUrl: String,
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
 * Checks GitHub Releases for a newer version of the app.
 *
 * APK naming convention: `clawseed-{version}-{abi}.apk`
 * where {abi} is arm64-v8a, x86_64, or armeabi-v7a.
 */
class AppUpdateChecker(private val context: Context) {

    companion object {
        private const val RELEASES_API_URL =
            "https://api.github.com/repos/lzx1413/clawseed/releases"
        private const val PAGE_SIZE = 100
        private const val MAX_PAGES = 5
        internal const val APK_PREFIX = "clawseed-"
        internal const val APK_SUFFIX = ".apk"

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

    private val client = OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS)
        .readTimeout(15, TimeUnit.SECONDS)
        .build()

    /**
     * Check GitHub for a newer release.
     *
     * @return [UpdateInfo] if a newer version is available, null if already up-to-date.
     * @throws Exception on network errors or API failures.
     */
    private fun fetchReleases(page: Int): List<GithubRelease> {
        val request = Request.Builder()
            .url("$RELEASES_API_URL?per_page=$PAGE_SIZE&page=$page")
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "ClawSeed/${BuildConfig.VERSION_NAME}")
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

    suspend fun checkUpdate(): UpdateInfo? = withContext(Dispatchers.IO) {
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
        selectAndroidUpdate(releases, BuildConfig.VERSION_NAME, preferredAbi())
    }
}
