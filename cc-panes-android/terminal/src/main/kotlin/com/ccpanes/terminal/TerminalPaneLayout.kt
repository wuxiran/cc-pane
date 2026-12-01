package com.ccpanes.terminal

import com.ccpanes.core.BuildTarget
import com.ccpanes.core.TerminalGeometry

/**
 * 跟随 PTY 网格时「明显放不满」的判定：剩余宽度或高度超过窗格的 15%。
 * 此时终端贴左上、右 / 下方大块留黑，外层据此给出「适配本机」入口。
 */
object TerminalFill {
    const val threshold: Double = 0.15

    fun underfills(grid: PaneSize, area: PaneSize): Boolean {
        if (area.width <= 0 || area.height <= 0) return false
        val spareWidth = (area.width - grid.width) / area.width
        val spareHeight = (area.height - grid.height) / area.height
        return spareWidth > threshold || spareHeight > threshold
    }

    /** 已缩到最小字号仍放不下（要横向 / 纵向滚动才能看全）。半格余量不算，留 1 单位浮点容差。 */
    fun overflows(grid: PaneSize, area: PaneSize, slack: PaneSize): Boolean {
        if (area.width <= 0 || area.height <= 0) return false
        return grid.width - slack.width > area.width + 1 || grid.height - slack.height > area.height + 1
    }
}

/**
 * 终端字号范围（dp）。跟随电脑网格时在 `minimum...fitMaximum` 之间取能放下整屏的最大值。
 *
 * 下限就是「还读得清」的最小字号：电脑端一屏常有 150～250 列，手机竖屏为了塞下整屏会缩到
 * 3～5，根本没法看。所以到下限就不再缩，改由外层横向滚动，并给出「适配本机」入口
 * （把 PTY 改成本机网格，CLI 按手机宽度重新排版）。
 */
object TerminalFontLimits {
    /** 「适配本机」网格与未知网格时用的字号。 */
    val comfortable: Double = if (BuildTarget.isPad) 15.0 else 13.0
    val fitMaximum: Double = if (BuildTarget.isPad) 22.0 else 18.0
    val minimum: Double = if (BuildTarget.isPad) 6.0 else 10.0
}

/** 键盘请求闸门：只认新出现的非零序号。 */
object TerminalFocusGate {
    fun shouldFocus(request: Int, last: Int): Boolean = request > 0 && request != last
}

/**
 * 终端窗格的布局结果（对应 iOS `TerminalContainer.applyLayout`，抽成纯函数便于 JVM 单测）。
 *
 * 共享 PTY 的网格属于 PTY（通常由电脑端决定）：本端终端的列数 / 行数**恒等于**
 * PTY 网格，绝不按窗格宽度重新折行——否则 Ink 等 TUI 的光标相对定位、擦行、
 * 分隔线全部错位。字号取能完整放下 PTY 网格的最大值：窗格大就放大（不超过 `fitMaximum`），
 * 窗格小就缩小，但不低于还读得清的 `minimum`（见 [TerminalFontLimits]）；再放不下就在外层
 * viewport 里横向 / 纵向滚动，并上报 overflow 让外层给出「适配本机」入口。
 * 「适配本机」则反过来把 PTY 改成本机网格。
 *
 * @property fontSize 选定字号（dp）。
 * @property cell 该字号下一格的尺寸（与 `area` 同单位）。
 * @property content 恰好 cols×rows 格 + 半格余量（与 iOS 同口径，underfill / overflow 按它判）；网格未知时 = 可用区域。
 */
data class TerminalPaneLayout(
    val grid: TerminalGeometry?,
    val fontSize: Double,
    val cell: PaneSize,
    val content: PaneSize,
    val underfills: Boolean,
    val overflows: Boolean,
) {
    /** 按 floor(边长 / 格) 取的网格（核对与 PTY 一致用）。 */
    val renderedGrid: TerminalGeometry
        get() = TerminalGeometry(
            cols = if (cell.width > 0) (content.width / cell.width).toInt() else 0,
            rows = if (cell.height > 0) (content.height / cell.height).toInt() else 0,
        )

    /**
     * 恰好 cols×rows 格的尺寸（不含半格余量）；网格未知时 = 可用区域。
     * Android 的终端视图按它定尺寸：termlib 的网格由模拟器决定、不从视图边长反推，不需要余量，
     * 也免得余量让内容比窗格多出几个像素、凭空可以滚动。
     */
    val gridSize: PaneSize
        get() = if (grid == null) content else PaneSize(grid.cols * cell.width, grid.rows * cell.height)

    /** 放不下时可滚动的最大偏移（放得下为 0）。 */
    fun maxScroll(area: PaneSize): PaneSize =
        PaneSize(maxOf(0.0, gridSize.width - area.width), maxOf(0.0, gridSize.height - area.height))

    companion object {
        /**
         * @param area 终端可用区域（已扣内边距与嵌入按键栏）。
         * @param grid PTY 网格；null = 未知（旧服务端），按窗格自适应。
         * @param previousFontSize 窗格还没尺寸时沿用的字号（0 = 没有）。
         */
        fun compute(
            area: PaneSize,
            grid: TerminalGeometry?,
            scale: Double,
            cell: CellMeasure,
            previousFontSize: Double = 0.0,
            comfortable: Double = TerminalFontLimits.comfortable,
            fitMaximum: Double = TerminalFontLimits.fitMaximum,
            minimum: Double = TerminalFontLimits.minimum,
        ): TerminalPaneLayout {
            val hasBounds = area.width > 0 && area.height > 0
            if (grid == null) {
                // 网格未知（旧服务端）：按窗格自适应
                return TerminalPaneLayout(null, comfortable, cell(comfortable, scale), area, underfills = false, overflows = false)
            }
            // 窗格还没尺寸（快照先于首次布局到达）也照 PTY 网格排：字号先沿用上次的 / 舒适字号
            val size = if (hasBounds) {
                TerminalCellMetrics.fittingFontSize(grid.cols, grid.rows, area, fitMaximum, minimum, scale, cell)
            } else if (previousFontSize > 0) previousFontSize else comfortable
            val c = cell(size, scale)
            // 恰好 cols×rows 格 + 半格余量：余量吸收浮点 / 像素取整误差，网格按 floor(边长 / 格) 取时不少一列
            val content = PaneSize(grid.cols * c.width + c.width / 2, grid.rows * c.height + c.height / 2)
            return TerminalPaneLayout(
                grid = grid,
                fontSize = size,
                cell = c,
                content = content,
                underfills = hasBounds && TerminalFill.underfills(content, area),
                overflows = hasBounds && TerminalFill.overflows(content, area, PaneSize(c.width / 2, c.height / 2)),
            )
        }

        /** 以舒适字号计算的本机网格（「适配本机」用）；区域为空时 null。 */
        fun comfortableGrid(
            area: PaneSize,
            scale: Double,
            cell: CellMeasure,
            comfortable: Double = TerminalFontLimits.comfortable,
        ): TerminalGeometry? {
            if (area.width <= 0 || area.height <= 0) return null
            return TerminalPadding.grid(area, cell(comfortable, scale))
        }
    }
}
