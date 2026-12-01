package com.ccpanes.chat

import com.ccpanes.core.AcpChatPhase
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlin.test.fail
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** 审批 / 提问生命周期、seq 去重、reset、历史回放、用户回显。 */
class AcpChatStateLifecycleTests {
    private val f = EventFactory()
    private val s = AcpChatState()

    private fun permission(key: String): AcpEvent = f.event(
        "permission_request",
        mapOf(
            "requestKey" to key,
            "params" to mapOf(
                "toolCall" to mapOf(
                    "toolCallId" to "t1", "title" to "rm -rf build", "kind" to "execute",
                    "rawInput" to mapOf("command" to "rm -rf build"),
                ),
                "options" to listOf(
                    mapOf("optionId" to "a", "name" to "允许", "kind" to "allow_once"),
                    mapOf("optionId" to "r", "name" to "拒绝", "kind" to "reject_once"),
                ),
            ),
        ),
    )

    private fun messageChunk(text: String) = mapOf(
        "update" to mapOf("sessionUpdate" to "agent_message_chunk", "content" to mapOf("type" to "text", "text" to text)),
    )

    // region 审批

    @Test
    fun permissionRequestParsesOptionsFromPayload() {
        s.apply(permission("k1"))
        val p = (s.dockedCard as? DockedCard.Permission)?.request ?: fail("no card")
        assertEquals("rm -rf build", p.title)
        assertEquals("rm -rf build", p.detail)
        assertEquals("execute", p.toolKind)
        assertEquals(listOf("a", "r"), p.options.map { it.optionId })
        assertEquals(listOf(true, false), p.options.map { it.isAllow })
    }

    @Test
    fun duplicateRequestKeyReplacesInsteadOfQueueing() {
        s.apply(permission("k1"))
        s.apply(permission("k1"))
        assertEquals(1, s.pendingPermissions.size)
    }

    @Test
    fun permissionResolvedElsewhereRemovesCard() {
        s.apply(permission("k1"))
        s.apply(permission("k2"))
        s.apply(f.event("permission_resolved", mapOf("requestKey" to "k1")))
        assertEquals(listOf("k2"), s.pendingPermissions.map { it.requestKey })
        s.apply(f.event("permission_resolved", mapOf("requestKey" to "unknown")))
        assertEquals(1, s.pendingPermissions.size, "未知 key 幂等")
    }

    @Test
    fun turnEndedAndTerminalStateClearPending() {
        s.apply(permission("k1"))
        s.apply(f.event("turn_ended", mapOf("stopReason" to "end_turn")))
        assertNull(s.dockedCard)
        s.apply(permission("k2"))
        s.apply(f.state("exited"))
        assertNull(s.dockedCard)
    }

    @Test
    fun onlyOneDockedCardPermissionFirst() {
        s.apply(
            f.event(
                "elicitation_request",
                mapOf(
                    "requestKey" to "q1",
                    "params" to mapOf(
                        "mode" to "form", "message" to "选一个",
                        "requestedSchema" to mapOf(
                            "type" to "object",
                            "properties" to mapOf("pick" to mapOf("type" to "string", "enum" to listOf("a", "b"))),
                            "required" to listOf("pick"),
                        ),
                    ),
                ),
            ),
        )
        s.apply(permission("k1"))
        assertTrue(s.dockedCard is DockedCard.Permission, "审批优先")
        s.apply(f.event("permission_resolved", mapOf("requestKey" to "k1")))
        val q = (s.dockedCard as? DockedCard.Question)?.question ?: fail("轮到提问")
        assertEquals(listOf("a", "b"), q.form.fields.first().choices.map { it.value })
        assertFalse(q.form.unsupported)
        s.apply(f.event("elicitation_cancelled", mapOf("requestKey" to "q1")))
        assertNull(s.dockedCard)
    }

    @Test
    fun questionFormContent() {
        val form = QuestionForm.parse(
            mode = "form",
            schema = jsonOf(
                mapOf(
                    "type" to "object",
                    "properties" to mapOf("n" to mapOf("type" to "integer"), "note" to mapOf("type" to "string")),
                    "required" to listOf("n"),
                ),
            ),
        )
        assertNull(form.content(emptyMap()), "必填缺失")
        assertNull(form.content(mapOf("n" to JsonPrimitive("1.5"))), "整数校验")
        assertEquals(mapOf("n" to jsonOf(3)), form.content(mapOf("n" to JsonPrimitive("3"))))
        assertEquals("""{"n":3}""", JsonObject(form.content(mapOf("n" to JsonPrimitive("3")))!!).toString(), "整数不写成 3.0")
        assertTrue(QuestionForm.parse(mode = "url", schema = null).unsupported)
    }

    // endregion

    // region seq / reset

    @Test
    fun duplicateSeqIsDropped() {
        val e = f.chunk("a")
        assertTrue(s.apply(e))
        assertFalse(s.apply(e))
        assertFalse(s.apply(AcpFrame.Event(AcpEvent(seq = 0, kind = "update", payload = JsonNull))))
        assertEquals(listOf(ChatItem(id = s.items[0].id, kind = ChatItemKind.Assistant("a"))), s.items)
        assertEquals(1, s.lastSeq)
    }

    @Test
    fun synchronizedMarksLive() {
        s.apply(AcpFrame.Synchronized(lastSeq = 5))
        assertTrue(s.synchronized)
        assertEquals(5, s.lastSeq)
        s.apply(AcpFrame.Closed(null))
        assertFalse(s.synchronized)
    }

    @Test
    fun resetClearsTranscriptAndReplaysFromFloor() {
        s.apply(f.chunk("old"))
        s.apply(permission("k1"))
        s.apply(AcpFrame.Reset(snapshot = jsonOf(mapOf("chatId" to "c", "phase" to "generating")), floorSeq = 100))
        assertTrue(s.items.isEmpty())
        assertNull(s.dockedCard)
        assertEquals(AcpChatPhase.Generating, s.phase)
        // 无论服务端从 floorSeq 还是 floorSeq+1 开始重放都能接住
        assertTrue(s.apply(AcpEvent(seq = 100, kind = "update", payload = jsonOf(messageChunk("new")))))
        assertEquals(listOf<ChatItemKind>(ChatItemKind.Assistant("new")), s.kinds())
    }

    @Test
    fun frameParsing() {
        assertEquals(
            AcpFrame.Event(AcpEvent(seq = 42, kind = "update", payload = jsonOf(mapOf("a" to 1)))),
            AcpFrame.parse("""{"type":"event","seq":42,"kind":"update","payload":{"a":1}}"""),
        )
        assertEquals(
            AcpFrame.Reset(snapshot = JsonObject(emptyMap()), floorSeq = 100),
            AcpFrame.parse("""{"type":"reset","snapshot":{},"floorSeq":100}"""),
        )
        assertEquals(AcpFrame.Synchronized(lastSeq = 57), AcpFrame.parse("""{"type":"synchronized","lastSeq":57}"""))
        assertNull(AcpFrame.parse("""{"type":"nope"}"""))
        assertNull(AcpFrame.parse("not json"))
    }

    @Test
    fun detailParsesFlatAndWrapped() {
        val flat = AcpChatSnapshot.parseDetail(jsonOf(mapOf("chatId" to "c", "phase" to "ready", "lastSeq" to 9)))
        assertEquals("c", flat.snapshot.chatId)
        assertEquals(9, flat.lastSeq)
        val wrapped = AcpChatSnapshot.parseDetail(jsonOf(mapOf("snapshot" to mapOf("chatId" to "d"), "lastSeq" to 3)))
        assertEquals("d", wrapped.snapshot.chatId)
        assertEquals(3, wrapped.lastSeq)
    }

    // endregion

    // region 历史回放

    @Test
    fun historyReplayCommitReplacesAndAbortKeeps() {
        s.apply(f.chunk("旧画面"))
        s.apply(f.event("history_replay", mapOf("phase" to "begin", "acpSessionId" to "s1")))
        s.apply(f.chunk("回放"))
        assertEquals(listOf<ChatItemKind>(ChatItemKind.Assistant("旧画面")), s.kinds(), "回放确认前旧画面不动")
        s.apply(f.event("history_replay", mapOf("phase" to "abort", "acpSessionId" to "s1")))
        assertEquals(listOf<ChatItemKind>(ChatItemKind.Assistant("旧画面")), s.kinds())

        s.apply(f.event("history_replay", mapOf("phase" to "begin", "acpSessionId" to "s1")))
        s.apply(f.update(userChunk("问")))
        s.apply(f.chunk("答"))
        s.apply(f.event("history_replay", mapOf("phase" to "commit", "acpSessionId" to "s1")))
        assertEquals(
            listOf(ChatItemKind.Assistant("旧画面"), ChatItemKind.User("问"), ChatItemKind.Assistant("答")),
            s.kinds(),
        )
    }

    // endregion

    // region 用户回显

    @Test
    fun localUserEchoIsSwallowed() {
        s.addLocalUser("你好世界")
        s.apply(f.update(userChunk("你好")))
        s.apply(f.update(userChunk("世界")))
        assertEquals(listOf<ChatItemKind>(ChatItemKind.User("你好世界")), s.kinds())
        assertEquals("", s.items[0].echoRemaining)
    }

    @Test
    fun remoteUserMessageAppearsAsBubble() {
        s.apply(f.update(userChunk("电脑端")))
        s.apply(f.update(userChunk("发的")))
        assertEquals(listOf<ChatItemKind>(ChatItemKind.User("电脑端发的")), s.kinds())
    }

    @Test
    fun terminalOutputStored() {
        s.apply(
            f.event(
                "terminal_output",
                mapOf("terminalId" to "term1", "output" to "hi", "truncated" to false, "exitStatus" to mapOf("exitCode" to 0)),
            ),
        )
        assertEquals(AcpTerminalOutput(terminalId = "term1", output = "hi", truncated = false, exitCode = 0), s.terminals["term1"])
    }

    @Test
    fun copyIsIndependent() {
        s.apply(f.chunk("a"))
        val copy = s.copy()
        copy.apply(f.chunk("b"))
        assertEquals(listOf<ChatItemKind>(ChatItemKind.Assistant("a")), s.kinds(), "已发布的状态不被后续合批改动")
        assertEquals(listOf<ChatItemKind>(ChatItemKind.Assistant("ab")), copy.kinds())
    }

    // endregion
}
