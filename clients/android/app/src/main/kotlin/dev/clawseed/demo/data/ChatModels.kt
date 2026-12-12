package dev.clawseed.demo.data

enum class TurnState { IDLE, STREAMING_TEXT, EXPECTING_RESULT, ERROR }

data class ToolCallInfo(
    val toolCallId: String,
    val toolName: String,
    val toolArgs: String,
    val toolResult: String? = null,
    val toolSuccess: Boolean? = null,
    val presentation: dev.clawseed.sdk.core.model.ToolPresentation? = null,
    val running: Boolean = false,
)

sealed class ChatEntry {
    abstract val id: String
    abstract val timestamp: Long

    data class UserMessage(
        override val id: String,
        override val timestamp: Long,
        val content: String,
        val attachments: List<dev.clawseed.sdk.core.model.ImageAttachment> = emptyList(),
        val files: List<dev.clawseed.sdk.core.model.FileAttachment> = emptyList(),
        val media: List<dev.clawseed.sdk.core.model.MediaRef> = emptyList(),
    ) : ChatEntry()

    data class AssistantMessage(
        override val id: String,
        override val timestamp: Long,
        val content: String,
        val isStreaming: Boolean = false,
        val metrics: dev.clawseed.sdk.core.model.ResponseMetrics? = null,
        val estimatedTokens: Int? = null,
        val estimatedToolTokens: Int? = null,
        val presentation: dev.clawseed.sdk.core.model.ToolPresentation? = null,
        /** Tool calls in the completed turn this answer closes; null when it closed none. */
        val stepCount: Int? = null,
    ) : ChatEntry()

    /** The files a completed turn changed, shown after its process fold. */
    data class ChangedFiles(
        override val id: String,
        override val timestamp: Long,
        val files: List<FileChange>,
    ) : ChatEntry()

    data class ToolInvocations(
        override val id: String,
        override val timestamp: Long,
        val invocations: List<ToolCallInfo>,
    ) : ChatEntry()

    data class Thinking(
        override val id: String,
        override val timestamp: Long,
        val content: String,
        val active: Boolean = false,
    ) : ChatEntry()

    /** Completed-turn activity summary containing the original thinking/tool order. */
    data class TurnActivity(
        override val id: String,
        override val timestamp: Long,
        val activities: List<ChatEntry>,
        val toolCount: Int,
    ) : ChatEntry()

    data class SystemMessage(
        override val id: String,
        override val timestamp: Long,
        val content: String,
    ) : ChatEntry()

    data class DebugInfo(
        override val id: String,
        override val timestamp: Long,
        val messagesJson: String,
        val estimatedTokens: Int,
        val toolsJson: String? = null,
        val estimatedToolTokens: Int = 0,
    ) : ChatEntry()

    data class ContextCompactionStatus(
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
    ) : ChatEntry()
}

data class ChatSession(
    val id: String,
    val name: String?,
    val createdAt: Long,
    val lastActivity: Long,
    val messageCount: Int,
)

data class ToolInfo(
    val name: String = "",
    val description: String = "",
    val source_type: String = "builtin",
    val source: String? = null,
)

data class StatusInfo(
    val provider: String? = null,
    val model: String = "",
    val temperature: Double = 0.7,
    val memory_backend: String? = null,
    val paired: Boolean = false,
    val gateway_port: Int = 0,
)
