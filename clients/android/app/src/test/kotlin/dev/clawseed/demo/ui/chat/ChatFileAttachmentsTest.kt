package dev.clawseed.demo.ui.chat

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ChatFileAttachmentsTest {
    @Test fun mapsSupportedExtensionsToGatewayDetectedMime() {
        assertEquals("text/markdown", ChatFileAttachments.documentMime("md"))
        assertEquals("text/markdown", ChatFileAttachments.documentMime("MARKDOWN"))
        assertEquals("text/csv", ChatFileAttachments.documentMime("csv"))
        assertEquals("application/pdf", ChatFileAttachments.documentMime("pdf"))
        assertEquals(
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            ChatFileAttachments.documentMime("docx"),
        )
        for (format in listOf(
            "txt", "tsv", "log", "json", "jsonl", "yaml", "yml", "toml", "ini", "conf", "cfg",
            "properties", "sql", "rst", "py", "js", "ts", "tsx", "jsx", "dart", "kt", "java",
            "c", "cpp", "h", "hpp", "go", "rs", "sh", "bash", "css",
        )) {
            assertEquals(format, "text/plain", ChatFileAttachments.documentMime(format))
        }
    }

    @Test fun rejectsActiveMarkupAndUnsupportedFormats() {
        for (format in listOf("html", "htm", "svg", "xml", "doc", "xlsx", "pptx", "zip", "mp4", "")) {
            assertNull(format, ChatFileAttachments.documentMime(format))
        }
    }
}
