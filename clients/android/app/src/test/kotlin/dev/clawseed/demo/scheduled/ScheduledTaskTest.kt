package dev.clawseed.demo.scheduled

import org.junit.Assert.*
import org.junit.Test

class ScheduledTaskTest {
    private val planned = 1_788_775_200_000L

    @Test fun manualRunKeepsOnceScheduleAndUsesRequestedSession() {
        val task = ScheduledTask(
            name = "One shot",
            message = "Run once",
            hour = 8,
            minute = 0,
            repeat = TaskRepeat.ONCE,
            enabled = true,
            sessionMode = TaskSessionMode.NEW,
            persona = "default",
            nextTriggerAt = planned,
        )

        val claimed = task.claimRun(
            planned = null,
            now = planned - 60_000,
            sessionOverride = "manual-session",
            defaultPersona = "helper",
        )!!

        assertTrue(claimed.enabled)
        assertEquals(planned, claimed.nextTriggerAt)
        val run = claimed.runs.last()
        assertEquals("manual-session", run.sessionId)
        assertEquals("helper", run.persona)
        assertNull(claimed.sessionId)
        assertTrue(run.sessionId in claimed.sessionIds)
    }

    @Test fun dedicatedManualRunBindsGeneratedSession() {
        val task = ScheduledTask(
            name = "Track",
            message = "Follow up",
            hour = 8,
            minute = 0,
            sessionMode = TaskSessionMode.DEDICATED,
            persona = "analyst",
        )

        val claimed = task.claimRun(null, planned, sessionOverride = "dedicated-session")!!

        assertEquals("dedicated-session", claimed.sessionId)
        assertEquals("analyst", claimed.runs.last().persona)
    }

    @Test fun importSanitizationClearsStaleScheduleState() {
        val task = ScheduledTask(
            name = "Imported",
            message = "hello",
            hour = 8,
            minute = 0,
            repeat = TaskRepeat.DAILY,
            nextTriggerAt = planned,
            lastStatus = TaskStatus.RUNNING,
            lastResult = "old",
            lastError = "old error",
            runs = listOf(
                TaskRun(
                    id = "unfinished",
                    scheduledAt = planned,
                    startedAt = planned,
                    sessionId = "s",
                    persona = "default",
                    message = "m",
                    mode = TaskSessionMode.NEW,
                    status = TaskStatus.RUNNING,
                ),
                TaskRun(
                    id = "finished",
                    scheduledAt = planned,
                    startedAt = planned,
                    finishedAt = planned + 1,
                    sessionId = "s",
                    persona = "default",
                    message = "m",
                    mode = TaskSessionMode.NEW,
                    status = TaskStatus.SUCCESS,
                ),
            ),
        )

        val sanitized = task.sanitizeForImport()!!

        assertNull(sanitized.nextTriggerAt)
        assertNull(sanitized.lastStatus)
        assertNull(sanitized.lastResult)
        assertNull(sanitized.lastError)
        assertEquals(listOf("finished"), sanitized.runs.map { it.id })
    }

    @Test fun importSanitizationRejectsInvalidSchedules() {
        val base = ScheduledTask(name = "Bad", message = "m", hour = 8, minute = 0)
        assertNull(base.copy(hour = 24).sanitizeForImport())
        assertNull(base.copy(repeat = TaskRepeat.CUSTOM, repeatDays = emptyList()).sanitizeForImport())
        assertNull(base.copy(repeat = TaskRepeat.CUSTOM, repeatDays = listOf(9)).sanitizeForImport())
    }

    @Test fun taskSessionIdsIncludeDedicatedAndNewButNotExistingOrAlarms() {
        val tasks = listOf(
            ScheduledTask(name = "dedicated", message = "m", hour = 1, minute = 0, sessionMode = TaskSessionMode.DEDICATED, sessionIds = listOf("a", "b")),
            ScheduledTask(name = "new", message = "m", hour = 2, minute = 0, sessionMode = TaskSessionMode.NEW, sessionIds = listOf("c")),
            ScheduledTask(name = "existing", message = "m", hour = 3, minute = 0, sessionMode = TaskSessionMode.EXISTING, sessionIds = listOf("d")),
            ScheduledTask(name = "alarm", message = "m", hour = 4, minute = 0, isAlarm = true, sessionIds = listOf("e")),
            ScheduledTask(name = "backup", message = "m", hour = 5, minute = 0, isWebDavBackup = true, sessionIds = listOf("f")),
        )
        assertEquals(setOf("a", "b", "c"), tasks.taskSessionIds())
    }
}
