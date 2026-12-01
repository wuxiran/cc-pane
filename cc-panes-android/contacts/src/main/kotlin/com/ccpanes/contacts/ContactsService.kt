package com.ccpanes.contacts

import com.ccpanes.chat.AcpChatDetail
import com.ccpanes.chat.AcpChatSnapshot
import com.ccpanes.chat.AcpClient
import com.ccpanes.chat.AcpError
import com.ccpanes.chat.AcpFrame
import com.ccpanes.chat.AcpHistoryEntry
import com.ccpanes.chat.AcpService
import com.ccpanes.core.APIClient
import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.AcpEngineInfo
import com.ccpanes.core.AddressBook
import com.ccpanes.core.Computer
import com.ccpanes.core.CoreJson
import kotlin.coroutines.cancellation.CancellationException
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.transformWhile
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.JsonElement

/**
 * 通讯录后端抽象（docs/112 §5）。真实实现按 §5.5「本机 Bot + 各已配对设备的 `/api/bots`」：
 * 手机对地址簿里每台电脑各自探测择优、带该电脑的设备令牌拉目录；对话直接连那台电脑的
 * `/ws/acp/bot-{id}`，发消息走它的 `POST /api/bots/{id}/messages`。
 * 所有路径 / 字段名只出现在 ContactsHTTP.kt、本文件与 `BotContact.parse`——后端改名是局部改动。
 */
interface ContactsService {
    /** 通讯录里有哪些电脑（真实 = 地址簿；mock = fixture）。 */
    fun nodes(computers: List<Computer>, currentId: String?): List<ContactNode>

    /** 拉一台电脑的 Bot 目录；不抛错，失败归入 `NodeDirectory.status`。 */
    suspend fun directory(node: ContactNode): NodeDirectory

    /** 与某个 Bot 对话用的 AcpService（连到 Bot 所在电脑）；电脑不可达返回 null。 */
    suspend fun chatService(contact: BotContact, node: ContactNode): AcpService?

    /** 能否从手机改 Bot 的远程策略（§5.2 `PATCH /api/bots/{id}`）。 */
    val canEditPolicy: Boolean

    /** 一轮刷新开始（真实实现借机清掉其他电脑的线路缓存，地址可能在局域网 ↔ Tailscale 间变了）。 */
    suspend fun beginRefresh()

    /** 改远程策略；返回服务端回的最新条目（拿不到时 null，调用方本地套用改动）。失败抛 [ContactsHTTPError]。 */
    suspend fun update(change: BotRemoteChange, contact: BotContact, node: ContactNode): BotContact?
}

// region Live

/** 电脑 id → 已连上的客户端 + 所用线路（复用 ConnectionHub 的常驻连接；离线 = null）。 */
typealias ContactsResolver = suspend (String) -> Pair<APIClient, AddressBook.Kind>?

/**
 * @param deviceName 本机设备名（进 `from.device`，仅展示；来源以令牌为准）。
 * @param acpService 由 [APIClient] 造 ACP 客户端（默认 [AcpClient]；单测替换）。
 */
class LiveContactsService(
    private val resolver: ContactsResolver,
    private val deviceName: String,
    private val acpService: (APIClient) -> AcpService = { AcpClient(it) },
) : ContactsService {
    override val canEditPolicy: Boolean get() = ContactsAPI.policyEditEnabled

    override fun nodes(computers: List<Computer>, currentId: String?): List<ContactNode> =
        computers.map { ContactNode.of(it, currentId) }

    override suspend fun directory(node: ContactNode): NodeDirectory {
        val (client, via) = resolver(node.id) ?: return NodeDirectory(NodeStatus.Offline)
        val http = ContactsHTTP(client)
        return try {
            coroutineScope {
                val chatsValue = async {
                    try {
                        http.get(ContactsAPI.chats)
                    } catch (e: CancellationException) {
                        throw e
                    } catch (_: Exception) {
                        null
                    }
                }
                val botsValue = http.get(ContactsAPI.bots)
                NodeDirectory(NodeStatus.Online, mergeChats(BotContact.parseList(botsValue, node.id), chatsValue.await()), via)
            }
        } catch (e: ContactsHTTPError) {
            NodeDirectory(e.nodeStatus, via = via)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            NodeDirectory(NodeStatus.Error(e.message ?: e.toString()), via = via)
        }
    }

    override suspend fun chatService(contact: BotContact, node: ContactNode): AcpService? {
        val (client, _) = resolver(node.id) ?: return null
        val http = ContactsHTTP(client)
        val device = deviceName
        val base = acpService(client)
        return BotChatService(base, botChatId = contact.chatId) { text, promptId ->
            try {
                http.send("POST", ContactsAPI.messages(contact.botId), ContactsAPI.messageBody(text, promptId, device))
            } catch (e: ContactsHTTPError.Status) {
                if (e.status != 404 || e.code == "BOT_NOT_FOUND") throw e
                // 电脑端还没有 §5.2 接口：Bot 对话已在跑时退回 ACP prompt（同一条 chat）。
                base.prompt(contact.chatId, text, promptId)
            }
        }
    }

    override suspend fun update(change: BotRemoteChange, contact: BotContact, node: ContactNode): BotContact? {
        val client = (if (canEditPolicy) resolver(node.id) else null)?.first
            ?: throw ContactsHTTPError.Network("连不上「${node.name}」")
        val value = ContactsHTTP(client).send("PATCH", ContactsAPI.bot(contact.botId), change.body)
        val updated = BotContact.parse(value, node.id) ?: return null
        // PATCH 回的是 SharedBot，不含对话态：沿用列表里合并来的那份。
        return updated.copy(
            pendingPermissions = contact.pendingPermissions,
            lastSeq = contact.lastSeq,
            updatedAt = contact.updatedAt,
            status = updated.status ?: contact.status,
        )
    }

    override suspend fun beginRefresh() {}

    companion object {
        /** 把同一台电脑 `/api/acp/chats` 的摘要并进 Bot 条目（按 chatId 或 botId 对上）；`chats` 解不出来就原样返回。 */
        fun mergeChats(bots: List<BotContact>, chats: JsonElement?): List<BotContact> {
            val summaries = chats?.let {
                runCatching { CoreJson.decodeFromJsonElement(ListSerializer(AcpChatSummary.serializer()), it) }.getOrNull()
            }.orEmpty()
            if (summaries.isEmpty()) return bots
            return bots.map { bot ->
                summaries.firstOrNull { it.chatId == bot.chatId || it.botId == bot.botId }?.let(bot::merge) ?: bot
            }
        }
    }
}

// endregion

// region Bot 对话

/** 发一条消息给 Bot（`POST /api/bots/{id}/messages`）；失败抛 [ContactsHTTPError]。 */
typealias BotMessageSender = suspend (text: String, promptId: String) -> Unit

/**
 * Bot 对话 = 那台电脑上 `chatId = bot-{id}` 的 ACP chat（复用 ChatScreen / AcpChatSession）。
 * 与普通对话的两处不同：
 * 1. 发消息走 `POST /api/bots/{id}/messages`（远程策略、按需拉起 Bot 都在服务端）；
 * 2. Bot 还没启动时事件环不存在（WS / 详情 404）：先「空闲在线」等着，发出第一条后再连。
 *
 * 带图片 / 换引擎 / 上下文交接沿用 [AcpService] 的默认实现（明确报「不支持」）。
 *
 * @param dormantPoll 未启动时多久复查一次（电脑端从别处拉起了 Bot）。
 */
class BotChatService(
    private val base: AcpService,
    val botChatId: String,
    private val dormantPoll: Duration = 5.seconds,
    private val sender: BotMessageSender,
) : AcpService {
    private val wake = WakeSignal()

    override suspend fun engines(): List<AcpEngineInfo> = base.engines()

    override suspend fun chats(): List<AcpChatSummary> = base.chats()

    override suspend fun history(): List<AcpHistoryEntry> = base.history()

    override suspend fun create(engineId: String, cwd: String, resumeAcpSessionId: String?): AcpChatSnapshot =
        base.create(engineId, cwd, resumeAcpSessionId)

    override suspend fun detail(chatId: String): AcpChatDetail = base.detail(chatId)

    override suspend fun prompt(chatId: String, text: String, promptId: String) {
        try {
            sender(text, promptId)
        } catch (e: ContactsHTTPError) {
            if (e is ContactsHTTPError.Status && e.status == 503) throw AcpError.HostUnavailable
            throw AcpError.Other(e.errorDescription)
        }
        wake.fire()
    }

    override suspend fun cancel(chatId: String) = base.cancel(chatId)

    override suspend fun setMode(chatId: String, modeId: String) = base.setMode(chatId, modeId)

    override suspend fun setModel(chatId: String, modelId: String) = base.setModel(chatId, modelId)

    override suspend fun setConfigOption(chatId: String, configId: String, value: String) =
        base.setConfigOption(chatId, configId, value)

    override suspend fun respondPermission(chatId: String, requestKey: String, optionId: String?) =
        base.respondPermission(chatId, requestKey, optionId)

    override suspend fun respondElicitation(chatId: String, requestKey: String, response: JsonElement) =
        base.respondElicitation(chatId, requestKey, response)

    override suspend fun stop(chatId: String) = base.stop(chatId)

    override fun openStream(chatId: String, afterSeq: Int): Flow<AcpFrame> = flow {
        var announcedIdle = false
        while (true) {
            var synced = false
            var dormant = false
            // 先登记唤醒再连：连接期间发出的首条消息也算数，不必等到下一次定时复查。
            val woken = wake.arm()
            try {
                base.openStream(chatId, afterSeq).transformWhile { frame ->
                    if (frame is AcpFrame.Closed && frame.status == 404 && !synced) {
                        dormant = true
                        false
                    } else {
                        if (frame is AcpFrame.Synchronized) synced = true
                        emit(frame)
                        true
                    }
                }.collect { emit(it) }
                if (!dormant) break
                // Bot 未启动：对会话而言是「已同步、无内容」，输入框可用；发出第一条或定时复查后重连。
                if (!announcedIdle) {
                    announcedIdle = true
                    emit(AcpFrame.Synchronized(lastSeq = afterSeq))
                }
                withTimeoutOrNull(dormantPoll) { woken.await() }
            } finally {
                wake.disarm(woken)
            }
        }
    }
}

/** 一次性唤醒：[arm] 登记一个等待者，[fire] 唤醒当前所有等待者（没有等待者时不留存）。 */
class WakeSignal {
    private val lock = Any()
    private val waiters = mutableSetOf<CompletableDeferred<Unit>>()

    fun fire() {
        val all = synchronized(lock) { waiters.toList().also { waiters.clear() } }
        for (waiter in all) waiter.complete(Unit)
    }

    fun arm(): CompletableDeferred<Unit> = CompletableDeferred<Unit>().also { synchronized(lock) { waiters += it } }

    fun disarm(waiter: CompletableDeferred<Unit>) {
        synchronized(lock) { waiters -= waiter }
    }

    /** 在 [fire] 或超时后返回。 */
    suspend fun wait(timeout: Duration) {
        val waiter = arm()
        try {
            withTimeoutOrNull(timeout) { waiter.await() }
        } finally {
            disarm(waiter)
        }
    }
}

// endregion
