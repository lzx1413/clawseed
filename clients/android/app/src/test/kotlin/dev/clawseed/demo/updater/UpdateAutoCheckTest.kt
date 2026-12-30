package dev.clawseed.demo.updater

import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class UpdateAutoCheckTest {
    @Test
    fun checksWhenEnabledAndDue() {
        val minute = 60L * 1000
        assertTrue(UpdateAutoCheck.isCheckDue(true, 0L, 1_000L))
        assertTrue(UpdateAutoCheck.isCheckDue(true, 1_000L, 1_000L + 2 * minute))
        assertFalse(UpdateAutoCheck.isCheckDue(true, 1_000L, 1_000L + minute))
        assertFalse(UpdateAutoCheck.isCheckDue(false, 0L, 1_000L))
    }

    @Test
    fun badgeRequiresNewerUnskippedVersionAndEnabledAutoCheck() {
        assertTrue(UpdateAutoCheck.hasAvailableUpdate(true, "2.4.5", null, "2.4.4"))
        assertTrue(UpdateAutoCheck.hasAvailableUpdate(true, "v2.4.5", "2.4.4", "2.4.4"))
        assertFalse(UpdateAutoCheck.hasAvailableUpdate(false, "2.4.5", null, "2.4.4"))
        assertFalse(UpdateAutoCheck.hasAvailableUpdate(true, "2.4.4", null, "2.4.4"))
        assertFalse(UpdateAutoCheck.hasAvailableUpdate(true, "2.4.3", null, "2.4.4"))
        assertFalse(UpdateAutoCheck.hasAvailableUpdate(true, "2.4.5", "2.4.5", "2.4.4"))
        assertFalse(UpdateAutoCheck.hasAvailableUpdate(true, null, null, "2.4.4"))
        assertFalse(UpdateAutoCheck.hasAvailableUpdate(true, " ", null, "2.4.4"))
        assertFalse(UpdateAutoCheck.hasAvailableUpdate(true, "windows-v0.7.6", null, "2.4.4"))
    }

    @Test
    fun oneSlowManifestDoesNotDelayDualManifestCheck() = runBlocking {
        fun manifest(version: String, notes: String) = """
            {
              "versionName": "$version",
              "versionCode": 20600,
              "downloadUrl": "https://oss.example.test/clawseed-$version-arm64-v8a.apk",
              "fallbackDownloadUrl": "https://github.com/lzx1413/clawseed/releases/download/v$version/clawseed-$version-arm64-v8a.apk",
              "downloadSize": 1234,
              "releaseNotes": "$notes",
              "htmlUrl": "https://github.com/lzx1413/clawseed/releases/tag/v$version"
            }
        """.trimIndent()

        val server = MockWebServer()
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse = when (request.path) {
                "/oss-update.json" -> MockResponse()
                    .setHeader("Content-Type", "application/json")
                    .setBody(manifest("2.6.0", "slow"))
                    .setHeadersDelay(2, TimeUnit.SECONDS)
                "/github-update.json" -> MockResponse()
                    .setHeader("Content-Type", "application/json")
                    .setBody(manifest("2.6.0", "fast"))
                else -> MockResponse().setResponseCode(404)
            }
        }
        server.start()
        server.use {
            val checker = AppUpdateChecker(
                currentVersionName = "2.5.1",
                abi = "arm64-v8a",
                client = OkHttpClient(),
                ossUpdateUrl = it.url("/oss-update.json").toString(),
                githubUpdateUrl = it.url("/github-update.json").toString(),
                releasesApiUrl = it.url("/releases").toString(),
                manifestTimeoutMillis = 250L,
            )
            val started = System.nanoTime()
            val selected = checker.checkUpdate()
            val elapsedMillis = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - started)
            assertEquals("2.6.0", selected?.versionName)
            assertEquals("fast", selected?.releaseNotes)
            assertTrue("checkUpdate took ${elapsedMillis}ms", elapsedMillis < 1_500L)
        }
    }
}
