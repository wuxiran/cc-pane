package com.ccpanes.android.mirror

import com.ccpanes.android.HomeDestination
import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.LayoutSnapshot
import com.ccpanes.core.MirrorCard
import com.ccpanes.core.SessionInfo
import com.ccpanes.core.buildMirrorState
import java.time.Instant
import kotlin.test.assertEquals
import kotlin.test.assertIs
import kotlin.test.assertNull
import org.junit.Test

/** 镜像卡的去处（iOS `AgentChatMirrorTests.testChatCardRoutesToChatScreen`，去掉 iPad 的 DeckItem 部分）+ 卡片文案。 */
class MirrorCardRoutingTests {
    private val snapshotJSON = """
    {"savedAt":"2026-11-28T06:00:00Z","payload":{"currentLayoutId":"L1","layouts":[
      {"id":"L1","name":"main","rootPane":{"type":"split","direction":"horizontal","children":[
        {"type":"panel","id":"p1","activeTabId":"chat-a","tabs":[
          {"id":"term-1","contentType":"terminal","title":"cc-pane (Claude)","projectPath":"/w/cc-pane","sessionId":"S1"},
          {"id":"chat-a","contentType":"agent-chat","title":"Agent Chat","projectPath":"/w/cc-pane","sessionId":null,
           "agentEngineId":"claude"}
        ]}
      ]}}
    ]}}
    """

    private val now = Instant.parse("2026-11-28T06:00:10Z")

    private fun cards(): List<MirrorCard> {
        val chats = listOf(
            AcpChatSummary(
                chatId = "chat-a", engineId = "claude", cwd = "/w/cc-pane", acpSessionId = "acp-chat-a", status = "ready",
                lastSeq = 3, origin = "desktop", updatedAt = 1_700_000_000_000,
            ),
        )
        val state = buildMirrorState(
            LayoutSnapshot.parse(snapshotJSON), listOf(SessionInfo(sessionId = "S1", status = "idle")), emptyMap(),
            chats = chats, now = now,
        )
        return state.groups.first().cards
    }

    @Test
    fun testChatCardRoutesToChatScreen() {
        val (term, chat) = cards()
        val destination = assertIs<HomeDestination.Chat>(chat.destination(computerId = "mac"))
        assertEquals("chat-a", destination.route.chatId)
        assertEquals("claude", destination.route.engineId)
        assertEquals("mac", destination.route.computerId)
        assertEquals(chat.displayTitle, destination.route.title)
        assertEquals(MirrorRoute.Chat(destination.route), MirrorRoute.of(chat, computerId = "mac"))
    }

    @Test
    fun testTerminalCardRoutesToTerminal() {
        val (term, _) = cards()
        assertNull(term.chatRoute(computerId = "mac"))
        val destination = assertIs<HomeDestination.Terminal>(term.destination(computerId = "mac"))
        assertEquals("S1", destination.route.sessionId)
        assertEquals("cc-pane", destination.route.title, "标题去掉 CLI 后缀")
        assertEquals("mac", destination.route.computerId)
        assertEquals(MirrorRoute.Terminal(destination.route), MirrorRoute.of(term, computerId = "mac"))
    }

    @Test
    fun testCardMetaAndCapsule() {
        val (term, chat) = cards()
        assertEquals("对话 · cc-pane · Claude", mirrorCardMeta(chat, now).substringBeforeLast(" · "))
        assertEquals("就绪", mirrorCardCapsuleText(chat))
        assertNull(mirrorCardCapsuleText(term))
        val running = term.copy(info = SessionInfo(sessionId = "S1", status = "toolRunning", currentToolName = "Bash"), cliTool = "codex")
        assertEquals("Bash", mirrorCardCapsuleText(running))
        assertEquals("Codex", mirrorCardMeta(running, now), "项目名与标题相同时不重复；无时间戳不带时间")
        assertEquals("Shell", mirrorCardMeta(running.copy(cliTool = "none"), now))
    }

    @Test
    fun testSyncAgoText() {
        val saved = Instant.parse("2026-11-28T06:00:00Z")
        assertEquals("电脑镜像", syncAgoText(null, now))
        assertEquals("同步于 刚刚", syncAgoText(saved, saved.plusSeconds(9)))
        assertEquals("同步于 10 秒前", syncAgoText(saved, now))
        assertEquals("同步于 2 分钟前", syncAgoText(saved, saved.plusSeconds(150)))
        assertEquals("同步于 3 小时前", syncAgoText(saved, saved.plusSeconds(3 * 3600 + 5)))
        assertEquals("Claude", cliDisplayName("CLAUDE"))
        assertEquals("gemini", cliDisplayName("gemini"))
    }
}
