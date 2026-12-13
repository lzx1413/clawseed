package dev.clawseed.demo.datatransfer

import java.io.File
import java.nio.file.Files
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

/**
 * Workspace files archive: the per-persona directories under the anchor's
 * `personas/` plus custom workspace directories registered inside the anchor.
 *
 * Absolute paths never enter the archive. Persona directories are addressed
 * by their deterministic content-addressed name and custom directories by
 * their path relative to the anchor, so archives restore onto a fresh install
 * with a different anchor path. Registrations themselves are not copied: the
 * gateway re-registers persona workspaces at startup from the persona
 * config, so restoring the files is sufficient. Workspaces registered
 * outside the anchor are recorded in the manifest and reported as skipped at
 * restore time; their files are never read into the archive.
 */
internal class WorkspaceArchive(
    private val anchor: File,
    /** `gateway/workspaces.json` of the running gateway; may be missing. */
    private val registry: File,
) {
    /** A custom workspace directory present in the archive: [path] is the
     *  absolute directory under the restore anchor, [title] the saved title. */
    data class Custom(val path: File, val title: String?)

    data class Restored(
        val written: Int,
        val skipped: Int,
        val outside: List<String>,
        /** Custom workspaces to re-register with the gateway after restore. */
        val custom: List<Custom> = emptyList(),
    )

    private val json = kotlinx.serialization.json.Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    @kotlinx.serialization.Serializable
    private data class ManifestEntry(
        /** Zip directory under `workspaces/` holding this workspace's files. */
        val source: String,
        /** Path relative to the anchor (validated on restore). */
        val dir: String,
        val title: String? = null,
    )

    @kotlinx.serialization.Serializable
    private data class Manifest(
        val workspaces: List<ManifestEntry> = emptyList(),
        /** Titles of registered workspaces outside the anchor: no files. */
        val outside: List<OutsideEntry> = emptyList(),
    )

    @kotlinx.serialization.Serializable
    private data class OutsideEntry(val title: String, val path: String)

    @kotlinx.serialization.Serializable
    private data class RegistryFile(
        val version: Int = 0,
        val workspaces: List<RegistryWorkspace> = emptyList(),
    )

    @kotlinx.serialization.Serializable
    private data class RegistryWorkspace(
        val id: String = "",
        val path: String = "",
        val title: String = "",
    )

    fun export(zip: ZipOutputStream) {
        val personaDirs = personasDir().listFiles()
            ?.filter { it.isDirectory && !Files.isSymbolicLink(it.toPath()) }
            ?.sortedBy { it.name }
            .orEmpty()
        val custom = registeredWorkspaces().mapNotNull { ws ->
            val canonical = runCatching { ws.file.canonicalFile }.getOrNull() ?: return@mapNotNull null
            if (!canonical.toPath().startsWith(anchor.canonicalFile.toPath())) return@mapNotNull null
            if (canonical == anchor.canonicalFile) return@mapNotNull null
            if (canonical.toPath().startsWith(personasDir().canonicalFile.toPath())) return@mapNotNull null
            ws to canonical
        }
        val outside = registeredWorkspaces()
            .mapNotNull { ws ->
                val canonical = runCatching { ws.file.canonicalFile }.getOrNull() ?: return@mapNotNull null
                if (canonical.toPath().startsWith(anchor.canonicalFile.toPath())) return@mapNotNull null
                OutsideEntry(ws.title.ifBlank { ws.file.name }, ws.file.path)
            }

        val workspaces = buildList {
            for (dir in personaDirs) {
                val relative = "personas/${dir.name}"
                addDirectory(zip, dir, "workspaces/$relative")
                add(ManifestEntry(source = relative, dir = relative))
            }
            for ((ws, canonical) in custom) {
                val relative = canonical.relativeTo(anchor.canonicalFile).invariantSeparatorsPath
                addDirectory(zip, canonical, "workspaces/custom/$relative")
                add(ManifestEntry(source = "custom/$relative", dir = relative, title = ws.title))
            }
        }
        zip.putNextEntry(ZipEntry("workspaces/manifest.json"))
        zip.write(json.encodeToString(Manifest.serializer(), Manifest(workspaces, outside)).toByteArray())
        zip.closeEntry()
    }

    fun restore(root: File, replace: Boolean): Restored {
        val manifestFile = root.resolve("manifest.json")
        val manifest = if (manifestFile.isFile) {
            json.decodeFromString(Manifest.serializer(), manifestFile.readText())
        } else {
            Manifest()
        }
        var written = 0
        var skipped = 0
        val custom = mutableListOf<Custom>()
        for (entry in manifest.workspaces) {
            val safeDir = normalizeRelative(entry.dir)
            val source = root.resolve(normalizeRelative(entry.source))
            val target = anchor.resolve(safeDir)
            require(
                safeDir.isNotEmpty() &&
                    source.canonicalFile.toPath().startsWith(root.canonicalFile.toPath()) &&
                    target.canonicalFile.toPath().startsWith(anchor.canonicalFile.toPath()) &&
                    target != anchor,
            ) { "Invalid workspace path in archive: ${entry.dir}" }
            if (!source.isDirectory) continue
            if (entry.source.startsWith("custom/")) custom.add(Custom(target, entry.title))
            if (replace && target.isDirectory) target.deleteRecursively()
            target.mkdirs()
            for (file in source.walkTopDown()) {
                val destination = File(target, file.relativeTo(source).path)
                if (file.isDirectory) {
                    destination.mkdirs()
                } else if (file.isFile) {
                    if (!replace && destination.exists()) {
                        skipped++
                    } else {
                        destination.parentFile?.mkdirs()
                        file.copyTo(destination, overwrite = true)
                        written++
                    }
                }
            }
        }
        return Restored(
            written = written,
            skipped = skipped,
            outside = manifest.outside.map { it.title },
            custom = custom,
        )
    }

    /** Reject absolute paths, `.`/`..` segments and empty segments. */
    private fun normalizeRelative(path: String): String {
        val segments = path.replace('\\', '/').split('/')
        require(segments.all { it.isNotEmpty() && it != "." && it != ".." }) { "Invalid workspace path: $path" }
        return segments.joinToString("/")
    }

    private fun personasDir(): File = File(anchor, "personas")

    private class Registered(val title: String, val file: File)

    /** Registry entries as absolute directories, best effort: a missing or
     *  unreadable file means no registrations. */
    private fun registeredWorkspaces(): List<Registered> {
        if (!registry.isFile) return emptyList()
        val file = runCatching {
            json.decodeFromString(RegistryFile.serializer(), registry.readText())
        }.getOrElse { return emptyList() }
        return file.workspaces
            .map { Registered(it.title, File(it.path)) }
            .filter { it.file.isAbsolute && it.file.exists() }
    }

    /** Copy a directory tree into the zip, skipping symbolic links. */
    private fun addDirectory(zip: ZipOutputStream, dir: File, prefix: String) {
        for (file in dir.walkTopDown()
            .onEnter { !Files.isSymbolicLink(it.toPath()) }
            .onFail { _, e -> throw e }) {
            if (Files.isSymbolicLink(file.toPath())) continue
            val suffix = file.relativeTo(dir).invariantSeparatorsPath
            val name = if (suffix.isEmpty()) prefix else "$prefix/$suffix"
            if (file.isDirectory) {
                zip.putNextEntry(ZipEntry("$name/"))
            } else if (file.isFile) {
                zip.putNextEntry(ZipEntry(name))
                file.inputStream().use { it.copyTo(zip) }
            } else {
                continue
            }
            zip.closeEntry()
        }
    }
}
