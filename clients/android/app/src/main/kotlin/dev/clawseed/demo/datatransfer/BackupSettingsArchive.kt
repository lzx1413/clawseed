package dev.clawseed.demo.datatransfer

import java.io.File
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

@Serializable
internal data class BackupSettingsArchive(
    val webDav: WebDavSettings,
    val autoBackup: WebDavAutoBackupSettings,
) {
    fun write(output: ZipOutputStream) {
        output.putNextEntry(ZipEntry(PATH))
        output.write(json.encodeToString(serializer(), this).toByteArray())
        output.closeEntry()
    }

    fun restoredPlan(grantedDirectories: Collection<String>, currentDirectory: String?): WebDavAutoBackupSettings {
        val directory = listOfNotNull(autoBackup.localDirectoryUri, currentDirectory)
            .firstOrNull { it in grantedDirectories }
        return autoBackup.copy(localDirectoryUri = directory).normalized()
    }

    companion object {
        private const val PATH = "config/backup_settings.json"
        private val json = Json { encodeDefaults = true; ignoreUnknownKeys = true }

        fun read(directory: File): BackupSettingsArchive? {
            val file = File(directory, PATH)
            return if (file.exists()) json.decodeFromString(serializer(), file.readText()) else null
        }
    }
}
