package dev.clawseed.demo.ui.feel

import org.junit.Assert.*
import org.junit.Test

class HapticTest {
    @Test fun beatsAreOrderedAndInRange() {
        Haptic.entries.forEach { haptic ->
            var previous = -1
            haptic.beats.forEach { beat ->
                assertTrue("${haptic.name} must be ordered", beat.atMs >= previous)
                previous = beat.atMs
                assertTrue("${haptic.name} intensity", beat.intensity in 0f..1f)
                assertTrue("${haptic.name} sharpness", beat.sharpness in 0f..1f)
                assertTrue("${haptic.name} swell", beat.swellMs >= 0)
            }
            assertEquals("${haptic.name} starts at 0", 0, haptic.beats.first().atMs)
        }
    }

    @Test fun switchDirectionsFeelDifferent() {
        assertNotEquals(Haptic.SwitchOn.beats, Haptic.SwitchOff.beats)
        assertTrue(Haptic.SwitchOn.beats.first().sharpness > Haptic.SwitchOff.beats.first().sharpness)
        assertTrue(Haptic.SwitchOn.beats.first().intensity > Haptic.SwitchOff.beats.first().intensity)
    }

    @Test fun outcomesCarryTheirOwnRhythm() {
        assertTrue("done is weak then strong",
            Haptic.Done.beats.last().intensity > Haptic.Done.beats.first().intensity)
        assertTrue("fail falls",
            Haptic.Fail.beats.zipWithNext().all { (a, b) -> b.intensity < a.intensity })
        assertEquals("waiting is two even knocks", 2, Haptic.Waiting.beats.size)
        assertEquals(Haptic.Waiting.beats[0].intensity, Haptic.Waiting.beats[1].intensity, 0f)
    }
}
