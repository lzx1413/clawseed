package dev.clawseed.demo.ui.chat.components

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class WebDocumentCardTest {
    @Test
    fun recognizesOnlySupportedFenceLanguages() {
        assertEquals("html", webDocumentKind("html"))
        assertEquals("html", webDocumentKind(" HTM "))
        assertEquals("svg", webDocumentKind("SVG"))
        assertNull(webDocumentKind(null))
        assertNull(webDocumentKind("xml"))
        assertNull(webDocumentKind("mermaid"))
    }

    @Test
    fun completeHtmlGetsCspInjectedIntoItsHead() {
        val html = buildSandboxedHtml(
            "<!doctype html><html><head><title>x</title></head><body><h1>Hi</h1></body></html>",
            dark = false,
        )
        val headIndex = html.indexOf("<head>")
        val cspIndex = html.indexOf("Content-Security-Policy")
        val titleIndex = html.indexOf("<title>")
        assertTrue(cspIndex in (headIndex + 6) until titleIndex)
        assertTrue(html.contains("default-src 'none'"))
        assertTrue(html.contains("#1b1b1b"))
        assertEquals(1, Regex("Content-Security-Policy").findAll(html).count())
    }

    @Test
    fun htmlWithoutHeadGetsOneInsertedAfterHtmlAndFragmentsAreWrapped() {
        val noHead = buildSandboxedHtml("<html lang=\"zh\"><body>你好</body></html>", dark = true)
        assertTrue(noHead.contains("<html lang=\"zh\"><head><meta charset=\"utf-8\">"))
        assertTrue(noHead.contains("#e6e6e6"))
        assertTrue(noHead.contains("<body>你好</body></html>"))

        val fragment = buildSandboxedHtml("<div id=\"chart\"></div>", dark = false)
        assertTrue(fragment.startsWith("<!doctype html><html><head>"))
        assertTrue(fragment.contains("<body><div id=\"chart\"></div></body></html>"))
        assertTrue(fragment.contains("Content-Security-Policy"))
    }

    @Test
    fun svgIsInlinedWithScriptsAndStripsXmlProlog() {
        val svg = "<?xml version=\"1.0\"?>\n<!DOCTYPE svg>\n" +
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><script>move()</script></svg>"
        val wrapped = buildSandboxedSvg(svg, 320, 220, dark = false)
        assertTrue(wrapped.contains("Content-Security-Policy"))
        assertTrue(wrapped.contains("<svg xmlns=\"http://www.w3.org/2000/svg\">"))
        assertTrue(wrapped.contains("<script>move()</script>"))
        assertFalse(wrapped.contains("<?xml"))
        assertFalse(wrapped.contains("<!DOCTYPE svg>"))
        assertFalse(wrapped.contains("data:image/svg+xml"))
    }

    @Test
    fun previewNetworkAllowsOnlyHttpsAndInlineSchemes() {
        assertTrue(isAllowedPreviewUrl("https://cdn.example.com/lib.js"))
        assertTrue(isAllowedPreviewUrl("HTTPS://cdn.example.com/lib.css"))
        assertTrue(isAllowedPreviewUrl("data:image/png;base64,AA=="))
        assertTrue(isAllowedPreviewUrl("blob:https://example.com/1"))
        assertTrue(isAllowedPreviewUrl("about:blank"))
        assertFalse(isAllowedPreviewUrl("http://cdn.example.com/lib.js"))
        assertFalse(isAllowedPreviewUrl("file:///etc/passwd"))
        assertFalse(isAllowedPreviewUrl("content://provider/file"))
        assertFalse(isAllowedPreviewUrl("javascript:alert(1)"))
        assertFalse(isAllowedPreviewUrl("ws://example.com/socket"))
    }

    @Test
    fun cspAllowsHttpsLibrariesButNotHttpOrFrames() {
        val html = buildSandboxedHtml("<canvas id=\"c\"></canvas>", dark = false)
        assertTrue(html.contains("script-src 'unsafe-inline' https:"))
        assertTrue(html.contains("style-src 'unsafe-inline' https:"))
        assertTrue(html.contains("connect-src https:"))
        assertTrue(html.contains("img-src data: blob: https:"))
        assertTrue(html.contains("frame-src 'none'"))
        assertFalse(html.contains("http:"))
    }
}
