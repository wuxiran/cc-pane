package com.ccpanes.core

import java.time.Instant
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/** 桌面布局里的 agent-chat 标签进镜像：chatId = 标签 id，join `/api/acp/chats`，不与对话列表重复。 */
class AgentChatMirrorTests {
    private fun decode(json: String) = LayoutSnapshot.parse(json)

    /** 真实形态：桌面 Tab 全字段落进快照（`exportLayoutSnapshotPayload` 不裁字段）。 */
    private val snapshotJSON = """
    {"savedAt":"2026-11-28T06:00:00Z","payload":{"currentLayoutId":"L1","layouts":[
      {"id":"L1","name":"main","rootPane":{"type":"split","direction":"horizontal","children":[
        {"type":"panel","id":"p1","activeTabId":"chat-a","tabs":[
          {"id":"term-1","contentType":"terminal","title":"cc-pane (Claude)","projectPath":"/w/cc-pane","sessionId":"S1"},
          {"id":"chat-a","contentType":"agent-chat","title":"Agent Chat","projectPath":"/w/cc-pane","sessionId":null,
           "agentEngineId":"claude"}
        ]},
        {"type":"panel","id":"p2","tabs":[
          {"id":"chat-b","contentType":"agent-chat","title":"修登录","projectPath":"/w/web","sessionId":null},
          {"id":"bot-reviewer","contentType":"agent-chat","title":"评审 Bot","projectPath":"","sessionId":null}
        ]}
      ]}},
      {"id":"S-star","name":"★","kind":"starred","rootPane":{"id":"p9","tabs":[
        {"id":"chat-a","contentType":"agent-chat","title":"Agent Chat","projectPath":"/w/cc-pane","sessionId":null}
      ]}}
    ]}}
    """

    private val now = Instant.parse("2026-11-28T06:00:10Z")

    private fun summary(id: String, engine: String, status: String, pending: Int = 0, title: String? = null) =
        AcpChatSummary(
            chatId = id, engineId = engine, cwd = "/w/cc-pane", title = title, acpSessionId = "acp-$id",
            status = status, lastSeq = 3, origin = "desktop", updatedAt = 1_700_000_000_000,
            pendingPermissions = pending,
        )

    @Test
    fun testCollectsAgentChatTabsWithTabIdAsChatId() {
        val cards = collectSessionCards(decode(snapshotJSON))
        assertEquals(listOf("S1", "chat-a", "chat-b", "bot-reviewer"), cards.map { it.sessionId }, "星标镜像去重")
        val chat = cards.first { it.sessionId == "chat-a" }
        assertEquals(SessionCard.Kind.AgentChat, chat.kind)
        assertEquals("claude", chat.cliTool, "标签上的引擎预选")
        assertEquals(1, chat.paneOrdinal)
        assertTrue(chat.isActiveLeaf, "pane 当前标签")
        assertEquals(SessionCard.Kind.Terminal, cards.first { it.sessionId == "S1" }.kind)
        assertEquals("评审 Bot", cards.first { it.sessionId == "bot-reviewer" }.title)
    }

    @Test
    fun testMissingContentTypeFallsBackSafely() {
        val json = """
        {"payload":{"layouts":[{"id":"L","name":"n","rootPane":{"id":"p","tabs":[
          {"id":"legacy","title":"old","projectPath":"/a","sessionId":"S-legacy"},
          {"id":"blank","title":"Agent Chat","projectPath":"/a"}
        ]}}]}}
        """
        val snapshot = decode(json)
        val tabs = collectPanels(snapshot.layouts[0].rootPane)[0].tabs
        assertEquals(listOf("", ""), tabs.map { it.contentType }, "缺失回落空串")
        assertTrue(tabs[0].isTerminal, "带会话 id 的按终端兜底")
        assertFalse(tabs[1].isTerminal)
        assertFalse(tabs[1].isAgentChat, "contentType 缺失不猜成对话")
        assertEquals(listOf("S-legacy"), collectSessionCards(snapshot).map { it.sessionId })
    }

    @Test
    fun testJoinsLiveChatsAndMarksPhase() {
        val chats = listOf(
            summary("chat-a", engine = "codex", status = "generating", pending = 2, title = "补测试"),
            summary("chat-b", engine = "claude", status = "ready"),
        )
        val state = buildMirrorState(
            decode(snapshotJSON), listOf(SessionInfo(sessionId = "S1", status = "waitingInput")),
            emptyMap(), chats = chats, now = now,
        )
        val cards = state.groups.first().cards
        assertEquals(listOf("S1", "chat-a", "chat-b", "bot-reviewer"), cards.map { it.sessionId })

        val a = cards[1]
        assertEquals(MirrorChat.Liveness.Live, a.chat?.liveness)
        assertEquals("codex", a.cliTool, "活对话的引擎以服务端为准")
        assertEquals("补测试", a.displayTitle, "默认标题换成会话标题")
        assertEquals(SessionPhase.Waiting, a.phase, "待审批 = 等待处理")
        assertEquals("2 待审批", a.chat?.capsuleText)
        assertEquals("cc-pane", a.projectName)
        assertEquals("acp", a.info.runtimeKind)

        val b = cards[2]
        assertEquals("修登录", b.displayTitle, "用户起的标签名保留")
        assertEquals(SessionPhase.Idle, b.phase)
        assertEquals("就绪", b.chat?.capsuleText)

        val bot = cards[3]
        assertEquals(MirrorChat.Liveness.NotRunning, bot.chat?.liveness, "活列表里没有 = 未运行")
        assertEquals(SessionPhase.Exited, bot.phase)
        assertEquals("未运行", bot.chat?.capsuleText)

        assertEquals(1, state.waitingCount, "对话的待审批算在「对话」tab，终端角标只数终端")
        assertEquals(1, state.desktopProjectCounts[normalizeProjectPath("/w/cc-pane")], "电脑在跑 N 只数终端")
        assertEquals(PhaseCounts(waiting = 2, idle = 1, exited = 1), state.groups.first().counts)
        assertEquals(SessionPhase.Waiting, state.groups.first().phase(ofPane = 1))
        assertEquals(SessionPhase.Idle, state.groups.first().phase(ofPane = 2))
    }

    @Test
    fun testUnknownLivenessWhenChatListUnavailable() {
        val state = buildMirrorState(decode(snapshotJSON), emptyList(), emptyMap(), chats = null, now = now)
        val cards = state.groups.flatMap { it.cards }
        assertEquals(listOf("chat-a", "chat-b", "bot-reviewer"), cards.map { it.sessionId }, "终端不在活会话被跳过，对话卡照出")
        assertTrue(cards.all { it.chat?.liveness == MirrorChat.Liveness.Unknown && it.phase == SessionPhase.Idle })
        assertEquals("对话", cards.first().chat?.capsuleText)
    }

    @Test
    fun testChatPhaseFoldsIntoSessionStatus() {
        fun status(raw: String?) = chatSessionInfo(MirrorChat("c", liveness = MirrorChat.Liveness.Live, status = raw), 1).status
        assertEquals("active", status("generating"))
        assertEquals("active", status("starting"))
        assertEquals("idle", status("ready"))
        assertEquals("exited", status("exited"))
        assertEquals("exited", status("failed"))
        assertEquals("idle", status("something-new"))
        assertEquals("idle", status(null))
        assertEquals("未知", AcpChatPhase.of(null).label)
        assertEquals("something-new", AcpChatPhase.of("something-new").label)
        assertTrue(AcpChatPhase.of("failed").isTerminal)
    }

    @Test
    fun testChatSummaryDecodesWithMissingFields() {
        val chat = CoreJson.decodeFromString(AcpChatSummary.serializer(), """{"chatId":"bot-7","engineId":"claude","cwd":"C:\\w\\proj"}""")
        assertTrue(chat.isBot)
        assertFalse(chat.isMobile)
        assertEquals("proj", chat.displayTitle)
        assertEquals("Cursor", AcpEngineStyle.label("cursor-agent"))
        assertEquals("My Engine", AcpEngineStyle.label("x", listOf(AcpEngineInfo("x", "My Engine", true, ""))))
        assertEquals("x", AcpEngineStyle.label("x"))
    }
}
