package dev.clawseed.demo.ui.feel

import android.content.Context
import android.media.AudioAttributes
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.VibrationAttributes
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager

/**
 * Plays [Haptic] patterns as finely as the phone allows, mirroring dsh-Go's
 * four tiers:
 *
 * 1. Android 12+ with composition primitives: each beat is a CLICK / TICK /
 *    THUD / LOW_TICK scaled by intensity, a swell is QUICK_RISE or SLOW_RISE,
 *    and delays are placed from the pattern's own timestamps.
 * 2. Android 10+: the system's predefined TICK / CLICK / HEAVY_CLICK, posted
 *    at each beat's time.
 * 3. Android 8+: one amplitude waveform per pattern, with swells expanded into
 *    short ramps.
 * 4. No vibrator: nothing.
 *
 * Vibrations carry the touch usage, so the system's haptics strength and its
 * master switch still apply.
 */
internal class FeelController(
    context: Context,
    private val enabled: () -> Boolean,
) : Feel {
    private val vibrator: Vibrator? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
        context.getSystemService(VibratorManager::class.java)?.defaultVibrator
    } else {
        @Suppress("DEPRECATION")
        context.getSystemService(Vibrator::class.java)
    }
    private val canVibrate = vibrator?.hasVibrator() == true
    private val handler = Handler(Looper.getMainLooper())
    private val pending = mutableListOf<Runnable>()

    private val primitivesSupported: Boolean =
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && runCatching {
            vibrator?.areAllPrimitivesSupported(
                VibrationEffect.Composition.PRIMITIVE_CLICK,
                VibrationEffect.Composition.PRIMITIVE_TICK,
                VibrationEffect.Composition.PRIMITIVE_THUD,
                VibrationEffect.Composition.PRIMITIVE_LOW_TICK,
                VibrationEffect.Composition.PRIMITIVE_QUICK_RISE,
                VibrationEffect.Composition.PRIMITIVE_SLOW_RISE,
            ) == true
        }.getOrDefault(false)

    override fun play(haptic: Haptic) {
        if (!enabled() || !canVibrate) return
        when {
            primitivesSupported -> playComposition(haptic.beats)
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q -> playPredefined(haptic.beats)
            else -> playWaveform(haptic.beats)
        }
    }

    fun cancel() {
        handler.removeCallbacksAndMessages(null)
        pending.clear()
        vibrator?.cancel()
    }

    private fun playComposition(beats: List<Beat>) {
        val composition = VibrationEffect.startComposition()
        var end = 0
        for (beat in beats) {
            val delay = (beat.atMs - end).coerceAtLeast(0)
            val primitive = when {
                beat.swellMs > 0 && beat.swellMs <= 200 -> VibrationEffect.Composition.PRIMITIVE_QUICK_RISE
                beat.swellMs > 0 -> VibrationEffect.Composition.PRIMITIVE_SLOW_RISE
                beat.sharpness >= 0.8f -> VibrationEffect.Composition.PRIMITIVE_CLICK
                beat.sharpness >= 0.55f -> VibrationEffect.Composition.PRIMITIVE_TICK
                beat.sharpness >= 0.3f -> VibrationEffect.Composition.PRIMITIVE_THUD
                else -> VibrationEffect.Composition.PRIMITIVE_LOW_TICK
            }
            composition.addPrimitive(primitive, beat.intensity, delay)
            end = beat.atMs + if (beat.swellMs > 0) beat.swellMs else 32
        }
        vibrate(composition.compose())
    }

    private fun playPredefined(beats: List<Beat>) {
        for (beat in beats) {
            val effect = VibrationEffect.createPredefined(
                when {
                    beat.intensity >= 0.8f -> VibrationEffect.EFFECT_HEAVY_CLICK
                    beat.intensity >= 0.5f -> VibrationEffect.EFFECT_CLICK
                    else -> VibrationEffect.EFFECT_TICK
                },
            )
            val runnable = Runnable { vibrate(effect) }
            pending += runnable
            handler.postDelayed(runnable, beat.atMs.toLong())
        }
    }

    private fun playWaveform(beats: List<Beat>) {
        val pulses = pulses(beats)
        if (pulses.isEmpty()) return
        val timings = mutableListOf<Long>()
        val amplitudes = mutableListOf<Int>()
        timings += pulses.first().start.toLong()
        pulses.forEachIndexed { index, pulse ->
            timings += pulse.duration.toLong()
            amplitudes += pulse.amplitude
            val next = pulses.getOrNull(index + 1)
            if (next != null) {
                timings += (next.start - (pulse.start + pulse.duration)).coerceAtLeast(0).toLong()
                amplitudes += 0
            }
        }
        vibrate(VibrationEffect.createWaveform(timings.toLongArray(), amplitudes.toIntArray(), -1))
    }

    /** A tap is one short pulse; a swell is a short ramp of growing pulses. */
    private fun pulses(beats: List<Beat>): List<Pulse> {
        val result = mutableListOf<Pulse>()
        for (beat in beats) {
            val amplitude = (beat.intensity * 255).toInt().coerceIn(1, 255)
            if (beat.swellMs > 0) {
                val steps = 4
                val stepMs = (beat.swellMs / steps).coerceAtLeast(1)
                for (step in 1..steps) {
                    result += Pulse(
                        start = beat.atMs + (step - 1) * stepMs,
                        duration = stepMs,
                        amplitude = (amplitude * step / steps).coerceAtLeast(1),
                    )
                }
            } else {
                result += Pulse(beat.atMs, 32, amplitude)
            }
        }
        return result
    }

    private fun vibrate(effect: VibrationEffect) {
        val vibrator = vibrator ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            vibrator.vibrate(effect, VibrationAttributes.createForUsage(VibrationAttributes.USAGE_TOUCH))
        } else {
            @Suppress("DEPRECATION")
            vibrator.vibrate(
                effect,
                AudioAttributes.Builder()
                    .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                    .setUsage(AudioAttributes.USAGE_ASSISTANCE_SONIFICATION)
                    .build(),
            )
        }
    }

    private data class Pulse(val start: Int, val duration: Int, val amplitude: Int)
}
