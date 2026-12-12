package dev.clawseed.sdk.android

import dev.clawseed.sdk.core.model.ToolPresentation

/** Message models emitted by [ChatAccumulator]. */
sealed class AccumulatedMessage {
    abstract val id: String
    abstract val timestamp: Long

    /** User-authored message. */
    data class User(
        override val id: String,
        override val timestamp: Long,
        val content: String,
        val attachments: List<dev.clawseed.sdk.core.model.ImageAttachment> = emptyList(),
        val files: List<dev.clawseed.sdk.core.model.FileAttachment> = emptyList(),
        /** Media v2 references sent with this message (opaque ids, no paths). */
        val media: List<dev.clawseed.sdk.core.model.MediaRef> = emptyList(),
    ) : AccumulatedMessage()

    /** Completed assistant message. */
    data class Assistant(
        override val id: String,
        override val timestamp: Long,
        val content: String,
        val metrics: dev.clawseed.sdk.core.model.ResponseMetrics? = null,
        /** Debug-only estimate for the provider message payload. */
        val estimatedTokens: Int? = null,
        /** Debug-only estimate for native tool specifications. */
        val estimatedToolTokens: Int? = null,
    ) : AccumulatedMessage()

    /** Server-side tool invocation entry. */
    data class ToolCall(
        override val id: String,
        override val timestamp: Long,
        val callId: String,
        val name: String,
        val args: String,
    ) : AccumulatedMessage()

    /** Server-side tool result entry. */
    data class ToolResult(
        override val id: String,
        override val timestamp: Long,
        val callId: String,
        val name: String,
        val output: String,
        val presentation: ToolPresentation? = null,
        val success: Boolean? = null,
    ) : AccumulatedMessage()

    /** Reasoning or thinking block captured before flush. */
    data class Thinking(
        override val id: String,
        override val timestamp: Long,
        val content: String,
        val active: Boolean = false,
    ) : AccumulatedMessage()

    /** System-level informational message, such as abort acknowledgement. */
    data class System(
        override val id: String,
        override val timestamp: Long,
        val content: String,
    ) : AccumulatedMessage()

    /** Error surfaced into accumulated UI state. */
    data class Error(
        override val id: String,
        override val timestamp: Long,
        val message: String,
    ) : AccumulatedMessage()

    /** Debug prompt payload captured when debug mode is enabled. */
    data class Debug(
        override val id: String,
        override val timestamp: Long,
        val messagesJson: String,
        val estimatedTokens: Int,
        val toolsJson: String? = null,
        val estimatedToolTokens: Int = 0,
    ) : AccumulatedMessage()

    /** Gateway context-compaction divider and live progress state. */
    data class ContextCompaction(
        override val id: String,
        override val timestamp: Long,
        val beforeTokens: Int,
        val sourceTokens: Int = 0,
        val completedChunks: Int = 0,
        val totalChunks: Int = 0,
        val stage: String = "summarizing",
        val afterTokens: Int? = null,
        val summaryTokens: Int? = null,
        val error: String? = null,
    ) : AccumulatedMessage()
}
