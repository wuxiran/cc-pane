import Foundation
import Observation

// 终端按键栏末尾的「更多」面板：分组列出更多组合键（控制键 / 导航 / 功能键 / 符号 / Claude Code / Codex / 粘滞修饰键），
// 可把常用的「固定」到主按键栏（持久化）。阅读排版（ReflowInputBar）与原始终端（TerminalKeyBar）共用。
// 按键 → 字节序列是纯数据，单测锁住（TerminalExtraKeysTests）。

/// 粘滞修饰键：点一下锁定，下一个从键盘输入（或面板里点）的键带上它。
enum StickyModifier: String, Equatable, Sendable {
    case control, option

    var symbol: String { self == .control ? "⌃" : "⌥" }
    var label: String { self == .control ? "Control" : "Option" }

    /// 键盘上敲的一个字符带上修饰键后的字节。
    /// - ⌃：字母 → 0x01–0x1a；`@ [ \ ] ^ _ 空格 ?` 按 xterm 约定；其他可打印 ASCII 按 `& 0x1f` 折；非 ASCII 原样。
    /// - ⌥（Meta）：ESC 前缀 + 原字符（readline / Ink 都认 `ESC x` = Alt+x）。
    func apply(toTyped character: Character) -> [UInt8] {
        let utf8 = Array(String(character).utf8)
        switch self {
        case .option:
            return [TerminalKeyBarLayout.esc] + utf8
        case .control:
            guard utf8.count == 1, let byte = utf8.first else { return utf8 }
            switch byte {
            case 0x20, 0x40: return [0x00]          // ⌃Space / ⌃@
            case 0x3f: return [0x7f]                // ⌃? = DEL
            case 0x61...0x7a: return [byte - 0x60]  // a–z
            case 0x21...0x7e: return [byte & 0x1f]  // A–Z [ \ ] ^ _ 等
            default: return utf8
            }
        }
    }

    /// 面板 / 按键栏里的键带上修饰键：⌃ 只折单个可打印字节（多字节序列原样）；⌥ 给每段加 ESC 前缀（已是 ESC 开头的不加）。
    func apply(toKey chunks: [[UInt8]]) -> [[UInt8]] {
        switch self {
        case .control:
            return chunks.map(TerminalKeyBarLayout.applyingControl)
        case .option:
            return chunks.map { chunk in
                chunk.first == TerminalKeyBarLayout.esc || chunk.isEmpty ? chunk : [TerminalKeyBarLayout.esc] + chunk
            }
        }
    }
}

/// 面板里一个键的动作。
enum ExtraKeyAction: Equatable, Sendable {
    /// 原样发出。
    case bytes([UInt8])
    /// 光标类键（Home / End）：普通模式 `ESC [ x`，应用光标模式（DECCKM）`ESC O x`。
    case cursor(UInt8)
    /// 分几段发（中间停一下）：`Esc Esc` 一次写进去会被当成 Alt+Esc。
    case sequence([[UInt8]])
    /// 锁定粘滞修饰键。
    case modifier(StickyModifier)
}

struct ExtraKey: Identifiable, Equatable, Sendable {
    var id: String
    var label: String
    /// 说明（面板里显示在键下方的小字 / 无障碍提示）。
    var hint: String
    var action: ExtraKeyAction
}

struct ExtraKeyGroup: Identifiable, Equatable, Sendable {
    var id: String
    var title: String
    var keys: [ExtraKey]
}

enum ExtraKeyCatalog {
    private static let esc = TerminalKeyBarLayout.esc

    private static func ctrl(_ letter: Character, _ hint: String, id: String? = nil) -> ExtraKey {
        ExtraKey(id: id ?? "ctrl-\(letter)", label: "⌃\(letter.uppercased())", hint: hint,
                 action: .bytes([TerminalKeyBarLayout.control(letter)]))
    }

    private static func csi(_ s: String) -> [UInt8] { [esc, 0x5b] + Array(s.utf8) }

    private static func text(_ s: String, _ hint: String, id: String? = nil) -> ExtraKey {
        ExtraKey(id: id ?? "sym-\(s)", label: s, hint: hint, action: .bytes(Array(s.utf8)))
    }

    static let modifiers = ExtraKeyGroup(id: "modifiers", title: "修饰键", keys: [
        ExtraKey(id: "mod-ctrl", label: "⌃", hint: "锁定 Control，再按键盘上的字母", action: .modifier(.control)),
        ExtraKey(id: "mod-alt", label: "⌥", hint: "锁定 Option（Meta），再按一个键", action: .modifier(.option)),
    ])

    static let control = ExtraKeyGroup(id: "control", title: "控制键", keys: [
        ctrl("a", "行首"), ctrl("e", "行尾"), ctrl("b", "左移一格"), ctrl("d", "删除 / 退出"),
        ctrl("k", "删到行尾"), ctrl("u", "删到行首"), ctrl("w", "删前一个词"), ctrl("y", "粘回删掉的"),
        ctrl("l", "清屏"), ctrl("t", "交换字符"), ctrl("g", "取消"), ctrl("z", "挂起"),
    ])

    static let navigation = ExtraKeyGroup(id: "navigation", title: "导航", keys: [
        ExtraKey(id: "home", label: "Home", hint: "行首", action: .cursor(0x48)),
        ExtraKey(id: "end", label: "End", hint: "行尾", action: .cursor(0x46)),
        ExtraKey(id: "pgup", label: "PgUp", hint: "上一页", action: .bytes(csi("5~"))),
        ExtraKey(id: "pgdn", label: "PgDn", hint: "下一页", action: .bytes(csi("6~"))),
        ExtraKey(id: "alt-left", label: "⌥←", hint: "上一个词", action: .bytes([esc, 0x62])),   // ESC b
        ExtraKey(id: "alt-right", label: "⌥→", hint: "下一个词", action: .bytes([esc, 0x66])),  // ESC f
        ExtraKey(id: "ctrl-left", label: "⌃←", hint: "上一个词（xterm）", action: .bytes(csi("1;5D"))),
        ExtraKey(id: "ctrl-right", label: "⌃→", hint: "下一个词（xterm）", action: .bytes(csi("1;5C"))),
        ExtraKey(id: "del", label: "⌦", hint: "向后删除", action: .bytes(csi("3~"))),
        ExtraKey(id: "alt-backspace", label: "⌥⌫", hint: "删前一个词", action: .bytes([esc, 0x7f])),
    ])

    static let function = ExtraKeyGroup(id: "function", title: "功能键", keys: (1...12).map { n in
        ExtraKey(id: "fn-\(n)", label: "F\(n)", hint: "", action: .bytes(TerminalKeyBarLayout.functionKey(n)))
    })

    static let symbols = ExtraKeyGroup(id: "symbols", title: "符号", keys: [
        text("|", "竖线"), text("~", "波浪号"), text("`", "反引号"), text("/", "斜杠"), text("\\", "反斜杠"),
        text("{", "左花括号"), text("}", "右花括号"), text("[", "左方括号"), text("]", "右方括号"),
        text("<", "小于"), text(">", "大于"), text("$", "美元"), text("&", "与"), text("*", "星号"),
        text(";", "分号"), text("-", "减号"), text("_", "下划线"), text("=", "等号"),
    ])

    /// Claude Code 交互模式快捷键（docs.claude.com「Interactive mode」）。
    static let claude = ExtraKeyGroup(id: "claude", title: "Claude Code", keys: [
        ExtraKey(id: "cc-shift-tab", label: "⇧Tab", hint: "切换模式（自动接受 / plan）", action: .bytes(csi("Z"))),
        ExtraKey(id: "cc-esc-esc", label: "Esc Esc", hint: "回退到之前的消息", action: .sequence([[esc], [esc]])),
        ExtraKey(id: "cc-ctrl-o", label: "⌃O", hint: "详细输出 / 对话记录", action: .bytes([0x0f])),
        ExtraKey(id: "cc-ctrl-r", label: "⌃R", hint: "搜索输入历史", action: .bytes([0x12])),
        ExtraKey(id: "cc-ctrl-t", label: "⌃T", hint: "任务列表", action: .bytes([0x14])),
        ExtraKey(id: "cc-ctrl-b", label: "⌃B", hint: "放到后台运行", action: .bytes([0x02])),
        ExtraKey(id: "cc-ctrl-g", label: "⌃G", hint: "用编辑器写提示词", action: .bytes([0x07])),
        ExtraKey(id: "cc-ctrl-j", label: "⌃J", hint: "换行（不发送）", action: .bytes([0x0a])),
        ExtraKey(id: "cc-alt-p", label: "⌥P", hint: "切换模型", action: .bytes([esc, 0x70])),
        ExtraKey(id: "cc-alt-t", label: "⌥T", hint: "思考开关", action: .bytes([esc, 0x74])),
        text("/", "斜杠命令", id: "cc-slash"),
        text("!", "bash 模式", id: "cc-bang"),
        text("@", "提及文件", id: "cc-at"),
    ])

    /// Codex CLI 快捷键。
    static let codex = ExtraKeyGroup(id: "codex", title: "Codex", keys: [
        ExtraKey(id: "cx-ctrl-t", label: "⌃T", hint: "对话记录", action: .bytes([0x14])),
        ExtraKey(id: "cx-esc-esc", label: "Esc Esc", hint: "编辑上一条消息", action: .sequence([[esc], [esc]])),
        ExtraKey(id: "cx-ctrl-j", label: "⌃J", hint: "换行（不发送）", action: .bytes([0x0a])),
        text("/", "斜杠命令", id: "cx-slash"),
        text("@", "搜索文件", id: "cx-at"),
        text("!", "运行 shell 命令", id: "cx-bang"),
    ])

    /// 面板分组：会话的 CLI 那组排在最前，修饰键随后，其余固定顺序；纯终端两组 CLI 都放最后。
    static func groups(cliTool: String?) -> [ExtraKeyGroup] {
        let base = [control, navigation, function, symbols]
        switch cliTool?.lowercased() {
        case "claude": return [claude, modifiers] + base + [codex]
        case "codex": return [codex, modifiers] + base + [claude]
        default: return [modifiers] + base + [claude, codex]
        }
    }

    static var all: [ExtraKey] { groups(cliTool: nil).flatMap(\.keys) }

    static func key(_ id: String) -> ExtraKey? { all.first { $0.id == id } }

    /// 一个键要发的字节（分段；`sequence` 以外都是一段）。修饰键本身不发字节。
    static func chunks(_ key: ExtraKey, applicationCursor: Bool) -> [[UInt8]] {
        switch key.action {
        case .bytes(let bytes): return [bytes]
        case .cursor(let final): return [[esc, applicationCursor ? 0x4f : 0x5b, final]]
        case .sequence(let parts): return parts
        case .modifier: return []
        }
    }
}

/// 固定到主按键栏的键（UserDefaults，最多 `limit` 个，按固定顺序）。
@MainActor
@Observable
final class TerminalKeyPins {
    static let shared = TerminalKeyPins()
    static let defaultsKey = "ccpanes.terminal.pinnedKeys.v1"
    static let limit = 12

    private(set) var ids: [String]
    @ObservationIgnored private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        ids = (defaults.stringArray(forKey: Self.defaultsKey) ?? []).filter { ExtraKeyCatalog.key($0) != nil }
    }

    var keys: [ExtraKey] { ids.compactMap(ExtraKeyCatalog.key) }

    func contains(_ id: String) -> Bool { ids.contains(id) }

    /// 固定 / 取消固定。满了再固定返回 false。
    @discardableResult
    func toggle(_ id: String) -> Bool {
        if let i = ids.firstIndex(of: id) {
            ids.remove(at: i)
        } else {
            guard ids.count < Self.limit, ExtraKeyCatalog.key(id) != nil else { return false }
            ids.append(id)
        }
        defaults.set(ids, forKey: Self.defaultsKey)
        return true
    }
}
