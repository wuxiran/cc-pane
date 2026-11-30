import Foundation

// Explorer 的另外两块纯数据，对齐桌面：
// - 「任务」模式：web/components/sidebar/taskBoardGroups.ts（等你处理 / 进行中 / 已结束）；
// - 「最近」：web/components/commandPalette/PaletteSessions.tsx::mergePaletteSessions + RecentSessionsSection（最多 30 条）。

enum TaskKind: Equatable, Sendable {
    case error, waiting, working, settled

    /// 任务类状态词（taskBoard.kind.*）；进行中 / 已结束用实时状态词。
    var label: String? {
        switch self {
        case .error: "出错"
        case .waiting: "等待输入"
        case .working, .settled: nil
        }
    }
}

struct TaskItem: Identifiable, Equatable {
    var row: SidebarRow
    var kind: TaskKind
    /// 进入当前分类的时刻；未知为 nil。iPad 拿不到桌面的「状态起点」，用最近活动近似。
    var since: Date?
    var id: String { row.id }
}

struct TaskBoardGroups: Equatable {
    var needsYou: [TaskItem] = []
    var working: [TaskItem] = []
    var settled: [TaskItem] = []
    var total: Int { needsYou.count + working.count + settled.count }

    /// 实时状态分类：出错 / 等待输入 → 等你处理；忙碌 → 进行中；其余 → 已结束。
    /// 桌面另有「跑完未看」（注意标记）进等你处理——那份标记只在桌面本机，iPad 拿不到。
    static func classify(_ row: SidebarRow) -> TaskKind {
        switch row.status {
        case .error: .error
        case .waitingInput: .waiting
        case let status? where status.isBusy: .working
        default: .settled
        }
    }

    static func build(_ rows: [SidebarRow]) -> TaskBoardGroups {
        var groups = TaskBoardGroups()
        for row in rows {
            let kind = classify(row)
            let item = TaskItem(row: row, kind: kind, since: row.lastActivity)
            switch kind {
            case .error, .waiting: groups.needsYou.append(item)
            case .working: groups.working.append(item)
            case .settled: groups.settled.append(item)
            }
        }
        groups.needsYou = byOldest(groups.needsYou)
        groups.working = byOldest(groups.working)
        groups.settled = byOldest(groups.settled)
        return groups
    }

    /// 早的在前（等得最久的排最上）；无时间的沉底，同值保持原序。
    static func byOldest(_ items: [TaskItem]) -> [TaskItem] {
        items.enumerated().sorted { a, b in
            switch (a.element.since, b.element.since) {
            case let (x?, y?) where x != y: return x < y
            case (.some, nil): return true
            case (nil, .some): return false
            default: return a.offset < b.offset
            }
        }.map(\.element)
    }
}

/// 「最近」里的一条：终端里跑过的 CLI 会话（会话索引）或 Agent 对话（对话历史）。
struct RecentSession: Identifiable, Equatable {
    enum Source: Equatable {
        case cli(SessionIndexEntry)
        case chat(AcpHistoryEntry)
    }

    var source: Source
    var title: String
    var time: Int64

    var id: String {
        switch source {
        case .cli(let entry): "s:" + entry.sessionId
        case .chat(let chat): "c:" + chat.acpSessionId
        }
    }

    var isCli: Bool { if case .cli = source { true } else { false } }
    var cwd: String {
        switch source {
        case .cli(let entry): entry.cwd
        case .chat(let chat): chat.cwd
        }
    }

    var sessionId: String {
        switch source {
        case .cli(let entry): entry.sessionId
        case .chat(let chat): chat.acpSessionId
        }
    }

    /// 在终端里手动恢复的命令；不知道写法的 CLI 为 nil。
    var resumeCommand: String? {
        guard case .cli(let entry) = source else { return nil }
        switch entry.cliTool {
        case "claude": return "claude --resume \(entry.sessionId)"
        case "codex": return "codex resume \(entry.sessionId)"
        default: return nil
        }
    }

    /// iPad 能直接恢复的 CLI（启动接口只认 claude / codex）。对话总能续接。
    var resumableTool: CliTool? {
        guard case .cli(let entry) = source else { return nil }
        return CliTool(rawValue: entry.cliTool).flatMap { $0 == .none ? nil : $0 }
    }

    static let limit = 30
    static let maxChats = 50

    /// 两种会话合成一份，按时间倒序；读不出标题的终端会话不列。
    static func merge(index: [SessionIndexEntry], chats: [AcpHistoryEntry], limit: Int = limit) -> [RecentSession] {
        var out: [RecentSession] = []
        for entry in index {
            let title = entry.displayTitle
            guard !title.isEmpty else { continue }
            out.append(RecentSession(source: .cli(entry), title: title, time: entry.mtimeMs))
        }
        for chat in chats.prefix(maxChats) where !chat.acpSessionId.isEmpty {
            let title = chat.title.trimmingCharacters(in: .whitespacesAndNewlines)
            out.append(RecentSession(source: .chat(chat), title: title.isEmpty ? chat.acpSessionId : title,
                                     time: normalizeEpochMs(chat.updatedAt)))
        }
        return Array(out.enumerated().sorted { a, b in
            a.element.time != b.element.time ? a.element.time > b.element.time : a.offset < b.offset
        }.map(\.element).prefix(limit))
    }

    /// 秒 / 毫秒时间戳归一到毫秒；无效为 0。
    static func normalizeEpochMs(_ value: Int64?) -> Int64 {
        guard let value, value > 0 else { return 0 }
        return value < 1_000_000_000_000 ? value * 1000 : value
    }
}
