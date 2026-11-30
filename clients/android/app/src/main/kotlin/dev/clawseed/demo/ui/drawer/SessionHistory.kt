package dev.clawseed.demo.ui.drawer

import dev.clawseed.sdk.core.model.SessionSummary
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId

/** Sessions grouped by the persona that owns their conversation history. */
internal data class SessionPersonaGroup(
    val persona: String?,
    val sessions: List<SessionSummary>,
    val pinnedCount: Int = 0,
    val taskId: String? = null,
    val taskName: String? = null,
) {
    // Prefix named personas so a real name cannot collide with the default group.
    val key: String get() = taskId?.let { "task:$it" } ?: persona?.let { "persona:$it" } ?: "default"
    val label: String? get() = taskName ?: persona
}

internal data class SessionHistory(
    val pinned: List<SessionSummary>,
    val groups: List<SessionPersonaGroup>,
)

internal fun sessionPersona(session: SessionSummary): String? = session.persona?.takeIf(String::isNotBlank)

/** Snapshot all sessions of a persona, independently of search, pinning and collapse. */
internal fun personaSessionIds(sessions: List<SessionSummary>, persona: String?): List<String> =
    sessions.filter { sessionPersona(it) == persona?.takeIf(String::isNotBlank) }.map { it.id }.distinct()

private fun matchesSession(session: SessionSummary, term: String, taskName: String? = null): Boolean {
    return session.messageCount > 0 && (term.isEmpty() || session.name.orEmpty().contains(term, ignoreCase = true) ||
        session.persona.orEmpty().contains(term, ignoreCase = true) || session.id.contains(term, ignoreCase = true) ||
        taskName.orEmpty().contains(term, ignoreCase = true))
}

private fun sessionActivityMillis(session: SessionSummary): Long =
    session.lastActivityMillis.takeIf { it > 0 } ?: session.createdAtMillis

/** Filters and sorts history into collapsible persona sections. */
internal fun buildSessionHistory(
    sessions: List<SessionSummary>,
    query: String,
    pinnedSessionIds: Set<String> = emptySet(),
    taskSessions: Map<String, Pair<String, String>> = emptyMap(),
): SessionHistory {
    val term = query.trim()
    val sorted = sessions.asSequence()
        .filter { matchesSession(it, term, taskSessions[it.id]?.second) }
        .map { it to sessionActivityMillis(it) }
        .sortedWith(
            compareByDescending<Pair<SessionSummary, Long>> { it.second }
                .thenBy { it.first.id },
        )
        .map { it.first }
        .toList()
    return SessionHistory(
        pinned = sorted.filter { it.id in pinnedSessionIds },
        groups = sorted.groupBy { taskSessions[it.id]?.first ?: sessionPersona(it)?.let { name -> "persona:$name" } ?: "default" }.map { (_, entries) ->
            val task = entries.firstNotNullOfOrNull { taskSessions[it.id] }
            val persona = if (task == null) sessionPersona(entries.first()) else null
            // Keep headers for personas with only pins so bulk actions remain reachable.
            SessionPersonaGroup(
                persona,
                entries.filter { it.id !in pinnedSessionIds },
                entries.count { it.id in pinnedSessionIds },
                taskId = task?.first?.removePrefix("task:"),
                taskName = task?.second,
            )
        },
    )
}

internal fun sessionHistoryDate(
    session: SessionSummary,
    zone: ZoneId = ZoneId.systemDefault(),
): LocalDate? {
    val time = sessionActivityMillis(session)
    return if (time > 0) Instant.ofEpochMilli(time).atZone(zone).toLocalDate() else null
}
