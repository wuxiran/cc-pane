package com.ccpanes.terminal

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.ccpanes.core.APIClient
import com.ccpanes.core.APIError
import com.ccpanes.core.CoreLog
import com.ccpanes.core.MirrorFixture
import com.ccpanes.core.TerminalGeometry
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

private const val LOG = "terminal-session"

/**
 * 单个会话的终端状态机：连 WS（缓冲）→ 取恢复快照 → 去重拼接 → 实时流。
 * 每次 attach 一个新世代，迟到的旧连接/旧快照一律丢弃。
 *
 * 线程：所有方法与状态只在主线程访问（对应 iOS 的 `@MainActor`）；[scope] 必须跑在主线程调度器上
 * （如 `rememberCoroutineScope()`），scope 取消后会话不再重连。
 */
class TerminalSession(
    val sessionId: String,
    private val api: APIClient,
    val canWrite: Boolean,
    private val scope: CoroutineScope,
) {
    sealed interface Phase {
        data object Connecting : Phase
        data object Reconnecting : Phase
        data object Connected : Phase
        data object Suspended : Phase
        data class Exited(val code: Int?) : Phase
        data class Failed(val message: String) : Phase
    }

    var phase: Phase by mutableStateOf(Phase.Connecting)
        private set

    /**
     * 共享 PTY 当前网格（快照几何 + 实时流里随输出下发的 resize；本端 resize 后更新）。
     * 本端终端网格恒等于它——窗格放不下时缩字号（到可读下限为止）/ 滚动，绝不按窗格宽度重新折行。
     */
    var ptyGeometry: TerminalGeometry? by mutableStateOf(null)
        private set

    /**
     * 「适配本机」：把共享 PTY 改成本机窗格网格，窗格尺寸变化时跟随。
     * 电脑端改回尺寸（重新聚焦该会话会按电脑尺寸 resize）即视为收回，自动关闭；
     * 关闭 / 离开时不主动改回。
     */
    val fitsLocal: Boolean get() = fitsLocalState
    private var fitsLocalState by mutableStateOf(false)

    /** 跟随电脑尺寸时网格明显放不满本机窗格（终端视图回报）。 */
    var underfillsPane: Boolean by mutableStateOf(false)
        private set

    /** 跟随电脑尺寸时网格在最小可读字号下仍放不下、要滚动才能看全（终端视图回报）。 */
    var overflowsPane: Boolean by mutableStateOf(false)
        private set

    /** 该不该给出「适配本机」入口：有写权限、已连上、未适配，且明显放不满或放不下。 */
    val suggestsFitLocal: Boolean get() = isInteractive && !fitsLocal && (underfillsPane || overflowsPane)

    /** 终端渲染接收端：reset 清屏，write 写入 VT 文本。由 [TerminalHost] 绑定。 */
    var sink: TerminalSink? = null

    private var socket: TerminalSocket? = null
    private var streamJob: Job? = null
    private var retryJob: Job? = null
    private var generation = 0
    private var backoff = ReconnectBackoff()
    private var resyncToken = 0
    private val sequencer = OutputSequencer()

    /** 本机窗格以舒适字号能容纳的网格（终端视图布局时上报）。 */
    private var localGrid: TerminalGeometry? = null

    /** 最近一次由本端发出的 PTY 尺寸：回声不算电脑端收回。 */
    private var lastSentGrid: TerminalGeometry? = null
    private var localFitJob: Job? = null

    init {
        // 本机新建的会话：按窗格网格创建，默认适配本机（创建网格算本端发出的，不算电脑端收回）
        val grid = if (canWrite) TerminalLaunchFit.launchGrid(sessionId) else null
        if (grid != null) {
            fitsLocalState = true
            lastSentGrid = grid
        }
    }

    val isInteractive: Boolean get() = canWrite && phase == Phase.Connected

    // region Lifecycle

    fun attach() {
        if (phase is Phase.Exited) return
        if (attachMockIfNeeded()) return
        generation += 1
        val gen = generation
        CoreLog.info(LOG, "attach gen=$gen")
        teardown()
        phase = if (backoff.attempt == 0) Phase.Connecting else Phase.Reconnecting
        sequencer.reset()

        // 1) 先连 WS 并缓冲，保证快照与实时流之间没有缺口
        val socket = TerminalSocket(api.terminalSocketRequest(sessionId))
        this.socket = socket
        val events = socket.open()
        streamJob = scope.launch {
            events.collect { event ->
                if (generation != gen) throw CancellationException("stale generation")
                handle(event, gen)
            }
        }

        // 2) 取快照，写入后冲刷缓冲
        resync(gen)
    }

    /**
     * 取快照并与缓冲中的实时帧拼接。desync 时在同一条 WS 上原地重做，不断线重连
     * （整条重连在高频输出下会陷入「desync→重连→desync」循环，期间无法输入/resize）。
     */
    private fun resync(gen: Int) {
        resyncToken += 1
        val token = resyncToken
        sequencer.reset()
        scope.launch {
            fun stale() = generation != gen || resyncToken != token
            try {
                val restored = loadSnapshot()
                if (stale()) return@launch
                CoreLog.info(LOG, "snapshot applied gen=$gen endSeq=${restored.endSeq ?: 0}")
                apply(restored)
                // 不在这里清退避：REST 通 ≠ WS 通（WS 握不上时快照照样成功，会退化成 1s 热循环）
                // WS 可能在快照途中已收到 exit；那时保持 exited
                if (phase !is Phase.Exited) {
                    phase = Phase.Connected
                    // apply() 时还没连上（isInteractive 为假），适配本机要在这里补一次
                    applyLocalFit()
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: APIError) {
                if (stale()) return@launch
                if (e.isNetwork) {
                    scheduleRetry()
                } else {
                    phase = Phase.Failed(e.message ?: "请求失败")
                    teardown()
                }
            } catch (e: Exception) {
                if (stale()) return@launch
                scheduleRetry()
            }
        }
    }

    /** 切后台：断开并停在 [Phase.Suspended]（已退出的会话保持 exited）。 */
    fun suspend() {
        generation += 1
        teardown()
        if (phase is Phase.Exited) return
        phase = Phase.Suspended
    }

    /** 回前台：只有 suspended 才重连。 */
    fun resume() {
        if (phase != Phase.Suspended) return
        backoff.reset()
        attach()
    }

    fun detach() {
        generation += 1
        teardown()
    }

    // endregion

    // region Input

    fun send(text: String) {
        if (!isInteractive) return
        socket?.sendInput(text)
    }

    /** 把共享 PTY 改成指定网格（会影响电脑端同一会话的排版）。只读 / 未连上时忽略。 */
    fun resizePty(cols: Int, rows: Int) {
        if (!isInteractive || cols < 2 || rows < 1) return
        CoreLog.info(LOG, "resize pty to ${cols}x$rows")
        val grid = TerminalGeometry(cols = cols, rows = rows)
        socket?.sendResize(cols = cols, rows = rows)
        lastSentGrid = grid
        if (grid != ptyGeometry) {
            ptyGeometry = grid
            sink?.resize(grid)
        }
    }

    /** 打开 / 关闭「适配本机」。关闭不改回 PTY（电脑端重新聚焦时自会按它的尺寸 resize）。 */
    fun setFitsLocal(on: Boolean) {
        fitsLocalState = on && canWrite
        localFitJob?.cancel()
        if (fitsLocal) applyLocalFit()
    }

    /** 终端网格在最小字号下是否仍放不下窗格（布局变化时回报）。 */
    fun paneOverflowChanged(overflows: Boolean) {
        if (overflowsPane != overflows) overflowsPane = overflows
    }

    /** 终端网格是否明显放不满窗格（布局变化时回报）。 */
    fun paneUnderfillChanged(underfills: Boolean) {
        if (underfillsPane != underfills) underfillsPane = underfills
    }

    /** 本机窗格网格变化（旋转 / 分栏 / 键盘）。适配本机时去抖后跟随。 */
    fun localGridChanged(grid: TerminalGeometry) {
        if (grid == localGrid) return
        localGrid = grid
        if (!fitsLocal) return
        localFitJob?.cancel()
        localFitJob = scope.launch {
            delay(250.milliseconds)
            applyLocalFit()
        }
    }

    private fun applyLocalFit() {
        val grid = localGrid
        if (!fitsLocal || !isInteractive || grid == null) return
        TerminalLaunchFit.consume(sessionId)
        if (grid == ptyGeometry) {
            lastSentGrid = grid
            return
        }
        resizePty(cols = grid.cols, rows = grid.rows)
    }

    /** 服务端告知的 PTY 网格（快照末尾 / 实时流）。与本端发出的不一致 = 电脑端收回了尺寸。 */
    private fun adoptRemoteGeometry(geometry: TerminalGeometry, sinkAlreadyApplied: Boolean = false) {
        if (fitsLocal && geometry != lastSentGrid && geometry != localGrid) {
            CoreLog.info(LOG, "pty resized elsewhere to ${geometry.cols}x${geometry.rows}: stop fitting local")
            fitsLocalState = false
            localFitJob?.cancel()
        }
        val changed = geometry != ptyGeometry
        ptyGeometry = geometry
        if (changed && !sinkAlreadyApplied) sink?.resize(geometry)
    }

    // endregion

    // region Internals

    private class Restored(val plan: TerminalReplayPlan.Input, val endSeq: Long?)

    private suspend fun loadSnapshot(): Restored {
        try {
            val r = api.recoverySnapshot(sessionId) ?: return Restored(TerminalReplayPlan.Input(delta = ""), endSeq = null)
            return Restored(
                TerminalReplayPlan.Input(
                    photo = r.checkpoint?.snapshotAnsi,
                    photoGeometry = r.photoGeometry,
                    delta = r.delta,
                    deltaGeometry = r.geometry,
                    deltaResizes = r.deltaResizes ?: emptyList(),
                ),
                endSeq = r.endSeq,
            )
        } catch (e: APIError.Http) {
            // 旧服务端无 /recovery-snapshot：回落 /snapshot（无序号）
            if (e.code != 404) throw e
            val legacy = api.replaySnapshot(sessionId)
            return Restored(TerminalReplayPlan.Input(delta = legacy?.data ?: ""), endSeq = null)
        }
    }

    private fun apply(restored: Restored) {
        val plan = restored.plan
        // 旧服务端不带尺寸：沿用已知网格（无则回落按窗格自适应）
        val initial = TerminalReplayPlan.initialGeometry(plan) ?: ptyGeometry
        ptyGeometry = initial
        sink?.reset(initial)
        for (step in TerminalReplayPlan.steps(plan)) {
            when (step) {
                is TerminalReplayStep.Resize -> sink?.resize(step.geometry)
                is TerminalReplayStep.Write -> sink?.write(step.text)
            }
        }
        TerminalReplayPlan.finalGeometry(plan)?.let { adoptRemoteGeometry(it, sinkAlreadyApplied = true) }
        val backlog = sequencer.snapshotApplied(restored.endSeq)
        if (backlog.isNotEmpty()) sink?.write(backlog)
        applyLocalFit()
    }

    private fun handle(event: TerminalEvent, gen: Int) {
        when (event) {
            TerminalEvent.Opened -> backoff.reset() // WS 握手成功才算连上
            is TerminalEvent.Output -> {
                backoff.reset()
                // 快照前缓冲的帧不换网格：快照末尾网格已含这些 resize
                if (event.geometry != null && sequencer.snapshotEnd != null) adoptRemoteGeometry(event.geometry)
                val text = sequencer.accept(OutputSequencer.OutputFrame(event.data, event.endSeq))
                if (!text.isNullOrEmpty()) sink?.write(text)
            }
            is TerminalEvent.Exit -> {
                // 不推进世代：快照若尚在途中仍应写入，让用户看到退出前的画面
                phase = Phase.Exited(event.code)
                socket?.close()
                socket = null
            }
            TerminalEvent.Desync -> {
                CoreLog.info(LOG, "desync gen=$gen: resync in place")
                resync(gen)
            }
            TerminalEvent.Closed -> if (generation == gen) scheduleRetry()
        }
    }

    private fun scheduleRetry() {
        if (phase is Phase.Exited) return
        generation += 1
        val gen = generation
        // 可能正是从 streamJob 里调过来的：先登记重试任务，再拆旧连接（teardown 会取消当前协程）
        val seconds = backoff.next()
        phase = Phase.Reconnecting
        val retry = scope.launch {
            delay(seconds.seconds)
            if (generation != gen) return@launch
            retryJob = null
            attach()
        }
        teardown()
        retryJob = retry
    }

    private fun teardown() {
        if (socket != null) CoreLog.info(LOG, "teardown closes socket")
        streamJob?.cancel()
        streamJob = null
        retryJob?.cancel()
        retryJob = null
        socket?.close()
        socket = null
    }

    // endregion

    // region Mock

    /** 调试：[TerminalDebug.mockMirror] 时样例布局里的会话不连 WS，直接把样例输出写进终端（离线截图 / UI 调试）。 */
    private fun attachMockIfNeeded(): Boolean {
        if (!TerminalDebug.mockMirror) return false
        // mockTermCols：模拟电脑端 N 列的宽 PTY（含窗口内 resize），验证镜像不折行 / 不错位
        val wide = TerminalDebug.mockTermCols
        val plan = if (wide >= 20) TerminalWideFixture.wideTerminalReplay(sessionId, cols = wide) else null
        if (plan != null) {
            apply(Restored(plan, endSeq = null))
            phase = Phase.Connected
            // mockTermResizeAfterSeconds：S 秒后模拟电脑端把 PTY 改成 60% 宽（尺寸随输出下发）
            val after = TerminalDebug.mockTermResizeAfterSeconds
            if (after > 0) {
                val target = TerminalGeometry(cols = maxOf(20, wide * 6 / 10), rows = TerminalWideFixture.wideRows)
                scope.launch {
                    delay(after.seconds)
                    adoptRemoteGeometry(target)
                    sink?.write(TerminalWideFixture.wideRedraw(target.cols))
                }
            }
            return true
        }
        val lines = MirrorFixture.terminalScreen(sessionId) ?: return false
        val geometry = TerminalGeometry(cols = 64, rows = 30)
        ptyGeometry = geometry
        sink?.reset(geometry)
        sink?.write(lines.joinToString("\r\n"))
        phase = Phase.Connected
        return true
    }

    // endregion
}

/** 终端渲染端抽象（[TerminalHostState] 实现；测试可替换）。只在主线程调用。 */
interface TerminalSink {
    fun reset(geometry: TerminalGeometry?)

    /** 换网格（必须同步生效：紧随其后的 write 按新网格解析）。 */
    fun resize(geometry: TerminalGeometry)

    fun write(text: String)
}

/**
 * 终端重连退避：1、2、4…封顶 30s。只有 WS 真正连上（握手完成 / 收到首帧）才清零——
 * 快照（REST）成功不算，否则「REST 通、WS 不通」时每次都从 1s 起跳，形成热循环。
 */
class ReconnectBackoff {
    var attempt = 0
        private set

    /** 本次重试前要等的秒数，并推进计数。 */
    fun next(): Int {
        val seconds = minOf(30, 1 shl minOf(attempt, 5))
        attempt += 1
        return seconds
    }

    fun reset() {
        attempt = 0
    }
}
