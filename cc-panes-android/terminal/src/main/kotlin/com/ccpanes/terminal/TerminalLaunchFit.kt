package com.ccpanes.terminal

import com.ccpanes.core.TerminalGeometry

/**
 * 本机发起创建的会话：建会话时直接用窗格网格，并默认开启「适配本机尺寸」。
 *
 * 新会话还没有窗格（终端页要等会话建好才打开），所以网格取「最近一次内嵌终端窗格上报的
 * 舒适网格」，没有就按窗口尺寸估算。估得不准也无妨：适配本机默认开启，首次布局后自会改成窗格的准确网格。
 *
 * iOS 上只有 iPad 工作台用它；Android 目前只有手机形态，登记（[register]）由 `:app` 自行决定是否使用。
 * 只在主线程访问。
 */
object TerminalLaunchFit {
    /** 最近一次内嵌（[TerminalKeyBarPlacement.Inline]）终端窗格上报的本机网格。 */
    var lastPaneGrid: TerminalGeometry? = null
        private set

    /** sessionId → 创建时用的网格（适配本机的起点，避免把自己的创建尺寸误判成电脑端收回）。 */
    private val pending = mutableMapOf<String, TerminalGeometry>()

    fun notePaneGrid(grid: TerminalGeometry) {
        lastPaneGrid = grid
    }

    /** 新会话的创建网格：已知窗格网格优先，否则按窗口尺寸估算。 */
    fun launchGrid(window: PaneSize, cell: PaneSize): TerminalGeometry =
        lastPaneGrid ?: estimate(window = window, cell = cell)

    /** 按窗口估算单格终端区：宽窗口扣掉侧栏，高度扣掉标签栏 / 导航栏 / 按键栏，再扣终端内边距（单位 dp）。 */
    fun estimate(window: PaneSize, cell: PaneSize, padding: PaneInsets = TerminalPadding.current): TerminalGeometry {
        val sidebar = if (window.width >= 900) 300.0 else 0.0
        val pane = PaneRect(0.0, 0.0, maxOf(0.0, window.width - sidebar), maxOf(0.0, window.height - 200))
        return TerminalPadding.grid(TerminalPadding.content(pane, padding).size, cell)
    }

    fun register(sessionId: String, grid: TerminalGeometry) {
        pending[sessionId] = grid
    }

    /** 只看不取：Compose 可能多次构造同一会话的初始值，由会话真正开启适配后 [consume]。 */
    fun launchGrid(sessionId: String): TerminalGeometry? = pending[sessionId]

    fun consume(sessionId: String) {
        pending.remove(sessionId)
    }
}
