import Foundation

/// 终端里的编号选项菜单（Claude Code / Codex 的 `/model`、权限确认、`/resume` 等都是这种形状）：
///
///     Do you want to proceed?
///     ❯ 1. Yes
///       2. Yes, and don't ask again
///       3. No, and tell Claude what to do differently (esc)
///
/// 阅读排版把它按手机宽度折行后很难对准光标，这里从屏幕底部把它认出来，手机上改成原生按钮：
/// 点哪项就发「从当前选中项挪过去的 ↑ / ↓」再回车，与在电脑上用方向键选完全一样。
struct TerminalMenu: Equatable {
    struct Option: Equatable, Identifiable {
        var number: Int
        var label: String
        var id: Int { number }
    }

    /// 菜单上方最近的一行说明（问题 / 标题），可能为空。
    var title: String
    var options: [Option]
    /// 当前光标所在项的下标（options 内）。
    var selected: Int

    /// 光标标记：Claude `❯`、Codex `›`，以及常见的 `>` `▶` `➤` `→`。
    static let markers: Set<Character> = ["❯", "›", ">", "▶", "➤", "→", "●"]
    /// 框线与列表符号：行首行尾的这些字符不算内容。
    private static let frame: Set<Character> = ["│", "┃", "║", "|", "╭", "╮", "╰", "╯", " "]

    /// 只看屏幕最底下这么多行（菜单总在输入区附近；更上面的编号列表多半是正文）。
    static let scanRows = 24

    /// 从屏幕各行（自上而下、纯文本）里认菜单。要求：≥2 项、编号从 1 起连续、彼此相邻（中间最多夹 1 行折行 / 说明）、
    /// 其中一项带光标标记。
    static func detect(screen lines: [String]) -> TerminalMenu? {
        let rows = Array(lines.suffix(scanRows))
        // 自下而上找最后一个「1.」开头的连续编号块
        var parsed: [(row: Int, number: Int, label: String, marked: Bool)] = []
        for (index, raw) in rows.enumerated() {
            if let item = parseOption(raw) { parsed.append((index, item.number, item.label, item.marked)) }
        }
        guard !parsed.isEmpty else { return nil }
        var best: [(row: Int, number: Int, label: String, marked: Bool)] = []
        var current: [(row: Int, number: Int, label: String, marked: Bool)] = []
        for item in parsed {
            if let last = current.last, item.number == last.number + 1, item.row - last.row <= 2 {
                current.append(item)
            } else if item.number == 1 {
                current = [item]
            } else {
                current = []
            }
            if current.count >= 2, current.first?.number == 1 { best = current }
        }
        // 真菜单一定有光标标记（❯ / ›）；正文里的普通编号列表没有，不能误认
        guard best.count >= 2, best.contains(where: \.marked) else { return nil }
        // 菜单得在屏幕下半部分附近：块尾之后不超过 8 行非空内容（底部的输入框 / 状态行）
        let trailing = rows[(best.last!.row + 1)...].filter { !strip($0).isEmpty }.count
        guard trailing <= 8 else { return nil }
        let selected = best.firstIndex(where: \.marked)!
        var title = ""
        var probe = best[0].row - 1
        while probe >= 0 {
            let text = strip(rows[probe])
            if !text.isEmpty, !isRule(text) { title = text; break }
            probe -= 1
        }
        return TerminalMenu(title: title,
                            options: best.map { Option(number: $0.number, label: $0.label) },
                            selected: selected)
    }

    /// 从当前选中项挪到第 `target` 项再确认的按键序列（方向键按 DECCKM 选 `ESC O` / `ESC [`）。
    func keys(toSelect target: Int, applicationCursor: Bool) -> [String] {
        guard options.indices.contains(target) else { return [] }
        let prefix = applicationCursor ? "\u{1b}O" : "\u{1b}["
        let delta = target - selected
        let arrow = prefix + (delta > 0 ? "B" : "A")
        return Array(repeating: arrow, count: abs(delta)) + ["\r"]
    }

    // MARK: 行解析

    static func strip(_ line: String) -> String {
        var text = Substring(line)
        while let first = text.first, frame.contains(first) { text = text.dropFirst() }
        while let last = text.last, frame.contains(last) { text = text.dropLast() }
        return String(text)
    }

    private static func isRule(_ text: String) -> Bool { ReflowText.isRule(text) }

    /// 「[标记] N. 文字」或「[标记] N) 文字」。
    static func parseOption(_ raw: String) -> (number: Int, label: String, marked: Bool)? {
        var text = Substring(strip(raw))
        var marked = false
        if let first = text.first, markers.contains(first) {
            marked = true
            text = text.dropFirst().drop(while: { $0 == " " })
        }
        let digits = text.prefix(while: \.isNumber)
        guard !digits.isEmpty, digits.count <= 2, let number = Int(digits) else { return nil }
        text = text.dropFirst(digits.count)
        guard let punct = text.first, punct == "." || punct == ")" else { return nil }
        text = text.dropFirst()
        guard text.first == " " else { return nil }
        let label = text.trimmingCharacters(in: .whitespaces)
        // 去掉选项后面按列对齐的大段空白与说明之间的多余空格
        let compact = label.replacingOccurrences(of: "\\s{3,}", with: "  ", options: .regularExpression)
        guard !compact.isEmpty else { return nil }
        return (number, compact, marked)
    }
}

/// 各 CLI 的常用斜杠命令（输入栏「/」面板）。只列手机上常用的；没列到的照样可以手打。
enum SlashCommands {
    struct Command: Identifiable, Equatable {
        var name: String
        var hint: String
        var id: String { name }
        /// 点错代价大的（清空 / 退出 / 改写文件）：先问一句再执行。
        var needsConfirm: Bool { ["/clear", "/new", "/quit", "/init"].contains(name) }
    }

    /// 输入框里正在打的命令（`/`、`/mo`）；普通文字、已带参数或多行的不算。
    static func query(in text: String) -> String? {
        guard text.hasPrefix("/"), !text.contains(where: \.isWhitespace) else { return nil }
        return text.lowercased()
    }

    /// 按输入筛选：开头匹配的在前，名字里含有的在后。
    static func matches(_ query: String, in commands: [Command]) -> [Command] {
        let word = query.dropFirst()
        guard !word.isEmpty else { return commands }
        let starts = commands.filter { $0.name.dropFirst().hasPrefix(word) }
        return starts + commands.filter { !starts.contains($0) && $0.name.contains(word) }
    }

    static func commands(for cliTool: String?) -> [Command] {
        switch cliTool {
        case "codex":
            return [
                .init(name: "/model", hint: "切换模型 / 推理强度"),
                .init(name: "/approvals", hint: "改审批模式"),
                .init(name: "/new", hint: "开一个新对话"),
                .init(name: "/compact", hint: "压缩上下文"),
                .init(name: "/diff", hint: "看当前改动"),
                .init(name: "/status", hint: "会话状态 / 用量"),
                .init(name: "/review", hint: "审查当前改动"),
                .init(name: "/init", hint: "生成 AGENTS.md"),
                .init(name: "/mcp", hint: "MCP 工具"),
                .init(name: "/quit", hint: "退出"),
            ]
        case "gemini":
            return [
                .init(name: "/model", hint: "切换模型"),
                .init(name: "/clear", hint: "清空对话"),
                .init(name: "/compress", hint: "压缩上下文"),
                .init(name: "/stats", hint: "用量统计"),
                .init(name: "/memory", hint: "记忆"),
                .init(name: "/tools", hint: "可用工具"),
                .init(name: "/mcp", hint: "MCP 服务"),
                .init(name: "/help", hint: "帮助"),
                .init(name: "/quit", hint: "退出"),
            ]
        default:
            // Claude Code（也是未知 CLI 的兜底）
            return [
                .init(name: "/model", hint: "切换模型"),
                .init(name: "/compact", hint: "压缩上下文"),
                .init(name: "/clear", hint: "清空对话，重新开始"),
                .init(name: "/context", hint: "上下文占用"),
                .init(name: "/cost", hint: "本次花费"),
                .init(name: "/resume", hint: "续接以前的对话"),
                .init(name: "/permissions", hint: "权限规则"),
                .init(name: "/agents", hint: "子代理"),
                .init(name: "/mcp", hint: "MCP 服务"),
                .init(name: "/memory", hint: "编辑记忆文件"),
                .init(name: "/status", hint: "账号 / 模型 / 状态"),
                .init(name: "/review", hint: "审查改动"),
                .init(name: "/init", hint: "生成 CLAUDE.md"),
                .init(name: "/help", hint: "帮助"),
            ]
        }
    }
}
