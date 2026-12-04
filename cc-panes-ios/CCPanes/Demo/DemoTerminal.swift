import Foundation

/// 演示终端的本机回显：把输入栏 / 按键栏发来的字节变成「终端输出」，不执行任何东西。
/// - 可打印字符原样回显，退格删一个字；
/// - 回车：CLI 会话把这句话作为一轮「> 输入」记进画面并给出演示说明，然后重画输入框；shell 打印说明后给新提示符；
/// - ⌃C 清空当前行；方向键 / esc / ⇧Tab 等控制序列忽略；括号粘贴的标记去掉。
struct DemoTerminalEcho: Equatable, Sendable {
    enum Style: Equatable, Sendable {
        /// Claude Code / Codex：画面底部是「横线 + > 输入行 + 横线 + 脚注」的输入框，光标停在输入行。
        case agent
        /// 普通 shell：`$ ` 提示符。
        case shell
    }

    let style: Style
    let cols: Int
    private(set) var line = ""

    init(style: Style, cols: Int = DemoCatalog.geometry.cols) {
        self.style = style
        self.cols = cols
    }

    static let notice = "演示模式：输入只在手机上回显，没有发送到任何电脑，也不会执行。"

    var rule: String { "\u{1B}[2m" + String(repeating: "─", count: max(10, cols - 2)) + "\u{1B}[0m" }

    /// 输入框（agent）/ 提示符（shell）。agent 画完后光标回到输入行 `> ` 之后。
    var prompt: String {
        switch style {
        case .agent:
            return rule + "\r\n> \r\n" + rule + "\r\n\u{1B}[2m  ? for shortcuts\u{1B}[0m\u{1B}[2A\u{1B}[3G"
        case .shell:
            return "\u{1B}[32m$\u{1B}[0m "
        }
    }

    /// 喂一段输入，返回应写进终端的回显。
    mutating func feed(_ input: String) -> String {
        var out = ""
        var scalars = Array(input.replacingOccurrences(of: "\u{1B}[200~", with: "")
            .replacingOccurrences(of: "\u{1B}[201~", with: "").unicodeScalars)
        var i = 0
        while i < scalars.count {
            let scalar = scalars[i]
            switch scalar {
            case "\u{1B}":
                // 跳过整个控制序列：ESC [ … 终止字节 / ESC O x / 单独的 esc
                i += 1
                if i < scalars.count, scalars[i] == "[" {
                    i += 1
                    while i < scalars.count, !(0x40...0x7E).contains(scalars[i].value) { i += 1 }
                } else if i < scalars.count, scalars[i] == "O" {
                    i += 1
                }
            case "\r", "\n":
                out += submit()
                // \r\n 只算一次回车
                if scalar == "\r", i + 1 < scalars.count, scalars[i + 1] == "\n" { i += 1 }
            case "\u{7F}", "\u{08}":
                if !line.isEmpty {
                    line.removeLast()
                    out += "\u{08} \u{08}"
                }
            case "\u{03}":
                line = ""
                out += style == .agent ? "\r\u{1B}[K> " : "^C\r\n" + prompt
            default:
                if scalar.value >= 0x20 {
                    line.unicodeScalars.append(scalar)
                    out.unicodeScalars.append(scalar)
                }
            }
            i += 1
        }
        scalars.removeAll()
        return out
    }

    private mutating func submit() -> String {
        let text = line.trimmingCharacters(in: .whitespaces)
        line = ""
        switch style {
        case .agent:
            guard !text.isEmpty else { return "" }
            // 回到输入框上沿、清掉旧框，把这一轮记进画面，再重画输入框
            return "\r\u{1B}[1A\u{1B}[J"
                + "\u{1B}[2m> \u{1B}[0m\u{1B}[1m\(text)\u{1B}[0m\r\n\r\n"
                + "\u{1B}[38;5;174m●\u{1B}[0m \(Self.notice)\r\n\r\n"
                + prompt
        case .shell:
            guard !text.isEmpty else { return "\r\n" + prompt }
            return "\r\n\u{1B}[2m(\(Self.notice))\u{1B}[0m\r\n" + prompt
        }
    }
}

/// 演示终端的输出记录：录屏 + 之后的回显，按 UTF-8 字节计序号（与真实输出帧 `endSeq` 同口径），
/// 恢复快照与 WS 回显都从这里取，离开再进来回显还在。进程内共享，退出演示时清空。
final class DemoTerminalStore: @unchecked Sendable {
    static let shared = DemoTerminalStore()

    private struct Entry {
        var text: String
        var echo: DemoTerminalEcho
        var bytes: UInt64 { UInt64(text.utf8.count) }
    }

    private let lock = NSLock()
    private var entries: [String: Entry] = [:]
    private let loader: @Sendable (String) -> String

    init(loader: @escaping @Sendable (String) -> String = { DemoRecording.load($0) }) {
        self.loader = loader
    }

    func reset() {
        lock.lock()
        entries.removeAll()
        lock.unlock()
    }

    /// 录屏名 / 风格：内置会话按目录，新建的会话按 CLI。
    static func recording(for sessionId: String) -> (name: String, style: DemoTerminalEcho.Style) {
        if let session = DemoCatalog.session(sessionId) {
            return (session.recording, session.cliTool == nil ? .shell : .agent)
        }
        let tool = DemoServer.shared.createdTool(sessionId)
        switch tool {
        case "claude": return ("claude-welcome", .agent)
        case "codex": return ("codex-welcome", .agent)
        default: return ("shell-welcome", .shell)
        }
    }

    private func entry(_ sessionId: String) -> Entry {
        if let entry = entries[sessionId] { return entry }
        let (name, style) = Self.recording(for: sessionId)
        let entry = Entry(text: loader(name), echo: DemoTerminalEcho(style: style))
        entries[sessionId] = entry
        return entry
    }

    /// 全部输出与末尾序号。
    func snapshot(_ sessionId: String) -> (text: String, endSeq: UInt64) {
        lock.lock()
        defer { lock.unlock() }
        let entry = entry(sessionId)
        return (entry.text, entry.bytes)
    }

    /// 用户输入：返回回显与它之后的末尾序号（没有可回显的返回 nil）。
    func input(_ sessionId: String, _ data: String) -> (text: String, endSeq: UInt64)? {
        lock.lock()
        defer { lock.unlock() }
        var entry = entry(sessionId)
        let out = entry.echo.feed(data)
        guard !out.isEmpty else {
            entries[sessionId] = entry
            return nil
        }
        entry.text += out
        entries[sessionId] = entry
        return (out, entry.bytes)
    }
}

/// 演示会话的「WebSocket」：握手即成功，输入交给 `DemoTerminalStore` 回显成输出帧。
final class DemoTerminalChannel: TerminalChannel, @unchecked Sendable {
    private let sessionId: String
    private let store: DemoTerminalStore
    private let lock = NSLock()
    private var continuation: AsyncStream<TerminalEvent>.Continuation?

    init(sessionId: String, store: DemoTerminalStore = .shared) {
        self.sessionId = sessionId
        self.store = store
    }

    func open() -> AsyncStream<TerminalEvent> {
        let (stream, continuation) = AsyncStream<TerminalEvent>.makeStream()
        lock.lock()
        self.continuation = continuation
        lock.unlock()
        continuation.yield(.opened)
        return stream
    }

    func sendInput(_ data: String) {
        guard let echo = store.input(sessionId, data) else { return }
        lock.lock()
        let continuation = self.continuation
        lock.unlock()
        continuation?.yield(.output(echo.text, endSeq: echo.endSeq))
    }

    func sendResize(cols: Int, rows: Int) {}

    func close() {
        lock.lock()
        let continuation = self.continuation
        self.continuation = nil
        lock.unlock()
        continuation?.finish()
    }
}
