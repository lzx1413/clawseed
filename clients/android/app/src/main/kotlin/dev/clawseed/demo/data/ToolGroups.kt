package dev.clawseed.demo.data

/** A tool kind as it is worded in a folded tool-group summary. */
internal enum class ToolGroupPhrase { Command, Read, Edit, Write, Search, Other }

internal data class ToolGroupCount(val phrase: ToolGroupPhrase, val count: Int)

/** Calls in one batch before it folds into a single summary row. */
internal const val TOOL_GROUP_MIN_CALLS = 3

/**
 * A batch folds only when it holds at least [TOOL_GROUP_MIN_CALLS] calls and none of them
 * carries a rich presentation; a call with a native card must stay outside the group.
 */
internal fun toolCallsGroupable(calls: List<ToolCallInfo>): Boolean =
    calls.size >= TOOL_GROUP_MIN_CALLS && calls.all { it.presentation == null }

/** Counts [calls] by kind in display order, keeping only the kinds that occurred. */
internal fun toolGroupCounts(calls: List<ToolCallInfo>): List<ToolGroupCount> {
    val counts = IntArray(ToolGroupPhrase.entries.size)
    for (call in calls) counts[phraseOf(toolKindOf(call)).ordinal]++
    return ToolGroupPhrase.entries.mapNotNull { phrase ->
        counts[phrase.ordinal].takeIf { it > 0 }?.let { ToolGroupCount(phrase, it) }
    }
}

/** Calls that stay visible under a folded summary: the ones still running. */
internal fun toolGroupLiveCalls(calls: List<ToolCallInfo>): List<ToolCallInfo> =
    calls.filter { it.running }

private fun phraseOf(kind: ToolKind): ToolGroupPhrase = when (kind) {
    ToolKind.Command -> ToolGroupPhrase.Command
    ToolKind.Read -> ToolGroupPhrase.Read
    ToolKind.Edit -> ToolGroupPhrase.Edit
    ToolKind.Write -> ToolGroupPhrase.Write
    ToolKind.Search -> ToolGroupPhrase.Search
    ToolKind.Other -> ToolGroupPhrase.Other
}
