package dev.clawseed.demo.ui.chat

import dev.clawseed.demo.data.ChatEntry
import dev.clawseed.demo.data.ToolCallInfo
import dev.clawseed.sdk.android.ChatAccumulator
import dev.clawseed.sdk.core.ClawSeedSession
import dev.clawseed.sdk.core.client.GatewayClient
import dev.clawseed.sdk.core.model.ChatEvent
import dev.clawseed.sdk.core.model.ContentBlock
import dev.clawseed.sdk.core.model.parseToolPresentation
import dev.clawseed.sdk.core.model.ConnectionState
import dev.clawseed.sdk.core.model.SessionInfo
import dev.clawseed.sdk.core.model.SessionMessage
import dev.clawseed.sdk.core.tool.ToolRegistry
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.*
import org.junit.Test

@OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
class SessionSlotTest {
    private val history = listOf(
        ChatEntry.UserMessage("hist-0", 0, "old question"),
        ChatEntry.ToolInvocations("tools-0", 0, listOf(ToolCallInfo("call", "search", "{}", "result", true))),
        ChatEntry.AssistantMessage("hist-1", 0, "old answer"),
    )

    @Test fun restoringSlotKeepsHistoryToolsAndBackgroundResponse() = runTest {
        val session = FakeSession()
        val acc = ChatAccumulator(session).also { it.startIn(backgroundScope) }
        runCurrent()
        val slots = mutableMapOf("old" to SessionSlot(session, acc, history))
        acc.addUserMessage("new question")
        session.events.emit(ChatEvent.Done("new answer"))
        runCurrent()
        val restored = slots.getValue("old").messages()
        assertEquals(history, restored.take(3))
        assertEquals("new answer", (restored.last() as ChatEntry.AssistantMessage).content)
        assertEquals(5, restored.size)
    }

    @Test fun interleavedThinkingAndToolsRemainInTimelineOrder() = runTest {
        val session = FakeSession()
        val acc = ChatAccumulator(session).also { it.startIn(backgroundScope) }
        runCurrent()
        val slot = SessionSlot(session, acc)

        slot.sendMessage("question")
        session.events.emit(ChatEvent.ThinkingChunk("before tool"))
        runCurrent()
        assertTrue((slot.messages().last() as ChatEntry.Thinking).active)
        session.events.emit(
            ChatEvent.ToolCallStarted(
                id = "call-1",
                name = "lookup",
                args = kotlinx.serialization.json.buildJsonObject {},
            ),
        )
        runCurrent()
        assertFalse(slot.messages().filterIsInstance<ChatEntry.Thinking>().single().active)
        assertTrue((slot.messages().last() as ChatEntry.ToolInvocations).invocations.single().running)
        session.events.emit(ChatEvent.ToolCallCompleted("call-1", "lookup", "result", success = false))
        session.events.emit(ChatEvent.ThinkingChunk("after tool"))
        session.events.emit(ChatEvent.Done("answer"))
        runCurrent()

        assertEquals(
            listOf(
                ChatEntry.UserMessage::class,
                ChatEntry.TurnActivity::class,
                ChatEntry.AssistantMessage::class,
            ),
            slot.messages().map { it::class },
        )
        val activity = slot.messages()[1] as ChatEntry.TurnActivity
        assertEquals(1, activity.toolCount)
        assertEquals(
            listOf(ChatEntry.Thinking::class, ChatEntry.ToolInvocations::class, ChatEntry.Thinking::class),
            activity.activities.map { it::class },
        )
        val tool = (activity.activities[1] as ChatEntry.ToolInvocations).invocations.single()
        assertEquals("result", tool.toolResult)
        assertEquals(false, tool.toolSuccess)
        assertFalse(tool.running)
    }

    @Test fun interruptedToolStaysIdleWhenAnotherTurnStarts() = runTest {
        val session = FakeSession()
        val acc = ChatAccumulator(session).also { it.startIn(backgroundScope) }
        runCurrent()
        val slot = SessionSlot(session, acc)
        slot.sendMessage("first")
        session.events.emit(ChatEvent.ToolCallStarted("call", "lookup", kotlinx.serialization.json.buildJsonObject {}))
        runCurrent()
        fun running() = slot.messages().filterIsInstance<ChatEntry.ToolInvocations>().single().invocations.single().running
        assertTrue(running())
        acc.failTurn("disconnected")
        assertFalse(running())
        slot.sendMessage("next")
        assertFalse(running())
    }

    @Test fun regeneratingLoadedHistoryReplacesOnlyTheLastReply() = runTest {
        val session = FakeSession()
        val acc = ChatAccumulator(session).also { it.startIn(backgroundScope) }
        runCurrent()
        val slot = SessionSlot(session, acc, history)
        slot.prepareRegenerate()
        assertEquals(listOf(history.first()), slot.messages())
        session.events.emit(ChatEvent.Done("replacement"))
        runCurrent()
        assertEquals(2, slot.messages().size)
        assertEquals("replacement", (slot.messages().last() as ChatEntry.AssistantMessage).content)
    }

    @Test fun completedThinkingWithoutToolsStillCollapsesWithZeroToolCount() = runTest {
        val session = FakeSession()
        val acc = ChatAccumulator(session).also { it.startIn(backgroundScope) }
        runCurrent()
        val slot = SessionSlot(session, acc)

        slot.sendMessage("question")
        session.events.emit(ChatEvent.ThinkingChunk("thinking"))
        session.events.emit(ChatEvent.Done("answer"))
        runCurrent()

        val activity = slot.messages().filterIsInstance<ChatEntry.TurnActivity>().single()
        assertEquals(0, activity.toolCount)
        assertEquals("thinking", (activity.activities.single() as ChatEntry.Thinking).content)
    }

    @Test fun profileSearchCardIsFilteredFromLiveAndRestoredReplies() = runTest {
        val raw = Json.parseToJsonElement(
            """{"version":1,"blocks":[{"type":"profile","title":"User profile"},{"type":"markdown","text":"visible"}]}""",
        )
        val session = FakeSession()
        val accumulator = ChatAccumulator(session).also { it.startIn(backgroundScope) }
        runCurrent()
        val slot = SessionSlot(session, accumulator)
        slot.sendMessage("question")
        session.events.emit(ChatEvent.ToolCallCompleted("call", "user_profile_search", "result", parseToolPresentation(raw)))
        session.events.emit(ChatEvent.Done("answer"))
        runCurrent()

        val restored = mapPersistedSessionMessages(listOf(SessionMessage(role = "assistant", content = "answer", presentation = raw)))
        for (entries in listOf(restored, slot.messages())) {
            val reply = entries.filterIsInstance<ChatEntry.AssistantMessage>().single()
            assertEquals("answer", reply.content)
            assertEquals(listOf(ContentBlock.Markdown("visible")), reply.presentation?.blocks)
        }
    }

    @Test fun legacyStructuredAssistantContentRestoresThinkingAndTools() {
        val messages = listOf(
            SessionMessage(role = "user", content = "question"),
            SessionMessage(
                role = "assistant",
                content = """{"tool_calls":[{"id":"call-1","name":"lookup","arguments":"{\"q\":\"x\"}"}],"reasoning_content":"thinking"}""",
            ),
            SessionMessage(
                role = "tool",
                content = """{"tool_call_id":"call-1","name":"lookup","content":"result"}""",
            ),
            SessionMessage(role = "assistant", content = "answer"),
        )

        val entries = mapPersistedSessionMessages(messages)
        assertEquals(listOf(ChatEntry.UserMessage::class, ChatEntry.TurnActivity::class, ChatEntry.AssistantMessage::class), entries.map { it::class })
        val activity = entries[1] as ChatEntry.TurnActivity
        assertEquals(1, activity.toolCount)
        assertEquals(ChatEntry.Thinking::class, activity.activities.first()::class)
        val invocation = activity.activities.filterIsInstance<ChatEntry.ToolInvocations>().single().invocations.single()
        assertEquals("lookup", invocation.toolName)
        assertEquals("{\"q\":\"x\"}", invocation.toolArgs)
        assertEquals("result", invocation.toolResult)
    }

    @Test fun persistedTimelineRestoresActivitiesBeforeAssistant() {
        val entries = mapPersistedSessionMessages(
            listOf(
                SessionMessage(role = "user", content = "question"),
                SessionMessage(
                    role = "assistant",
                    content = "answer",
                    timeline = Json.parseToJsonElement(
                        """{"version":1,"events":[{"kind":"thinking","content":"think"},{"kind":"tool_call","id":"call-1","name":"lookup","args":"{}"},{"kind":"tool_result","id":"call-1","name":"lookup","output":"result","success":false}]}""",
                    ),
                ),
            ),
        )
        val activity = entries[1] as ChatEntry.TurnActivity
        assertEquals(1, activity.toolCount)
        assertEquals("think", (activity.activities.first() as ChatEntry.Thinking).content)
        val tool = (activity.activities[1] as ChatEntry.ToolInvocations).invocations.single()
        assertEquals("result", tool.toolResult)
        assertEquals(false, tool.toolSuccess)
        assertFalse(tool.running)
    }

    @Test fun mediaPresentationSurvivesATurnWithoutAssistantText() = runTest {
        val session = FakeSession()
        val acc = ChatAccumulator(session).also { it.startIn(backgroundScope) }
        runCurrent()
        val slot = SessionSlot(session, acc)
        val presentation = parseToolPresentation(
            Json.parseToJsonElement(
                """{"version":2,"blocks":[{"type":"media","kind":"image","status":"done","items":[{"media_id":"med_abc","mime":"image/png","bytes":3,"name":"a.png"}]}]}""",
            ),
        )

        acc.addUserMessage("show image")
        session.events.emit(ChatEvent.ToolCallStarted("call-1", "media_present", kotlinx.serialization.json.buildJsonObject {}))
        session.events.emit(ChatEvent.ToolCallCompleted("call-1", "media_present", "已请求", presentation = presentation))
        session.events.emit(ChatEvent.Done(""))
        runCurrent()

        val assistant = slot.messages().filterIsInstance<ChatEntry.AssistantMessage>().single()
        assertEquals("", assistant.content)
        assertEquals(listOf(ContentBlock.Media::class), assistant.presentation?.blocks?.map { it::class })
    }

    @Test fun automaticSendRejectsThePreviousSessionAndWaitsForAnIdleTurn() {
        val session = FakeSession()
        val acc = ChatAccumulator(session)
        val slot = SessionSlot(session, acc)
        assertFalse(slot.sendMessage("task", expectedSessionId = "target"))
        assertTrue(slot.messages().isEmpty())
        session.sessionInfo.value = SessionInfo("target", null, false, 0)
        assertTrue(slot.sendMessage("task", expectedSessionId = "target"))
        assertFalse(slot.sendMessage("duplicate", expectedSessionId = "target"))
        assertEquals(listOf("task"), session.sentMessages)
    }

    @Test fun retryOnConnectedSessionRegeneratesWithoutDuplicatingUserMessage() {
        val session = FakeSession()
        val acc = ChatAccumulator(session)
        val slot = SessionSlot(session, acc)
        slot.sendMessage("question")
        acc.failTurn("Unauthorized")
        slot.regenerate()
        assertEquals(1, session.regenerationCount)
        assertEquals(1, slot.messages().filterIsInstance<ChatEntry.UserMessage>().size)
        assertTrue(acc.isGenerating.value)
        assertNull(acc.error.value)
    }

    @Test fun sessionSwitchVersionIsHandledOnlyOnceAcrossScreenRecreation() {
        val gate = SessionSwitchVersionGate()

        assertTrue(gate.tryAcquire(7))
        assertFalse(gate.tryAcquire(7))
        assertTrue(gate.tryAcquire(8))
    }

    @Test fun regenerateRegistersGenerationBeforeWritingToSocket() {
        val session = FakeSession()
        val acc = ChatAccumulator(session)
        val registered = mutableListOf<Boolean>()
        val slot = SessionSlot(session, acc, onGenerationStateChanged = { registered += it })
        slot.sendMessage("question")
        acc.failTurn("failed")
        registered.clear()

        var registeredBeforeCall = false
        session.onRegenerate = {
            registeredBeforeCall = registered.lastOrNull() == true
        }
        slot.regenerate()

        assertTrue(registeredBeforeCall)
        assertEquals(listOf(true), registered)
        assertEquals(1, session.regenerationCount)
    }

    @Test fun failedRegenerateClearsSynchronousGenerationRegistration() {
        val session = FakeSession().apply {
            regenerateFailure = IllegalStateException("socket closed")
        }
        val acc = ChatAccumulator(session)
        val registered = mutableListOf<Boolean>()
        val slot = SessionSlot(session, acc, onGenerationStateChanged = { registered += it })
        slot.sendMessage("question")
        acc.failTurn("failed")
        registered.clear()

        slot.regenerate()

        assertEquals(listOf(true, false), registered)
        assertEquals("socket closed", acc.error.value)
        assertFalse(acc.isGenerating.value)
    }

    @Test fun liveTodoWriteUpdatesAndNextUserClears() = runTest {
        val session = FakeSession()
        val acc = ChatAccumulator(session).also { it.startIn(backgroundScope) }
        runCurrent()
        val slot = SessionSlot(session, acc)

        slot.sendMessage("question")
        val args = Json.parseToJsonElement(
            """{"todos":[
                {"content":"read code","status":"completed"},
                {"content":"write implementation","status":"in_progress"}
            ]}""",
        ).jsonObject
        session.events.emit(ChatEvent.ToolCallStarted("c1", "todo_write", args))
        session.events.emit(
            ChatEvent.ToolCallCompleted("c1", "todo_write", "Todo list updated (1/2).", success = true),
        )
        session.events.emit(ChatEvent.Done("answer"))
        runCurrent()

        assertEquals(
            listOf(
                TodoItem("read code", TodoStatus.COMPLETED),
                TodoItem("write implementation", TodoStatus.IN_PROGRESS),
            ),
            foldTodos(slot.messages()),
        )

        slot.sendMessage("next")
        runCurrent()
        assertNull(foldTodos(slot.messages()))
    }

    private class FakeSession : ClawSeedSession {
        val sentMessages = mutableListOf<String>()
        var regenerationCount = 0
        var onRegenerate: (() -> Unit)? = null
        var regenerateFailure: Throwable? = null
        override val connectionState = MutableStateFlow(ConnectionState.CONNECTED)
        override val sessionInfo = MutableStateFlow<SessionInfo?>(null)
        override val events = MutableSharedFlow<ChatEvent>()
        override val tools = ToolRegistry()
        override val gateway = GatewayClient("http://localhost")
        override suspend fun connect(sessionId: String?, persona: String?) = Unit
        override suspend fun disconnect() = Unit
        override fun sendMessage(content: String, debug: Boolean) { sentMessages.add(content) }
        override fun regenerate(debug: Boolean) {
            regenerationCount++
            onRegenerate?.invoke()
            regenerateFailure?.let { throw it }
        }
        override suspend fun abort() = Unit
        override fun close() = Unit
    }
}
