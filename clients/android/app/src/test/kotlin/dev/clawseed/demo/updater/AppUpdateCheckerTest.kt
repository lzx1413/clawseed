package dev.clawseed.demo.updater

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AppUpdateCheckerTest {
    private fun asset(version: String, abi: String) = GithubAsset(
        name = "clawseed-$version-$abi.apk",
        size = 1234,
        browser_download_url = "https://example.test/clawseed-$version-$abi.apk",
    )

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
    fun updateInfoRoundTripsThroughStorage() {
        val info = UpdateInfo(
            versionName = "2.6.0",
            versionCode = 20600,
            downloadUrl = "https://example.test/app.apk",
            downloadSize = 42,
            releaseNotes = "notes",
            htmlUrl = "https://example.test/release",
        )
        assertEquals(info, UpdateStorage.decode(UpdateStorage.encode(info)))
        assertNull(UpdateStorage.decode(null))
        assertNull(UpdateStorage.decode("not json"))
        assertNull(UpdateStorage.encode(null))
        assertFalse(isAndroidRelease(GithubRelease(tag_name = "windows-v0.7.6")))
        assertTrue(isAndroidRelease(GithubRelease(tag_name = "v2.6.0")))
    }
}
