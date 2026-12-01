package com.ccpanes.terminal

/** 尺寸（单位由调用方定：Android 视图层一律用像素，见 [TerminalPaneLayout]）。对应 iOS 的 CGSize。 */
data class PaneSize(val width: Double, val height: Double) {
    companion object {
        val Zero = PaneSize(0.0, 0.0)
    }
}

/** 矩形。对应 iOS 的 CGRect。 */
data class PaneRect(val x: Double, val y: Double, val width: Double, val height: Double) {
    val minX: Double get() = x
    val minY: Double get() = y
    val maxX: Double get() = x + width
    val maxY: Double get() = y + height
    val size: PaneSize get() = PaneSize(width, height)
}

/** 四边内边距。对应 iOS 的 UIEdgeInsets。 */
data class PaneInsets(val top: Double, val left: Double, val bottom: Double, val right: Double) {
    operator fun times(scale: Double) = PaneInsets(top * scale, left * scale, bottom * scale, right * scale)

    companion object {
        val Zero = PaneInsets(0.0, 0.0, 0.0, 0.0)
    }
}

/** 格子尺寸函数：`(字号, 屏幕密度) → 一格的宽高`。 */
typealias CellMeasure = (fontSize: Double, scale: Double) -> PaneSize

/**
 * 终端格子尺寸与字号适配。
 *
 * 真实的格子尺寸必须与终端模拟器同算法（Android 见 `AndroidCellMetrics`，与 termlib 的
 * `measureText("M")` / `ceil(descent - ascent)` 一致）：本端按它推「cols 列需要多宽」，
 * 两边差一点点，200 列累积下来就差出整列——镜像的 TUI 立刻折行错位。
 * 这里只放与平台无关的选字号逻辑，格子尺寸函数由调用方传入。
 */
object TerminalCellMetrics {
    /** 能把 cols×rows 完整放进 `container` 的最大字号（0.25 步进）；放不下就返回 `minSize`（由调用方滚动）。 */
    fun fittingFontSize(
        cols: Int,
        rows: Int,
        container: PaneSize,
        maxSize: Double,
        minSize: Double,
        scale: Double,
        cell: CellMeasure,
    ): Double {
        if (cols <= 0 || rows <= 0) return maxSize
        var size = maxSize
        while (size > minSize) {
            val c = cell(size, scale)
            if (cols * c.width <= container.width && rows * c.height <= container.height) return size
            size -= 0.25
        }
        return minSize
    }
}
