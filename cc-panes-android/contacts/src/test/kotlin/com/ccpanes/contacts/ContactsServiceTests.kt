package com.ccpanes.contacts

import com.ccpanes.chat.AcpChatDetail
import com.ccpanes.chat.AcpChatSnapshot
import com.ccpanes.chat.AcpChatState
import com.ccpanes.chat.AcpError
import com.ccpanes.chat.AcpEvent
import com.ccpanes.chat.AcpFrame
import com.ccpanes.chat.AcpHistoryEntry
import com.ccpanes.chat.AcpService
import com.ccpanes.chat.MockAcpService
import com.ccpanes.chat.jsonOf
import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.AcpEngineInfo
import com.ccpanes.core.Computer
import com.ccpanes.core.MemoryKeyValueStore
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject

/** Bot 对话服务、目录合并与 [ContactsModel]（iOS `ContactsTests.swift` 的异步部分 + Android 侧补充）。 */
@OptIn(ExperimentalCoroutinesApi::class)
class ContactsServiceTests {
    // region Bot 对话：未启动时先同步空闲，发出首条后重连

    @Test
    fun externalPromptAnnouncementIsNotANotice() {
        val state = AcpChatState()
        state.apply(
            AcpFrame.Event(
                AcpEvent(seq = 1, kind = "external_prompt", payload = jsonOf(mapOf("text" to "hi", "origin" to "device:iPhone", "promptId" to "p"))),
            ),
        )
        assertTrue(state.items.isEmpty(), "external_prompt 只是公告，气泡由 user_prompt 负责")
    }

    @Test
    fun botChatDormantThenWakesAfterSend() = runTest {
        val base = MockAcpService(scope = backgroundScope)
        val service = BotChatService(base, botChatId = "bot-z", dormantPoll = 30.seconds) { text, promptId ->
            base.ensureBotChat(chatId = "bot-z", botId = "z", engineId = "claude", cwd = "/tmp", title = "Z")
            base.prompt("bot-z", text, promptId)
        }
        val frames = Channel<AcpFrame>(Channel.UNLIMITED)
        backgroundScope.launch { service.openStream("bot-z", afterSeq = 0).collect { frames.send(it) } }
        assertEquals(AcpFrame.Synchronized(lastSeq = 0), frames.receive(), "Bot 未启动：视作已同步的空对话")
        val sentAt = currentTime
        service.prompt("bot-z", text = "你好", promptId = "p-1")
        var sawState = false
        var sawSync = false
        while (!sawSync) {
            val frame = frames.receive()
            if (frame is AcpFrame.Event && frame.event.kind == "state") sawState = true
            if (frame is AcpFrame.Synchronized) sawSync = true
        }
        assertTrue(sawState, "唤醒后重连拿到 Bot 对话的事件环")
        assertTrue(currentTime - sentAt < 30_000, "由发送唤醒，而不是等定时复查")
    }

    @Test
    fun botChatDormantRechecksOnPoll() = runTest {
        val base = MockAcpService(scope = backgroundScope)
        val service = BotChatService(base, botChatId = "bot-y", dormantPoll = 5.seconds) { _, _ -> }
        val frames = Channel<AcpFrame>(Channel.UNLIMITED)
        backgroundScope.launch { service.openStream("bot-y", afterSeq = 0).collect { frames.send(it) } }
        assertEquals(AcpFrame.Synchronized(lastSeq = 0), frames.receive())
        // 电脑端从别处拉起了 Bot：不发消息，下一次定时复查时连上
        base.ensureBotChat(chatId = "bot-y", botId = "y", engineId = "claude", cwd = "/tmp", title = "Y")
        val first = frames.receive()
        assertTrue(first is AcpFrame.Event && first.event.kind == "state", "复查后直接进事件环，不再重复「空闲同步」")
        assertEquals(5_000, currentTime)
    }

    @Test
    fun botChatPassesThroughLiveStreamAndEndsWithIt() = runTest {
        val frames = listOf(AcpFrame.Synchronized(3), AcpFrame.Closed(404))
        val service = BotChatService(StubAcpService(stream = flowOf(*frames.toTypedArray())), botChatId = "bot-x") { _, _ -> }
        assertEquals(frames, service.openStream("bot-x", afterSeq = 0).toList(), "已同步过的 404 不是「未启动」：原样下发并结束")
        val closed = BotChatService(StubAcpService(stream = flowOf(AcpFrame.Closed(503))), botChatId = "bot-x") { _, _ -> }
        assertEquals(listOf<AcpFrame>(AcpFrame.Closed(503)), closed.openStream("bot-x", afterSeq = 0).toList())
    }

    @Test
    fun botChatPromptMapsErrors() = runTest {
        fun service(error: ContactsHTTPError) = BotChatService(StubAcpService(), botChatId = "bot-x") { _, _ -> throw error }
        assertFailsWith<AcpError.HostUnavailable> {
            service(ContactsHTTPError.Status(503, code = "ACP_HOST_UNAVAILABLE")).prompt("bot-x", "hi", "p")
        }
        val denied = assertFailsWith<AcpError.Other> {
            service(ContactsHTTPError.Status(403, code = "BOT_REMOTE_DENIED", detail = "x")).prompt("bot-x", "hi", "p")
        }
        assertEquals("这个 Bot 没有对其他设备共享，无法远程发消息", denied.message)
        val offline = assertFailsWith<AcpError.Other> { service(ContactsHTTPError.Network("超时")).prompt("bot-x", "hi", "p") }
        assertEquals("网络请求失败：超时", offline.message)
        val withImage = assertFailsWith<AcpError.Other> {
            service(ContactsHTTPError.Unauthorized()).prompt("bot-x", "hi", listOf(com.ccpanes.chat.PromptImage("image/jpeg", ByteArray(1), 1, 1)), "p")
        }
        assertEquals("这个对话不支持发送图片", withImage.message, "Bot 对话只接纯文本，带图明确报错")
    }

    @Test
    fun wakeSignalFiresOrTimesOut() = runTest {
        val signal = WakeSignal()
        signal.fire() // 没有等待者：不留存
        val waiter = launch { signal.wait(timeout = 60.seconds) }
        runCurrent()
        signal.fire()
        waiter.join()
        assertEquals(0, currentTime, "fire 立即唤醒")
        signal.wait(timeout = 2.seconds)
        assertEquals(2_000, currentTime, "超时返回")
    }

    // endregion

    // region 目录合并

    @Test
    fun mergeChatsMatchesByChatIdOrBotId() {
        val bots = BotContact.parseList(Json.parseToJsonElement("""[{"id":"a"},{"id":"b","chatId":"custom"},{"id":"c"}]"""), nodeId = "n")
        val chats = Json.parseToJsonElement(
            """
            [{"chatId":"bot-a","engineId":"claude","status":"generating","lastSeq":5,"pendingPermissions":1},
             {"chatId":"other","engineId":"codex","botId":"b","lastSeq":9,"updatedAt":77},
             {"chatId":"plain","engineId":"claude","lastSeq":100}]
            """,
        )
        val merged = LiveContactsService.mergeChats(bots, chats)
        assertEquals(listOf(5, 9, null), merged.map { it.lastSeq })
        assertEquals(1, merged[0].pendingPermissions)
        assertEquals("generating", merged[0].status)
        assertEquals(77L, merged[1].updatedAt)
        assertEquals(bots, LiveContactsService.mergeChats(bots, null), "对话列表拉不到：目录照常显示")
        assertEquals(bots, LiveContactsService.mergeChats(bots, JsonObject(emptyMap())), "形状不对同样忽略")
    }

    @Test
    fun liveServiceReportsOfflineWhenUnresolved() = runTest {
        val service = LiveContactsService(resolver = { null }, deviceName = "Pixel")
        val node = ContactNode(id = "n", name = "书房 Mac", isCurrent = false)
        assertEquals(NodeDirectory(NodeStatus.Offline), service.directory(node))
        val bot = BotContact(nodeId = "n", botId = "a", name = "a", engineId = "claude", remotePolicy = RemotePolicy.AskOrigin, chatId = "bot-a")
        assertNull(service.chatService(bot, node))
        val error = assertFailsWith<ContactsHTTPError.Network> { service.update(BotRemoteChange(policy = RemotePolicy.Deny), bot, node) }
        assertEquals("连不上「书房 Mac」", error.detail)
        val computers = listOf(Computer(id = "n", name = "书房 Mac", addresses = listOf("http://192.168.1.2:18080"), tokenAccount = "n"))
        assertEquals(
            listOf(ContactNode(id = "n", name = "书房 Mac", isCurrent = true, addresses = listOf("http://192.168.1.2:18080"), tokenAccount = "n")),
            service.nodes(computers, currentId = "n"),
        )
    }

    // endregion

    // region ContactsModel

    private fun bot(node: String, id: String, lastSeq: Int? = null, pending: Int = 0) = BotContact(
        nodeId = node, botId = id, name = id, engineId = "claude", status = "ready",
        remotePolicy = RemotePolicy.AskOrigin, chatId = "bot-$id", pendingPermissions = pending, lastSeq = lastSeq,
    )

    private class FakeContactsService(var nodeList: List<ContactNode>) : ContactsService {
        val gates = mutableMapOf<String, CompletableDeferred<NodeDirectory>>()
        var updateResult: (BotRemoteChange, BotContact) -> BotContact? = { _, _ -> null }
        var updateError: Exception? = null
        var refreshes = 0
        val updates = mutableListOf<BotRemoteChange>()

        override val canEditPolicy = true

        override fun nodes(computers: List<Computer>, currentId: String?) = nodeList

        override suspend fun directory(node: ContactNode): NodeDirectory = gates.getOrPut(node.id) { CompletableDeferred() }.await()

        override suspend fun chatService(contact: BotContact, node: ContactNode): AcpService? = StubAcpService()

        override suspend fun beginRefresh() {
            refreshes += 1
        }

        override suspend fun update(change: BotRemoteChange, contact: BotContact, node: ContactNode): BotContact? {
            updates += change
            updateError?.let { throw it }
            return updateResult(change, contact)
        }
    }

    private fun TestScope.model(service: ContactsService) =
        ContactsModel(backgroundScope, service, ContactReadMarks(MemoryKeyValueStore()))

    @Test
    fun reloadShowsDirectoriesAsTheyArrive() = runTest {
        val service = FakeContactsService(
            listOf(ContactNode(id = "cur", name = "当前", isCurrent = true), ContactNode(id = "far", name = "远端", isCurrent = false)),
        )
        val model = model(service)
        val job = launch { model.reload(emptyList(), null) }
        runCurrent()
        assertFalse(model.loaded)
        assertEquals(listOf(NodeStatus.Loading, NodeStatus.Loading), model.sections().map { it.directory.status })

        service.gates.getValue("far").complete(NodeDirectory(NodeStatus.Online, listOf(bot("far", "x", pending = 2))))
        runCurrent()
        assertEquals(NodeStatus.Online, model.directories["far"]?.status, "先到先显示")
        assertEquals(NodeStatus.Loading, model.directories["cur"]?.status)
        assertFalse(model.loaded)
        assertEquals(2, model.remotePending)

        model.reload(emptyList(), null) // 上一轮没结束：直接返回
        assertEquals(1, service.refreshes)

        service.gates.getValue("cur").complete(NodeDirectory(NodeStatus.Online, listOf(bot("cur", "y", pending = 1))))
        job.join()
        assertTrue(model.loaded)
        assertEquals(2, model.totalBots)
        assertEquals(2, model.remotePending, "当前电脑的待审批不计入通讯录角标")
        assertEquals("y", model.contact("current/y")?.botId, "`current/` 指代当前电脑")
        assertEquals("x", model.contact("far/x")?.botId)
        assertTrue(model.isOnline(model.contact("far/x")!!))
        assertNull(model.contact("far/nope"))
    }

    @Test
    fun reloadDropsRemovedComputersAndKeepsPreviousDirectoryWhileRefreshing() = runTest {
        val service = FakeContactsService(listOf(ContactNode(id = "a", name = "A", isCurrent = true), ContactNode(id = "b", name = "B", isCurrent = false)))
        val model = model(service)
        service.gates["a"] = CompletableDeferred(NodeDirectory(NodeStatus.Online, listOf(bot("a", "1"))))
        service.gates["b"] = CompletableDeferred(NodeDirectory(NodeStatus.Offline))
        model.reload(emptyList(), null)
        assertEquals(setOf("a", "b"), model.directories.keys)

        service.nodeList = service.nodeList.take(1)
        service.gates["a"] = CompletableDeferred()
        val job = launch { model.reload(emptyList(), null) }
        runCurrent()
        assertEquals(setOf("a"), model.directories.keys, "地址簿里删掉的电脑不再显示")
        assertEquals(NodeStatus.Online, model.directories["a"]?.status, "刷新期间保留上一轮结果，不闪回加载中")
        service.gates.getValue("a").complete(NodeDirectory(NodeStatus.HostUnavailable))
        job.join()
        assertEquals(NodeStatus.HostUnavailable, model.directories["a"]?.status)
    }

    @Test
    fun unreadDotFollowsLastSeqAndMarkSeen() = runTest {
        val service = FakeContactsService(listOf(ContactNode(id = "a", name = "A", isCurrent = true)))
        val model = model(service)
        service.gates["a"] = CompletableDeferred(NodeDirectory(NodeStatus.Online, listOf(bot("a", "1", lastSeq = 10))))
        model.reload(emptyList(), null)
        assertFalse(model.isUnread(model.contact("a/1")!!), "首次见到以当前 lastSeq 为基线")

        service.gates["a"] = CompletableDeferred(NodeDirectory(NodeStatus.Online, listOf(bot("a", "1", lastSeq = 12))))
        model.reload(emptyList(), null)
        assertTrue(model.isUnread(model.contact("a/1")!!))

        val tick = model.readTick
        var reloaded = false
        model.markChatsSeen(listOf("a/1", "a/gone")) { reloaded = true }
        assertTrue(reloaded, "从对话返回：先刷新一轮再记已读")
        assertFalse(model.isUnread(model.contact("a/1")!!))
        assertEquals(tick + 1, model.readTick)
    }

    @Test
    fun updateUsesServerEntryOrFallsBackToLocalChange() = runTest {
        val service = FakeContactsService(listOf(ContactNode(id = "a", name = "A", isCurrent = true)))
        val model = model(service)
        service.gates["a"] = CompletableDeferred(NodeDirectory(NodeStatus.Online, listOf(bot("a", "1"), bot("a", "2"))))
        model.reload(emptyList(), null)

        // 回包解析不了：本地套用改动
        model.update(BotRemoteChange(policy = RemotePolicy.Full, confirmFull = true), model.contact("a/1")!!)
        assertEquals(RemotePolicy.Full, model.contact("a/1")?.remotePolicy)
        assertEquals(RemotePolicy.AskOrigin, model.contact("a/2")?.remotePolicy)
        assertTrue(service.updates.single().confirmFull, "「完全信任」带 confirmFull")

        // 以服务端回的条目为准
        service.updateResult = { _, contact -> contact.copy(remotePolicy = RemotePolicy.Allowlist, remoteAllowKinds = listOf("read")) }
        model.update(BotRemoteChange(allowKinds = listOf("read", "edit")), model.contact("a/1")!!)
        assertEquals(listOf("read"), model.contact("a/1")?.remoteAllowKinds)
        assertEquals(RemotePolicy.Allowlist, model.contact("a/1")?.remotePolicy)

        // 失败：抛给界面，列表不变
        service.updateError = ContactsHTTPError.Status(400, code = "BOT_FULL_CONFIRM_REQUIRED")
        val error = assertFailsWith<ContactsHTTPError> { model.update(BotRemoteChange(policy = RemotePolicy.Full), model.contact("a/1")!!) }
        assertEquals("开启「完全信任」需要二次确认", error.message)
        assertEquals(RemotePolicy.Allowlist, model.contact("a/1")?.remotePolicy)
    }

    @Test
    fun mockServiceCoversDirectoryAndPolicyEditing() = runTest {
        val service = MockContactsService(acp = { MockAcpService(scope = backgroundScope) })
        val model = model(service)
        model.reload(emptyList(), null)
        assertEquals(listOf(MockContactsService.macId, MockContactsService.winId, MockContactsService.nasId), model.sections().map { it.id })
        assertEquals(listOf("代码评审", "日报助手", "运维值班"), model.sections()[0].contacts.map { it.name }, "待审批 → 工作中 → 在线")
        assertEquals(NodeStatus.Offline, model.sections()[2].directory.status)
        assertEquals(0, model.remotePending)

        val builder = model.contact("${MockContactsService.winId}/builder")!!
        assertFailsWith<ContactsHTTPError.Status> { model.update(BotRemoteChange(policy = RemotePolicy.Full), builder) }
        model.update(BotRemoteChange(policy = RemotePolicy.Full, confirmFull = true), builder)
        model.reload(emptyList(), null)
        assertEquals(RemotePolicy.Full, model.contact(builder.id)?.remotePolicy, "mock 记住改过的策略")

        assertNull(model.chatService(bot(MockContactsService.nasId, "x")), "离线电脑连不上")
        val chat = model.chatService(builder)!!
        val frames = Channel<AcpFrame>(Channel.UNLIMITED)
        backgroundScope.launch { chat.openStream(builder.chatId, afterSeq = 0).collect { frames.send(it) } }
        assertEquals(AcpFrame.Synchronized(lastSeq = 0), frames.receive(), "未启动的 Bot：空闲同步")
        chat.prompt(builder.chatId, "你好", "p-1")
        val kinds = mutableListOf<String>()
        while ("turn_ended" !in kinds) (frames.receive() as? AcpFrame.Event)?.let { kinds += it.event.kind }
        assertEquals("state", kinds.first(), "首条消息拉起 Bot 对话并进入事件环")
        assertTrue("user_prompt" in kinds, "$kinds")
    }

    // endregion
}

/** 什么都不做的 [AcpService]（iOS `MeshReviewFixesTests` 的 `StubAcpService`）。 */
private class StubAcpService(private val stream: Flow<AcpFrame> = flowOf(AcpFrame.Closed())) : AcpService {
    override suspend fun engines(): List<AcpEngineInfo> = emptyList()

    override suspend fun chats(): List<AcpChatSummary> = emptyList()

    override suspend fun history(): List<AcpHistoryEntry> = emptyList()

    override suspend fun create(engineId: String, cwd: String, resumeAcpSessionId: String?) = AcpChatSnapshot(JsonObject(emptyMap()))

    override suspend fun detail(chatId: String) = AcpChatDetail(AcpChatSnapshot(JsonObject(emptyMap())), null)

    override suspend fun prompt(chatId: String, text: String, promptId: String) {}

    override suspend fun cancel(chatId: String) {}

    override suspend fun setMode(chatId: String, modeId: String) {}

    override suspend fun setModel(chatId: String, modelId: String) {}

    override suspend fun setConfigOption(chatId: String, configId: String, value: String) {}

    override suspend fun respondPermission(chatId: String, requestKey: String, optionId: String?) {}

    override suspend fun respondElicitation(chatId: String, requestKey: String, response: JsonElement) {}

    override suspend fun stop(chatId: String) {}

    override fun openStream(chatId: String, afterSeq: Int): Flow<AcpFrame> = stream
}
