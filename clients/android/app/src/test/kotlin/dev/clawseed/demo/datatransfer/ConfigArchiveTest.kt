package dev.clawseed.demo.datatransfer

import java.io.File
import java.util.zip.ZipFile
import java.util.zip.ZipOutputStream
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ConfigArchiveTest {
    @get:Rule val folder = TemporaryFolder()

    @Test
    fun configRetainsApiKeysThroughExportAndRestore() {
        val original = "api_key = \"test-key\"\r\n[reliability]\r\napi_keys = [\"fallback-key\"]\r\n".toByteArray()
        val config = folder.newFile("clawseed.toml").apply { writeBytes(original) }
        val archive = folder.newFile("backup.zip")
        ZipOutputStream(archive.outputStream()).use { ArchiveFiles.exportConfig(it, config) }
        val directory = folder.newFolder("import")
        ZipFile(archive).use { zip ->
            val entry = zip.getEntry("config/clawseed.toml")
            val extracted = File(directory, entry.name)
            extracted.parentFile!!.mkdirs()
            zip.getInputStream(entry).use { input -> extracted.outputStream().use { input.copyTo(it) } }
        }
        config.writeText("")
        assertTrue(ArchiveFiles.restoreConfig(directory, config))
        assertArrayEquals(original, config.readBytes())
    }
}
