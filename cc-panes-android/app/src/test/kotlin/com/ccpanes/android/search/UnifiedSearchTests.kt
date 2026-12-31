package com.ccpanes.android.search

import com.ccpanes.android.HomeDestination
import com.ccpanes.chat.AcpHistoryEntry
import com.ccpanes.chat.ChatRoute
import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.CoreJson
import com.ccpanes.core.LayoutSnapshot
import com.ccpanes.core.MirrorCard
import com.ccpanes.core.MirrorGroup
import com.ccpanes.core.MirrorGroupKind
import com.ccpanes.core.SessionInfo
import com.ccpanes.core.Workspace
import com.ccpanes.core.buildMirrorState
import com.ccpanes.local.LocalChatListItem
import java.time.Instant
import kotlin.test.assertEquals
import kotlin.test.assertIs
import kotlin.test.assertTrue
import org.junit.Test

/** 统一搜索（iOS `HomeShellTests` 的搜索段 + `AgentChatMirrorTests` / `LocalLLMTests` 里涉及搜索的用例）。 */
class UnifiedSearchTests {
    private val mac = UnifiedSearch.Tag("m", "MacBook")
    private val pc = UnifiedSearch.Tag("p", "台式机")

    private fun chat(id: String, title: String, pending: Int = 0, session: String? = null) = AcpChatSummary(
        chatId = id, engineId = "claude", cwd = "/w/$title", title = title, acpSessionId = session,
        pendingPermissions = pending,
    )

    private fun workspace(name: String, projects: List<String>): Workspace {
        val items = projects.joinToString(",") { """{"id":"$it","path":"/code/$it"}""" }
        return CoreJson.decodeFromString(Workspace.serializer(), """{"id":"$name","name":"$name","projects":[$items]}""")
    }

    private fun card(id: String, title: String, status: String = "idle") = MirrorCard(
        sessionId = id, title = title,
        info = SessionInfo(sessionId = id, status = status, lastOutputAt = 0, updatedAt = 0),
        projectName = title,
    )

    private fun layout(title: String, vararg cards: MirrorCard) =
        MirrorGroup(kind = MirrorGroupKind.Layout, title = title, cards = cards.toList())

    @Test
    fun testSearchGroupsByKindAndTagsComputer() {
        val corpus = UnifiedSearch.Corpus(
            computers = listOf(
                UnifiedSearch.Computer(
                    tag = mac, chats = listOf(chat("c1", "cc-pane 重构")),
                    workspaces = listOf(workspace("main", listOf("cc-pane"))),
                    mirror = listOf(layout("布局1", card("s1", "cc-pane"))),
                ),
                UnifiedSearch.Computer(tag = pc, chats = listOf(chat("c2", "周报"))),
            ),
        )
        val sections = UnifiedSearch.results("cc", corpus)
        assertEquals(
            listOf(UnifiedSearch.Kind.Chats, UnifiedSearch.Kind.Projects, UnifiedSearch.Kind.Terminals),
            sections.map { it.kind },
        )
        assertEquals(mac, sections[0].hits.first().tag)
        // 项目结果应跳到工作区启动 sheet
        assertEquals(
            HomeDestination.Project(computerId = "m", workspaceId = "main", projectId = "cc-pane"),
            sections[1].hits[0].destination,
        )
        val terminal = assertIs<HomeDestination.Terminal>(sections[2].hits[0].destination)
        assertEquals("m", terminal.route.computerId)
    }

    @Test
    fun testSearchByComputerNameAndRanking() {
        val corpus = UnifiedSearch.Corpus(
            computers = listOf(
                UnifiedSearch.Computer(tag = mac, chats = listOf(chat("a", "xx 周报"), chat("b", "周报"))),
                UnifiedSearch.Computer(tag = pc, chats = listOf(chat("c", "整理"))),
            ),
        )
        // 前缀命中排在包含之前
        assertEquals(listOf("m|chat:b", "m|chat:a"), UnifiedSearch.results("周报", corpus)[0].hits.map { it.id })
        // 电脑名作为次要字段：只看那台电脑
        assertEquals(listOf("p|chat:c"), UnifiedSearch.results("台式机", corpus)[0].hits.map { it.id })
        // 多词：每个词都要命中
        assertTrue(UnifiedSearch.results("周报 台式机", corpus).isEmpty())
    }

    @Test
    fun testHistoryHidesLiveAndRanksAfterChats() {
        val live = chat("c", "deploy", session = "s1")
        val corpus = UnifiedSearch.Corpus(
            computers = listOf(
                UnifiedSearch.Computer(
                    tag = mac, chats = listOf(live),
                    history = listOf(
                        AcpHistoryEntry(acpSessionId = "s1", engineId = "claude", cwd = "/w", title = "deploy"),
                        AcpHistoryEntry(acpSessionId = "s2", engineId = "claude", cwd = "/w", title = "deploy old"),
                    ),
                ),
            ),
        )
        val hits = UnifiedSearch.results("deploy", corpus)[0].hits
        assertEquals(listOf("m|chat:c", "m|history:s2"), hits.map { it.id })
        val resume = assertIs<HomeDestination.Resume>(hits[1].destination)
        assertEquals("m", resume.computerId)
    }

    @Test
    fun testEmptyQuerySuggestsPendingAndWaiting() {
        val corpus = UnifiedSearch.Corpus(
            computers = listOf(
                UnifiedSearch.Computer(
                    tag = mac, chats = listOf(chat("a", "x", pending = 2), chat("b", "y")),
                    mirror = listOf(layout("L", card("w", "t", status = "waitingInput"), card("i", "u"))),
                ),
            ),
        )
        val sections = UnifiedSearch.results("  ", corpus)
        assertEquals(listOf(UnifiedSearch.Kind.Attention), sections.map { it.kind })
        assertEquals(listOf("m|chat:a", "m|terminal:w"), sections[0].hits.map { it.id })
    }

    @Test
    fun testSearchTruncatesButKeepsTotal() {
        val chats = (0 until 30).map { chat("c$it", "task $it") }
        val corpus = UnifiedSearch.Corpus(computers = listOf(UnifiedSearch.Computer(tag = mac, chats = chats)))
        val section = UnifiedSearch.results("task", corpus, limit = 5)[0]
        assertEquals(5, section.hits.size)
        assertEquals(30, section.total)
    }

    @Test
    fun testTokenizeAndScore() {
        assertEquals(listOf("周报", "mac"), UnifiedSearch.tokenize("  周报\u3000Mac\n"))
        assertEquals(0, UnifiedSearch.score(listOf("deploy"), "Deploy", emptyList()))
        assertEquals(1, UnifiedSearch.score(listOf("dep"), "deploy", emptyList()))
        assertEquals(2, UnifiedSearch.score(listOf("ploy"), "deploy", emptyList()))
        assertEquals(4, UnifiedSearch.score(listOf("mac"), "deploy", listOf(null, "MacBook")))
        assertEquals(null, UnifiedSearch.score(listOf("dep", "nope"), "deploy", listOf("x")))
    }

    // region iOS AgentChatMirrorTests.testSearchDoesNotDuplicateLiveChat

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
      ]}}
    ]}}
    """

    @Test
    fun testSearchDoesNotDuplicateLiveChat() {
        val chats = listOf(
            AcpChatSummary(
                chatId = "chat-a", engineId = "claude", cwd = "/w/cc-pane", title = "补测试", acpSessionId = "acp-chat-a",
                status = "ready", lastSeq = 3, origin = "desktop", updatedAt = 1_700_000_000_000, pendingPermissions = 1,
            ),
        )
        val state = buildMirrorState(
            LayoutSnapshot.parse(snapshotJSON), emptyList(), emptyMap(), chats = chats,
            now = Instant.parse("2026-11-28T06:00:10Z"),
        )
        val corpus = UnifiedSearch.Corpus(
            computers = listOf(UnifiedSearch.Computer(tag = UnifiedSearch.Tag("mac", "Mac"), chats = chats, mirror = state.groups)),
        )
        val ids = UnifiedSearch.results("补测试", corpus).flatMap { it.hits }.map { it.id }
        assertEquals(listOf("mac|chat:chat-a"), ids, "活对话只在对话分组出现一次")
        // 未运行的对话标签只在终端分组出现，点按去对话
        val hit = UnifiedSearch.results("修登录", corpus).first().hits.first()
        val destination = assertIs<HomeDestination.Chat>(hit.destination)
        assertEquals("chat-b", destination.route.chatId)
        // 空查询的「需要你处理」：待审批只按对话列一次
        assertEquals(listOf("mac|chat:chat-a"), UnifiedSearch.suggestions(corpus).first().hits.map { it.id })
    }

    // endregion

    /** iOS LocalLLMTests.testUnifiedSearchFindsLocalChats */
    @Test
    fun testUnifiedSearchFindsLocalChats() {
        val item = LocalChatListItem(
            id = "x", title = "旅行计划", preview = "去京都", updatedAt = Instant.now(), providerName = "Relay",
            modelId = "m", isGenerating = false, hasError = false,
        )
        val sections = UnifiedSearch.results("京都", UnifiedSearch.Corpus(local = listOf(item)))
        val hit = assertIs<UnifiedSearch.Hit.Local>(sections.first().hits.first(), "应命中本机对话")
        assertEquals("x", hit.item.id)
        assertEquals(UnifiedSearch.localTag, hit.tag)
        assertEquals(
            HomeDestination.Chat(
                ChatRoute(chatId = "x", title = "旅行计划", engineId = "local", computerId = LocalChatListItem.computerId),
            ),
            hit.destination,
        )
    }

    @Test
    fun testSearchFindsTheLastPrompt() {
        val terminal = card("s1", "api").let { it.copy(info = it.info.copy(lastPrompt = "登录加限流")) }
        val corpus = UnifiedSearch.Corpus(
            computers = listOf(
                UnifiedSearch.Computer(
                    tag = mac, chats = listOf(chat("c1", "对话").copy(lastPrompt = "修登录")),
                    mirror = listOf(layout("布局1", terminal)),
                ),
            ),
        )
        assertEquals(
            listOf(UnifiedSearch.Kind.Chats, UnifiedSearch.Kind.Terminals),
            UnifiedSearch.results("登录", corpus).map { it.kind },
        )
    }
}
