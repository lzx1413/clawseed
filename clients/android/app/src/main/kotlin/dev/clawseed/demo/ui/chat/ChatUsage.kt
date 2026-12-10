package dev.clawseed.demo.ui.chat

import dev.clawseed.demo.data.ChatEntry
import java.util.Locale
import kotlin.math.roundToInt

/**
 * Token use and context pressure of the current conversation.
 *
 * Everything here comes from provider-reported [ResponseMetrics] already
 * attached to assistant messages (live turns and persisted history alike).
 * The context window is reported once by the gateway at session start.
 */
data class ChatUsage(
    /** Tokens the latest provider request occupied in the context window. */
    val contextTokens: Long?,
    val contextWindowTokens: Int?,
    /** Sum of every request's input, including cache reads and writes. */
    val cumulativeInput: Long?,
    val cumulativeOutput: Long?,
    val cachedInput: Long?,
    /** Output tokens / decoding time, aggregated over the conversation. */
    val outputTokensPerSecond: Double?,
    val turns: Int,
) {
    /** Fraction of the context window in use, when both values are known. */
    val contextFraction: Float?
        get() {
            val window = contextWindowTokens?.takeIf { it > 0 } ?: return null
            val tokens = contextTokens?.takeIf { it > 0 } ?: return null
            return (tokens.toDouble() / window).coerceIn(0.0, 1.0).toFloat()
        }

    /** Share of input served from the provider prompt cache. */
    val cacheHitRate: Double?
        get() {
            val input = cumulativeInput?.takeIf { it > 0 } ?: return null
            val cached = cachedInput ?: return null
            return cached.toDouble() / input
        }
}

/**
 * Aggregates [messages] into one [ChatUsage]. Returns null when the session has
 * neither provider metrics nor a context window to show.
 */
internal fun chatUsage(messages: List<ChatEntry>, contextWindowTokens: Int?): ChatUsage? {
    var input = 0L
    var output = 0L
    var cached = 0L
    var hasInput = false
    var hasOutput = false
    var hasCached = false
    var turns = 0
    var latestContext: Long? = null
    var speedOutput = 0L
    var speedSeconds = 0.0

    for (entry in messages) {
        if (entry !is ChatEntry.AssistantMessage || entry.isStreaming) continue
        // Exact provider-reported usage only; when a provider omits usage the
        // context ring stays hidden rather than showing an estimate.
        val metrics = entry.metrics ?: continue
        turns++
        metrics.inputTokens?.let {
            input += it
            hasInput = true
        }
        val turnOutput = metrics.outputTokens ?: 0L
        metrics.outputTokens?.let {
            output += it
            hasOutput = true
        }
        metrics.cachedInputTokens?.let {
            cached += it
            hasCached = true
        }

        latestContext = metrics.inputTokens?.takeIf { it > 0 } ?: latestContext

        val tokensPerSecond = metrics.outputTokensPerSecond
        if (tokensPerSecond != null && tokensPerSecond > 0 && turnOutput > 0) {
            speedOutput += turnOutput
            speedSeconds += turnOutput / tokensPerSecond
        }
    }

    if (turns == 0 && latestContext == null && contextWindowTokens == null) return null
    return ChatUsage(
        contextTokens = latestContext,
        contextWindowTokens = contextWindowTokens,
        cumulativeInput = input.takeIf { hasInput },
        cumulativeOutput = output.takeIf { hasOutput },
        cachedInput = cached.takeIf { hasCached },
        outputTokensPerSecond = if (speedOutput > 0 && speedSeconds > 0) {
            speedOutput / speedSeconds
        } else {
            null
        },
        turns = turns,
    )
}

/**
 * `812` / `12.4K` / `43K` / `1.05M`. K is a thousand and M a million, matching
 * how model context windows are quoted.
 */
internal fun formatTokenCount(value: Long): String {
    if (value < 0) return "-${formatTokenCount(-value)}"
    if (value < 1_000) return String.format(Locale.US, "%,d", value)
    if (value < 1_000_000) {
        val thousands = value / 1_000.0
        val text = trimZeros(
            String.format(Locale.US, if (thousands >= 100) "%.0f" else "%.1f", thousands),
        )
        // 999_950 rounds to 1000K; show the carry as M instead.
        if (text != "1000") return "${text}K"
    }
    return "${trimZeros(String.format(Locale.US, "%.2f", value / 1_000_000.0))}M"
}

/** `12%`; above zero but below 1% reads `<1%`. */
internal fun formatPercent(fraction: Float): String {
    if (fraction > 0f && fraction < 0.01f) return "<1%"
    return "${(fraction * 100).roundToInt()}%"
}

/** `8.5` / `117`; null when the provider did not report a speed. */
internal fun formatSpeed(speed: Double?): String? {
    if (speed == null || !speed.isFinite() || speed < 0) return null
    return if (speed < 9.95) String.format(Locale.US, "%.1f", speed) else speed.roundToInt().toString()
}

private fun trimZeros(text: String): String {
    if ('.' !in text) return text
    return text.trimEnd('0').trimEnd('.')
}
