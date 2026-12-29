package dev.clawseed.demo.ui.drawer

import dev.clawseed.sdk.core.model.SessionSummary
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId

/** Time buckets used to group conversation history in the drawer. */
internal enum class SessionTimeSection { TODAY, YESTERDAY, LAST_7_DAYS, OLDER }

internal data class SessionTimeGroup(
    val section: SessionTimeSection,
    val sessions: List<SessionSummary>,
)

/** Sessions created or used by one scheduled task, kept together. */
internal data class SessionTaskGroup(
    val taskId: String,
    val taskName: String,
    val sessions: List<SessionSummary>,
)

/**
 * Conversation history split into a global pinned section plus collapsible
 * sections: task-owned sessions and time buckets. Persona is a filter facet
 * and row label rather than the primary grouping key.
 */
internal data class SessionHistory(
    val pinned: List<SessionSummary>,
    val taskGroups: List<SessionTaskGroup> = emptyList(),
    val timeGroups: List<SessionTimeGroup> = emptyList(),
) {
    /** All sessions currently visible in the history list, in display order. */
    val visibleSessions: List<SessionSummary>
        get() = pinned + taskGroups.flatMap { it.sessions } + timeGroups.flatMap { it.sessions }
}

internal fun sessionPersona(session: SessionSummary): String? =
    session.persona?.takeIf(String::isNotBlank)

/** Stable filter key for persona chips; blank personas group with the default. */
internal fun sessionPersonaKey(session: SessionSummary): String =
    sessionPersona(session)?.let { name -> "persona:$name" } ?: "default"

private fun matchesSession(
    session: SessionSummary,
    term: String,
    taskName: String? = null,
): Boolean {
    if (session.messageCount <= 0) return false
    if (term.isEmpty()) return true
    return session.name.orEmpty().contains(term, ignoreCase = true) ||
        session.persona.orEmpty().contains(term, ignoreCase = true) ||
        session.id.contains(term, ignoreCase = true) ||
        taskName.orEmpty().contains(term, ignoreCase = true)
}

private fun sessionActivityMillis(session: SessionSummary): Long =
    session.lastActivityMillis.takeIf { it > 0 } ?: session.createdAtMillis

/** Filters and sorts history into pinned, task and time-bucketed sections. */
internal fun buildSessionHistory(
    sessions: List<SessionSummary>,
    query: String,
    pinnedSessionIds: Set<String> = emptySet(),
    taskSessions: Map<String, Pair<String, String>> = emptyMap(),
    nowMillis: Long = System.currentTimeMillis(),
    zone: ZoneId = ZoneId.systemDefault(),
    personaFilter: String? = null,
    showArchived: Boolean = false,
    tasksOnly: Boolean = false,
): SessionHistory {
    val term = query.trim()
    val today = Instant.ofEpochMilli(nowMillis).atZone(zone).toLocalDate()
    val sorted = sessions.asSequence()
        .filter { if (tasksOnly) !it.archived else it.archived == showArchived }
        .filter { !tasksOnly || it.id in taskSessions }
        .filter { tasksOnly || personaFilter == null || sessionPersonaKey(it) == personaFilter }
        .filter { matchesSession(it, term, taskSessions[it.id]?.second) }
        .map { it to sessionActivityMillis(it) }
        .sortedWith(
            compareByDescending<Pair<SessionSummary, Long>> { it.second }
                .thenBy { it.first.id },
        )
        .map { it.first }
        .toList()

    // Archived sessions are listed by time only; pin state is preserved on
    // the server and applies again once the session is restored.
    val pinned = if (showArchived || tasksOnly) {
        emptyList()
    } else {
        sorted.filter { it.pinned || it.id in pinnedSessionIds }
    }
    val remaining = sorted.filterNot { session -> pinned.any { it.id == session.id } }

    val taskGroups = if (showArchived) {
        emptyList()
    } else {
        remaining
            .filter { it.id in taskSessions }
            .groupBy { taskSessions.getValue(it.id).first }
            .map { (taskKey, entries) ->
                val taskName = taskSessions.getValue(entries.first().id).second
                SessionTaskGroup(
                    taskId = taskKey.removePrefix("task:"),
                    taskName = taskName,
                    sessions = entries,
                )
            }
            .sortedWith(compareBy<SessionTaskGroup> { it.taskName }.thenBy { it.taskId })
    }

    val taskSessionIds = taskGroups.flatMap { group -> group.sessions.map { it.id } }.toSet()
    val timeGroups = if (tasksOnly) {
        emptyList()
    } else {
        remaining
            .filterNot { it.id in taskSessionIds }
            .groupBy { timeSectionFor(sessionHistoryDate(it, zone), today) }
            .map { (section, entries) -> SessionTimeGroup(section, entries) }
            .sortedBy { it.section.ordinal }
    }

    return SessionHistory(
        pinned = pinned,
        taskGroups = taskGroups,
        timeGroups = timeGroups,
    )
}

private fun timeSectionFor(date: LocalDate?, today: LocalDate): SessionTimeSection = when {
    date == null -> SessionTimeSection.OLDER
    date >= today -> SessionTimeSection.TODAY
    date == today.minusDays(1) -> SessionTimeSection.YESTERDAY
    date > today.minusDays(7) -> SessionTimeSection.LAST_7_DAYS
    else -> SessionTimeSection.OLDER
}

/** Sessions in [sessionIds] that may be archived: task-bound sessions are excluded. */
internal fun archivableSessionIds(
    sessionIds: Collection<String>,
    taskSessions: Map<String, Pair<String, String>>,
    serverTaskBoundIds: Set<String> = emptySet(),
): List<String> = sessionIds.distinct().filterNot { it in taskSessions || it in serverTaskBoundIds }

/** Persona filter keys present in active history, default first. */
internal fun sessionPersonaOptions(
    sessions: List<SessionSummary>,
): List<String> = sessions
    .filter { !it.archived && it.messageCount > 0 }
    .map(::sessionPersonaKey)
    .distinct()
    .sortedWith(compareBy<String> { it != "default" }.thenBy { it.removePrefix("persona:") })

internal fun sessionHistoryDate(
    session: SessionSummary,
    zone: ZoneId = ZoneId.systemDefault(),
): LocalDate? {
    val time = sessionActivityMillis(session)
    return if (time > 0) Instant.ofEpochMilli(time).atZone(zone).toLocalDate() else null
}
