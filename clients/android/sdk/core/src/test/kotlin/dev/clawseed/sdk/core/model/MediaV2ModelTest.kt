package dev.clawseed.sdk.core.model

import kotlinx.serialization.json.Json
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertNull
import kotlin.test.assertTrue

class MediaV2ModelTest {

    private val json = Json { ignoreUnknownKeys = true }

    @Test
    fun mediaRefDecodesWireNamesAndDefaults() {
        val ref = json.decodeFromString<MediaRef>(
            """{"media_id":"med_1","kind":"document","mime":"text/plain","bytes":12,
               |"name":"notes.txt","sha256":"ab"}""".trimMargin(),
        )
        assertEquals("med_1", ref.mediaId)
        assertEquals(12L, ref.bytes)
        assertTrue(ref.isDocument)
        assertFalse(ref.isImage)
        assertFalse(ref.offloaded)
        assertFalse(ref.isWorkspaceSnapshot)
        assertNull(ref.width)
        assertNull(ref.durationMs)

        val clip = json.decodeFromString<MediaRef>(
            """{"media_id":"wm_2","kind":"video","mime":"video/mp4","bytes":900,
               |"name":"clip.mp4","sha256":"cd","width":1920,"height":1080,
               |"duration_ms":4200,"offloaded":true}""".trimMargin(),
        )
        assertTrue(clip.isVideo)
        assertTrue(clip.offloaded)
        assertTrue(clip.isWorkspaceSnapshot)
        assertEquals(4200L, clip.durationMs)
        assertEquals(1920, clip.width)
    }

    @Test
    fun sessionStartAdvertisesMediaCapabilities() {
        val event = ChatEvent.parse(
            """{"type":"session_start","session_id":"s1","resumed":false,"message_count":0,
               |"media_v2":true,"media_upload_stream":true,"media_range":true,"media_video":true,
               |"media_max_bytes":{"image":20971520,"file":209715200,"video":314572800}}""".trimMargin(),
            json,
        )
        val started = assertIs<ChatEvent.SessionStarted>(event)
        assertTrue(started.mediaV2)
        assertTrue(started.mediaUploadStream)
        assertTrue(started.mediaRange)
        assertTrue(started.mediaVideo)
        val limits = started.mediaMaxBytes!!
        assertEquals(20_971_520L, limits.limitFor(MediaKinds.IMAGE))
        assertEquals(209_715_200L, limits.limitFor(MediaKinds.DOCUMENT))
        assertEquals(314_572_800L, limits.limitFor(MediaKinds.VIDEO))
        assertEquals(314_572_800L, limits.limitFor(MediaKinds.AUDIO))
    }

    @Test
    fun legacySessionStartHasNoMediaV2() {
        val event = ChatEvent.parse(
            """{"type":"session_start","session_id":"s1","resumed":true,"message_count":3}""",
            json,
        )
        val started = assertIs<ChatEvent.SessionStarted>(event)
        assertFalse(started.mediaV2)
        assertFalse(started.mediaUploadStream)
        assertFalse(started.mediaRange)
        assertFalse(started.mediaVideo)
        assertNull(started.mediaMaxBytes)
    }

    @Test
    fun presentationParsesMediaAndFileCards() {
        val presentation = parseToolPresentation(
            json.parseToJsonElement(
                """
                {
                  "version": 2,
                  "blocks": [
                    {
                      "type": "media",
                      "kind": "video",
                      "status": "running",
                      "job_id": "job-1",
                      "items": [{
                        "media_id": "med_v",
                        "mime": "video/mp4",
                        "bytes": 900,
                        "width": 1920,
                        "height": 1080,
                        "duration_ms": 4200,
                        "poster_media_id": "med_p",
                        "name": "clip.mp4"
                      }],
                      "prompt": "a cat"
                    },
                    {
                      "type": "file",
                      "items": [{ "media_id": "med_d", "name": "report.pdf", "bytes": 102400 }]
                    },
                    { "type": "media", "kind": "image", "items": [{ "media_key": "out_0" }] }
                  ]
                }
                """.trimIndent(),
            ),
        )!!
        assertEquals(2, presentation.version)
        assertEquals(3, presentation.blocks.size)

        val card = assertIs<ContentBlock.Media>(presentation.blocks[0])
        assertEquals(MediaKinds.VIDEO, card.kind)
        assertEquals("running", card.status)
        assertEquals("job-1", card.jobId)
        assertEquals("a cat", card.prompt)
        assertNull(card.error)
        val item = card.items.single()
        assertEquals("med_v", item.mediaId)
        assertEquals("med_p", item.posterMediaId)
        assertEquals(4200L, item.durationMs)
        assertTrue(item.isRenderable)

        val file = assertIs<ContentBlock.File>(presentation.blocks[1])
        assertEquals("report.pdf", file.items.single().name)
        assertEquals(102_400L, file.items.single().bytes)

        // A plugin-declared key is not renderable until the host rewrites it.
        val pending = assertIs<ContentBlock.Media>(presentation.blocks[2])
        assertEquals("out_0", pending.items.single().mediaKey)
        assertFalse(pending.items.single().isRenderable)
    }

    @Test
    fun historyMessageCarriesMediaRefs() {
        val message = json.decodeFromString<SessionMessage>(
            """{"role":"user","content":"summarize","media":[
               |{"media_id":"med_1","kind":"document","mime":"text/plain","bytes":12,
               |"name":"notes.txt","sha256":"ab"}]}""".trimMargin(),
        )
        assertEquals("med_1", message.media.single().mediaId)
        assertTrue(
            json.decodeFromString<SessionMessage>("""{"role":"user","content":"hi"}""")
                .media.isEmpty(),
        )
    }

    @Test
    fun presentationParsesWebBlocksAndFallsBackOnInvalidOnes() {
        val presentation = parseToolPresentation(
            json.parseToJsonElement(
                """
                {
                  "version": 2,
                  "blocks": [
                    { "type": "web", "kind": "html", "title": "chart.html", "content": "<h1>Hi</h1>" },
                    { "type": "web", "kind": "svg", "content": "<svg/>" },
                    { "type": "web", "kind": "pdf", "content": "nope" },
                    { "type": "web", "kind": "html", "content": "" }
                  ]
                }
                """.trimIndent(),
            ),
        )!!
        assertEquals(4, presentation.blocks.size)
        val html = assertIs<ContentBlock.Web>(presentation.blocks[0])
        assertEquals("html", html.kind)
        assertEquals("chart.html", html.title)
        assertEquals("<h1>Hi</h1>", html.content)
        val svg = assertIs<ContentBlock.Web>(presentation.blocks[1])
        assertEquals("svg", svg.kind)
        assertNull(svg.title)
        val badKind = assertIs<ContentBlock.Unsupported>(presentation.blocks[2])
        assertEquals("web", badKind.type)
        val empty = assertIs<ContentBlock.Unsupported>(presentation.blocks[3])
        assertEquals("web", empty.type)
    }
}
