package dev.clawseed.demo.ui.chat

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import java.io.ByteArrayOutputStream

class WavPcmTest {

    @Test
    fun parsesPcm16MonoWav() {
        val pcm = byteArrayOf(1, 2, 3, 4, 5, 6)
        val wav = wav(sampleRate = 24_000, channels = 1, bits = 16, audioFormat = 1, pcm = pcm)
        val parsed = WavPcm.parse(wav)
        assertEquals(24_000, parsed.sampleRate)
        assertEquals(1, parsed.channelCount)
        assertArrayEquals(pcm, parsed.pcm)
    }

    @Test
    fun parsesStereoWavWithExtraChunkAndOddPadding() {
        val pcm = byteArrayOf(9, 8, 7, 6, 5, 4, 3, 2)
        val out = ByteArrayOutputStream()
        writeAscii(out, "RIFF")
        writeLeInt(out, 0)
        writeAscii(out, "WAVE")
        // An odd-sized LIST chunk must be padded to an even length before the next chunk.
        writeAscii(out, "LIST")
        writeLeInt(out, 3)
        out.write(byteArrayOf(1, 2, 3))
        out.write(0)
        writeFmt(out, sampleRate = 16_000, channels = 2, bits = 16, audioFormat = 1)
        writeAscii(out, "data")
        writeLeInt(out, pcm.size)
        out.write(pcm)
        val parsed = WavPcm.parse(out.toByteArray())
        assertEquals(16_000, parsed.sampleRate)
        assertEquals(2, parsed.channelCount)
        assertArrayEquals(pcm, parsed.pcm)
    }

    @Test
    fun treatsZeroSizedDataChunkAsRestOfBuffer() {
        val pcm = byteArrayOf(10, 20, 30, 40)
        val parsed = WavPcm.parse(wav(8_000, 1, 16, 1, pcm, declaredDataSize = 0))
        assertArrayEquals(pcm, parsed.pcm)
    }

    @Test
    fun rejectsNonPcmData() {
        val wav = wav(sampleRate = 24_000, channels = 1, bits = 16, audioFormat = 3, pcm = ByteArray(4))
        assertThrows(IllegalArgumentException::class.java) { WavPcm.parse(wav) }
    }

    @Test
    fun rejectsGarbage() {
        assertThrows(IllegalArgumentException::class.java) { WavPcm.parse(ByteArray(64)) }
    }

    private fun wav(
        sampleRate: Int,
        channels: Int,
        bits: Int,
        audioFormat: Int,
        pcm: ByteArray,
        declaredDataSize: Int = pcm.size,
    ): ByteArray {
        val out = ByteArrayOutputStream()
        writeAscii(out, "RIFF")
        writeLeInt(out, 0)
        writeAscii(out, "WAVE")
        writeFmt(out, sampleRate, channels, bits, audioFormat)
        writeAscii(out, "data")
        writeLeInt(out, declaredDataSize)
        out.write(pcm)
        return out.toByteArray()
    }

    private fun writeFmt(out: ByteArrayOutputStream, sampleRate: Int, channels: Int, bits: Int, audioFormat: Int) {
        writeAscii(out, "fmt ")
        writeLeInt(out, 16)
        writeLeShort(out, audioFormat)
        writeLeShort(out, channels)
        writeLeInt(out, sampleRate)
        writeLeInt(out, sampleRate * channels * bits / 8)
        writeLeShort(out, channels * bits / 8)
        writeLeShort(out, bits)
    }

    private fun writeAscii(out: ByteArrayOutputStream, text: String) {
        out.write(text.toByteArray(Charsets.US_ASCII))
    }

    private fun writeLeShort(out: ByteArrayOutputStream, value: Int) {
        out.write(value and 0xFF)
        out.write((value ushr 8) and 0xFF)
    }

    private fun writeLeInt(out: ByteArrayOutputStream, value: Int) {
        out.write(value and 0xFF)
        out.write((value ushr 8) and 0xFF)
        out.write((value ushr 16) and 0xFF)
        out.write((value ushr 24) and 0xFF)
    }
}
