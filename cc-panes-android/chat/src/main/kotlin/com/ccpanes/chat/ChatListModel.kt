package com.ccpanes.chat

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ccpanes.core.AcpChatSummary
import com.ccpanes.core.AcpEngineInfo
import com.ccpanes.core.RefreshOutcome
import com.ccpanes.core.pathBasename
import kotlin.coroutines.cancellation.CancellationException
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay

/** 打开一个对话所需的最小信息（导航参数）。 */
data class ChatRoute(
    val chatId: String,
    val title: String,
    val engineId: String,
    /** 对话所在电脑（ConnectionHub 的 link id）；Bot 详情页内嵌时可为空。 */
    val computerId: String = "",
)

/** 「对话」tab：活会话 + 落盘历史 + 引擎清单。可见时每 4s 轮询活会话（状态 / 审批角标）。 */
class ChatListModel(val service: AcpService) {
    var chats: List<AcpChatSummary> by mutableStateOf(emptyList())
        private set
    var history: List<AcpHistoryEntry> by mutableStateOf(emptyList())
        private set
    var engines: List<AcpEngineInfo> by mutableStateOf(emptyList())
        private set
    var loaded by mutableStateOf(false)
        private set
    var hostUnavailable by mutableStateOf(false)
        private set

    /** 电脑端版本没有 `/api/acp/…`（404）：对话能力不可用，但终端 / 工作区照常。 */
    var unsupported by mutableStateOf(false)
        private set
    var error: String? by mutableStateOf(null)
        private set

    /** 最近一轮活会话拉取的结果（连接健康度信号，ConnectionHub 据此降级）。 */
    var lastOutcome: RefreshOutcome by mutableStateOf(RefreshOutcome.Skipped)
        private set

    /** 所属电脑（ChatRoute 带上，聊天页据此找回这台电脑的服务）。 */
    var computerId: String = ""

    /** 待审批总数。 */
    val pendingTotal: Int get() = chats.sumOf { it.pendingPermissions ?: 0 }

    /** 非 Bot 对话的待审批数（「对话」tab 角标；Bot 的算在「通讯录」）。 */
    val pendingNonBot: Int get() = chats.filter { !it.isBot }.sumOf { it.pendingPermissions ?: 0 }

    /** 历史中去掉正在跑的（同 acpSessionId）。 */
    val visibleHistory: List<AcpHistoryEntry>
        get() {
            val live = chats.mapNotNull { it.acpSessionId }.toSet()
            return history.filter { it.acpSessionId !in live }
        }

    suspend fun reload() = coroutineScope {
        val list = async { attempt { service.chats() } }
        val past = async { attempt { service.history() } }
        val engineList = async { attempt { service.engines() } }
        val listResult = list.await()
        val failure = listResult.exceptionOrNull()
        when {
            failure == null -> {
                chats = listResult.getOrThrow()
                hostUnavailable = false
                unsupported = false // 电脑端升级后恢复对话能力
                error = null
                lastOutcome = RefreshOutcome.Ok
            }
            failure is AcpError.HostUnavailable -> {
                hostUnavailable = true
                chats = emptyList()
                lastOutcome = RefreshOutcome.Ok // 电脑可达，只是桌面端没开
            }
            failure is AcpError.Http && failure.status == 404 -> {
                unsupported = true
                chats = emptyList()
                loaded = true
                lastOutcome = RefreshOutcome.Ok
                past.cancel()
                engineList.cancel()
                return@coroutineScope
            }
            else -> {
                lastOutcome = RefreshOutcome.of(failure)
                if (chats.isEmpty()) error = failure.message ?: failure.javaClass.simpleName
            }
        }
        history = past.await().getOrNull() ?: history
        engines = engineList.await().getOrNull() ?: engines
        loaded = true
    }

    suspend fun poll() {
        while (true) {
            reload()
            delay(4.seconds)
        }
    }

    suspend fun create(engineId: String, cwd: String, resume: String? = null): ChatRoute {
        val snapshot = service.create(engineId, cwd, resume)
        val chatId = snapshot.chatId ?: throw AcpError.Other("服务端未返回 chatId")
        reload()
        return ChatRoute(chatId = chatId, title = snapshot.title ?: pathBasename(cwd), engineId = engineId, computerId = computerId)
    }

    fun route(chat: AcpChatSummary): ChatRoute =
        ChatRoute(chatId = chat.chatId, title = chat.displayTitle, engineId = chat.engineId, computerId = computerId)

    private suspend fun <T> attempt(block: suspend () -> T): Result<T> = try {
        Result.success(block())
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        Result.failure(e)
    }
}
