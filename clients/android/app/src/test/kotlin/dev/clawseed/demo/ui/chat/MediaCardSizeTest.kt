package dev.clawseed.demo.ui.chat

import androidx.compose.ui.unit.dp
import dev.clawseed.demo.ui.chat.components.mediaCardSize
import org.junit.Assert.assertEquals
import org.junit.Test

class MediaCardSizeTest {
    @Test fun landscapeImageUsesFullWidthAndKeepsRatio() {
        val size = mediaCardSize(boxWidth = 300.dp, aspectRatio = 4f / 3f, maxHeight = 260.dp)
        assertEquals(300f, size.width.value, 0.01f)
        assertEquals(225f, size.height.value, 0.01f)
    }

    @Test fun portraitImageIsCappedByHeightInsteadOfForcedIntoTheBox() {
        val size = mediaCardSize(boxWidth = 300.dp, aspectRatio = 3f / 4f, maxHeight = 260.dp)
        assertEquals(260f, size.height.value, 0.01f)
        assertEquals(195f, size.width.value, 0.01f)
    }

    @Test fun narrowCardStripKeepsOriginalPortraitAndLandscapeRatios() {
        val portrait = mediaCardSize(boxWidth = 124.dp, aspectRatio = 3f / 4f, maxHeight = 260.dp)
        assertEquals(124f, portrait.width.value, 0.01f)
        assertEquals(165.33f, portrait.height.value, 0.01f)

        val landscape = mediaCardSize(boxWidth = 124.dp, aspectRatio = 4f / 3f, maxHeight = 260.dp)
        assertEquals(124f, landscape.width.value, 0.01f)
        assertEquals(93f, landscape.height.value, 0.01f)
    }

    @Test fun invalidAspectFallsBackToLandscapeDefault() {
        val size = mediaCardSize(boxWidth = 300.dp, aspectRatio = Float.NaN, maxHeight = 260.dp)
        assertEquals(300f, size.width.value, 0.01f)
        assertEquals(225f, size.height.value, 0.01f)

        val zero = mediaCardSize(boxWidth = 300.dp, aspectRatio = 0f, maxHeight = 260.dp)
        assertEquals(300f, zero.width.value, 0.01f)
        assertEquals(225f, zero.height.value, 0.01f)
    }
}
