package dev.clawseed.demo.ui.feel

import androidx.compose.runtime.Immutable

/**
 * One beat of a haptic.
 *
 * [intensity] is 0–1; [sharpness] is 0 (round, low) to 1 (crisp, high).
 * [swellMs] > 0 turns the beat into a ramp that builds to [intensity] over
 * that time — the wind-up before a landing.
 */
@Immutable
data class Beat(
    val atMs: Int,
    val intensity: Float,
    val sharpness: Float,
    val swellMs: Int = 0,
) {
    init {
        require(atMs >= 0) { "atMs must be >= 0" }
        require(intensity in 0f..1f) { "intensity must be 0..1" }
        require(sharpness in 0f..1f) { "sharpness must be 0..1" }
        require(swellMs >= 0) { "swellMs must be >= 0" }
    }

    companion object {
        fun swell(atMs: Int, swellMs: Int, intensity: Float, sharpness: Float): Beat =
            Beat(atMs, intensity, sharpness, swellMs)
    }
}

/**
 * The haptic vocabulary. Each meaning is a short rhythm:
 *
 * - one beat: acknowledged ([Tick], [Tap], [Press], switches)
 * - a swell, then a beat: leaving / landing ([Send])
 * - weak then strong: done ([Done])
 * - two even knocks: waiting on you ([Waiting])
 * - three falling beats: failed ([Fail])
 *
 * The Android player turns these into the finest effect the phone supports;
 * see `FeelController`.
 */
enum class Haptic(val beats: List<Beat>) {
    /** A selection moved: a tab, a segment, a picker step. */
    Tick(listOf(Beat(0, 0.40f, 0.80f))),

    /** A light press: a button, a chip, a row's action. */
    Tap(listOf(Beat(0, 0.55f, 0.60f))),

    /** A firmer one: a long press or something picked up. */
    Press(listOf(Beat(0, 0.75f, 0.45f))),

    /** A message leaving: a small lift, then the click. */
    Send(listOf(Beat.swell(0, 40, 0.30f, 0.50f), Beat(45, 0.62f, 0.70f))),

    /** A reply finished: weak, then strong — landed. */
    Done(listOf(Beat(0, 0.45f, 0.40f), Beat(110, 0.85f, 0.55f))),

    /** Something waits for your answer: two even knocks. */
    Waiting(listOf(Beat(0, 0.70f, 0.60f), Beat(150, 0.70f, 0.60f))),

    /** It failed: three falling beats. */
    Fail(listOf(Beat(0, 1f, 0.35f), Beat(85, 0.75f, 0.30f), Beat(170, 0.50f, 0.25f))),

    /** A switch on: bright. */
    SwitchOn(listOf(Beat(0, 0.62f, 0.85f))),

    /** A switch off: duller and lighter, so the direction is felt. */
    SwitchOff(listOf(Beat(0, 0.45f, 0.25f))),
}
