package com.ccpanes.terminal

import com.ccpanes.core.TerminalDeltaResize
import com.ccpanes.core.TerminalGeometry

/**
 * 恢复快照的回放步骤：按 PTY 当时的网格写入，遇到窗口内 resize 先换网格再写。
 *
 * raw VT 流（尤其 Ink 等 TUI 的「光标上移 N 行 + 擦行」差量重绘）只有在与 PTY
 * 相同的列数 / 行数下回放才正确——网格不对时旧帧擦不干净、长行被硬折行。
 * 与桌面端 `terminalReplayDelta.ts` 同口径。
 */
sealed interface TerminalReplayStep {
    data class Resize(val geometry: TerminalGeometry) : TerminalReplayStep
    data class Write(val text: String) : TerminalReplayStep
}

object TerminalReplayPlan {
    data class Input(
        val photo: String? = null,
        val photoGeometry: TerminalGeometry? = null,
        val delta: String,
        val deltaGeometry: TerminalGeometry? = null,
        val deltaResizes: List<TerminalDeltaResize> = emptyList(),
    )

    /** 回放起点网格：有照片按照片网格，否则按 delta 起点网格。 */
    fun initialGeometry(input: Input): TerminalGeometry? {
        if (!input.photo.isNullOrEmpty() && input.photoGeometry != null) return input.photoGeometry
        return input.deltaGeometry ?: input.photoGeometry
    }

    /** 回放结束时（= 快照时刻）PTY 的网格。 */
    fun finalGeometry(input: Input): TerminalGeometry? {
        input.deltaResizes.lastOrNull()?.let { return TerminalGeometry(cols = it.cols, rows = it.rows) }
        return input.deltaGeometry ?: input.photoGeometry
    }

    /** 起点网格由调用方 reset 时设好；这里只产出其后的写入 / 换网格序列。 */
    fun steps(input: Input): List<TerminalReplayStep> {
        val steps = mutableListOf<TerminalReplayStep>()
        var current = initialGeometry(input)
        fun resize(geometry: TerminalGeometry?) {
            if (geometry == null || geometry == current) return
            steps.add(TerminalReplayStep.Resize(geometry))
            current = geometry
        }
        if (!input.photo.isNullOrEmpty()) steps.add(TerminalReplayStep.Write(input.photo))
        resize(input.deltaGeometry)
        if (input.deltaResizes.isEmpty()) {
            if (input.delta.isNotEmpty()) steps.add(TerminalReplayStep.Write(input.delta))
            return steps
        }
        // offset 是 UTF-16 下标，正好是 Kotlin String 的下标
        val delta = input.delta
        var offset = 0
        for (mark in input.deltaResizes) {
            val end = mark.offset.coerceIn(0, delta.length)
            if (end > offset) {
                steps.add(TerminalReplayStep.Write(delta.substring(offset, end)))
                offset = end
            }
            resize(TerminalGeometry(cols = mark.cols, rows = mark.rows))
        }
        if (offset < delta.length) steps.add(TerminalReplayStep.Write(delta.substring(offset)))
        return steps
    }
}
