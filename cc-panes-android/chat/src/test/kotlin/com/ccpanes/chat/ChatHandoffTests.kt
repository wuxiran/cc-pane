package com.ccpanes.chat

import com.ccpanes.core.AcpEngineInfo
import com.ccpanes.core.MemoryKeyValueStore
import java.util.UUID
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlin.test.fail

/** 换引擎上下文交接：请求体 / 条目上传形状 / 响应解码 / 错误映射 / 待发摘要 / 交接上下文不当用户气泡。 */
class ChatHandoffTests {
    private fun item(kind: ChatItemKind, parent: String? = null, promptError: String? = null) =
        ChatItem(id = UUID.randomUUID().toString(), kind = kind, parentToolCallId = parent, promptError = promptError)

    @Test
    fun transcriptItemsMatchDesktopShape() {
        val edit = AcpToolCall("t1").merge(
            jsonOf(
                mapOf(
                    "kind" to "edit", "status" to "completed",
                    "content" to listOf(
                        mapOf("type" to "diff", "path" to "/repo/a.swift", "oldText" to "x", "newText" to "y"),
                        mapOf("type" to "diff", "path" to "/repo/same.swift", "oldText" to "z", "newText" to "z"),
                    ),
                    "locations" to listOf(mapOf("path" to "/repo/a.swift", "line" to 12)),
                ),
            ),
        )
        val failed = AcpToolCall("t2").merge(
            jsonOf(mapOf("kind" to "edit", "status" to "failed", "locations" to listOf(mapOf("path" to "/repo/b.swift")))),
        )
        val items = listOf(
            item(ChatItemKind.User("  修登录页  ")),
            item(ChatItemKind.User("没发出去"), promptError = "网络错误"),
            item(ChatItemKind.Thought("想一想", done = true)),
            item(ChatItemKind.Assistant("子 agent"), parent = "task-1"),
            item(ChatItemKind.Assistant("好的")),
            item(ChatItemKind.ToolCall(edit)),
            item(ChatItemKind.ToolCall(failed)),
            item(ChatItemKind.Notice("提示")),
            item(ChatItemKind.User("<handoff_context>\n旧摘要\n</handoff_context>")),
        )
        val out = ChatHandoff.transcriptItems(items)
        assertEquals(3, out.size)
        assertEquals(jsonOf(mapOf("type" to "user", "text" to "修登录页")), out[0])
        assertEquals(jsonOf(mapOf("type" to "assistant", "text" to "好的")), out[1])
        val call = out[2]["call"]
        assertEquals("tool_call", out[2]["type"].string)
        assertEquals("completed", call["status"].string)
        assertEquals("edit", call["kind"].string)
        // diff 正文不上传，只报路径；未改动的 diff 丢弃；locations 去掉行号
        assertEquals(
            jsonOf(listOf(mapOf("type" to "diff", "path" to "/repo/a.swift", "oldText" to null, "newText" to ""))),
            call["content"],
        )
        assertEquals(jsonOf(listOf(mapOf("path" to "/repo/a.swift"))), call["locations"])
    }

    @Test
    fun longTranscriptKeepsFirstPromptAndRecentItems() {
        val items = mutableListOf(item(ChatItemKind.User("最初的任务")))
        for (i in 0 until 500) {
            items += item(ChatItemKind.Assistant("reply $i"))
            items += item(ChatItemKind.User("q $i"))
        }
        val out = ChatHandoff.transcriptItems(items)
        assertEquals(ChatHandoff.MAX_ITEMS, out.size)
        assertEquals("最初的任务", out.first()["text"].string)
        assertEquals("q 499", out.last()["text"].string)
        val long = ChatHandoff.transcriptItems(listOf(item(ChatItemKind.Assistant("长".repeat(10_000)))))
        assertEquals(ChatHandoff.MAX_TEXT_CHARS, long[0]["text"].string?.length)
    }

    @Test
    fun stripLineOnlyRemovesTrailingNumber() {
        assertEquals("/a/b.swift", ChatHandoff.stripLine("/a/b.swift:42"))
        assertEquals("/a/b.swift", ChatHandoff.stripLine("/a/b.swift"))
        assertEquals("C:\\repo\\a.rs", ChatHandoff.stripLine("C:\\repo\\a.rs"))
    }

    @Test
    fun requestBodyCarriesTargetEngine() {
        val body = ChatHandoff.requestBody("mobile-1", "gemini", emptyList(), dryRun = true)
        assertEquals(
            jsonOf(mapOf("sourceChatId" to "mobile-1", "targetEngineId" to "gemini", "items" to emptyList<Any>(), "dryRun" to true)),
            body,
        )
        val withPrompt = ChatHandoff.requestBody("c", "claude", emptyList(), prompt = " 继续 ")
        assertEquals("继续", withPrompt["prompt"].string)
        assertEquals(false, withPrompt["dryRun"].bool)
        assertNull(ChatHandoff.requestBody("c", "x", emptyList(), prompt = "  ")["prompt"])
    }

    @Test
    fun promptBodyPutsHandoffContextFirst() {
        val body = AcpClient.promptBody("继续", promptId = "p1", context = "<handoff_context>x</handoff_context>")
        assertEquals(
            jsonOf(
                listOf(
                    mapOf("type" to "text", "text" to "<handoff_context>x</handoff_context>"),
                    mapOf("type" to "text", "text" to "继续"),
                ),
            ),
            body["blocks"],
        )
        assertEquals(1, AcpClient.promptBody("hi", promptId = "p2")["blocks"].array?.size)
    }

    @Test
    fun decodesSwitchResponses() {
        val preview = """
            {"fromLabel":"Claude Code · Opus","toLabel":"Gemini CLI","userMessages":2,"assistantMessages":1,
             "omittedMessages":0,"fileCount":1,"files":["/repo/a.swift"],"contextChars":321,
             "firstUserMessage":"修登录页"}
        """.trimIndent()
        val switched = """
            {"dryRun":false,"sourceChatId":"mobile-1","targetEngineId":"gemini","cwd":"/repo",
             "fromLabel":"Claude Code · Opus","toLabel":"Gemini CLI · 2.5 Pro","preview":$preview,
             "context":"<handoff_context>…</handoff_context>",
             "chat":{"snapshot":{"chatId":"mobile-new","phase":"ready"},"lastSeq":3},"promptSent":false}
        """.trimIndent()
        val a = ChatHandoffResult.decode(switched)
        assertEquals("mobile-new", a.chatId)
        assertEquals("gemini", a.targetEngineId)
        assertEquals("Gemini CLI · 2.5 Pro", a.toLabel)
        assertEquals(listOf("/repo/a.swift"), a.preview?.files)
        assertEquals("<handoff_context>…</handoff_context>", a.context)
        assertFalse(a.promptSent)
        // 空对话：照样换引擎，没有摘要
        val empty = """
            {"dryRun":false,"targetEngineId":"claude","cwd":"/repo","fromLabel":"Codex","toLabel":"Claude Code",
             "preview":null,"context":null,"chat":{"snapshot":{"chatId":"mobile-2"}}}
        """.trimIndent()
        val b = ChatHandoffResult.decode(empty)
        assertEquals("mobile-2", b.chatId)
        assertNull(b.context)
        assertNull(b.preview)
        // 缺必填字段：报解码错，不悄悄造一个结果
        assertTrue(runCatching { ChatHandoffResult.decode("""{"cwd":"/repo"}""") }.isFailure)
    }

    @Test
    fun errorMappingFlagsOutdatedDesktop() {
        val old = """{"code":"NOT_FOUND","message":"Unknown ACP route"}"""
        assertEquals(AcpError.Other(ChatHandoff.OUTDATED_MESSAGE), ChatHandoff.error(404, old))
        assertEquals(AcpError.Other(ChatHandoff.OUTDATED_MESSAGE), ChatHandoff.error(404, ""))
        val missing = """{"code":"HANDOFF_ENGINE_UNAVAILABLE","message":"x"}"""
        assertEquals("电脑端这个引擎不可用（请在电脑上安装并登录对应 CLI）", ChatHandoff.error(409, missing).message)
        assertEquals(AcpError.ReadOnly(""), ChatHandoff.error(403, """{"code":"READ_ONLY","message":""}"""))
        assertEquals(AcpError.HostUnavailable, ChatHandoff.error(503, ""))
    }

    @Test
    fun switchTargetsAreAvailableOtherEngines() {
        val engines = listOf(
            AcpEngineInfo("claude", "Claude", available = true, requirement = ""),
            AcpEngineInfo("codex-app-server", "Codex", available = true, requirement = ""),
            AcpEngineInfo("gemini", "Gemini", available = false, requirement = ""),
            AcpEngineInfo("grok", "Grok", available = true, requirement = ""),
        )
        assertEquals(listOf("codex-app-server", "grok"), ChatHandoff.targets(engines, current = "claude").map { it.id })
        assertEquals(listOf("claude", "grok"), ChatHandoff.targets(engines, current = "codex-app-server").map { it.id })
        assertTrue(ChatHandoff.supports("mobile-1"))
        assertFalse(ChatHandoff.supports("bot-reviewer"))
    }

    @Test
    fun pendingHandoffStorePersistsAndExpires() {
        val defaults = MemoryKeyValueStore()
        val now = System.currentTimeMillis()
        val record = PendingHandoff(
            context = "ctx", fromLabel = "A", toLabel = "B", sourceChatId = "s", sourceEngineId = "claude",
            sourceTitle = "t", createdAt = now,
        )
        ChatHandoffStore(defaults).set(record, "new")
        assertEquals(record, ChatHandoffStore(defaults).pending("new"), "重开 App 仍在")
        assertNull(ChatHandoffStore(defaults, now = now + 8 * 86_400_000L).pending("new"), "7 天过期")
        val store = ChatHandoffStore(defaults)
        store.clear("new")
        assertNull(ChatHandoffStore(defaults).pending("new"))
        assertEquals("已从 A 切换到 B，下一条消息会带上之前对话的上下文", ChatHandoffBanner.message(record))
        assertEquals("已从 A 切换到 B", ChatHandoffBanner.message(record.copy(context = null)))
    }

    /** 端到端（mock 后端）：对话里换引擎 → 新对话记下待发摘要 → 下一条消息带上摘要，发出后清掉。 */
    @Test
    fun switchEngineCarriesContextIntoNextMessage() = sessionTest { scope ->
        val service = MockAcpService()
        val store = ChatHandoffStore(MemoryKeyValueStore())
        val source = service.create("claude", "/tmp/x", null)
        val old = AcpChatSession(source.chatId!!, service, canWrite = true, scope = scope, handoffs = store)
        old.attach()
        waitUntil { old.isLiveAndReady }
        old.send("修登录页")
        waitUntil { old.state.items.any { it.kind is ChatItemKind.Assistant } }
        waitUntil { old.isLiveAndReady && old.canSwitchEngine }
        val target = AcpEngineInfo("codex", "Codex", available = true, requirement = "")
        val result = old.switchEngine(target, sourceTitle = "登录页") ?: fail("换引擎失败：${old.actionError}")
        val newId = assertNotNull(result.chatId)
        assertNotEquals(old.chatId, newId)
        val pending = assertNotNull(store.pending(newId))
        assertEquals(old.chatId, pending.sourceChatId)
        assertEquals("claude", pending.sourceEngineId)
        assertNotNull(pending.context)
        old.detach()

        val next = AcpChatSession(newId, service, canWrite = true, scope = scope, handoffs = store)
        assertEquals(pending, next.pendingHandoff)
        next.attach()
        waitUntil { next.isLiveAndReady }
        assertEquals(AcpChatSession.SendOutcome.Sent, next.send("继续"))
        assertNull(next.pendingHandoff)
        assertNull(store.pending(newId))
        waitUntil { next.state.items.any { it.kind == ChatItemKind.Notice(AcpChatState.HANDOFF_NOTICE) } }
        val users = next.state.items.filter { it.kind is ChatItemKind.User }
        assertEquals(listOf<ChatItemKind>(ChatItemKind.User("继续")), users.map { it.kind }, "摘要不当用户气泡")
        next.detach()
    }

    @Test
    fun handoffContextBlockRendersAsNoticeNotUserBubble() {
        val state = AcpChatState()
        val context = "<handoff_context>\n很长的摘要\n</handoff_context>"
        state.apply(
            AcpEvent(
                seq = 1, kind = "user_prompt",
                payload = jsonOf(
                    mapOf(
                        "promptId" to "handoff-1", "origin" to "mobile",
                        "blocks" to listOf(mapOf("type" to "text", "text" to context), mapOf("type" to "text", "text" to "继续写测试")),
                    ),
                ),
            ),
        )
        // 适配器回显上下文块：不重复上屏
        state.apply(AcpEvent(seq = 2, kind = "update", payload = jsonOf(mapOf("update" to userChunk(context)))))
        assertEquals(listOf(ChatItemKind.Notice(AcpChatState.HANDOFF_NOTICE), ChatItemKind.User("继续写测试")), state.kinds())
    }
}
