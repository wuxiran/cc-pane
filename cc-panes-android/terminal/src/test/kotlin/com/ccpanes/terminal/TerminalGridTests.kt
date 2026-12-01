package com.ccpanes.terminal

import com.ccpanes.core.APIClient
import com.ccpanes.core.TerminalDeltaResize
import com.ccpanes.core.TerminalGeometry
import kotlin.math.ceil
import org.junit.After
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import okhttp3.HttpUrl.Companion.toHttpUrl

/**
 * 镜像终端的网格必须与 PTY 一致：回放顺序、尺寸下发、终端视图的布局。
 *
 * iOS 版有一组用例直接量 `TerminalContainer`（UIView）的布局；Android 的布局算式抽成了纯函数
 * [TerminalPaneLayout]，这里用一个与 Android 画笔同形状的格子函数（宽不取整、高向上取整到像素）来测它。
 */
class TerminalGridTests {
    private val scope = CoroutineScope(Dispatchers.Unconfined)

    @After
    fun tearDown() = scope.cancel()

    private fun g(cols: Int, rows: Int) = TerminalGeometry(cols = cols, rows = rows)

    /** 与 `AndroidCellMetrics` 同形状：宽 = 字号 × 0.6（浮点），高 = ceil(字号 × 1.17)，单位像素。 */
    private val pixelCell: CellMeasure = { size, scale -> PaneSize(size * scale * 0.6, ceil(size * scale * 1.17)) }

    private fun layout(width: Double, height: Double, grid: TerminalGeometry?, scale: Double = 2.0): TerminalPaneLayout {
        val inner = TerminalPadding.content(PaneRect(0.0, 0.0, width, height), TerminalPadding.current * scale)
        return TerminalPaneLayout.compute(inner.size, grid, scale, pixelCell)
    }

    @Test
    fun testDeltaIsSplitAtResizeOffsets() {
        val input = TerminalReplayPlan.Input(
            photo = "P", photoGeometry = g(80, 24),
            delta = "ab中cd", deltaGeometry = g(100, 30),
            deltaResizes = listOf(
                TerminalDeltaResize(offset = 3, cols = 120, rows = 30),
                TerminalDeltaResize(offset = 99, cols = 150, rows = 40),
            ),
        )
        assertEquals(g(80, 24), TerminalReplayPlan.initialGeometry(input))
        assertEquals(
            listOf(
                TerminalReplayStep.Write("P"), TerminalReplayStep.Resize(g(100, 30)), TerminalReplayStep.Write("ab中"),
                TerminalReplayStep.Resize(g(120, 30)), TerminalReplayStep.Write("cd"), TerminalReplayStep.Resize(g(150, 40)),
            ),
            TerminalReplayPlan.steps(input),
        )
        assertEquals(g(150, 40), TerminalReplayPlan.finalGeometry(input))
    }

    @Test
    fun testDeltaWithoutResizesWritesAtStartGeometry() {
        val input = TerminalReplayPlan.Input(delta = "xyz", deltaGeometry = g(200, 50))
        assertEquals(g(200, 50), TerminalReplayPlan.initialGeometry(input))
        assertEquals(listOf<TerminalReplayStep>(TerminalReplayStep.Write("xyz")), TerminalReplayPlan.steps(input))
        assertEquals(g(200, 50), TerminalReplayPlan.finalGeometry(input))
    }

    @Test
    fun testOutputFrameCarriesGeometry() {
        val frame = """{"type":"output","data":"x","endSeq":7,"geometry":{"cols":200,"rows":50}}"""
        assertEquals(TerminalEvent.Output("x", endSeq = 7, geometry = g(200, 50)), TerminalSocket.parse(frame))
        assertEquals(TerminalEvent.Output("y", endSeq = null, geometry = null), TerminalSocket.parse("""{"type":"output","data":"y"}"""))
    }

    /** 其余帧类型与坏帧（iOS 无对应用例，Android 补充）。 */
    @Test
    fun testOtherFramesParse() {
        assertEquals(TerminalEvent.Exit(3), TerminalSocket.parse("""{"type":"exit","exitCode":3}"""))
        assertEquals(TerminalEvent.Exit(null), TerminalSocket.parse("""{"type":"exit"}"""))
        assertEquals(TerminalEvent.Exit(null), TerminalSocket.parse("""{"type":"sessionKilled"}"""))
        assertEquals(TerminalEvent.Desync, TerminalSocket.parse("""{"type":"desync"}"""))
        assertNull(TerminalSocket.parse("""{"type":"pong"}"""))
        assertNull(TerminalSocket.parse("not json"))
        // 网格不合法（列 < 2）当作没带
        assertEquals(
            TerminalEvent.Output("z", endSeq = 1, geometry = null),
            TerminalSocket.parse("""{"type":"output","data":"z","endSeq":1,"geometry":{"cols":1,"rows":0}}"""),
        )
    }

    @Test
    fun testFittingFontShrinksToMinimumThenStops() {
        val cell: CellMeasure = { size, _ -> PaneSize(size * 0.6, size * 1.2) }
        // 100 列 × 0.6 × 10 = 600 ≤ 600
        assertEquals(10.0, TerminalCellMetrics.fittingFontSize(100, 10, PaneSize(600.0, 1000.0), maxSize = 15.0, minSize = 5.0, scale = 2.0, cell = cell))
        // 放不下 → 最小字号（交给 viewport 滚动）
        assertEquals(5.0, TerminalCellMetrics.fittingFontSize(1000, 10, PaneSize(600.0, 1000.0), maxSize = 15.0, minSize = 5.0, scale = 2.0, cell = cell))
    }

    /** 窗格比 PTY 网格大：放大到能完整放下的最大字号，但不超过上限。 */
    @Test
    fun testFittingFontGrowsUpToMaximum() {
        val cell: CellMeasure = { size, _ -> PaneSize(size * 0.6, size * 1.2) }
        // 60 列 × 0.6 × 20 = 720 ≤ 720；行 20 × 1.2 × 20 = 480 ≤ 1000
        assertEquals(20.0, TerminalCellMetrics.fittingFontSize(60, 20, PaneSize(720.0, 1000.0), maxSize = 22.0, minSize = 6.0, scale = 2.0, cell = cell))
        // 窗格极大 → 封顶 22
        assertEquals(22.0, TerminalCellMetrics.fittingFontSize(40, 10, PaneSize(4000.0, 4000.0), maxSize = 22.0, minSize = 6.0, scale = 2.0, cell = cell))
        // 行数决定：30 行 × 1.2 × s ≤ 540 → s = 15
        assertEquals(15.0, TerminalCellMetrics.fittingFontSize(40, 30, PaneSize(4000.0, 540.0), maxSize = 22.0, minSize = 6.0, scale = 2.0, cell = cell))
    }

    /** 大窗格里小网格的终端铺满（字号大于舒适字号），不再只占左上角。 */
    @Test
    fun testSmallPtyGridFillsLargePane() {
        val pane = TerminalPaneLayout.compute(
            PaneSize(2200.0, 1800.0), g(64, 30), scale = 2.0, cell = pixelCell, fitMaximum = 22.0, minimum = 6.0,
        )
        assertEquals(g(64, 30), pane.renderedGrid)
        assertTrue(pane.fontSize > 15)
    }

    @Test
    fun testLaunchGridEstimateSubtractsSidebar() {
        val cell = PaneSize(10.0, 20.0)
        assertEquals(g(100, 40), TerminalLaunchFit.estimate(PaneSize(1300.0, 1000.0), cell, PaneInsets.Zero))
        assertEquals(g(60, 40), TerminalLaunchFit.estimate(PaneSize(600.0, 1000.0), cell, PaneInsets.Zero))
        assertEquals(g(20, 5), TerminalLaunchFit.estimate(PaneSize.Zero, cell))
        // 平板内边距 12 / 8：宽 1000 − 24 = 976 → 97 列；高 800 − 16 = 784 → 39 行
        val pad = TerminalPadding.insets(isPad = true)
        assertEquals(g(97, 39), TerminalLaunchFit.estimate(PaneSize(1300.0, 1000.0), cell, pad))
    }

    /** 内边距：网格按扣边距后的区域算，不多出一列被裁。 */
    @Test
    fun testPaddingContentAreaAndGrid() {
        val pad = TerminalPadding.insets(isPad = true)
        val area = TerminalPadding.content(PaneRect(0.0, 0.0, 500.0, 300.0), pad)
        assertEquals(PaneRect(12.0, 8.0, 476.0, 284.0), area)
        // 不扣边距 500 / 10 = 50 列；扣了 476 / 10 = 47 列
        assertEquals(g(47, 14), TerminalPadding.grid(area.size, PaneSize(10.0, 20.0)))
        assertEquals(PaneSize.Zero, TerminalPadding.content(PaneRect(0.0, 0.0, 10.0, 6.0), pad).size)
        val phone = TerminalPadding.insets(isPad = false)
        assertTrue(phone.left < pad.left)
    }

    /** PTY 网格完整放进扣边距后的区域；「适配本机」网格也扣了边距。 */
    @Test
    fun testTerminalLaidOutInsidePadding() {
        val scale = 2.0
        val inner = TerminalPadding.content(PaneRect(0.0, 0.0, 1120.0, 1800.0), TerminalPadding.current * scale)
        val pane = TerminalPaneLayout.compute(inner.size, g(80, 30), scale, pixelCell)
        assertEquals(g(80, 30), pane.renderedGrid)
        // 字号按扣边距后的区域选：网格（不含半格余量）不超出右边距线
        val size = TerminalCellMetrics.fittingFontSize(
            80, 30, inner.size, TerminalFontLimits.fitMaximum, TerminalFontLimits.minimum, scale, pixelCell,
        )
        assertEquals(size, pane.fontSize)
        assertTrue(pane.gridSize.width <= inner.width + 0.5)
        assertTrue(pane.gridSize.height <= inner.height + 0.5)
        assertFalse(pane.overflows)
        assertEquals(
            TerminalPadding.grid(inner.size, pixelCell(TerminalFontLimits.comfortable, scale)),
            TerminalPaneLayout.comfortableGrid(inner.size, scale, pixelCell),
        )
    }

    /** 电脑端的宽网格进手机竖屏：字号停在可读下限，不再缩到看不清；放不下的部分靠滚动，并上报 overflow。 */
    @Test
    fun testWideDesktopGridStaysReadableAndScrolls() {
        // 手机的下限是读得清的字号
        assertTrue(TerminalFontLimits.minimum >= 10)
        val scale = 2.0
        val inner = TerminalPadding.content(PaneRect(0.0, 0.0, 786.0, 1400.0), TerminalPadding.current * scale)
        val pane = TerminalPaneLayout.compute(inner.size, g(200, 50), scale, pixelCell)
        // 网格仍是 PTY 网格（不重新折行）
        assertEquals(g(200, 50), pane.renderedGrid)
        assertEquals(TerminalFontLimits.minimum, pane.fontSize)
        val minimumCell = pixelCell(TerminalFontLimits.minimum, scale)
        assertEquals(200 * minimumCell.width + minimumCell.width / 2, pane.content.width, 0.5)
        assertTrue(pane.content.width > inner.width)
        assertTrue(pane.overflows)
        assertFalse(pane.underfills)
        // 横向可滚、停在底部用的最大偏移
        assertEquals(200 * minimumCell.width - inner.width, pane.maxScroll(inner.size).width, 0.5)
        // 改成本机网格后放得下，不再提示
        val local = assertNotNull(TerminalPaneLayout.comfortableGrid(inner.size, scale, pixelCell))
        val fitted = TerminalPaneLayout.compute(inner.size, local, scale, pixelCell)
        assertFalse(fitted.overflows)
        assertEquals(PaneSize.Zero, fitted.maxScroll(inner.size))
    }

    @Test
    fun testOverflowIgnoresHalfCellSlack() {
        val area = PaneSize(400.0, 700.0)
        val slack = PaneSize(3.0, 7.0)
        assertFalse(TerminalFill.overflows(PaneSize(403.0, 707.0), area, slack))
        assertTrue(TerminalFill.overflows(PaneSize(1200.0, 600.0), area, slack))
        assertTrue(TerminalFill.overflows(PaneSize(300.0, 900.0), area, slack))
        assertFalse(TerminalFill.overflows(PaneSize.Zero, PaneSize.Zero, PaneSize.Zero))
    }

    /** 跟随电脑尺寸且明显放不满时上报 underfill（视图贴左上摆放，右 / 下留黑）。 */
    @Test
    fun testFollowGridReportsUnderfill() {
        val pane = layout(2200.0, 1800.0, g(64, 30))
        assertTrue(pane.underfills)
        // 换成本机能铺满的网格后不再提示
        val scale = 2.0
        val inner = TerminalPadding.content(PaneRect(0.0, 0.0, 2200.0, 1800.0), TerminalPadding.current * scale)
        val local = assertNotNull(TerminalPaneLayout.comfortableGrid(inner.size, scale, pixelCell))
        assertFalse(TerminalPaneLayout.compute(inner.size, local, scale, pixelCell).underfills)
    }

    @Test
    fun testFillThreshold() {
        val area = PaneSize(1000.0, 800.0)
        assertFalse(TerminalFill.underfills(PaneSize(900.0, 780.0), area))
        assertTrue(TerminalFill.underfills(PaneSize(840.0, 800.0), area))
        assertTrue(TerminalFill.underfills(PaneSize(1000.0, 600.0), area))
        assertFalse(TerminalFill.underfills(PaneSize(1200.0, 900.0), area))
        assertFalse(TerminalFill.underfills(PaneSize.Zero, PaneSize.Zero))
    }

    /** 「适配本机」入口：只读时不出现。 */
    @Test
    fun testFitLocalSuggestionRequiresWrite() {
        val api = APIClient("http://127.0.0.1:1".toHttpUrl())
        val readOnly = TerminalSession("ro", api, canWrite = false, scope = scope)
        readOnly.paneUnderfillChanged(true)
        assertFalse(readOnly.suggestsFitLocal)
    }

    /** 按窗格网格新建的会话默认开启「适配本机」。 */
    @Test
    fun testRegisteredLaunchDefaultsToFitLocal() {
        TerminalLaunchFit.register("fit-1", g(100, 40))
        try {
            val api = APIClient("http://127.0.0.1:1".toHttpUrl())
            assertTrue(TerminalSession("fit-1", api, canWrite = true, scope = scope).fitsLocal)
            assertFalse(TerminalSession("fit-1", api, canWrite = false, scope = scope).fitsLocal)
            assertFalse(TerminalSession("other", api, canWrite = true, scope = scope).fitsLocal)
        } finally {
            TerminalLaunchFit.consume("fit-1")
        }
    }

    /** 回归：窗格宽度与 PTY 列数无关，布局出的网格必须恰好等于 PTY 网格。 */
    @Test
    fun testRenderedGridMatchesPtyGeometry() {
        for ((width, height) in listOf(1120.0 to 2400.0, 786.0 to 1400.0, 2200.0 to 1600.0)) {
            for (pty in listOf(g(60, 40), g(148, 61), g(200, 50), g(272, 61))) {
                for (scale in listOf(2.0, 2.625, 3.0)) {
                    val pane = layout(width, height, pty, scale)
                    assertEquals(pty, pane.renderedGrid, "pane ${width}x$height @$scale")
                    assertEquals(pty, pane.grid)
                    val resized = g(pty.cols - 13, pty.rows - 3)
                    assertEquals(resized, layout(width, height, resized, scale).renderedGrid, "live resize in ${width}x$height @$scale")
                }
            }
        }
    }

    /** 快照可能先于首次布局到达：窗格还是 0 尺寸时也必须按 PTY 网格排。 */
    @Test
    fun testGridAppliedBeforeFirstLayout() {
        val before = TerminalPaneLayout.compute(PaneSize.Zero, g(200, 40), scale = 2.0, cell = pixelCell)
        assertEquals(g(200, 40), before.renderedGrid)
        assertEquals(TerminalFontLimits.comfortable, before.fontSize)
        assertFalse(before.overflows || before.underfills)
        val after = layout(1120.0, 2400.0, g(200, 40))
        assertEquals(g(200, 40), after.renderedGrid)
        // 网格未知（旧服务端）：按窗格自适应，舒适字号
        val unknown = layout(1120.0, 2400.0, null)
        assertNull(unknown.grid)
        assertEquals(TerminalFontLimits.comfortable, unknown.fontSize)
    }

    @Test
    fun testFocusGateOnlyTakesNewNonZeroSerial() {
        assertTrue(TerminalFocusGate.shouldFocus(request = 1, last = 0))
        assertFalse(TerminalFocusGate.shouldFocus(request = 1, last = 1))
        assertFalse(TerminalFocusGate.shouldFocus(request = 0, last = 1))
    }

    @Test
    fun testReconnectBackoffCapsAtThirtySeconds() {
        val backoff = ReconnectBackoff()
        assertEquals(listOf(1, 2, 4, 8, 16, 30, 30), List(7) { backoff.next() })
        backoff.reset()
        assertEquals(1, backoff.next())
    }
}
