package dev.clawseed.demo.datatransfer

import java.io.BufferedInputStream
import java.io.File
import java.io.FileInputStream
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

internal object ArchiveFiles {
    const val CONFIG_PATH = "config/clawseed.toml"

    fun addFileToZip(zipOut: ZipOutputStream, file: File, entryName: String) {
        zipOut.putNextEntry(ZipEntry(entryName))
        BufferedInputStream(FileInputStream(file)).use { input ->
            input.copyTo(zipOut, bufferSize = 8192)
        }
        zipOut.closeEntry()
    }

    fun exportConfig(zip: ZipOutputStream, config: File) {
        if (config.exists()) addFileToZip(zip, config, CONFIG_PATH)
    }

    fun restoreConfig(directory: File, config: File): Boolean {
        val source = File(directory, CONFIG_PATH)
        if (!source.exists()) return false
        source.copyTo(config, overwrite = true)
        return true
    }
}
