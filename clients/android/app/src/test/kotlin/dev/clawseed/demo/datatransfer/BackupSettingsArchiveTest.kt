package dev.clawseed.demo.datatransfer

import java.io.File
import java.util.zip.ZipFile
import java.util.zip.ZipOutputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class BackupSettingsArchiveTest {
    @get:Rule val folder = TemporaryFolder()

    private val settings = BackupSettingsArchive(
        WebDavSettings("https://example.test", "archives", "archives/latest.enc", "name",
            "test-login", true, "test-encryption", true),
        WebDavAutoBackupSettings(enabled = true, frequency = WebDavAutoBackupFrequency.WEEKLY,
            destination = AutoBackupDestination.LOCAL_AND_WEBDAV, localDirectoryUri = "content://old",
            wifiOnly = false, retainCount = 13, hour = 19, minute = 38, weeklyDay = 2),
    )

    @Test fun savedConnectionAndScheduleSurviveZipRoundTrip() {
        val archive = folder.newFile()
        ZipOutputStream(archive.outputStream()).use { settings.write(it) }
        ZipFile(archive).use { zip ->
            val entry = zip.getEntry("config/backup_settings.json")
            val extracted = File(folder.root, entry.name)
            extracted.parentFile!!.mkdirs()
            zip.getInputStream(entry).use { input -> extracted.outputStream().use { input.copyTo(it) } }
        }
        assertEquals(settings, BackupSettingsArchive.read(folder.root))
    }

    @Test fun legacyConfigHasNoSettingsToApply() {
        assertNull(BackupSettingsArchive.read(folder.root))
    }

    @Test fun localDestinationRequiresAnExistingGrant() {
        assertNull(settings.restoredPlan(emptyList(), null).localDirectoryUri)
        assertEquals("content://new", settings.restoredPlan(listOf("content://new"), "content://new").localDirectoryUri)
        assertEquals(settings.autoBackup, settings.restoredPlan(listOf("content://old"), null))
    }
}
