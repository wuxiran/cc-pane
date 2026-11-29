#if DEBUG
import Foundation

/// `-mockMirror YES -mockTermCols N`：模拟电脑端 N 列的宽 PTY 上跑着 Claude Code。
/// delta 前段按较窄网格画、窗口内 resize 到 N 列后整屏重画，再做一次 Ink 式「上移 + 擦行」
/// 差量重绘——本端网格与 PTY 不一致时，长行会被硬折行、分隔线断成两截、擦行留残影。
extension MirrorFixture {
    static let wideRows = 40

    static func wideTerminalReplay(_ sessionId: String, cols: Int) -> TerminalReplayPlan.Input? {
        guard terminalScreen(sessionId) != nil else { return nil }
        let narrow = max(20, cols - 40)
        let early = wideScreen(cols: narrow, title: "早期画面（\(narrow) 列）")
        let late = wideScreen(cols: cols, title: "会话 \(sessionId) · PTY \(cols)×\(wideRows)")
        let redraw = inkRedraw(cols: cols)
        let delta = early + late + redraw
        return TerminalReplayPlan.Input(
            delta: delta,
            deltaGeometry: TerminalGeometry(cols: narrow, rows: wideRows),
            deltaResizes: [TerminalDeltaResize(offset: early.utf16.count, cols: cols, rows: wideRows)]
        )
    }

    /// 电脑端 resize 后 TUI 的整屏重画（`-mockTermResizeAfter` 用）。
    static func wideRedraw(cols: Int) -> String {
        wideScreen(cols: cols, title: "电脑端 resize 到 \(cols)×\(wideRows)") + inkRedraw(cols: cols)
    }

    private static func wideScreen(cols: Int, title: String) -> String {
        let rule = String(repeating: "─", count: cols)
        let note = "reclaude: the legacy directory migration is incomplete (Codex still uses the legacy directory); "
            + "files have been preserved and migration will retry on the next start"
        var lines = [
            "\u{1B}[38;5;208m╭" + String(repeating: "─", count: cols - 2) + "╮\u{1B}[0m",
            "\u{1B}[38;5;208m│\u{1B}[0m" + pad(" * Welcome to Claude Code - \(title)", cols - 2) + "\u{1B}[38;5;208m│\u{1B}[0m",
            "\u{1B}[38;5;208m╰" + String(repeating: "─", count: cols - 2) + "╯\u{1B}[0m",
            pad(note, cols - 4) + " END",
            "",
            "⏺ Read(CCPanes/Terminal/TerminalHost.swift)",
            "  ⎿  Read 212 lines",
            "",
        ]
        for i in 1...6 {
            lines.append(pad("  \(i). 第 \(i) 行：右边界标记应恰好落在最后一列 →", cols - 1) + "|")
        }
        lines += ["", rule, "> ", rule, "  ▸▸ bypass permissions on · esc to interrupt"]
        return "\u{1B}[2J\u{1B}[3J\u{1B}[H" + lines.joined(separator: "\r\n")
    }

    /// Ink 式差量重绘：光标上移到输入框上沿，逐行擦掉再画（依赖列宽：宽度不对就擦不干净）。
    private static func inkRedraw(cols: Int) -> String {
        let rule = String(repeating: "─", count: cols)
        let erase = String(repeating: "\u{1B}[2K\u{1B}[1A", count: 3) + "\u{1B}[2K\r"
        return erase + "\u{1B}[38;5;208m✻ Gitifying…\u{1B}[0m\r\n" + rule + "\r\n> 111\r\n" + rule + "\r\n"
            + "  ▸▸ bypass permissions on · esc to interrupt · ← 3 agents"
    }

    private static func pad(_ text: String, _ width: Int) -> String {
        let clipped = String(text.prefix(width))
        let used = clipped.reduce(0) { $0 + (($1.unicodeScalars.first?.value ?? 0) > 0x2E80 ? 2 : 1) }
        return clipped + String(repeating: " ", count: max(0, width - used))
    }
}
#endif
