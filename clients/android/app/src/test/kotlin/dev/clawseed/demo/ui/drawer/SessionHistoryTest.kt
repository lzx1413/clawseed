package dev.clawseed.demo.ui.drawer

import dev.clawseed.sdk.core.model.SessionSummary
import java.time.LocalDate
import java.time.ZoneId
import org.junit.Assert.*
import org.junit.Test

class SessionHistoryTest {
    private val zone = ZoneId.of("Asia/Shanghai")
    private val today = LocalDate.of(2026, 9, 7)
    private val now = today.atStartOfDay(zone).plusHours(12).toInstant().toEpochMilli()

    private fun history(
        sessions: List<SessionSummary>,
        query: String = "",
        pinnedSessionIds: Set<String> = emptySet(),
        taskSessions: Map<String, Pair<String, String>> = emptyMap(),
        personaFilter: String? = null,
        showArchived: Boolean = false,
        tasksOnly: Boolean = false,
        taskOrder: List<String> = emptyList(),
    ) = buildSessionHistory(
        sessions,
        query,
        pinnedSessionIds,
        taskSessions,
        nowMillis = now,
        zone = zone,
        personaFilter = personaFilter,
        showArchived = showArchived,
        tasksOnly = tasksOnly,
        taskOrder = taskOrder,
    )

    private fun idsOf(history: SessionHistory): List<String> =
        history.visibleSessions.map { it.id }

    @Test fun groupsByTimeBucketsAndDisplaysDatesInLocalTimezone() {
        val sessions = listOf(
            SessionSummary("old", lastActivity = "2026-08-20T02:00:00Z", messageCount = 1),
            SessionSummary("week", lastActivity = "2026-09-03T02:00:00Z", messageCount = 1),
            SessionSummary("today", lastActivity = "2026-09-07T02:00:00Z", messageCount = 1),
            SessionSummary("yesterday", lastActivity = "2026-09-06T02:00:00Z", messageCount = 1),
        )
        val history = history(sessions)
        assertEquals(
            listOf(
                SessionTimeSection.TODAY,
                SessionTimeSection.YESTERDAY,
                SessionTimeSection.LAST_7_DAYS,
                SessionTimeSection.OLDER,
            ),
            history.timeGroups.map { it.section },
        )
        assertEquals(
            listOf("today", "yesterday", "week", "old"),
            idsOf(history),
        )
        val fresh = sessions.first { it.id == "today" }
        val old = sessions.first { it.id == "old" }
        assertEquals(LocalDate.of(2026, 9, 7), sessionHistoryDate(fresh, zone))
        assertEquals(LocalDate.of(2026, 8, 20), sessionHistoryDate(old, zone))
    }

    @Test fun searchMatchesTitlePersonaAndIdIgnoringCaseAndOuterWhitespace() {
        val sessions = listOf(
            SessionSummary("one", name = "Project Chat", messageCount = 2),
            SessionSummary("two", persona = "RESEARCH", messageCount = 2),
            SessionSummary("THREE", messageCount = 2),
        )
        for ((term, id) in listOf(
            " project " to "one",
            "research" to "two",
            "three" to "THREE",
        )) {
            assertEquals(listOf(id), idsOf(history(sessions, term)))
        }
        assertTrue(idsOf(history(sessions, "missing")).isEmpty())
    }

    @Test fun invalidActivityFallsBackToCreationAndUnknownDatesComeLast() {
        val unknown = SessionSummary("unknown", lastActivity = "invalid", messageCount = 1)
        val dated = SessionSummary(
            "dated",
            createdAt = "2026-09-07T02:00:00Z",
            messageCount = 1,
        )
        val history = history(listOf(unknown, dated))
        assertEquals(listOf("dated", "unknown"), idsOf(history))
        assertNull(sessionHistoryDate(unknown, zone))
        assertEquals(SessionTimeSection.TODAY, history.timeGroups.first().section)
    }

    @Test fun loadingStateDoesNotInitiallyClaimHistoryIsEmpty() {
        assertTrue(SessionsUiState().isLoading)
    }

    @Test fun emptySessionsStayOutOfHistoryEvenWhenNamedOrBoundToPersona() {
        val sessions = listOf(
            SessionSummary("empty"),
            SessionSummary("named", name = "Project Chat", createdAt = "2026-09-07T00:00:00Z"),
            SessionSummary("persona", persona = "RESEARCH"),
        )
        for (query in listOf("", "Project", "RESEARCH", "empty")) {
            assertTrue(idsOf(history(sessions, query)).isEmpty())
        }
    }

    @Test fun pinsAreGlobalAndNotDuplicatedInTimeOrTaskSections() {
        val serverPinned = SessionSummary(
            "server-pin",
            persona = "Research",
            lastActivity = "2026-09-01T02:00:00Z",
            messageCount = 1,
            pinned = true,
        )
        val legacyPinned = SessionSummary(
            "legacy-pin",
            lastActivity = "2026-09-08T02:00:00Z",
            messageCount = 1,
        )
        val regular = SessionSummary(
            "regular",
            lastActivity = "2026-09-07T02:00:00Z",
            messageCount = 1,
        )
        val history = history(
            listOf(regular, serverPinned, legacyPinned),
            pinnedSessionIds = setOf("legacy-pin"),
        )
        assertEquals(listOf("legacy-pin", "server-pin"), history.pinned.map { it.id })
        assertEquals(listOf("regular"), history.timeGroups.flatMap { it.sessions }.map { it.id })
    }

    @Test fun archivedSessionsStayOutOfActiveHistoryAndKeepPinForRestore() {
        val active = SessionSummary(
            "active",
            lastActivity = "2026-09-07T02:00:00Z",
            messageCount = 1,
        )
        val archived = SessionSummary(
            "archived",
            lastActivity = "2026-09-06T02:00:00Z",
            messageCount = 1,
            archived = true,
            pinned = true,
        )
        val activeHistory = history(listOf(active, archived))
        assertEquals(listOf("active"), idsOf(activeHistory))

        val archivedHistory = history(listOf(active, archived), showArchived = true)
        assertTrue(archivedHistory.pinned.isEmpty())
        assertEquals(listOf("archived"), idsOf(archivedHistory))
        assertEquals(SessionTimeSection.YESTERDAY, archivedHistory.timeGroups.single().section)
        assertTrue(archivedHistory.visibleSessions.single().pinned)
    }

    @Test fun personaFilterNarrowsHistoryAndKeepsDefaultDistinct() {
        val sessions = listOf(
            SessionSummary("default-session", persona = "", messageCount = 1),
            SessionSummary("named-default", persona = "default", messageCount = 1),
            SessionSummary("research", persona = "Research", messageCount = 1),
            SessionSummary("other", persona = "Other", messageCount = 1),
        )
        assertEquals(
            listOf("default-session"),
            idsOf(history(sessions, personaFilter = "default")),
        )
        assertEquals(
            listOf("named-default"),
            idsOf(history(sessions, personaFilter = "persona:default")),
        )
        assertEquals(
            listOf("research"),
            idsOf(history(sessions, personaFilter = "persona:Research")),
        )
        assertEquals(listOf("other"), idsOf(history(sessions, personaFilter = "persona:Other")))
    }

    @Test fun taskSessionsHaveTheirOwnGroupAndCanBeSearchedByTaskName() {
        val taskSession = SessionSummary(
            "task-session",
            persona = "Research",
            lastActivity = "2026-09-07T02:00:00Z",
            messageCount = 1,
        )
        val regular = SessionSummary(
            "regular",
            lastActivity = "2026-09-07T01:00:00Z",
            messageCount = 1,
        )
        val tasks = mapOf("task-session" to ("task:morning" to "Morning briefing"))
        val history = history(
            listOf(taskSession, regular),
            query = "morning",
            taskSessions = tasks,
            tasksOnly = true,
        )
        assertEquals(listOf("task-session"), history.taskGroups.single().sessions.map { it.id })
        assertEquals("Morning briefing", history.taskGroups.single().taskName)
        assertEquals("morning", history.taskGroups.single().taskId)
        assertTrue(history.timeGroups.isEmpty())

        // Task-owned sessions stay out of the regular history views.
        val all = history(listOf(taskSession, regular), taskSessions = tasks)
        assertEquals(listOf("regular"), idsOf(all))
        assertTrue(all.taskGroups.isEmpty())
        val persona = history(
            listOf(taskSession, regular),
            taskSessions = tasks,
            personaFilter = "persona:Research",
        )
        assertTrue(persona.visibleSessions.isEmpty())
        assertTrue(persona.taskGroups.isEmpty())

        val tasksView = history(listOf(taskSession, regular), taskSessions = tasks, tasksOnly = true)
        assertEquals(listOf("task-session"), idsOf(tasksView))
        assertEquals(listOf("task-session"), tasksView.taskGroups.flatMap { it.sessions }.map { it.id })
    }

    @Test fun taskGroupsFollowSavedOrderWithNewTasksAppendedByName() {
        fun taskSession(id: String, time: String) =
            SessionSummary(id, lastActivity = time, messageCount = 1)
        val sessions = listOf(
            taskSession("alpha-session", "2026-09-07T03:00:00Z"),
            taskSession("zeta-session", "2026-09-07T02:00:00Z"),
            taskSession("mid-session", "2026-09-07T01:00:00Z"),
        )
        val tasks = mapOf(
            "alpha-session" to ("task:alpha" to "Alpha"),
            "zeta-session" to ("task:zeta" to "Zeta"),
            "mid-session" to ("task:mid" to "Mid"),
        )
        val defaultOrder = history(sessions, taskSessions = tasks, tasksOnly = true)
        assertEquals(listOf("alpha", "mid", "zeta"), defaultOrder.taskGroups.map { it.taskId })

        val saved = history(
            sessions,
            taskSessions = tasks,
            tasksOnly = true,
            taskOrder = listOf("zeta", "alpha"),
        )
        assertEquals(listOf("zeta", "alpha", "mid"), saved.taskGroups.map { it.taskId })
    }

    @Test fun tasksOnlyHistoryShowsAllActiveTaskSessionsEvenWhenPinned() {
        val pinnedTask = SessionSummary(
            "task-pinned",
            persona = "Research",
            lastActivity = "2026-09-07T02:00:00Z",
            messageCount = 1,
            pinned = true,
        )
        val archivedTask = SessionSummary(
            "task-archived",
            persona = "Research",
            lastActivity = "2026-09-06T02:00:00Z",
            messageCount = 1,
            archived = true,
        )
        val regular = SessionSummary("regular", lastActivity = "2026-09-07T01:00:00Z", messageCount = 1)
        val tasks = mapOf(
            "task-pinned" to ("task:morning" to "Morning briefing"),
            "task-archived" to ("task:evening" to "Evening recap"),
        )
        val result = history(listOf(pinnedTask, archivedTask, regular), taskSessions = tasks, tasksOnly = true)
        assertTrue(result.pinned.isEmpty())
        assertTrue(result.timeGroups.isEmpty())
        assertEquals(listOf("task-pinned"), result.taskGroups.flatMap { it.sessions }.map { it.id })
        assertEquals("Morning briefing", result.taskGroups.single().taskName)

        val filtered = history(
            listOf(pinnedTask, archivedTask, regular),
            query = "evening",
            taskSessions = tasks,
            tasksOnly = true,
        )
        assertTrue(filtered.visibleSessions.isEmpty())
    }

    @Test fun orderingIsDeterministicRegardlessOfInputOrder() {
        val sessions = listOf(
            SessionSummary("b", persona = "Other", lastActivity = "2026-09-07T01:00:00Z", messageCount = 1),
            SessionSummary("a", persona = "Research", lastActivity = "2026-09-07T02:00:00Z", messageCount = 1),
            SessionSummary("older", persona = "Research", lastActivity = "2026-09-01T02:00:00Z", messageCount = 1),
        )
        val pins = setOf("older")
        assertEquals(history(sessions, pinnedSessionIds = pins), history(sessions.reversed(), pinnedSessionIds = pins))
        val forward = history(sessions)
        assertEquals(listOf("a", "b"), forward.timeGroups.first().sessions.map { it.id })
        assertEquals(listOf("older"), forward.timeGroups.last().sessions.map { it.id })
    }

    @Test fun archivableIdsSkipTaskBoundSessions() {
        val taskSessions = mapOf(
            "scheduled" to ("task:morning" to "Morning briefing"),
            "task-two" to ("task:evening" to "Evening recap"),
        )
        assertEquals(
            listOf("regular", "other"),
            archivableSessionIds(
                listOf("regular", "scheduled", "other", "task-two", "regular"),
                taskSessions,
            ),
        )
        assertTrue(archivableSessionIds(listOf("scheduled", "task-two"), taskSessions).isEmpty())
        assertEquals(
            listOf("regular"),
            archivableSessionIds(listOf("regular", "server-bound"), emptyMap(), setOf("server-bound")),
        )
    }

    @Test fun personaOptionsListAvailableFacets() {
        val sessions = listOf(
            SessionSummary("a", persona = "Research", messageCount = 1),
            SessionSummary("b", messageCount = 1),
            SessionSummary("c", persona = "Other", messageCount = 1),
            SessionSummary("d", persona = "Archived", messageCount = 1, archived = true),
            SessionSummary("e", persona = "Empty"),
        )
        assertEquals(listOf("default", "persona:Other", "persona:Research"), sessionPersonaOptions(sessions))
    }

    @Test fun drawerChipsDefaultOrderAndRespectSavedOrder() {
        val personas = listOf("default", "persona:Research")
        assertEquals(
            listOf("all", "default", "persona:Research", "tasks", "archived"),
            orderDrawerChips(personas, emptyList()),
        )
        val saved = listOf("tasks", "archived", "persona:Research", "default", "all")
        assertEquals(saved, orderDrawerChips(personas, saved))
        // Unknown/deleted keys are dropped and new personas are appended.
        assertEquals(
            listOf("all", "default", "persona:Research", "persona:New", "tasks", "archived"),
            orderDrawerChips(
                listOf("default", "persona:Research", "persona:New"),
                listOf("all", "persona:Deleted"),
            ),
        )
    }

    @Test fun firstPersistedMessageMakesSessionVisibleWithoutWaitingForReply() {
        val session = SessionSummary("first", persona = "RESEARCH")
        assertTrue(idsOf(history(listOf(session))).isEmpty())
        val sent = session.copy(messageCount = 1)
        val unused = SessionSummary("unused", name = "Unused draft")
        assertEquals(listOf("first"), idsOf(history(listOf(unused, sent))))
    }
}
