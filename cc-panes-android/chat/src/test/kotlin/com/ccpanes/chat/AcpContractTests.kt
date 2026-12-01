package com.ccpanes.chat

import com.ccpanes.core.AcpChatPhase
import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.CoreJson
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.serialization.builtins.ListSerializer

/** docs/112 §3 定稿契约：user_prompt 去重、*_resolved 收卡、floorSeq、嵌套详情、configOptions、列表字段。 */
class AcpContractTests {
    private val f = EventFactory()
    private val s = AcpChatState()

    private fun userPrompt(text: String, id: String?, origin: String): AcpEvent {
        val payload = mutableMapOf<String, Any?>("origin" to origin, "blocks" to listOf(mapOf("type" to "text", "text" to text)))
        if (id != null) payload["promptId"] = id
        return f.event("user_prompt", payload)
    }

    @Test
    fun ownPromptEchoIsDedupedByPromptId() {
        s.addLocalUser("你好", promptId = "p1")
        assertTrue(s.items[0].promptPending)
        s.apply(userPrompt("你好", id = "p1", origin = "mobile"))
        assertEquals(listOf<ChatItemKind>(ChatItemKind.User("你好")), s.kinds())
        assertFalse(s.items[0].promptPending)
        // 适配器若再回显 user_message_chunk，仍被吞掉
        s.apply(f.update(userChunk("你好")))
        assertEquals(1, s.items.size)
    }

    @Test
    fun remotePromptInsertsBubbleWithOrigin() {
        s.apply(userPrompt("跑下测试", id = "desk-1", origin = "desktop"))
        s.apply(f.update(userChunk("跑下测试")))
        s.apply(f.chunk("好的"))
        assertEquals(listOf(ChatItemKind.User("跑下测试"), ChatItemKind.Assistant("好的")), s.kinds())
        assertEquals("desktop", s.items[0].origin)
        assertEquals("mac-mini", AcpOrigin.label("device:mac-mini"))
        assertEquals("Bot reviewer", AcpOrigin.label("bot:reviewer"))
        assertEquals("其他端", AcpOrigin.label(null))
    }

    @Test
    fun permissionResolvedElsewhereRemovesCardWithNotice() {
        s.apply(
            f.event(
                "permission_request",
                mapOf("requestKey" to "k1", "params" to mapOf("toolCall" to mapOf("title" to "rm -rf build"), "options" to emptyList<Any>())),
            ),
        )
        assertNotNull(s.dockedCard)
        s.apply(f.event("permission_resolved", mapOf("requestKey" to "k1", "optionId" to "allow", "by" to "desktop")))
        assertNull(s.dockedCard)
        assertEquals(ChatItemKind.Notice("「rm -rf build」已在电脑端处理"), s.items.last().kind)
        // 未知 key 幂等
        s.apply(f.event("permission_resolved", mapOf("requestKey" to "zzz", "by" to "desktop")))
        assertEquals(1, s.items.size)
    }

    @Test
    fun elicitationResolvedRemovesQuestion() {
        s.apply(f.event("elicitation_request", mapOf("requestKey" to "q1", "params" to mapOf("message" to "选哪个？"))))
        assertNotNull(s.dockedCard)
        s.apply(f.event("elicitation_resolved", mapOf("requestKey" to "q1", "by" to "desktop")))
        assertNull(s.dockedCard)
    }

    @Test
    fun resetFloorSeqIsFirstRetainedSeq() {
        s.apply(AcpFrame.Reset(snapshot = jsonOf(mapOf("chatId" to "c", "phase" to "ready")), floorSeq = 100))
        assertEquals(99, s.lastSeq)
        val payload = mapOf(
            "update" to mapOf("sessionUpdate" to "agent_message_chunk", "content" to mapOf("type" to "text", "text" to "保留的首条")),
        )
        assertTrue(s.apply(AcpEvent(seq = 100, kind = "update", payload = jsonOf(payload))))
        assertEquals(listOf<ChatItemKind>(ChatItemKind.Assistant("保留的首条")), s.kinds())
    }

    @Test
    fun detailIsNestedSnapshot() {
        val detail = AcpChatSnapshot.parseDetail(parseJson("""{"snapshot":{"chatId":"c1","phase":"generating"},"lastSeq":57}""")!!)
        assertEquals("c1", detail.snapshot.chatId)
        assertEquals(AcpChatPhase.Generating, detail.snapshot.phase)
        assertEquals(57, detail.lastSeq)
    }

    @Test
    fun configOptionsHideLegacyCategories() {
        val snapshot = AcpChatSnapshot(
            jsonOf(
                mapOf(
                    "models" to mapOf("currentModelId" to "opus", "availableModels" to listOf(mapOf("modelId" to "opus"))),
                    "configOptions" to listOf(
                        mapOf(
                            "configId" to "model", "category" to "model", "type" to "select", "currentValue" to "opus",
                            "options" to listOf(mapOf("value" to "opus")),
                        ),
                        mapOf(
                            "configId" to "thinking", "name" to "思考", "category" to "thought_level", "currentValue" to "high",
                            "options" to listOf(mapOf("value" to "low"), mapOf("value" to "high", "name" to "高")),
                        ),
                        mapOf("configId" to "toggle", "type" to "boolean", "currentValue" to "x", "options" to listOf(mapOf("value" to "x"))),
                        mapOf("configId" to "empty", "type" to "select", "options" to emptyList<Any>()),
                    ),
                ),
            ),
        )
        val options = snapshot.configOptions
        assertEquals(listOf("thinking"), options.map { it.configId })
        assertEquals("high", options[0].currentValue)
        assertEquals(listOf(AcpChoice("low", "low"), AcpChoice("high", "高")), options[0].choices)
    }

    /** claude-agent-acp 线上形状：`id`（不是 configId），legacy `modes` 在时隐藏 mode 类别。 */
    @Test
    fun configOptionsAcceptAcpWireId() {
        val snapshot = AcpChatSnapshot(
            jsonOf(
                mapOf(
                    "modes" to mapOf("currentModeId" to "default", "availableModes" to listOf(mapOf("id" to "default", "name" to "Manual"))),
                    "configOptions" to listOf(
                        mapOf(
                            "id" to "mode", "category" to "mode", "type" to "select", "currentValue" to "default",
                            "options" to listOf(mapOf("value" to "default")),
                        ),
                        mapOf(
                            "id" to "model", "name" to "Model", "category" to "model", "type" to "select", "currentValue" to "haiku",
                            "options" to listOf(mapOf("value" to "sonnet"), mapOf("value" to "haiku", "name" to "Haiku")),
                        ),
                        mapOf(
                            "id" to "agent", "name" to "Agent", "type" to "select", "currentValue" to "default",
                            "options" to listOf(mapOf("value" to "default")),
                        ),
                    ),
                ),
            ),
        )
        val options = snapshot.configOptions
        assertEquals(listOf("model", "agent"), options.map { it.configId })
        assertEquals("haiku", options[0].currentValue)
    }

    @Test
    fun promptBodyCarriesPromptId() {
        val body = AcpClient.promptBody("hi", promptId = "android-1")
        assertEquals("android-1", body["promptId"].string)
        assertEquals("hi", body["blocks"].array?.first()["text"].string)
        assertEquals("""{"blocks":[{"type":"text","text":"hi"}],"promptId":"android-1"}""", AcpClient.encode(body))
    }

    @Test
    fun pathSegmentEncoding() {
        assertEquals("bot-reviewer", AcpClient.encodePathSegment("bot-reviewer"))
        assertEquals("a%20b%2Fc", AcpClient.encodePathSegment("a b/c"))
    }

    @Test
    fun summaryListFields() {
        val json = """[{"chatId":"bot-reviewer","engineId":"claude","status":"ready","lastSeq":3,"origin":"bot","pendingPermissions":2,"botId":"reviewer","updatedAt":1},{"chatId":"mobile-1","engineId":"codex","origin":"mobile"}]"""
        val list = CoreJson.decodeFromString(ListSerializer(AcpChatSummary.serializer()), json)
        assertTrue(list[0].isBot)
        assertEquals("reviewer", list[0].botId)
        assertEquals(2, list[0].pendingPermissions)
        assertFalse(list[1].isBot)
        assertTrue(list[1].isMobile)
    }

    @Test
    fun historyEntryDecodes() {
        val json = """[{"acpSessionId":"h1","engineId":"claude","cwd":"/w","title":"t","updatedAt":1700000000000,"extra":1}]"""
        val list = CoreJson.decodeFromString(ListSerializer(AcpHistoryEntry.serializer()), json)
        assertEquals("h1", list[0].id)
        assertEquals(1_700_000_000_000, list[0].updatedDate?.toEpochMilli())
        assertNull(list[0].createdAt)
    }
}

/** mock 端到端：user_prompt 回显 / permission_resolved / config 路由都走一遍。 */
class AcpMockContractTests {
    @Test
    fun mockEmitsUserPromptAndPermissionResolved() = sessionTest { scope ->
        val session = AcpChatSession("mock-done", MockAcpService(), canWrite = true, scope = scope)
        session.attach()
        waitUntil { session.isLiveAndReady && session.state.items.size >= 5 }
        assertEquals("desktop", session.state.items.first().origin, "剧本以电脑端 user_prompt 开场")
        assertTrue(session.state.items.any { it.kind == ChatItemKind.Notice("「编辑 OutputSequencerTests.swift」已在电脑端处理") })
        session.detach()
    }

    @Test
    fun mockConfigOptionRoundTrip() = sessionTest { scope ->
        val service = MockAcpService()
        val created = service.create("claude", "/tmp/x", null)
        val session = AcpChatSession(created.chatId!!, service, canWrite = true, scope = scope)
        session.attach()
        waitUntil { session.isLiveAndReady }
        assertEquals("medium", session.state.snapshot?.configOptions?.first()?.currentValue)
        session.setConfigOption("thinking", "high")
        waitUntil { session.state.snapshot?.configOptions?.first()?.currentValue == "high" }
        session.detach()
    }

    @Test
    fun chatListModelLoadsFromMock() = sessionTest { _ ->
        val model = ChatListModel(MockAcpService())
        model.computerId = "mac"
        model.reload()
        assertTrue(model.loaded)
        assertEquals(listOf("mock-live", "mock-done", "bot-reviewer"), model.chats.map { it.chatId })
        assertEquals(1, model.pendingTotal)
        assertEquals(1, model.pendingNonBot)
        assertEquals(2, model.visibleHistory.size)
        assertEquals(3, model.engines.size)
        val route = model.create("claude", "/tmp/proj")
        assertEquals(ChatRoute(route.chatId, "proj", "claude", "mac"), route)
        assertEquals(4, model.chats.size)
        assertEquals("给 OutputSequencer 补 reset 测试", model.route(model.chats.first { it.chatId == "mock-live" }).title)
    }
}
