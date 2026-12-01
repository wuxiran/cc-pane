package com.ccpanes.chat

import com.ccpanes.core.AcpChatPhase
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import kotlin.test.fail

class AcpChatStateTests {
    private val f = EventFactory()
    private val s = AcpChatState()

    private fun toolCall(index: Int = 0): AcpToolCall =
        (s.items.getOrNull(index)?.kind as? ChatItemKind.ToolCall)?.call ?: fail("not tool call")

    private fun textContent(text: String) = listOf(mapOf("type" to "content", "content" to mapOf("type" to "text", "text" to text)))

    // region chunk 合并

    @Test
    fun adjacentChunksMergeIntoOneBubble() {
        s.apply(f.chunk("Hel"))
        s.apply(f.chunk("lo"))
        assertEquals(listOf<ChatItemKind>(ChatItemKind.Assistant("Hello")), s.kinds())
    }

    @Test
    fun thoughtThenAnswerClosesThought() {
        s.apply(f.chunk("想", thought = true))
        s.apply(f.chunk("一想", thought = true))
        s.apply(f.chunk("答"))
        assertEquals(listOf(ChatItemKind.Thought("想一想", done = true), ChatItemKind.Assistant("答")), s.kinds())
    }

    @Test
    fun chunksFromDifferentParentsDoNotMerge() {
        s.apply(f.chunk("主"))
        s.apply(f.chunk("子", parent = "task-1"))
        assertEquals(2, s.items.size)
        assertEquals("task-1", s.items[1].parentToolCallId)
    }

    @Test
    fun chunkAfterToolCallStartsNewBubble() {
        s.apply(f.chunk("a"))
        s.apply(f.update(mapOf("sessionUpdate" to "tool_call", "toolCallId" to "t1", "title" to "读文件")))
        s.apply(f.chunk("b"))
        assertEquals(3, s.items.size)
        assertEquals(ChatItemKind.Assistant("b"), s.items[2].kind)
    }

    @Test
    fun itemIdIsStableWhileStreaming() {
        s.apply(f.chunk("a"))
        val id = s.items[0].id
        s.apply(f.chunk("b"))
        assertEquals(id, s.items[0].id)
    }

    @Test
    fun nonTextChunkDegradesToPlaceholder() {
        s.apply(f.update(mapOf("sessionUpdate" to "agent_message_chunk", "content" to mapOf("type" to "resource_link", "uri" to "x"))))
        assertEquals(listOf<ChatItemKind>(ChatItemKind.Assistant("[resource_link]")), s.kinds())
    }

    // endregion

    // region tool_call

    @Test
    fun toolCallUpdateMergesById() {
        s.apply(
            f.update(
                mapOf("sessionUpdate" to "tool_call", "toolCallId" to "t1", "title" to "跑测试", "kind" to "execute", "status" to "pending"),
            ),
        )
        s.apply(f.chunk("中间"))
        s.apply(
            f.update(
                mapOf("sessionUpdate" to "tool_call_update", "toolCallId" to "t1", "status" to "completed", "content" to textContent("ok")),
            ),
        )
        assertEquals(2, s.items.size)
        val call = toolCall()
        assertEquals("completed", call.status)
        assertEquals("跑测试", call.title, "未给出的字段保留")
        assertEquals("execute", call.kind)
        assertEquals(listOf<ToolContentPiece>(ToolContentPiece.Text("ok")), call.renderedContent)
    }

    @Test
    fun toolCallContentIsReplacedNotAppended() {
        s.apply(f.update(mapOf("sessionUpdate" to "tool_call", "toolCallId" to "t1", "content" to textContent("a"))))
        s.apply(f.update(mapOf("sessionUpdate" to "tool_call_update", "toolCallId" to "t1", "content" to textContent("b"))))
        assertEquals(listOf<ToolContentPiece>(ToolContentPiece.Text("b")), toolCall().renderedContent)
    }

    @Test
    fun orphanToolCallUpdateCreatesCard() {
        s.apply(f.update(mapOf("sessionUpdate" to "tool_call_update", "toolCallId" to "t9", "status" to "in_progress")))
        assertEquals("t9", toolCall().toolCallId)
    }

    @Test
    fun diffContentParsed() {
        s.apply(
            f.update(
                mapOf(
                    "sessionUpdate" to "tool_call", "toolCallId" to "t1",
                    "locations" to listOf(mapOf("path" to "a.swift", "line" to 3)),
                    "content" to listOf(mapOf("type" to "diff", "path" to "a.swift", "oldText" to "x", "newText" to "y")),
                ),
            ),
        )
        val call = toolCall()
        assertEquals(listOf("a.swift:3"), call.locations)
        assertEquals(listOf<ToolContentPiece>(ToolContentPiece.Diff("a.swift", "x", "y")), call.renderedContent)
        assertEquals(listOf('-', '+'), ToolContentPiece.diffLines("x", "y").map { it.sign })
    }

    // endregion

    // region plan / misc updates

    @Test
    fun planReplacesPreviousPlanCard() {
        s.apply(f.update(mapOf("sessionUpdate" to "plan", "entries" to listOf(mapOf("content" to "a", "status" to "pending")))))
        s.apply(f.chunk("x"))
        s.apply(
            f.update(
                mapOf("sessionUpdate" to "plan", "entries" to listOf(mapOf("content" to "a", "status" to "completed"), mapOf("content" to "b"))),
            ),
        )
        assertEquals(2, s.items.size)
        assertEquals(
            ChatItemKind.Plan(listOf(AcpPlanEntry("a", status = "completed"), AcpPlanEntry("b"))),
            s.items[0].kind,
        )
    }

    @Test
    fun unknownUpdateVariantBecomesNoticeOnce() {
        s.apply(f.update(mapOf("sessionUpdate" to "brand_new_thing")))
        s.apply(f.update(mapOf("sessionUpdate" to "brand_new_thing")))
        assertEquals(listOf<ChatItemKind>(ChatItemKind.Notice("[ACP] 未渲染的更新类型: brand_new_thing")), s.kinds())
    }

    @Test
    fun unknownEventKindBecomesNotice() {
        s.apply(f.event("mystery_kind", emptyMap()))
        assertEquals(listOf<ChatItemKind>(ChatItemKind.Notice("[ACP] 未处理的事件类型: mystery_kind")), s.kinds())
    }

    @Test
    fun protocolNoiseAndKnownSilentUpdatesAreNotRendered() {
        s.apply(f.event("protocol_noise", mapOf("line" to "garbage")))
        s.apply(f.update(mapOf("sessionUpdate" to "session_info_update", "title" to "t")))
        s.apply(f.update(mapOf("sessionUpdate" to "available_commands_update", "availableCommands" to listOf(mapOf("name" to "init")))))
        s.apply(f.update(mapOf("sessionUpdate" to "usage_update", "used" to 10, "size" to 100)))
        assertTrue(s.items.isEmpty())
        assertEquals(listOf("init"), s.availableCommands)
        assertEquals(AcpUsage(used = 10, size = 100), s.usage)
    }

    @Test
    fun currentModeUpdatePatchesSnapshot() {
        s.apply(
            f.event(
                "state",
                mapOf(
                    "phase" to "ready",
                    "modes" to mapOf("currentModeId" to "default", "availableModes" to listOf(mapOf("id" to "default"), mapOf("id" to "plan"))),
                ),
            ),
        )
        s.apply(f.update(mapOf("sessionUpdate" to "current_mode_update", "currentModeId" to "plan")))
        assertEquals("plan", s.snapshot?.currentModeId)
        assertEquals(listOf("default", "plan"), s.snapshot?.modes?.map { it.id })
    }

    @Test
    fun autoApprovedAndLoadFailedNotifications() {
        s.apply(f.event("notification", mapOf("method" to "ccpanes/load-failed")))
        s.apply(
            f.event(
                "notification",
                mapOf("method" to "ccpanes/auto-approved", "resolvedKind" to "execute", "params" to mapOf("toolCall" to mapOf("title" to "ls"))),
            ),
        )
        s.apply(f.event("notification", mapOf("method" to "something/else")))
        assertEquals(
            listOf<ChatItemKind>(ChatItemKind.Notice("未能续接历史对话，已开始新会话"), ChatItemKind.Notice("已自动放行：ls（执行）")),
            s.kinds(),
        )
    }

    @Test
    fun turnEndedCancelledShowsNoticeAndClosesThought() {
        s.apply(f.chunk("想", thought = true))
        s.apply(f.event("turn_ended", mapOf("stopReason" to "end_turn")))
        assertEquals(listOf<ChatItemKind>(ChatItemKind.Thought("想", done = true)), s.kinds())
        s.apply(f.event("turn_ended", mapOf("stopReason" to "cancelled")))
        assertEquals(ChatItemKind.Notice("已取消本轮"), s.items.last().kind)
    }

    @Test
    fun stateErrorBecomesNoticeOncePerChange() {
        s.apply(f.state("failed", error = "握手失败"))
        s.apply(f.state("failed", error = "握手失败"))
        assertEquals(listOf<ChatItemKind>(ChatItemKind.Notice("握手失败")), s.kinds())
        assertEquals(AcpChatPhase.Failed, s.phase)
    }

    // endregion
}
