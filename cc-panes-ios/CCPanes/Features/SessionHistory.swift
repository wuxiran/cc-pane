import Foundation

/// 能按时间归到某一天的行。
protocol HistoryTimed {
    /// 最后活动时间（毫秒）。
    var time: Int64 { get }
}

extension SessionRow: HistoryTimed {}

/// 「全部历史」的一行：终端会话（在跑的和已结束的）、开着的 Agent / 本机对话、已结束的 Agent 对话。
enum SessionHistoryItem: Identifiable, Equatable, HistoryTimed {
    case session(SessionRow)
    case open(HomeSession)
    case chat(AcpHistoryEntry, computerId: String)

    enum Kind: String, CaseIterable, Identifiable {
        case all, terminal, chat
        var id: String { rawValue }
        var label: String {
            switch self {
            case .all: "全部类型"
            case .terminal: "只看终端"
            case .chat: "只看 Agent 对话"
            }
        }
    }

    var id: String {
        switch self {
        case .session(let row): row.id
        case .open(let session): session.id
        case .chat(let entry, let computerId): computerId + "|" + entry.acpSessionId
        }
    }

    var time: Int64 {
        switch self {
        case .session(let row): row.time
        // 开着但没报过时间的按此刻算，不能落到 1970 年那一组
        case .open(let session): Int64((session.updatedAt ?? .now).timeIntervalSince1970 * 1000)
        case .chat(let entry, _): entry.updatedAt ?? entry.createdAt ?? 0
        }
    }

    var computerId: String {
        switch self {
        case .session(let row): row.computerId
        case .open(let session): session.computerId
        case .chat(_, let computerId): computerId
        }
    }

    private var cwd: String? {
        switch self {
        case .session(let row): return row.entry.cwd
        case .chat(let entry, _): return entry.cwd
        case .open(let session):
            switch session.kind {
            case .card(let card): return card.projectPath
            case .chat(let chat): return chat.cwd
            case .local: return nil
            }
        }
    }

    func matches(kind: Kind) -> Bool {
        switch self {
        case .session: kind != .chat
        case .open, .chat: kind != .terminal
        }
    }

    func belongs(to workspace: Workspace) -> Bool {
        if case .session(let row) = self { return WorkspaceHome.belongs(row, to: workspace) }
        return cwd.map { WorkspaceHome.contains(workspace, cwd: $0) } ?? false
    }

    /// query 已经过 `WorkspaceHome.normalizedQuery`。
    func matches(_ query: String) -> Bool {
        if query.isEmpty { return true }
        let texts: [String?]
        switch self {
        case .session(let row): return WorkspaceHome.matches(row, query)
        case .open(let session): texts = [session.title, session.detail, session.tool, cwd]
        case .chat(let entry, _): texts = [entry.title, entry.engineId, cwd]
        }
        return texts.contains { $0?.lowercased().contains(query) == true }
    }
}

extension SessionHome {
    /// 全部历史，按最后活动时间倒序。同一个对话只列一次：开着的 > 在跑的终端 > Agent 对话记录 > 会话索引
    /// （Agent 对话的记录也会出现在 CLI 的会话索引里，不去重会被当成终端再列一遍）。
    static func history(_ sources: [Source], local: [LocalChatListItem] = [],
                        book: SessionMarkBook) -> [SessionHistoryItem] {
        var items: [SessionHistoryItem] = local.map { .open(HomeSession(local: $0)) }
        for source in sources {
            var taken = Set(source.chats.filter { AcpChatPhase($0.status) != .exited }.compactMap(\.acpSessionId))
            for session in sessions(source, book: book) where !session.isTerminal { items.append(.open(session)) }
            for row in source.rows where row.live != nil && taken.insert(row.entry.sessionId).inserted {
                items.append(.session(row))
            }
            for entry in source.chatHistory where taken.insert(entry.acpSessionId).inserted {
                items.append(.chat(entry, computerId: source.computerId))
            }
            for row in source.rows where row.live == nil && taken.insert(row.entry.sessionId).inserted {
                items.append(.session(row))
            }
        }
        return items.sorted { $0.time != $1.time ? $0.time > $1.time : $0.id < $1.id }
    }
}
