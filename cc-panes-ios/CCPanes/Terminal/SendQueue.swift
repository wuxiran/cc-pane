import Foundation
import Observation

/// 手机端「待发送」里的一条：文字 + 已上传好的附件路径（电脑上的路径，发送时按粘贴写进终端），
/// 或断网时按下的控制键（`keys` 非 nil，原样写进终端，不按回车）。
struct QueuedMessage: Codable, Equatable, Identifiable, Sendable {
    var id = UUID()
    var text: String
    var paths: [String] = []
    var createdAt = Date()
    /// 断网时按下的按键（esc / ⌃C / Tab…）；nil = 普通消息。
    var keys: String? = nil
    /// 按键的显示名（「esc」）。
    var keyLabel: String? = nil

    static func key(_ bytes: String, label: String) -> QueuedMessage {
        QueuedMessage(text: "", keys: bytes, keyLabel: label)
    }

    var isKey: Bool { keys != nil }

    /// 列表里的一行摘要。
    var summary: String {
        if isKey { return "按键 \(keyLabel ?? "")" }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let files = paths.map { ($0 as NSString).lastPathComponent }
        if files.isEmpty { return trimmed }
        let attached = files.count == 1 ? "📎 \(files[0])" : "📎 \(files.count) 个附件"
        return trimmed.isEmpty ? attached : "\(attached) · \(trimmed)"
    }
}

/// 屏幕上能看出的 CLI 状态。
enum ScreenVerdict: Equatable, Sendable {
    /// 正在跑一轮（Claude Code / Codex / Gemini 的「esc to interrupt / esc to cancel」状态行）。
    case busy
    /// 输入提示符在、没有忙碌状态行：CLI 在等你说话。
    case idle
    /// 看不出来（普通 shell、全屏程序、画面还没到）：交给电脑端上报的状态判断。
    case unknown
}

/// 从终端屏幕最底下几行判断 CLI 是否在跑一轮（纯函数）。宁可判「看不出来」也不乱判忙 / 闲。
///
/// - 忙：底部若干非空行里有一行在「(」之后出现 `esc to interrupt` / `esc to cancel`（不分大小写）。
///   Claude Code `✻ Thinking… (12s · ↑ 1.2k tokens · esc to interrupt)`、
///   Codex `• Working (5s • esc to interrupt)`、Gemini `⠏ Thinking (esc to cancel, 3s)` 都是这个形状；
///   要求在括号里，免得正文里讨论这几个字时误判。
/// - 闲：没有忙碌行，且底部有 CLI 的输入提示行（行首 `>` / `❯` / `›`，可在框线 `│` 里）。
/// - 其余：看不出来。
enum CLIBusyDetector {
    /// 只看最底下这么多非空行（Claude 的状态行上方可能还隔着待办清单 + 输入框 + 脚注）。
    static let scanLines = 16
    static let busyPhrases = ["esc to interrupt", "esc to cancel"]
    private static let promptMarks: Set<Character> = [">", "❯", "›"]

    static func verdict(screen lines: [String]) -> ScreenVerdict {
        let rows = Array(lines.lazy.filter { !$0.trimmingCharacters(in: .whitespaces).isEmpty }.suffix(scanLines))
        if rows.contains(where: isBusyLine) { return .busy }
        if rows.contains(where: isPromptLine) { return .idle }
        return .unknown
    }

    static func isBusyLine(_ line: String) -> Bool {
        let lower = line.lowercased()
        for phrase in busyPhrases {
            guard let hit = lower.range(of: phrase) else { continue }
            if lower[..<hit.lowerBound].contains("(") { return true }
        }
        return false
    }

    /// 输入提示行：去掉框线后以提示符开头，后面是空或空格（`> 你好`、`❯ `、`›`）。编号菜单的 `❯ 1. Yes` 也会命中，
    /// 但菜单另有 `TerminalMenu` 拦着自动发送。
    static func isPromptLine(_ line: String) -> Bool {
        let text = TerminalMenu.strip(line)
        guard let first = text.first, promptMarks.contains(first) else { return false }
        let rest = text.dropFirst()
        return rest.isEmpty || rest.first == " " || rest.first == "\u{00a0}"
    }
}

/// 某一刻的会话情况（屏幕 + 电脑端上报的状态 + 连接）。
struct CLIActivity: Equatable, Sendable {
    var screen: ScreenVerdict = .unknown
    /// 电脑端 `/api/sessions` 的状态原文（thinking / toolRunning / idle / waitingInput …）；nil = 不知道或已过期。
    var status: String?
    /// 屏幕底部认出了选项菜单（权限确认、`/model`…）。
    var menuOpen = false
    /// WebSocket 已连上且可写。
    var connected = true

    /// 电脑端认为在干活（与 cc-panes-core `SessionStatus::is_busy` 同口径）。
    var statusBusy: Bool {
        switch status {
        case "thinking", "toolRunning", "compacting", "active": true
        default: false
        }
    }

    /// 屏幕有明确迹象时信屏幕（实时），否则信电脑端状态（最多晚几秒）。
    var isBusy: Bool {
        switch screen {
        case .busy: true
        case .idle: false
        case .unknown: statusBusy
        }
    }
}

/// 一个会话的发送队列（纯值类型状态机，视图只负责把结果写进终端）。
///
/// - 会话忙（或队列里还有没发的）时，点发送 = 排进队尾，保持先后顺序。
/// - 自动发送：会话不忙、没有菜单、连着、并且已经「闲」够 `settle` 秒，才发队首一条；
///   发完先等它变忙（最多 `busyGrace` 秒，斜杠命令之类可能根本不会忙），再等它闲下来，才轮到下一条。
/// - 菜单在屏幕上时绝不自动发（会被当成选项输入），暂停并提示。
struct SendQueue: Equatable, Sendable {
    enum Stage: Equatable, Sendable {
        /// 可以发下一条（仍需满足空闲条件）。
        case ready
        /// 刚发出一条，等它开始忙。
        case awaitingBusy(since: Date)
        /// 刚发出的那条正在跑，等它结束。
        case awaitingIdle
    }

    /// 为什么现在没自动发。
    enum Hold: Equatable, Sendable {
        case menu, busy, disconnected, inFlight, settling
    }

    /// 连续空闲这么久才自动发（屏幕状态行刷新时可能闪一下）。
    static let settle: TimeInterval = 1.2
    /// 发出后等它变忙的最长时间；超时视为这条已经处理完（命令没触发一轮）。
    static let busyGrace: TimeInterval = 10

    private(set) var items: [QueuedMessage] = []
    private(set) var stage: Stage = .ready
    /// 最近一次观察到「不忙」的起点（nil = 上次看是忙的）。
    private var idleSince: Date?

    init(items: [QueuedMessage] = []) {
        self.items = items
    }

    var isEmpty: Bool { items.isEmpty }
    var count: Int { items.count }

    /// 按控制键时：只有断网（或前面还有断网时排着的）才排队；连着时 esc / ⌃C 就是要立刻打断，照常直发。
    func shouldQueueKey(_ activity: CLIActivity) -> Bool {
        !activity.connected || items.contains(where: \.isKey)
    }

    /// 点发送时：该排队还是直接发？断网、忙、或者前面还有排着的（保持顺序）、或者刚发的那条还没跑完。
    func shouldQueue(_ activity: CLIActivity) -> Bool {
        if !items.isEmpty || activity.isBusy || !activity.connected { return true }
        if case .ready = stage { return false }
        return true
    }

    /// 排进队尾。空消息不排。
    @discardableResult
    mutating func enqueue(_ message: QueuedMessage) -> Bool {
        guard message.isKey || !message.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !message.paths.isEmpty else {
            return false
        }
        items.append(message)
        return true
    }

    /// 直接发出了一条（没进队列）：同样要等它跑完，后面排的才接着发。
    mutating func noteSent(at now: Date) {
        stage = .awaitingBusy(since: now)
        idleSince = nil
    }

    /// 编辑：从队列里拿出来放回输入框。
    mutating func takeForEdit(_ id: UUID) -> QueuedMessage? {
        guard let index = items.firstIndex(where: { $0.id == id }) else { return nil }
        return items.remove(at: index)
    }

    mutating func delete(_ id: UUID) {
        items.removeAll { $0.id == id }
    }

    /// 立即发送 / 打断后发送：拿出来交给视图发，并按「刚发出」等它跑完。
    mutating func takeForSendNow(_ id: UUID, at now: Date) -> QueuedMessage? {
        guard let index = items.firstIndex(where: { $0.id == id }) else { return nil }
        let message = items.remove(at: index)
        noteSent(at: now)
        return message
    }

    /// 当前为什么不自动发（nil = 条件都满足或队列空）。
    /// 队首是断网时按的键：等前一条排队消息跑完、没菜单就发（不等空闲——esc / ⌃C 本来就是要打断）。
    func hold(_ activity: CLIActivity, now: Date) -> Hold? {
        guard let head = items.first else { return nil }
        if !activity.connected { return .disconnected }
        if activity.menuOpen { return .menu }
        switch stage {
        case .awaitingBusy, .awaitingIdle: return .inFlight
        case .ready: break
        }
        if head.isKey { return nil }
        if activity.isBusy { return .busy }
        if let since = idleSince, now.timeIntervalSince(since) >= Self.settle { return nil }
        return .settling
    }

    /// 推进一步：返回此刻该自动发出的那条（并已从队列移除），没有则 nil。定时调用即可（如每 0.5s）。
    mutating func tick(_ activity: CLIActivity, now: Date) -> QueuedMessage? {
        let busy = activity.isBusy || activity.menuOpen
        if busy {
            idleSince = nil
        } else if idleSince == nil {
            idleSince = now
        }
        switch stage {
        case .awaitingBusy(let since):
            if activity.isBusy {
                stage = .awaitingIdle
            } else if now.timeIntervalSince(since) >= Self.busyGrace {
                stage = .ready
            }
        case .awaitingIdle:
            if !activity.isBusy { stage = .ready }
        case .ready:
            break
        }
        guard hold(activity, now: now) == nil, !items.isEmpty else { return nil }
        let next = items.removeFirst()
        if !next.isKey { noteSent(at: now) }
        return next
    }
}

/// 队列条顶上的说明。
enum SendQueueCaption {
    static func text(hold: SendQueue.Hold?, count: Int) -> String {
        switch hold {
        case .disconnected: "网络断了 · \(count) 条等恢复后发送"
        case .menu: "等你先选完菜单 · \(count) 条待发送"
        case .busy, .inFlight, .settling: "正在忙 · \(count) 条空闲后依次发送"
        case nil: "\(count) 条待发送"
        }
    }
}

/// 各会话的发送队列：内存里一份（离开再回到终端页仍在），消息内容按会话存进 UserDefaults（重启 App 仍在）。
/// 发送进度（等变忙 / 等结束）不持久化：重开后从「可以发」开始，仍要满足空闲条件。
@MainActor
@Observable
final class SendQueueStore {
    static let shared = SendQueueStore()
    static let defaultsKey = "ccpanes.sendQueue.v1"

    private(set) var queues: [String: SendQueue] = [:]
    @ObservationIgnored private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        if let data = defaults.data(forKey: Self.defaultsKey),
           let saved = try? JSONDecoder().decode([String: [QueuedMessage]].self, from: data) {
            queues = saved.filter { !$0.value.isEmpty }.mapValues { SendQueue(items: $0) }
        }
    }

    func queue(_ sessionId: String) -> SendQueue { queues[sessionId] ?? SendQueue() }

    /// 会话卡上的「N 条待发」。
    func count(_ sessionId: String) -> Int { queues[sessionId]?.count ?? 0 }

    /// 改某个会话的队列；消息列表变了才落盘。
    @discardableResult
    func update<T>(_ sessionId: String, _ body: (inout SendQueue) -> T) -> T {
        var value = queue(sessionId)
        let before = value.items
        let result = body(&value)
        if value != queues[sessionId] ?? SendQueue() { queues[sessionId] = value }
        if value.items != before { persist() }
        return result
    }

    private func persist() {
        let saved = queues.filter { !$0.value.isEmpty }.mapValues(\.items)
        if let data = try? JSONEncoder().encode(saved) { defaults.set(data, forKey: Self.defaultsKey) }
    }
}
