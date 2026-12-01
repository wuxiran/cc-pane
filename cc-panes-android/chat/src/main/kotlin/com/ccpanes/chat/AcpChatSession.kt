package com.ccpanes.chat

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ccpanes.core.APIError
import com.ccpanes.core.AcpChatPhase
import com.ccpanes.core.AcpEngineInfo
import com.ccpanes.core.CoreLog
import java.util.UUID
import kotlin.coroutines.cancellation.CancellationException
import kotlin.time.Duration
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonElement

/**
 * 单个对话的连接状态机：取快照 → 连 WS（afterSeq 续传）→ 帧缓冲 16ms 合批进 reducer。
 * 每次 attach 一个新世代，迟到的旧连接帧一律丢弃；断线指数退避重连，带最后 seq 续传。
 *
 * 所有方法都在 [scope] 的调度器上调用（App 里是主线程）；可观察属性是 Compose 快照状态。
 *
 * @param scope 连接 / 重试 / 合批任务的作用域，取消即全部停止。
 */
class AcpChatSession(
    val chatId: String,
    private val service: AcpService,
    canWrite: Boolean,
    private val scope: CoroutineScope,
    private val flushInterval: Duration = 16.milliseconds,
    private val handoffs: ChatHandoffStore = ChatHandoffStore.shared,
) {
    sealed interface Link {
        data object Connecting : Link
        data object Live : Link
        data object Reconnecting : Link
        data object Suspended : Link
        data object HostUnavailable : Link
        data class Failed(val message: String) : Link
    }

    var state by mutableStateOf(AcpChatState())
        private set
    var link: Link by mutableStateOf(Link.Connecting)
        private set

    /** 写操作被服务端 403 拒绝过（远程只读）。 */
    var readOnly by mutableStateOf(!canWrite)
        private set
    var actionError: String? by mutableStateOf(null)
        private set

    /** 服务端明确回 404：电脑端没有这个 chatId 的活会话（还没开始 / 已回收）。界面据此区分文案。 */
    var chatNotFound by mutableStateOf(false)
        private set
    var busy by mutableStateOf(false)
        private set

    /** 换引擎进行中（等电脑端拉起新引擎）。 */
    var switchingEngine by mutableStateOf(false)
        private set

    /** 由换引擎开出来、交接摘要还没随消息发出的对话（下一条消息带上它）。 */
    var pendingHandoff: PendingHandoff? by mutableStateOf(handoffs.pending(chatId))
        private set

    private var streamJob: Job? = null
    private var retryJob: Job? = null
    private var flushJob: Job? = null
    private val pending = mutableListOf<AcpFrame>()
    private var generation = 0
    private var retryAttempt = 0

    val isGenerating: Boolean get() = state.phase == AcpChatPhase.Generating
    val canSend: Boolean get() = sendBlockedReason == null

    /** 现在不能发送的原因（null = 可以发）。发送按钮被绕过（快捷键 / 状态刚变）时用它给出提示。 */
    val sendBlockedReason: String?
        get() = when {
            readOnly -> "远程只读：不能发送消息"
            state.phase.isTerminal -> "会话已结束，不能再发送"
            state.phase == AcpChatPhase.Starting -> "agent 还在启动，稍后再发"
            link != Link.Live -> "对话尚未连上电脑，稍后再发"
            else -> null
        }

    /** 一次发送的结果：只有 [Sent] 时调用方才清空草稿 / 附件。 */
    sealed interface SendOutcome {
        data object Sent : SendOutcome

        /** 没有发出（不满足发送条件 / 内容为空），气泡也没插入。 */
        data class Blocked(val reason: String) : SendOutcome

        /** 已插入本地气泡但 POST 失败；气泡已标失败。 */
        data class Failed(val reason: String) : SendOutcome

        val succeeded: Boolean get() = this == Sent
    }

    // region Lifecycle

    fun attach() {
        generation += 1
        val gen = generation
        teardown()
        link = if (retryAttempt == 0) Link.Connecting else Link.Reconnecting
        val afterSeq = state.lastSeq
        streamJob = scope.launch {
            if (afterSeq == 0) {
                val detail = try {
                    service.detail(chatId)
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    null
                }
                if (generation != gen) return@launch
                if (detail != null && state.snapshot == null) mutate { it.snapshot = detail.snapshot }
            }
            service.openStream(chatId, afterSeq).collect { frame ->
                if (generation == gen) receive(frame, gen)
            }
            // 流未带 Closed 就结束（被取消以外）：同样按断线处理
            if (generation == gen && isActive) receive(AcpFrame.Closed(null), gen)
        }
    }

    fun suspend() {
        generation += 1
        teardown()
        flushNow()
        link = Link.Suspended
    }

    fun resume() {
        if (link != Link.Suspended) return
        retryAttempt = 0
        attach()
    }

    /** 手动重连（「对话还没开始」页的「重新连接」：电脑端开始对话后再连一次）。 */
    fun reconnect() {
        chatNotFound = false
        retryAttempt = 0
        attach()
    }

    fun detach() {
        generation += 1
        teardown()
        flushJob?.cancel()
        flushJob = null
    }

    // endregion

    // region Frames

    private fun receive(frame: AcpFrame, gen: Int) {
        when (frame) {
            is AcpFrame.Closed -> {
                val status = frame.status
                pending += frame
                flushNow()
                if (status == 503) link = Link.HostUnavailable
                if (status == 403) readOnly = true
                if (status == 401) link = Link.Failed(APIError.TokenRejected().message.orEmpty())
                // 404 = 电脑端已没有这个对话的事件环（app 重启 / 已回收）：重连永远不会成功，停在可读的失败态。
                if (status == 404) {
                    generation += 1
                    teardown()
                    chatNotFound = true
                    link = Link.Failed("对话已不存在（电脑端可能已重启）")
                    return
                }
                scheduleRetry(slow = status == 503 || status == 401)
            }
            is AcpFrame.Synchronized -> {
                pending += frame
                flushNow()
                link = Link.Live
                retryAttempt = 0
            }
            else -> {
                pending += frame
                scheduleFlush()
            }
        }
    }

    /** 合批：流式 chunk 每帧都触发界面重组就是渲染风暴，攒 16ms 一次性进 reducer。 */
    private fun scheduleFlush() {
        if (flushJob != null) return
        flushJob = scope.launch {
            delay(flushInterval)
            flushJob = null
            flushNow()
        }
    }

    fun flushNow() {
        flushJob?.cancel()
        flushJob = null
        if (pending.isEmpty()) return
        val next = state.copy()
        for (frame in pending) next.apply(frame)
        pending.clear()
        state = next
    }

    /** 联调：模拟 WS 断线（与真实断线同一条重连 + afterSeq 续传路径）。 */
    fun debugSimulateDrop() {
        if (link != Link.Live) return
        CoreLog.info(TAG, "debug: simulate drop at lastSeq=${state.lastSeq}")
        receive(AcpFrame.Closed(null), generation)
    }

    private fun scheduleRetry(slow: Boolean) {
        generation += 1
        val gen = generation
        teardown()
        val wait = if (slow) 10 else minOf(30, 1 shl minOf(retryAttempt, 5))
        retryAttempt += 1
        if (link !is Link.Failed && link != Link.HostUnavailable) link = Link.Reconnecting
        CoreLog.info(TAG, "retry in ${wait}s afterSeq=${state.lastSeq}")
        retryJob = scope.launch {
            delay(wait.seconds)
            if (generation == gen) attach()
        }
    }

    private fun teardown() {
        // 先摘引用再取消：teardown 可能就在 streamJob 自己的协程里被调到
        val stream = streamJob
        val retry = retryJob
        streamJob = null
        retryJob = null
        stream?.cancel()
        retry?.cancel()
    }

    private inline fun mutate(block: (AcpChatState) -> Unit) {
        val next = state.copy()
        block(next)
        state = next
    }

    // endregion

    // region Actions

    suspend fun send(text: String, images: List<PromptImage> = emptyList()): SendOutcome {
        val trimmed = text.trim()
        if (trimmed.isEmpty() && images.isEmpty()) return SendOutcome.Blocked("没有要发送的内容")
        sendBlockedReason?.let { return SendOutcome.Blocked(it) }
        flushNow()
        val promptId = "android-${UUID.randomUUID().toString().lowercase()}"
        mutate { it.addLocalUser(trimmed, promptId, images.map(PromptImage::chatImage)) }
        val context = pendingHandoff?.context
        val error = performCapturing {
            if (context != null) {
                service.prompt(chatId, trimmed, images, promptId, context)
            } else {
                service.prompt(chatId, trimmed, images, promptId)
            }
        }
        if (error == null) {
            if (pendingHandoff != null) dismissHandoff()
            return SendOutcome.Sent
        }
        mutate { it.markPromptFailed(promptId, error) }
        return SendOutcome.Failed(error)
    }

    /** 附件入口是否可用（引擎 promptCapabilities.image / 只读 / 会话状态）。 */
    fun attachmentAvailability(engineLabel: String): ChatAttachmentAvailability =
        ChatAttachmentAvailability.evaluate(state.snapshot, readOnly, engineLabel)

    suspend fun cancelTurn() = perform { service.cancel(chatId) }

    suspend fun setMode(id: String) = perform { service.setMode(chatId, id) }

    suspend fun setModel(id: String) = perform { service.setModel(chatId, id) }

    suspend fun setConfigOption(configId: String, value: String) =
        perform { service.setConfigOption(chatId, configId, value) }

    suspend fun stop() = perform { service.stop(chatId) }

    suspend fun respondPermission(key: String, optionId: String?) {
        val card = state.pendingPermissions.firstOrNull { it.requestKey == key } ?: return
        if (card.responding) return
        mutate { s -> s.updatePermission(key) { it.copy(responding = true, error = null) } }
        val error = performCapturing { service.respondPermission(chatId, key, optionId) }
        // 成功才出队；失败保留原卡供重试（与桌面同）。permission_resolved 也会移除，幂等。
        flushNow()
        mutate { s ->
            if (error != null) s.updatePermission(key) { it.copy(responding = false, error = error) }
            else s.resolvePermission(key)
        }
    }

    suspend fun respondQuestion(key: String, response: JsonElement) {
        val card = state.pendingQuestions.firstOrNull { it.requestKey == key } ?: return
        if (card.responding) return
        mutate { s -> s.updateQuestion(key) { it.copy(responding = true) } }
        val error = performCapturing { service.respondElicitation(chatId, key, response) }
        flushNow()
        mutate { s ->
            if (error != null) s.updateQuestion(key) { it.copy(responding = false, error = error) }
            else s.resolveQuestion(key)
        }
    }

    fun clearActionError() {
        actionError = null
    }

    // endregion

    // region 换引擎（上下文交接）

    suspend fun engines(): List<AcpEngineInfo> = service.engines()

    /** 同桌面 `canSwitchEngine`：就绪、没在生成、没有待处理审批 / 提问、非只读；Bot 对话不切。 */
    val canSwitchEngine: Boolean
        get() = !readOnly && link == Link.Live && state.phase == AcpChatPhase.Ready && !busy && !switchingEngine &&
            state.pendingPermissions.isEmpty() && state.pendingQuestions.isEmpty() && ChatHandoff.supports(chatId)

    /**
     * 换到 `target` 继续：电脑端同目录新开目标引擎对话并回交接摘要；摘要记进 [ChatHandoffStore]，
     * 等用户在新对话里发下一条消息时挂在前面。原对话保持不动。返回新对话（失败时 null，原因进 actionError）。
     */
    suspend fun switchEngine(target: AcpEngineInfo, sourceTitle: String): ChatHandoffResult? {
        val current = state.snapshot?.engineId ?: ""
        if (!canSwitchEngine || target.id == current) return null
        switchingEngine = true
        try {
            flushNow()
            val items = ChatHandoff.transcriptItems(state.items)
            val result = service.handoff(chatId, target.id, items, dryRun = false)
            val next = result.chatId
            if (next == null) {
                actionError = "电脑端没有返回新对话"
                return null
            }
            handoffs.set(
                PendingHandoff(
                    context = result.context, fromLabel = result.fromLabel, toLabel = result.toLabel,
                    sourceChatId = chatId, sourceEngineId = current, sourceTitle = sourceTitle,
                    createdAt = System.currentTimeMillis(),
                ),
                next,
            )
            return result
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            actionError = describe(e)
            return null
        } finally {
            switchingEngine = false
        }
    }

    /** 不再携带交接摘要（横幅上关掉 / 已随消息发出）。 */
    fun dismissHandoff() {
        handoffs.clear(chatId)
        pendingHandoff = null
    }

    private suspend fun perform(body: suspend () -> Unit) {
        performCapturing(body)?.let { actionError = it }
    }

    /** 执行写操作；403 → 切只读；返回错误文案（null = 成功）。 */
    private suspend fun performCapturing(body: suspend () -> Unit): String? {
        busy = true
        try {
            body()
            return null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            return describe(e)
        } finally {
            busy = false
        }
    }

    /** 错误 → 文案；顺带把 403 / 503 记进状态。 */
    private fun describe(error: Exception): String {
        if (error is AcpError.ReadOnly) readOnly = true
        if (error is AcpError.HostUnavailable) link = Link.HostUnavailable
        return error.message?.takeIf { it.isNotEmpty() } ?: error.javaClass.simpleName
    }

    // endregion

    private companion object {
        const val TAG = "acp-session"
    }
}
