package dev.clawseed.demo.scheduled

import java.util.UUID

/** One-shot request handed from task list navigation to the chat screen for "Run now". */
data class ManualTaskRunRequest(
    val requestId: String = UUID.randomUUID().toString(),
    val taskId: String,
    val sessionId: String,
    val persona: String? = null,
)
