package com.ccpanes.chat

import com.ccpanes.core.AcpChatPhase
import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.AcpEngineInfo
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.JsonElement

/** 在 runBlocking 的事件循环上跑会话（等价于 iOS 的 MainActor）；结束时取消会话的全部任务。 */
fun sessionTest(block: suspend (scope: CoroutineScope) -> Unit) = runBlocking {
    val job = Job()
    try {
        block(CoroutineScope(coroutineContext + job))
    } finally {
        job.cancel()
    }
}

/** 状态机 + mock 事件环：补发 → synchronized → 实时，断开重连带 lastSeq 不重复。 */
class AcpChatSessionTests {
    @Test
    fun replayThenReconnectDoesNotDuplicate() = sessionTest { scope ->
        val session = AcpChatSession("mock-done", MockAcpService(), canWrite = true, scope = scope)
        session.attach()
        waitUntil { session.isLiveAndReady && session.state.items.size >= 5 }
        val snapshot = session.state.items.toList()
        val lastSeq = session.state.lastSeq
        assertTrue(lastSeq > 0)
        assertNull(session.state.dockedCard, "instant 剧本里审批已在别处处理")

        session.suspend()
        assertEquals(AcpChatSession.Link.Suspended, session.link)
        session.resume()
        waitUntil { session.link == AcpChatSession.Link.Live }
        assertEquals(snapshot, session.state.items, "按 lastSeq 续传，不重复")
        assertEquals(lastSeq, session.state.lastSeq)
        session.detach()
    }

    @Test
    fun simulatedDropReconnectsWithoutDuplicates() = sessionTest { scope ->
        val session = AcpChatSession("mock-done", MockAcpService(), canWrite = true, scope = scope)
        session.attach()
        waitUntil { session.isLiveAndReady && session.state.items.size >= 5 }
        val snapshot = session.state.items.toList()
        session.debugSimulateDrop()
        assertEquals(AcpChatSession.Link.Reconnecting, session.link)
        waitUntil { session.link == AcpChatSession.Link.Live } // 首次退避 1s
        assertEquals(snapshot, session.state.items)
        session.detach()
    }

    @Test
    fun sendAddsLocalBubbleAndEchoIsSwallowed() = sessionTest { scope ->
        val service = MockAcpService()
        val created = service.create("claude", "/tmp/x", null)
        val session = AcpChatSession(created.chatId!!, service, canWrite = true, scope = scope)
        session.attach()
        waitUntil { session.isLiveAndReady }
        session.send("你好")
        waitUntil { session.state.items.any { it.kind is ChatItemKind.Assistant } }
        waitUntil { session.state.phase == AcpChatPhase.Ready }
        val users = session.state.items.filter { it.kind is ChatItemKind.User }
        assertEquals(listOf<ChatItemKind>(ChatItemKind.User("你好")), users.map { it.kind })
        assertFalse(users[0].promptPending, "user_prompt 回显后不再是发送中")
        session.detach()
    }

    @Test
    fun readOnlySessionCannotSend() = sessionTest { scope ->
        val session = AcpChatSession("mock-done", MockAcpService(), canWrite = false, scope = scope)
        assertTrue(session.readOnly)
        val outcome = session.send("x")
        assertEquals(AcpChatSession.SendOutcome.Blocked("远程只读：不能发送消息"), outcome, "发不出去要给原因，不能静默 return")
        assertTrue(session.state.items.isEmpty())
    }

    @Test
    fun sendBeforeLiveIsBlockedWithReason() = sessionTest { scope ->
        val session = AcpChatSession("mock-done", MockAcpService(), canWrite = true, scope = scope)
        val outcome = session.send("x")
        assertTrue(outcome is AcpChatSession.SendOutcome.Blocked && outcome.reason.isNotEmpty(), "$outcome")
        assertFalse(outcome.succeeded)
        assertTrue(session.state.items.isEmpty(), "没发出去就不插气泡")
        assertEquals(AcpChatSession.SendOutcome.Blocked("没有要发送的内容"), session.send("   "))
    }

    @Test
    fun sendSuccessReportsSent() = sessionTest { scope ->
        val service = MockAcpService()
        val created = service.create("claude", "/tmp/x", null)
        val session = AcpChatSession(created.chatId!!, service, canWrite = true, scope = scope)
        session.attach()
        waitUntil { session.isLiveAndReady }
        assertEquals(AcpChatSession.SendOutcome.Sent, session.send("你好"))
        session.detach()
    }

    @Test
    fun postFailureMarksBubbleFailed() = sessionTest { scope ->
        val mock = MockAcpService()
        val created = mock.create("claude", "/tmp/x", null)
        val session = AcpChatSession(created.chatId!!, FailingPromptService(mock), canWrite = true, scope = scope)
        session.attach()
        waitUntil { session.isLiveAndReady }
        assertEquals(AcpChatSession.SendOutcome.Failed("HTTP 500"), session.send("会失败"))
        val bubble = session.state.items.last { it.kind is ChatItemKind.User }
        assertFalse(bubble.promptPending, "失败后不能一直卡在「发送中」")
        assertEquals("HTTP 500", bubble.promptError)
        assertNull(session.actionError, "失败由输入框提示，不再额外弹一次")
        session.detach()
    }

    @Test
    fun permissionReplyFailureKeepsCardWithError() = sessionTest { scope ->
        val session = AcpChatSession("mock-live", RejectingPermissionService(MockAcpService(scriptDelayMs = 2)), canWrite = true, scope = scope)
        session.attach()
        waitUntil { session.state.dockedCard is DockedCard.Permission }
        val key = session.state.pendingPermissions.first().requestKey
        session.respondPermission(key, "allow")
        val card = session.state.pendingPermissions.first()
        assertFalse(card.responding)
        assertEquals("远程只读模式，无法操作对话", card.error, "失败保留原卡供重试")
        assertTrue(session.readOnly, "403 → 切只读")
        session.detach()
    }

    @Test
    fun permissionReplyResolvesCard() = sessionTest { scope ->
        val session = AcpChatSession("mock-live", MockAcpService(scriptDelayMs = 2), canWrite = true, scope = scope)
        session.attach()
        waitUntil { session.state.dockedCard is DockedCard.Permission }
        session.respondPermission(session.state.pendingPermissions.first().requestKey, "allow")
        assertNull(session.state.dockedCard)
        waitUntil { session.state.phase == AcpChatPhase.Ready && session.state.usage != null }
        assertFalse(session.state.items.any { (it.kind as? ChatItemKind.Notice)?.text?.contains("已在") == true }, "本机回复的不提示「已在别处处理」")
        session.detach()
    }

    @Test
    fun notFoundStreamFlagsChatMissingAndReconnectClears() = sessionTest { scope ->
        val session = AcpChatSession("desk-tab-1", NotFoundService(), canWrite = true, scope = scope)
        session.attach()
        waitUntil { session.chatNotFound }
        assertTrue(session.link is AcpChatSession.Link.Failed, "${session.link}")
        session.reconnect()
        assertFalse(session.chatNotFound)
        waitUntil { session.chatNotFound }
        session.detach()
    }

    @Test
    fun unavailableCopyDistinguishesNotStarted() {
        val started = ChatUnavailableCopy.resolve("对话已不存在（电脑端可能已重启）", notFound = true, desktopTabExists = true)
        assertEquals("这个对话还没开始", started.title)
        assertTrue(started.offersReconnect)
        val gone = ChatUnavailableCopy.resolve("对话已不存在（电脑端可能已重启）", notFound = true, desktopTabExists = false)
        assertEquals("无法打开对话", gone.title)
        assertEquals("对话已不存在（电脑端可能已重启）", gone.message)
        assertFalse(gone.offersReconnect)
        val other = ChatUnavailableCopy.resolve("令牌失效", notFound = false, desktopTabExists = true)
        assertEquals("无法打开对话", other.title, "非 404 的失败不改口径")
    }

    @Test
    fun errorMapping() {
        assertEquals(AcpError.HostUnavailable, AcpError.from(503, ""))
        assertEquals(AcpError.HostUnavailable, AcpError.from(500, """{"code":"ACP_HOST_UNAVAILABLE"}"""))
        assertEquals(AcpError.ReadOnly("只读"), AcpError.from(403, """{"code":"READ_ONLY","message":"只读"}"""))
        assertEquals(AcpError.Http(400, "坏请求"), AcpError.from(400, """{"message":"坏请求"}"""))
        assertEquals(AcpError.Http(404, ""), AcpError.from(404, ""))
        assertEquals("HTTP 404", AcpError.from(404, "").message)
        assertEquals(404, AcpError.from(404, "<html>").httpStatus)
    }

    @Test
    fun headerStatusFollowsLinkAndPhase() {
        assertEquals(ChatHeaderStatus(ChatHeaderStatus.Tone.Busy, "正在思考…"), ChatHeaderStatus.of(AcpChatSession.Link.Live, AcpChatPhase.Generating))
        assertEquals(ChatHeaderStatus(ChatHeaderStatus.Tone.Ok, null), ChatHeaderStatus.of(AcpChatSession.Link.Live, AcpChatPhase.Ready))
        assertEquals("重连中", ChatHeaderStatus.of(AcpChatSession.Link.Reconnecting, AcpChatPhase.Ready).text)
        assertEquals(ChatHeaderStatus.Tone.Error, ChatHeaderStatus.of(AcpChatSession.Link.Failed("x"), AcpChatPhase.Ready).tone)
    }
}

/** prompt 一律 500，其余转给 mock。 */
private class FailingPromptService(base: MockAcpService) : AcpService by base {
    override suspend fun prompt(chatId: String, text: String, promptId: String): Unit = throw AcpError.Other("HTTP 500")

    override suspend fun prompt(chatId: String, text: String, images: List<PromptImage>, promptId: String): Unit =
        throw AcpError.Other("HTTP 500")
}

/** 审批回复一律 403。 */
private class RejectingPermissionService(base: MockAcpService) : AcpService by base {
    override suspend fun respondPermission(chatId: String, requestKey: String, optionId: String?): Unit = throw AcpError.ReadOnly("")
}

/** 电脑端没有这个 chatId：detail 失败、WS 以 404 关闭。 */
private class NotFoundService : AcpService {
    override suspend fun engines(): List<AcpEngineInfo> = emptyList()
    override suspend fun chats(): List<AcpChatSummary> = emptyList()
    override suspend fun history(): List<AcpHistoryEntry> = emptyList()
    override suspend fun create(engineId: String, cwd: String, resumeAcpSessionId: String?): AcpChatSnapshot =
        throw AcpError.Other("unsupported")

    override suspend fun detail(chatId: String): AcpChatDetail = throw AcpError.Other("HTTP 404")
    override suspend fun prompt(chatId: String, text: String, promptId: String) = Unit
    override suspend fun cancel(chatId: String) = Unit
    override suspend fun setMode(chatId: String, modeId: String) = Unit
    override suspend fun setModel(chatId: String, modelId: String) = Unit
    override suspend fun setConfigOption(chatId: String, configId: String, value: String) = Unit
    override suspend fun respondPermission(chatId: String, requestKey: String, optionId: String?) = Unit
    override suspend fun respondElicitation(chatId: String, requestKey: String, response: JsonElement) = Unit
    override suspend fun stop(chatId: String) = Unit
    override fun openStream(chatId: String, afterSeq: Int): Flow<AcpFrame> = flowOf(AcpFrame.Closed(404))
}
