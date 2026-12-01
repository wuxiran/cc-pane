package com.ccpanes.terminal

import com.ccpanes.core.MirrorFixture
import com.ccpanes.core.TerminalDeltaResize
import com.ccpanes.core.TerminalGeometry

/**
 * `mockMirror` + `mockTermCols = N`（[TerminalDebug]）：模拟电脑端 N 列的宽 PTY 上跑着 Claude Code。
 * delta 前段按较窄网格画、窗口内 resize 到 N 列后整屏重画，再做一次 Ink 式「上移 + 擦行」
 * 差量重绘——本端网格与 PTY 不一致时，长行会被硬折行、分隔线断成两截、擦行留残影。
 */
object TerminalWideFixture {
    const val wideRows = 40
    private const val ESC = "\u001B"

    fun wideTerminalReplay(sessionId: String, cols: Int): TerminalReplayPlan.Input? {
        if (MirrorFixture.terminalScreen(sessionId) == null) return null
        val narrow = maxOf(20, cols - 40)
        val early = wideScreen(cols = narrow, title = "早期画面（$narrow 列）")
        val late = wideScreen(cols = cols, title = "会话 $sessionId · PTY $cols×$wideRows")
        val redraw = inkRedraw(cols)
        return TerminalReplayPlan.Input(
            delta = early + late + redraw,
            deltaGeometry = TerminalGeometry(cols = narrow, rows = wideRows),
            deltaResizes = listOf(TerminalDeltaResize(offset = early.length, cols = cols, rows = wideRows)),
        )
    }

    /** 电脑端 resize 后 TUI 的整屏重画（`mockTermResizeAfterSeconds` 用）。 */
    fun wideRedraw(cols: Int): String =
        wideScreen(cols = cols, title = "电脑端 resize 到 $cols×$wideRows") + inkRedraw(cols)

    private fun wideScreen(cols: Int, title: String): String {
        val rule = "─".repeat(cols)
        val note = "reclaude: the legacy directory migration is incomplete (Codex still uses the legacy directory); " +
            "files have been preserved and migration will retry on the next start"
        val lines = mutableListOf(
            "$ESC[38;5;208m╭" + "─".repeat(cols - 2) + "╮$ESC[0m",
            "$ESC[38;5;208m│$ESC[0m" + pad(" * Welcome to Claude Code - $title", cols - 2) + "$ESC[38;5;208m│$ESC[0m",
            "$ESC[38;5;208m╰" + "─".repeat(cols - 2) + "╯$ESC[0m",
            pad(note, cols - 4) + " END",
            "",
            "⏺ Read(CCPanes/Terminal/TerminalHost.swift)",
            "  ⎿  Read 212 lines",
            "",
        )
        for (i in 1..6) {
            lines.add(pad("  $i. 第 $i 行：右边界标记应恰好落在最后一列 →", cols - 1) + "|")
        }
        lines += listOf("", rule, "> ", rule, "  ▸▸ bypass permissions on · esc to interrupt")
        return "$ESC[2J$ESC[3J$ESC[H" + lines.joinToString("\r\n")
    }

    /** Ink 式差量重绘：光标上移到输入框上沿，逐行擦掉再画（依赖列宽：宽度不对就擦不干净）。 */
    private fun inkRedraw(cols: Int): String {
        val rule = "─".repeat(cols)
        val erase = "$ESC[2K$ESC[1A".repeat(3) + "$ESC[2K\r"
        return erase + "$ESC[38;5;208m✻ Gitifying…$ESC[0m\r\n" + rule + "\r\n> 111\r\n" + rule + "\r\n" +
            "  ▸▸ bypass permissions on · esc to interrupt · ← 3 agents"
    }

    private fun pad(text: String, width: Int): String {
        val clipped = text.take(maxOf(0, width))
        val used = clipped.sumOf { (if (it.code > 0x2E80) 2 else 1).toInt() }
        return clipped + " ".repeat(maxOf(0, width - used))
    }
}
