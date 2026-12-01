package com.ccpanes.terminal

import android.graphics.Typeface
import android.text.TextPaint
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.TextUnit
import kotlin.math.ceil

/**
 * 终端格子尺寸（像素）——与 termlib 的 `Terminal` 完全同算法：
 * 宽 = `TextPaint.measureText("M")`，高 = `ceil(descent - ascent)`，画笔为等宽字体 + 抗锯齿。
 *
 * 必须同算法：本端按它推「cols 列需要多宽」并给终端视图定尺寸，termlib 按它的画笔逐格绘制。
 * 两边差一点点，200 列累积下来就差出整列。字号走一遍 px → sp → px（[fontSize] / [textSizePx]），
 * 与 termlib 内部 `initialFontSize.toPx()` 得到的值逐位一致（含系统字体缩放）。
 *
 * 只在主线程使用（共用一支画笔）。
 */
internal object AndroidCellMetrics {
    val typeface: Typeface = Typeface.MONOSPACE

    private val paint = TextPaint().apply {
        typeface = AndroidCellMetrics.typeface
        isAntiAlias = true
    }
    private val cache = HashMap<Float, PaneSize>()

    /** 字号（dp，不随系统字体缩放）→ 交给 termlib 的 sp 值。 */
    fun fontSize(density: Density, sizeDp: Double): TextUnit = with(density) { (sizeDp * density.density).toFloat().toSp() }

    /** termlib 实际使用的画笔字号（像素）。 */
    fun textSizePx(density: Density, sizeDp: Double): Float = with(density) { fontSize(density, sizeDp).toPx() }

    fun cell(textSizePx: Float): PaneSize = cache.getOrPut(textSizePx) {
        paint.textSize = textSizePx
        val width = paint.measureText("M")
        val metrics = paint.fontMetrics
        val height = ceil(metrics.descent - metrics.ascent)
        PaneSize(maxOf(1f, width).toDouble(), (if (height <= 0f) 20f else height).toDouble())
    }

    /** 给 [TerminalPaneLayout] 用的格子尺寸函数（字号 dp → 像素格）。 */
    fun measure(density: Density): CellMeasure = { size, _ -> cell(textSizePx(density, size)) }
}
