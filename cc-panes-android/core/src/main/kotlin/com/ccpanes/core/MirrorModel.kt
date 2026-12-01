package com.ccpanes.core

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.time.Instant
import kotlin.coroutines.cancellation.CancellationException
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** 对话活列表来源（`/api/acp/chats`）。`:chat` 的 AcpService 实现它，镜像据此给 agent-chat 卡标状态。 */
fun interface ChatListSource {
    suspend fun chats(): List<AcpChatSummary>
}

/**
 * 「终端」tab：5s 轮询 layout-snapshot（新旧 profileId 择新）+ /api/sessions + /api/acp/chats，合成电脑布局镜像
 * （桌面布局里的 agent-chat 标签按 chatId join 活对话列表）。
 * 同时承担手机端启动/关闭会话（启动记录进「手机远程会话」组）。
 *
 * 状态是 Compose 快照状态；挂起函数请在主调度器上调用（对应 iOS 的 `@MainActor`），网络本身不阻塞线程。
 *
 * @param scope 模型自己起的任务（[startPolling] / [requestPreview]）所在的作用域。
 * @param chatService 与「对话」tab 同一个服务；null = 不 join 对话状态（卡片标「状态未知」）。
 * @param mock 调试：用内置样例布局（[MirrorFixture]，无电脑 / 截图用），不访问镜像接口。
 */
class MirrorModel(
    private val scope: CoroutineScope,
    private val api: APIClient,
    private val chatService: ChatListSource? = null,
    private val mock: Boolean = false,
    private val now: () -> Instant = Instant::now,
) {
    var state by mutableStateOf(MirrorState())
        private set
    var loaded by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
        private set

    private val previewMap = mutableStateMapOf<String, String>()

    /** sessionId → 最近一段有意义的输出（降噪后，见 [meaningfulPreview]）。卡片可见时按需刷新（节流）。 */
    val previews: Map<String, String> get() = previewMap

    /** 每轮轮询 +1：可见卡片据此触发预览刷新。 */
    var tick by mutableIntStateOf(0)
        private set

    /** 最近一轮拉取是否失败（连接健康度信号；已有画面时 [error] 不会被置上）。 */
    var lastRefreshFailed by mutableStateOf(false)
        private set

    /** 最近一轮拉取的结果（区分网络错与其他失败，ConnectionHub 据此降级）。 */
    var lastOutcome by mutableStateOf(RefreshOutcome.Skipped)
        private set

    private val localLaunches = mutableMapOf<String, LocalLaunch>()
    private val names = mutableMapOf<String, LaunchRecord>()
    private val previewFetchedAt = mutableMapOf<String, Instant>()

    /** 已查过 launch-history 的孤儿 id（查不到名字也不再反复拉）。 */
    private val namesLookedUp = mutableSetOf<String>()

    /** 页面存活期间轮询；协程取消即停。 */
    suspend fun poll() {
        while (true) {
            refresh()
            delay(MirrorConfig.pollInterval)
        }
    }

    /** 在模型的作用域里轮询；返回的 Job 取消即停。 */
    fun startPolling(): Job = scope.launch { poll() }

    suspend fun refresh() {
        try {
            if (mock) {
                state = buildMirrorState(
                    MirrorFixture.snapshot(now()), MirrorFixture.sessions(now()), localLaunches.toMap(), names.toMap(),
                    MirrorFixture.chats(now()), now(),
                )
                loaded = true
                lastOutcome = RefreshOutcome.Ok
                return
            }
            val (snapshot, sessions, chats) = coroutineScope {
                val snapshot = async { fetchCurrentSnapshot() }
                val sessions = async { capture { api.sessions() } }
                // 对话列表失败（旧版无 /api/acp、电脑端未运行）不影响终端镜像：对话卡标「状态未知」
                val chats = async { capture { chatService?.chats() } }
                Triple(snapshot.await(), sessions.await(), chats.await())
            }
            snapshot.fold(
                onSuccess = { value ->
                    state = buildMirrorState(
                        value, sessions.getOrNull().orEmpty(), localLaunches.toMap(), names.toMap(),
                        chats.getOrNull(), now(),
                    )
                    error = null
                    lastRefreshFailed = false
                    lastOutcome = RefreshOutcome.Ok
                },
                onFailure = { failure ->
                    lastRefreshFailed = true
                    lastOutcome = RefreshOutcome.of(failure)
                    // 已有数据时保留旧画面，只在首次加载失败时显示错误（同 Flutter）
                    if (!loaded || state.isEmpty) error = failure.message ?: failure.toString()
                },
            )
            loaded = true
            refreshNamesIfNeeded()
        } finally {
            tick += 1
        }
    }

    /** 卡片可见时调用：取最近输出、降噪后作预览；同一会话 15s 内不重复拉。 */
    suspend fun loadPreview(sessionId: String) {
        val stamp = now()
        previewFetchedAt[sessionId]?.let { last ->
            if (stamp.toEpochMilli() - last.toEpochMilli() < PREVIEW_THROTTLE.inWholeMilliseconds) return
        }
        previewFetchedAt[sessionId] = stamp
        val lines = if (mock) {
            MirrorFixture.output(sessionId)
        } else {
            capture { api.sessionOutput(sessionId, lines = 24) }.getOrNull() ?: return
        }
        val preview = meaningfulPreview(lines)
        if (preview == null) previewMap.remove(sessionId) else previewMap[sessionId] = preview
    }

    /** [loadPreview] 的非挂起入口（卡片进入可见区时调）。 */
    fun requestPreview(sessionId: String): Job = scope.launch { loadPreview(sessionId) }

    /**
     * 手机在工作空间 / 项目里启动会话；成功返回 sessionId。
     * 默认按手机竖屏的大致网格创建（终端页可「适配本机尺寸」）。
     */
    suspend fun launch(
        request: LaunchRequest,
        tool: CliTool,
        resumeId: String? = null,
        grid: TerminalGeometry = TerminalGeometry(cols = 60, rows = 40),
    ): String {
        val id = api.createSession(
            projectPath = request.cwd, workspaceName = request.workspaceName, workspacePath = request.workspacePath,
            cliTool = tool, resumeId = resumeId, cols = grid.cols, rows = grid.rows,
        )
        localLaunches[id] = LocalLaunch(
            sessionId = id, projectPath = request.cwd, workspaceName = request.workspaceName,
            cliTool = tool.rawValue.takeIf { tool != CliTool.None }, title = request.title,
        )
        refresh()
        return id
    }

    suspend fun kill(sessionId: String) {
        try {
            api.killSession(sessionId)
            refresh()
        } finally {
            localLaunches.remove(sessionId)
        }
    }

    private suspend fun fetchCurrentSnapshot(): Result<LayoutSnapshot?> = coroutineScope {
        val scoped = async { capture { api.layoutSnapshot(scopedLayoutProfileId) } }
        val legacy = async { capture { api.layoutSnapshot(legacyLayoutProfileId) } }
        pickCurrentSnapshot(scoped.await(), legacy.await())
    }

    /** 孤儿会话用 launch-history 起名；只有出现未知孤儿时才拉。 */
    private suspend fun refreshNamesIfNeeded() {
        val orphanIds = state.groups.firstOrNull { it.kind == MirrorGroupKind.Orphan }?.cards?.map { it.sessionId }.orEmpty()
        val unknown = orphanIds.filter { it !in namesLookedUp }
        if (unknown.isEmpty()) return
        val records = capture { api.launchHistory(limit = 300) }.getOrNull() ?: return
        namesLookedUp += unknown
        for (record in records) {
            val pty = record.ptySessionId ?: continue
            names.putIfAbsent(pty, record)
        }
        // 立即用新名字重算一次，避免等下一轮轮询
        if (unknown.any { it in names }) refresh()
    }

    private companion object {
        val PREVIEW_THROTTLE = 15.seconds
    }
}

/** `runCatching` 的协程版：取消照常向上抛，其余异常装进 Result。 */
internal suspend fun <T> capture(body: suspend () -> T): Result<T> =
    try {
        Result.success(body())
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        Result.failure(e)
    }
