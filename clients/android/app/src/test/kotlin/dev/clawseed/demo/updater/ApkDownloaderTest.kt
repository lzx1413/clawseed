package dev.clawseed.demo.updater

import java.io.File
import java.nio.file.Files
import java.util.Properties
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.runBlocking
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okio.Buffer
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

class ApkDownloaderTest {
    private lateinit var dir: File
    private lateinit var downloader: ApkDownloader

    @Before
    fun setUp() {
        dir = Files.createTempDirectory("clawseed-updater-test-").toFile()
        downloader = ApkDownloader(dir)
    }

    @After
    fun tearDown() {
        dir.deleteRecursively()
    }

    private fun updateInfo(
        url: String,
        size: Long,
        version: String = "2.5.0",
        fallbackUrl: String = "",
    ) = UpdateInfo(
        versionName = version,
        versionCode = 250,
        downloadUrl = url,
        downloadSize = size,
        releaseNotes = "",
        htmlUrl = "",
        fallbackDownloadUrl = fallbackUrl,
    )

    private fun bodyResponse(bytes: ByteArray, offset: Int = 0, length: Int = bytes.size - offset): MockResponse =
        MockResponse().setBody(Buffer().write(bytes, offset, length))

    private suspend fun makePartial(server: MockWebServer, info: UpdateInfo, full: ByteArray, half: Int) {
        server.enqueue(
            MockResponse()
                .setResponseCode(200)
                .setHeader("ETag", "\"v1\"")
                .setBody(Buffer().write(full, 0, half))
        )
        val result = runCatching { downloader.download(info).toList() }
        assertTrue(result.isFailure)
        assertFalse(updateApkFile(dir, "2.5.0").exists())
        assertTrue(updatePartFile(dir, info.versionName).exists())
        assertTrue(updateMetaFile(dir, info.versionName).exists())
        server.takeRequest()
    }

    @Test
    fun downloadsFullApkOnFreshRequest() = runBlocking {
        MockWebServer().use { server ->
            val data = ByteArray(1024) { (it % 251).toByte() }
            server.enqueue(bodyResponse(data).setHeader("ETag", "\"v1\""))
            val info = updateInfo(server.url("/app.apk").toString(), data.size.toLong())

            val progress = downloader.download(info).toList()

            assertEquals(100, progress.last().percent)
            assertArrayEquals(data, updateApkFile(dir, "2.5.0").readBytes())
            assertFalse(updatePartFile(dir, info.versionName).exists())
            assertFalse(updateMetaFile(dir, info.versionName).exists())
            assertNull(server.takeRequest().getHeader("Range"))
        }
    }

    @Test
    fun resumesInterruptedDownloadWithRangeAndIfRange() = runBlocking {
        MockWebServer().use { server ->
            val full = ByteArray(2048) { (it % 251).toByte() }
            val half = full.size / 2
            val info = updateInfo(server.url("/app.apk").toString(), full.size.toLong())
            makePartial(server, info, full, half)

            val resume = downloader.resumeProgress(info)
            assertEquals(half.toLong(), resume?.downloadedBytes)
            assertEquals(50, resume?.percent)

            server.enqueue(
                MockResponse()
                    .setResponseCode(206)
                    .setHeader("ETag", "\"v1\"")
                    .setHeader("Content-Range", "bytes $half-${full.size - 1}/${full.size}")
                    .setBody(Buffer().write(full, half, full.size - half))
            )

            val progress = downloader.download(info).toList()

            assertEquals(100, progress.last().percent)
            assertArrayEquals(full, updateApkFile(dir, "2.5.0").readBytes())
            val resumedRequest = server.takeRequest()
            assertEquals("bytes=$half-", resumedRequest.getHeader("Range"))
            assertEquals("\"v1\"", resumedRequest.getHeader("If-Range"))
            assertFalse(updatePartFile(dir, info.versionName).exists())
            assertFalse(updateMetaFile(dir, info.versionName).exists())
        }
    }

    @Test
    fun fullResponseDuringResumeRestartsFromZero() = runBlocking {
        MockWebServer().use { server ->
            val full = ByteArray(2000) { (it % 251).toByte() }
            val half = full.size / 2
            val info = updateInfo(server.url("/app.apk").toString(), full.size.toLong())
            makePartial(server, info, full, half)

            server.enqueue(bodyResponse(full).setHeader("ETag", "\"v2\""))
            val progress = downloader.download(info).toList()

            assertEquals(100, progress.last().percent)
            assertArrayEquals(full, updateApkFile(dir, "2.5.0").readBytes())
            assertEquals("bytes=$half-", server.takeRequest().getHeader("Range"))
        }
    }

    @Test
    fun discardsPartialWhenMetadataDoesNotMatch() = runBlocking {
        MockWebServer().use { server ->
            val full = ByteArray(1200) { (it % 251).toByte() }
            val half = full.size / 2
            val firstInfo = updateInfo(server.url("/old.apk").toString(), full.size.toLong())
            makePartial(server, firstInfo, full, half)
            assertTrue(updatePartFile(dir, firstInfo.versionName).exists())

            val newInfo = updateInfo(server.url("/new.apk").toString(), full.size.toLong())
            server.enqueue(bodyResponse(full).setHeader("ETag", "\"v2\""))
            val progress = downloader.download(newInfo).toList()

            assertEquals(100, progress.last().percent)
            assertArrayEquals(full, updateApkFile(dir, "2.5.0").readBytes())
            val request = server.takeRequest()
            assertNull(request.getHeader("Range"))
            assertNull(request.getHeader("If-Range"))
        }
    }

    @Test
    fun restartsOnceWhenServerRespondsRangeNotSatisfiable() = runBlocking {
        MockWebServer().use { server ->
            val full = ByteArray(1500) { (it % 251).toByte() }
            val half = full.size / 2
            val info = updateInfo(server.url("/app.apk").toString(), full.size.toLong())
            makePartial(server, info, full, half)

            server.enqueue(MockResponse().setResponseCode(416))
            server.enqueue(bodyResponse(full).setHeader("ETag", "\"v2\""))

            val progress = downloader.download(info).toList()

            assertEquals(100, progress.last().percent)
            assertArrayEquals(full, updateApkFile(dir, "2.5.0").readBytes())
            val firstRequest = server.takeRequest()
            val secondRequest = server.takeRequest()
            assertEquals("bytes=$half-", firstRequest.getHeader("Range"))
            assertNull(secondRequest.getHeader("Range"))
        }
    }

    @Test
    fun completesWithoutRequestWhenPartialAlreadyHasFullSize() = runBlocking {
        MockWebServer().use { server ->
            val full = ByteArray(900) { (it % 251).toByte() }
            val info = updateInfo(server.url("/app.apk").toString(), full.size.toLong())
            updatePartFile(dir, info.versionName).writeBytes(full)
            val props = Properties().apply {
                setProperty("url", info.downloadUrl)
                setProperty("versionName", info.versionName)
                setProperty("totalBytes", full.size.toString())
            }
            updateMetaFile(dir, info.versionName).outputStream().use { props.store(it, null) }

            val progress = downloader.download(info).toList()

            assertEquals(100, progress.last().percent)
            assertArrayEquals(full, updateApkFile(dir, "2.5.0").readBytes())
            assertEquals(0, server.requestCount)
            assertFalse(updatePartFile(dir, info.versionName).exists())
            assertFalse(updateMetaFile(dir, info.versionName).exists())
        }
    }

    @Test
    fun fallsBackToMirrorWhenPrimaryFails() = runBlocking {
        MockWebServer().use { server ->
            val data = ByteArray(1024) { (it % 251).toByte() }
            val primary = server.url("/oss.apk").toString()
            val mirror = server.url("/github.apk").toString()
            server.enqueue(MockResponse().setResponseCode(500))
            server.enqueue(bodyResponse(data).setHeader("ETag", "\"gh\""))
            val info = updateInfo(primary, data.size.toLong(), fallbackUrl = mirror)

            val progress = downloader.download(info).toList()

            assertEquals(100, progress.last().percent)
            assertArrayEquals(data, updateApkFile(dir, "2.5.0").readBytes())
            val first = server.takeRequest()
            assertEquals("/oss.apk", first.path)
            assertNull(first.getHeader("Range"))
            val second = server.takeRequest()
            assertEquals("/github.apk", second.path)
            assertNull(second.getHeader("Range"))
        }
    }

    @Test
    fun switchingSourceAfterPartialDownloadDoesNotReuseOldPart() = runBlocking {
        MockWebServer().use { server ->
            val full = ByteArray(2048) { (it % 251).toByte() }
            val half = full.size / 2
            val primary = server.url("/oss.apk").toString()
            val mirror = server.url("/github.apk").toString()
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setHeader("ETag", "\"oss\"")
                    .setBody(Buffer().write(full, 0, half)),
            )
            server.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setHeader("ETag", "\"github\"")
                    .setBody(Buffer().write(full)),
            )
            val info = updateInfo(primary, full.size.toLong(), fallbackUrl = mirror)

            val progress = downloader.download(info).toList()

            assertEquals(100, progress.last().percent)
            assertArrayEquals(full, updateApkFile(dir, "2.5.0").readBytes())
            assertEquals("/oss.apk", server.takeRequest().path)
            val fallbackRequest = server.takeRequest()
            assertEquals("/github.apk", fallbackRequest.path)
            assertNull(fallbackRequest.getHeader("Range"))
            assertNull(fallbackRequest.getHeader("If-Range"))
            assertFalse(updatePartFile(dir, info.versionName).exists())
            assertFalse(updateMetaFile(dir, info.versionName).exists())
        }
    }

    @Test
    fun allSourcesFailingThrowsReadableError() = runBlocking {
        MockWebServer().use { server ->
            val primary = server.url("/oss.apk").toString()
            val mirror = server.url("/github.apk").toString()
            server.enqueue(MockResponse().setResponseCode(404))
            server.enqueue(MockResponse().setResponseCode(503))
            val info = updateInfo(primary, 1000, fallbackUrl = mirror)

            val failure = runCatching { downloader.download(info).toList() }

            assertTrue(failure.isFailure)
            val message = failure.exceptionOrNull()?.message.orEmpty()
            assertTrue(message, message.contains("Download failed from all sources"))
            assertTrue(message, message.contains("HTTP 404"))
            assertTrue(message, message.contains("HTTP 503"))
            assertTrue(message, message.contains("/oss.apk"))
            assertTrue(message, message.contains("/github.apk"))
        }
    }

    @Test
    fun ignoresAndCleansHistoricalApkFiles() = runBlocking {
        MockWebServer().use { server ->
            val data = ByteArray(1000) { (it % 251).toByte() }
            val legacy = File(dir, "update.apk").apply { writeBytes(byteArrayOf(1, 2, 3)) }
            val historical = updateApkFile(dir, "1.0.0").apply { writeBytes(byteArrayOf(4, 5, 6)) }
            val historicalPart = updatePartFile(dir, "1.0.0").apply { writeBytes(byteArrayOf(7, 8)) }
            val info = updateInfo(server.url("/app.apk").toString(), data.size.toLong())
            server.enqueue(bodyResponse(data).setHeader("ETag", "\"v1\""))

            val progress = downloader.download(info).toList()

            assertEquals(100, progress.last().percent)
            assertArrayEquals(data, updateApkFile(dir, info.versionName).readBytes())
            assertFalse(legacy.exists())
            assertFalse(historical.exists())
            assertFalse(historicalPart.exists())
        }
    }
}
