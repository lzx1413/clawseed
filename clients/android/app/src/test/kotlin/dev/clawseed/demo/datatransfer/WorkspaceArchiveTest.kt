package dev.clawseed.demo.datatransfer

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.nio.file.Files
import java.util.zip.ZipInputStream
import java.util.zip.ZipOutputStream

class WorkspaceArchiveTest {
    @get:Rule val temp = TemporaryFolder()

    private fun registryJson(vararg entries: Triple<String, File, String>): String {
        val items = entries.joinToString(",") { (id, path, title) ->
            """{"id":"$id","path":"${path.canonicalPath}","title":"$title"}"""
        }
        return """{"version":1,"workspaces":[$items]}"""
    }

    private fun writeRegistry(anchor: File, json: String): File =
        anchor.resolve("gateway/workspaces.json").apply {
            requireNotNull(parentFile).mkdirs()
            writeText(json)
        }

    private fun export(anchor: File, registry: File): File {
        val zip = temp.newFile("workspaces-${System.nanoTime()}.zip")
        ZipOutputStream(zip.outputStream()).use { WorkspaceArchive(anchor, registry).export(it) }
        return zip
    }

    /** Extracts the zip; returns the `workspaces/` root the archive restores from. */
    private fun extract(zip: File, into: File): File {
        ZipInputStream(zip.inputStream()).use { input ->
            while (true) {
                val entry = input.nextEntry ?: break
                val target = into.resolve(entry.name).canonicalFile
                require(
                    target.toPath().startsWith(into.canonicalFile.toPath()) && target != into.canonicalFile,
                ) { "bad entry ${entry.name}" }
                if (entry.isDirectory) {
                    target.mkdirs()
                } else {
                    requireNotNull(target.parentFile).mkdirs()
                    target.outputStream().use { out -> input.copyTo(out) }
                }
            }
        }
        return into.resolve("workspaces")
    }

    private fun zipEntries(zip: File): List<String> = buildList {
        ZipInputStream(zip.inputStream()).use { input ->
            while (true) {
                val entry = input.nextEntry ?: break
                add(entry.name)
            }
        }
    }

    private fun sourceAnchor(): Source {
        val anchor = temp.newFolder("source")
        val persona = anchor.resolve("personas/记忆管理员-12345678").apply { mkdirs() }
        persona.resolve("notes.md").writeText("persona notes")
        val custom = anchor.resolve("projects/demo").apply { mkdirs() }
        custom.resolve("main.txt").writeText("custom data")
        val outside = temp.newFolder("outside")
        outside.resolve("secret.txt").writeText("outside data")
        val registry = writeRegistry(
            anchor,
            registryJson(
                Triple("ws_default", anchor, "Workspace"),
                Triple("ws_custom", custom, "Demo Project"),
                Triple("ws_outside", outside, "Outside"),
            ),
        )
        return Source(anchor, registry, custom, outside)
    }

    private data class Source(val anchor: File, val registry: File, val custom: File, val outside: File)

    @Test
    fun roundTripReanchorsPersonaAndCustomWorkspaces() {
        val source = sourceAnchor()
        // Symlinked entries are never followed into the archive.
        Files.createSymbolicLink(
            source.anchor.resolve("personas/记忆管理员-12345678/link.md").toPath(),
            source.outside.resolve("secret.txt").toPath(),
        )

        val zip = export(source.anchor, source.registry)
        val entries = zipEntries(zip)
        assertTrue(entries.contains("workspaces/personas/记忆管理员-12345678/notes.md"))
        assertTrue(entries.contains("workspaces/custom/projects/demo/main.txt"))
        assertFalse(entries.any { it.endsWith("link.md") })
        assertFalse(entries.any { it.contains("outside/secret.txt") })

        val extracted = extract(zip, temp.newFolder("extracted"))
        val manifest = extracted.resolve("manifest.json").readText()
        assertFalse(manifest.contains(source.anchor.canonicalPath))
        assertTrue(manifest.contains("custom/projects/demo"))

        val dest = temp.newFolder("dest")
        val restored = WorkspaceArchive(dest, temp.newFile("unused.json"))
            .restore(extracted, replace = false)

        assertEquals(
            "persona notes",
            dest.resolve("personas/记忆管理员-12345678/notes.md").readText(),
        )
        assertEquals("custom data", dest.resolve("projects/demo/main.txt").readText())
        assertFalse(dest.resolve("outside/secret.txt").exists())
        assertEquals(listOf("Outside"), restored.outside)
        val custom = restored.custom.single()
        assertEquals("Demo Project", custom.title)
        assertEquals(
            dest.resolve("projects/demo").canonicalPath,
            custom.path.canonicalPath,
        )
        assertEquals(2, restored.written)
    }

    @Test
    fun mergeSkipsExistingFilesAndReplaceOverwritesTheDirectory() {
        val source = sourceAnchor()
        val extracted = extract(export(source.anchor, source.registry), temp.newFolder("extracted"))
        val dest = temp.newFolder("dest")
        val personaDir = dest.resolve("personas/记忆管理员-12345678").apply { mkdirs() }
        personaDir.resolve("notes.md").writeText("local")
        personaDir.resolve("obsolete.txt").writeText("old")

        val archive = WorkspaceArchive(dest, temp.newFile("unused.json"))
        val merged = archive.restore(extracted, replace = false)
        assertEquals("local", personaDir.resolve("notes.md").readText())
        assertTrue(personaDir.resolve("obsolete.txt").exists())
        assertTrue(merged.skipped >= 1)

        archive.restore(extracted, replace = true)
        assertEquals("persona notes", personaDir.resolve("notes.md").readText())
        assertFalse(personaDir.resolve("obsolete.txt").exists())
        assertEquals("custom data", dest.resolve("projects/demo/main.txt").readText())
    }

    @Test
    fun restoreRejectsManifestPathsEscapingTheAnchor() {
        val anchor = temp.newFolder("anchor")

        val unusedRegistry = temp.newFile("unused.json")

        val relativeEscape = temp.newFolder("relative")
        relativeEscape.resolve("manifest.json").writeText(
            """{"workspaces":[{"source":"custom/ok","dir":"../escape"}]}""",
        )
        relativeEscape.resolve("custom/ok").mkdirs()
        assertThrows(IllegalArgumentException::class.java) {
            WorkspaceArchive(anchor, unusedRegistry).restore(relativeEscape, false)
        }

        val absoluteEscape = temp.newFolder("absolute")
        absoluteEscape.resolve("manifest.json").writeText(
            """{"workspaces":[{"source":"custom/ok","dir":"/tmp/elsewhere"}]}""",
        )
        absoluteEscape.resolve("custom/ok").mkdirs()
        assertThrows(IllegalArgumentException::class.java) {
            WorkspaceArchive(anchor, unusedRegistry).restore(absoluteEscape, false)
        }
    }
}
