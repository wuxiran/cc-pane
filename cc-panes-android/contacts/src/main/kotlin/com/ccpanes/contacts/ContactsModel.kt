package com.ccpanes.contacts

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ccpanes.chat.AcpService
import com.ccpanes.core.Computer
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * 「通讯录」tab 的状态：地址簿里每台电脑并发拉 Bot 目录，先到先显示；可见时每 10s 刷新。
 *
 * 状态是 Compose 快照状态，与 iOS 的 `@MainActor` 同口径：所有方法都在主线程（或同一个单线程调度器）上调用。
 *
 * @param scope [requestReload] 所在的作用域。
 */
class ContactsModel(
    private val scope: CoroutineScope,
    val service: ContactsService,
    val marks: ContactReadMarks,
) {
    var nodes by mutableStateOf<List<ContactNode>>(emptyList())
        private set
    var directories by mutableStateOf<Map<String, NodeDirectory>>(emptyMap())
        private set
    var loaded by mutableStateOf(false)
        private set

    /** 已读标记变化时递增，驱动「新消息」点重算。 */
    var readTick by mutableIntStateOf(0)
        private set

    private var refreshing = false

    fun sections(query: String = ""): List<ContactSection> = ContactsDirectory.sections(nodes, directories, query)

    /** 其他电脑上 Bot 的待审批数（tab 角标）。 */
    val remotePending: Int get() = ContactsDirectory.remotePending(nodes, directories)

    val totalBots: Int get() = directories.values.sumOf { it.bots.size }

    fun node(id: String): ContactNode? = nodes.firstOrNull { it.id == id }

    /** id = `电脑id/botId`；调试参数可用 `current/<botId>` 指代当前电脑（地址簿 id 是 UUID，不好手写）。 */
    fun contact(id: String): BotContact? {
        var key = id
        if (id.startsWith("current/")) {
            nodes.firstOrNull { it.isCurrent }?.let { key = it.id + id.removePrefix("current") }
        }
        return directories.values.asSequence().flatMap { it.bots }.firstOrNull { it.id == key }
    }

    fun isOnline(contact: BotContact): Boolean = directories[contact.nodeId]?.status?.isOnline ?: false

    fun isUnread(contact: BotContact): Boolean {
        readTick // 读一次：已读标记变化时触发重组
        return marks.isUnread(contact)
    }

    fun markSeen(contact: BotContact) {
        marks.markSeen(contact)
        readTick += 1
    }

    suspend fun reload(computers: List<Computer>, currentId: String?) {
        if (refreshing) return
        refreshing = true
        try {
            val next = service.nodes(computers, currentId)
            nodes = next
            val ids = next.mapTo(HashSet()) { it.id }
            directories = directories.filterKeys { it in ids }
            service.beginRefresh()
            directories = directories + next.filter { it.id !in directories }.map { it.id to NodeDirectory(NodeStatus.Loading) }
            coroutineScope {
                for (node in next) {
                    launch {
                        val directory = service.directory(node)
                        directories = directories + (node.id to directory)
                        marks.reconcile(directory.bots)
                    }
                }
            }
            loaded = true
        } finally {
            refreshing = false
        }
    }

    /** [reload] 的非挂起入口。 */
    fun requestReload(computers: List<Computer>, currentId: String?): Job = scope.launch { reload(computers, currentId) }

    /** 可见期间循环刷新（协程取消即停）；`computers` 每轮取当前地址簿与当前电脑 id。 */
    suspend fun poll(interval: Duration = POLL_INTERVAL, computers: () -> Pair<List<Computer>, String?>) {
        while (currentCoroutineContext().isActive) {
            val (list, current) = computers()
            reload(list, current)
            delay(interval)
        }
    }

    /** 改远程策略；失败抛 [ContactsHTTPError]。 */
    suspend fun update(change: BotRemoteChange, contact: BotContact) {
        val node = node(contact.nodeId) ?: return
        // 以服务端回的 SharedBot 为准；回包解析不了时本地套用改动。
        val next = service.update(change, contact, node) ?: contact.copy(
            remotePolicy = change.policy ?: contact.remotePolicy,
            remoteAllowKinds = change.allowKinds ?: contact.remoteAllowKinds,
        )
        val directory = directories[contact.nodeId] ?: return
        if (directory.bots.none { it.id == contact.id }) return
        directories = directories +
            (contact.nodeId to directory.copy(bots = directory.bots.map { if (it.id == contact.id) next else it }))
    }

    suspend fun chatService(contact: BotContact): AcpService? {
        val node = node(contact.nodeId) ?: return null
        return service.chatService(contact, node)
    }

    /**
     * 从对话返回：刷新一轮后把这些 Bot 记为已读（含刚才自己这轮产生的事件）。
     * `reload` 由 `:app` 提供（iOS 是 `hub.refreshAll()`）。
     */
    suspend fun markChatsSeen(contactIds: List<String>, reload: suspend () -> Unit) {
        if (contactIds.isEmpty()) return
        reload()
        for (id in contactIds) contact(id)?.let(::markSeen)
    }

    companion object {
        val POLL_INTERVAL: Duration = 10.seconds
    }
}
