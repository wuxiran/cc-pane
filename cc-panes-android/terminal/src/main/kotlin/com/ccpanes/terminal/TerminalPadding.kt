package com.ccpanes.terminal

import com.ccpanes.core.BuildTarget
import com.ccpanes.core.TerminalGeometry

/**
 * 终端内边距：文字不贴窗格左右边缘与顶部导航栏（对照桌面 `.cc-terminal-host { padding: 4px 10px }`）。
 *
 * 边距区由外层容器画成与终端同色的黑底；字号适配、「适配本机」网格、新会话网格估算**一律按扣掉边距后的区域算**，
 * 否则会多算出一列 / 一行，最后一列被裁。纵向比横向窄：上下每多一点都可能被向下取整吃掉一整行。
 */
object TerminalPadding {
    /** 平板左右 12 / 上下 8；手机屏窄，左右 8 / 上下 4（dp）。 */
    fun insets(isPad: Boolean): PaneInsets =
        if (isPad) PaneInsets(top = 8.0, left = 12.0, bottom = 8.0, right = 12.0)
        else PaneInsets(top = 4.0, left = 8.0, bottom = 4.0, right = 8.0)

    val current: PaneInsets get() = insets(isPad = BuildTarget.isPad)

    /** 扣掉边距后的终端区域（太小时收成 0，不出负尺寸）。 */
    fun content(rect: PaneRect, insets: PaneInsets): PaneRect = PaneRect(
        x = rect.minX + insets.left,
        y = rect.minY + insets.top,
        width = maxOf(0.0, rect.width - insets.left - insets.right),
        height = maxOf(0.0, rect.height - insets.top - insets.bottom),
    )

    /** 给定可用区域（已扣边距）与格子尺寸能放下的网格；下限 20×5。 */
    fun grid(area: PaneSize, cell: PaneSize): TerminalGeometry {
        val cols = if (cell.width > 0) (area.width / cell.width).toInt() else 0
        val rows = if (cell.height > 0) (area.height / cell.height).toInt() else 0
        return TerminalGeometry(cols = maxOf(cols, 20), rows = maxOf(rows, 5))
    }
}
