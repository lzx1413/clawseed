package dev.clawseed.demo.ui.chat

import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class SessionMediaPathTest {
    @Test fun workspaceRootsPreferSessionWorkspaceAndKeepAnchorFallback() {
        val temp = Files.createTempDirectory("session-media-roots").toFile()
        try {
            val anchor = File(temp, "workspace").apply { mkdirs() }
            val persona = File(anchor, "personas/coder-1234").apply { mkdirs() }

            assertEquals(listOf(persona, anchor), workspaceRootsFor(persona.path, anchor))
            assertEquals(listOf(anchor), workspaceRootsFor(anchor.path, anchor))
            assertEquals(listOf(anchor), workspaceRootsFor(null, anchor))
            assertEquals(listOf(anchor), workspaceRootsFor("  ", anchor))
        } finally {
            temp.deleteRecursively()
        }
    }

    @Test fun resolvesFilesRelativeToTheBoundSessionWorkspace() {
        val temp = Files.createTempDirectory("session-media-test").toFile()
        try {
            val anchor = File(temp, "workspace").apply { mkdirs() }
            val persona = File(anchor, "personas/coder-1234").apply { mkdirs() }
            val personaOut = File(persona, "out").apply { mkdirs() }
            val chart = File(personaOut, "chart.png").apply { writeText("persona image") }
            // Same relative path exists in the anchor; persona resolution must not pick it.
            File(anchor, "out").apply { mkdirs() }
            File(anchor, "out/chart.png").apply { writeText("default image") }

            assertEquals(chart.canonicalFile, resolveWorkspaceFile(persona, "out/chart.png"))
            assertEquals(
                "persona image",
                resolveWorkspaceFile(persona, "./out/chart.png").readText(),
            )
            assertThrows(IllegalArgumentException::class.java) {
                resolveWorkspaceFile(persona, "only-in-anchor.png")
            }
            assertEquals(
                chart.canonicalFile,
                resolveWorkspaceFileInRoots("out/chart.png", anchor, persona.path),
            )
        } finally {
            temp.deleteRecursively()
        }
    }

    @Test fun fallsBackToTheAnchorWorkspaceForLegacyAnchorRelativePaths() {
        val temp = Files.createTempDirectory("session-media-fallback").toFile()
        try {
            val anchor = File(temp, "workspace").apply { mkdirs() }
            val persona = File(anchor, "personas/豆包-f64660ef").apply { mkdirs() }
            File(anchor, "root.png").apply { writeText("root") }
            File(anchor, "personas/豆包-f64660ef/inner.png").apply { writeText("inner") }

            assertEquals(
                File(anchor, "root.png").canonicalFile,
                resolveWorkspaceFileInRoots("root.png", anchor, persona.path),
            )
            assertEquals(
                File(anchor, "personas/豆包-f64660ef/inner.png").canonicalFile,
                resolveWorkspaceFileInRoots("personas/豆包-f64660ef/inner.png", anchor, persona.path),
            )
            assertEquals(
                File(anchor, "personas/豆包-f64660ef/inner.png").canonicalFile,
                resolveWorkspaceFileInRoots("inner.png", anchor, persona.path),
            )
        } finally {
            temp.deleteRecursively()
        }
    }

    @Test fun rejectsTraversalAndSymlinkEscapes() {
        val temp = Files.createTempDirectory("session-media-escape").toFile()
        try {
            val root = File(temp, "root").apply { mkdirs() }
            val outside = File(temp, "outside.png").apply { writeText("secret") }
            File(root, "inside.png").apply { writeText("ok") }
            Files.createSymbolicLink(File(root, "link.png").toPath(), outside.toPath())

            assertThrows(IllegalArgumentException::class.java) {
                resolveWorkspaceFile(root, "../outside.png")
            }
            assertThrows(IllegalArgumentException::class.java) {
                resolveWorkspaceFile(root, "link.png")
            }
            assertEquals(File(root, "inside.png").canonicalFile, resolveWorkspaceFile(root, "inside.png"))
        } finally {
            temp.deleteRecursively()
        }
    }

    @Test fun keepsTheAnchorGatewayInternalDirectoryClosed() {
        val temp = Files.createTempDirectory("session-media-gateway").toFile()
        try {
            val anchor = File(temp, "workspace").apply { mkdirs() }
            File(anchor, "gateway").apply { mkdirs() }
            File(anchor, "gateway/sessions.db").apply { writeText("internal") }

            assertThrows(IllegalArgumentException::class.java) {
                resolveWorkspaceFile(anchor, "gateway/sessions.db", File(anchor, "gateway"))
            }
            // Only the embedded anchor protects its internal gateway directory;
            // a custom workspace may legitimately contain a gateway/ folder.
            assertEquals(
                File(anchor, "gateway/sessions.db").canonicalFile,
                resolveWorkspaceFile(anchor, "gateway/sessions.db"),
            )
        } finally {
            temp.deleteRecursively()
        }
    }

    @Test fun webDocumentKindIsChosenByFileNameExtension() {
        assertEquals("html", webDocumentKindOf("out/chart.html"))
        assertEquals("html", webDocumentKindOf("index.HTM"))
        assertEquals("svg", webDocumentKindOf("out/图 1.svg"))
        assertEquals(null, webDocumentKindOf("out/chart.png"))
        assertEquals(null, webDocumentKindOf("out"))
    }
}
