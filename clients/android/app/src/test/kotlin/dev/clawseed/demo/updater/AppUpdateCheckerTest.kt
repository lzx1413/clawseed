package dev.clawseed.demo.updater

import kotlinx.coroutines.runBlocking
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AppUpdateCheckerTest {
    private fun asset(version: String, abi: String) = GithubAsset(
        name = "clawseed-$version-$abi.apk",
        size = 1234,
        browser_download_url = "https://example.test/clawseed-$version-$abi.apk",
    )

    private fun manifest(
        version: String,
        notes: String = "notes $version",
        downloadUrl: String = "https://oss.example.test/clawseed/apks/$version/clawseed-$version-arm64-v8a.apk",
        fallbackDownloadUrl: String =
            "https://github.com/lzx1413/clawseed/releases/download/v$version/clawseed-$version-arm64-v8a.apk",
    ): String = """
        {
          "versionName": "$version",
          "versionCode": ${AppUpdateChecker.parseVersionCode(version)},
          "downloadUrl": "$downloadUrl",
          "fallbackDownloadUrl": "$fallbackDownloadUrl",
          "downloadSize": 1234,
          "releaseNotes": "$notes",
          "htmlUrl": "https://github.com/lzx1413/clawseed/releases/tag/v$version"
        }
    """.trimIndent()

    private fun releasesJson(version: String, notes: String = "api notes"): String = """
        [
          {
            "tag_name": "v$version",
            "body": "$notes",
            "html_url": "https://github.com/lzx1413/clawseed/releases/tag/v$version",
            "assets": [
              {
                "name": "clawseed-$version-arm64-v8a.apk",
                "size": 1234,
                "browser_download_url": "https://github.com/lzx1413/clawseed/releases/download/v$version/clawseed-$version-arm64-v8a.apk"
              }
            ]
          }
        ]
    """.trimIndent()

    private fun server(route: (String) -> MockResponse): MockWebServer {
        val server = MockWebServer()
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse =
                route(request.path.orEmpty())
        }
        server.start()
        return server
    }

    private fun checker(
        server: MockWebServer,
        currentVersionName: String = "2.5.1",
        manifestTimeoutMillis: Long = 6_000L,
    ): AppUpdateChecker = AppUpdateChecker(
        currentVersionName = currentVersionName,
        abi = "arm64-v8a",
        client = OkHttpClient(),
        ossUpdateUrl = server.url("/oss-update.json").toString(),
        githubUpdateUrl = server.url("/github-update.json").toString(),
        releasesApiUrl = server.url("/releases").toString(),
        manifestTimeoutMillis = manifestTimeoutMillis,
    )

    private fun MockResponse.json(body: String): MockResponse =
        setHeader("Content-Type", "application/json").setBody(body)

    @Test
    fun versionParsingRejectsNonAndroidReleaseTags() {
        assertEquals(20500, AppUpdateChecker.parseVersionCode("v2.5.0"))
        assertEquals(20510, AppUpdateChecker.parseVersionCode("2.5.10"))
        assertEquals(20500, AppUpdateChecker.parseVersionCode("2.5"))
        assertNull(AppUpdateChecker.parseVersionCode("windows-v0.7.6"))
        assertNull(AppUpdateChecker.parseVersionCode("v2.5.0-beta"))
        assertNull(AppUpdateChecker.parseVersionCode("v"))
    }

    @Test
    fun selectsLatestAndroidReleaseEvenWhenWindowsReleaseIsNewer() {
        val releases = listOf(
            GithubRelease(
                tag_name = "windows-v0.9.0",
                assets = listOf(GithubAsset(name = "ClawSeed-Setup-0.9.0.exe")),
            ),
            GithubRelease(
                tag_name = "v2.7.0",
                draft = true,
                assets = listOf(asset("2.7.0", "arm64-v8a")),
            ),
            GithubRelease(
                tag_name = "v2.6.1",
                prerelease = true,
                assets = listOf(asset("2.6.1", "arm64-v8a")),
            ),
            GithubRelease(
                tag_name = "v2.6.0",
                body = "notes",
                html_url = "https://example.test/release",
                assets = listOf(
                    asset("2.6.0", "x86_64"),
                    asset("2.6.0", "arm64-v8a"),
                ),
            ),
            GithubRelease(
                tag_name = "v2.5.0",
                assets = listOf(asset("2.5.0", "arm64-v8a")),
            ),
        )
        val selected = selectAndroidUpdate(releases, "2.5.0", "arm64-v8a")
        assertEquals("2.6.0", selected?.versionName)
        assertEquals(20600, selected?.versionCode)
        assertEquals("notes", selected?.releaseNotes)
        assertEquals(
            "https://example.test/clawseed-2.6.0-arm64-v8a.apk",
            selected?.downloadUrl,
        )
    }

    @Test
    fun returnsNullWhenUpToDateOrOnlyOtherPlatformReleasesExist() {
        val android = GithubRelease(
            tag_name = "v2.5.0",
            assets = listOf(asset("2.5.0", "arm64-v8a")),
        )
        assertNull(selectAndroidUpdate(listOf(android), "2.5.0", "arm64-v8a"))
        val windowsOnly = listOf(
            GithubRelease(
                tag_name = "windows-v0.9.0",
                assets = listOf(GithubAsset(name = "ClawSeed-Setup-0.9.0.exe")),
            ),
        )
        assertNull(selectAndroidUpdate(windowsOnly, "2.5.0", "arm64-v8a"))
    }

    @Test
    fun throwsWhenNewerAndroidReleaseHasNoApk() {
        val release = GithubRelease(tag_name = "v2.6.0", assets = emptyList())
        val failure = runCatching { selectAndroidUpdate(listOf(release), "2.5.0", "arm64-v8a") }
        assertTrue(failure.isFailure)
    }

    @Test
    fun sameManifestVersionPrefersOss() = runBlocking {
        val ossUrl = "https://oss.example.test/clawseed/apks/2.6.0/clawseed-2.6.0-arm64-v8a.apk"
        val githubManifestUrl = "https://github.example.test/clawseed-2.6.0-arm64-v8a.apk"
        val fallbackUrl =
            "https://github.com/lzx1413/clawseed/releases/download/v2.6.0/clawseed-2.6.0-arm64-v8a.apk"
        server { path ->
            when (path) {
                "/oss-update.json" -> MockResponse().json(
                    manifest("2.6.0", notes = "oss notes", downloadUrl = ossUrl, fallbackDownloadUrl = fallbackUrl),
                )
                "/github-update.json" -> MockResponse().json(
                    manifest("2.6.0", notes = "github notes", downloadUrl = githubManifestUrl),
                )
                else -> MockResponse().setResponseCode(404)
            }
        }.use { server ->
            val selected = checker(server).checkUpdate()
            assertEquals("2.6.0", selected?.versionName)
            assertEquals("oss notes", selected?.releaseNotes)
            assertEquals(ossUrl, selected?.downloadUrl)
            assertEquals(fallbackUrl, selected?.fallbackDownloadUrl)
        }
    }

    @Test
    fun newerGithubManifestWinsOverOlderOssManifest() = runBlocking {
        server { path ->
            when (path) {
                "/oss-update.json" -> MockResponse().json(manifest("2.6.0", notes = "oss"))
                "/github-update.json" -> MockResponse().json(manifest("2.6.1", notes = "github"))
                else -> MockResponse().setResponseCode(404)
            }
        }.use { server ->
            val selected = checker(server).checkUpdate()
            assertEquals("2.6.1", selected?.versionName)
            assertEquals("github", selected?.releaseNotes)
        }
    }

    @Test
    fun newerOssManifestWinsOverOlderGithubManifest() = runBlocking {
        server { path ->
            when (path) {
                "/oss-update.json" -> MockResponse().json(manifest("2.6.2", notes = "oss"))
                "/github-update.json" -> MockResponse().json(manifest("2.6.0", notes = "github"))
                else -> MockResponse().setResponseCode(404)
            }
        }.use { server ->
            val selected = checker(server).checkUpdate()
            assertEquals("2.6.2", selected?.versionName)
            assertEquals("oss", selected?.releaseNotes)
        }
    }

    @Test
    fun onlyGithubManifestUsesGithubFallbackAsPrimaryDownload() = runBlocking {
        val fallbackUrl =
            "https://github.com/lzx1413/clawseed/releases/download/v2.6.0/clawseed-2.6.0-arm64-v8a.apk"
        server { path ->
            when (path) {
                "/oss-update.json" -> MockResponse().setResponseCode(503)
                "/github-update.json" -> MockResponse().json(
                    manifest("2.6.0", notes = "github", fallbackDownloadUrl = fallbackUrl),
                )
                else -> MockResponse().setResponseCode(404)
            }
        }.use { server ->
            val selected = checker(server).checkUpdate()
            assertEquals("2.6.0", selected?.versionName)
            assertEquals(fallbackUrl, selected?.downloadUrl)
            assertEquals(fallbackUrl, selected?.fallbackDownloadUrl)
        }
    }

    @Test
    fun bothManifestsFailingFallsBackToReleasesApi() = runBlocking {
        var releasesCalls = 0
        server { path ->
            when {
                path == "/oss-update.json" -> MockResponse().setResponseCode(500)
                path == "/github-update.json" -> MockResponse().setResponseCode(503)
                path.startsWith("/releases") -> {
                    releasesCalls++
                    MockResponse().json(releasesJson("2.6.0"))
                }
                else -> MockResponse().setResponseCode(404)
            }
        }.use { server ->
            val selected = checker(server).checkUpdate()
            assertEquals("2.6.0", selected?.versionName)
            assertEquals("api notes", selected?.releaseNotes)
            assertEquals(1, releasesCalls)
        }
    }

    @Test
    fun invalidManifestsFallBackWithoutCrashing() = runBlocking {
        val invalidVersion = """
            {
              "versionName": "not-a-version",
              "versionCode": 0,
              "downloadUrl": "https://oss.example.test/app.apk",
              "downloadSize": 10,
              "releaseNotes": "bad",
              "htmlUrl": "https://example.test/release"
            }
        """.trimIndent()
        val insecureDownload = """
            {
              "versionName": "2.6.0",
              "versionCode": 20600,
              "downloadUrl": "http://oss.example.test/app.apk",
              "fallbackDownloadUrl": "https://github.com/lzx1413/clawseed/releases/download/v2.6.0/app.apk",
              "downloadSize": 10,
              "releaseNotes": "bad",
              "htmlUrl": "https://example.test/release"
            }
        """.trimIndent()
        server { path ->
            when {
                path == "/oss-update.json" -> MockResponse().json(invalidVersion)
                path == "/github-update.json" -> MockResponse().json(insecureDownload)
                path.startsWith("/releases") -> MockResponse().json(releasesJson("2.6.0"))
                else -> MockResponse().setResponseCode(404)
            }
        }.use { server ->
            val selected = checker(server).checkUpdate()
            assertEquals("2.6.0", selected?.versionName)
            assertEquals("api notes", selected?.releaseNotes)
        }
    }

    @Test
    fun validManifestForCurrentVersionReturnsNullWithoutReleasesApi() = runBlocking {
        var releasesCalls = 0
        server { path ->
            when {
                path == "/oss-update.json" -> MockResponse().json(manifest("2.5.1"))
                path == "/github-update.json" -> MockResponse().json(manifest("2.5.1"))
                path.startsWith("/releases") -> {
                    releasesCalls++
                    MockResponse().json(releasesJson("2.6.0"))
                }
                else -> MockResponse().setResponseCode(404)
            }
        }.use { server ->
            assertNull(checker(server).checkUpdate())
            assertEquals(0, releasesCalls)
        }
    }

    @Test
    fun updateInfoRoundTripsThroughStorage() {
        val info = UpdateInfo(
            versionName = "2.6.0",
            versionCode = 20600,
            downloadUrl = "https://example.test/app.apk",
            downloadSize = 42,
            releaseNotes = "notes",
            htmlUrl = "https://example.test/release",
            fallbackDownloadUrl = "https://example.test/fallback.apk",
        )
        assertEquals(info, UpdateStorage.decode(UpdateStorage.encode(info)))
        assertNull(UpdateStorage.decode(null))
        assertNull(UpdateStorage.decode("not json"))
        assertNull(UpdateStorage.encode(null))
        assertFalse(isAndroidRelease(GithubRelease(tag_name = "windows-v0.7.6")))
        assertTrue(isAndroidRelease(GithubRelease(tag_name = "v2.6.0")))
    }

    @Test
    fun oldUpdateInfoJsonWithoutFallbackUrlStillDecodes() {
        val oldJson = """
            {
              "versionName": "2.5.1",
              "versionCode": 20501,
              "downloadUrl": "https://example.test/app.apk",
              "downloadSize": 42,
              "releaseNotes": "notes",
              "htmlUrl": "https://example.test/release"
            }
        """.trimIndent()
        val decoded = UpdateStorage.decode(oldJson)
        assertNotNull(decoded)
        assertEquals("2.5.1", decoded?.versionName)
        assertEquals("", decoded?.fallbackDownloadUrl)
    }
}
