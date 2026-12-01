package dev.clawseed.sdk.android.cetp

import dev.clawseed.sdk.core.tool.ToolResult
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertIs
import kotlin.test.assertTrue

class ExternalToolBridgeResultTest {
    @Test
    fun richCetpResultCarriesPresentationAndAssetsToWebSocketResult() {
        val result = parseCetpToolResult(
            """
            {
              "output": "generated image",
              "presentation": {
                "version": 1,
                "blocks": [{
                  "type": "image",
                  "media": {
                    "path": "outputs/result.png",
                    "mime_type": "image/png"
                  }
                }]
              },
              "assets": [{
                "path": "outputs/result.png",
                "mime_type": "image/png",
                "content_base64": "aGVsbG8="
              }]
            }
            """.trimIndent(),
        )

        val success = assertIs<ToolResult.Success>(result)
        assertEquals("generated image", success.output)
        assertEquals("outputs/result.png", success.assets.single().path)
        assertEquals("aGVsbG8=", success.assets.single().contentBase64)
        assertTrue(success.presentation?.containsKey("blocks") == true)
    }

    @Test
    fun legacyJsonResultRemainsPlainToolOutput() {
        val result = assertIs<ToolResult.Success>(parseCetpToolResult("""{"value": 42}"""))

        assertEquals("{\"value\": 42}", result.output)
        assertTrue(result.presentation == null)
        assertTrue(result.assets.isEmpty())
    }

    @Test
    fun malformedAssetsAreRejected() {
        val result = parseCetpToolResult(
            """{"output":"bad","assets":[{"path":"result.png"}]}""",
        )

        val failure = assertIs<ToolResult.Failure>(result)
        assertEquals("Invalid CETP tool assets", failure.error)
    }
}
