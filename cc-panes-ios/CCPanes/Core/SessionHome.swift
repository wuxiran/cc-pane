import Foundation

// 「会话」首页的纯逻辑：把终端、Agent 对话、本机对话和历史合成一份列表。
//
// 规则：
// - 同一个对话只出现一次（按 CLI 对话 id 去重；在跑的优先于历史）；
// - 派活的会话（leader）固定在「团队」一栏，worker 只列在它下面，不进「做完未看 / 进行中 / 空闲」，
//   开再多 worker 也不会把 leader 挤走；只有等你处理的 worker 会另外出现在「需要你」；
// - 「进行中」只放真在跑的，开着但没在干活的进「空闲」；
// - 「团队」的顺序只看置顶和名称，不随 worker 的动静跳来跳去。

/// 一行会话的状态（全 App 只用这一套词）。
enum HomeSessionState: Equatable, Sendable {
    case approval, waiting, failed, running, unread, idle, offline

    var label: String {
        switch self {
        case .approval: "审批"
        case .waiting: "等你"
        case .failed: "失败"
        case .running: "运行中"
        case .unread: "做完"
        case .idle: "空闲"
        case .offline: "离线"
        }
    }

    var needsYou: Bool { self == .approval || self == .waiting || self == .failed }
}

/// 首页的一行（在跑的会话；历史另用 `HomeRecent`）。
struct HomeSession: Identifiable, Equatable, Sendable {
    enum Kind: Equatable, Sendable {
        case card(MirrorCard)
        case chat(AcpChatSummary)
        case local(LocalChatListItem)
    }

    var computerId: String
    var kind: Kind
    var title: String
    /// 最近进展（没有就空）。
    var detail = ""
    /// 用户最后发的一句话（「你：…」）；没有时为 nil。
    var lastPrompt: String?
    var project: String?
    var tool: String?
    /// 跑它的环境（运行配置短名）；认不出为 nil。
    var environment: String? = nil
    var state: HomeSessionState
    var updatedAt: Date?
    var pinned = false
    /// 这个会话是 worker 时，派活给它的会话（master 已结束时只有名字）。
    var leaderTitle: String?
    /// 副标题：你最后说的话优先，其次最近进展。worker 收到的话是 leader 派的，不当成你说的。
    var subtitle: String { leaderTitle == nil ? lastPrompt ?? detail : detail }

    /// 终端 = PTY 会话 id；对话 = chatId。
    var sessionId: String {
        switch kind {
        case .card(let card): card.sessionId
        case .chat(let chat): chat.chatId
        case .local(let item): item.id
        }
    }
    var id: String { computerId + "|" + sessionId }
    var isTerminal: Bool { if case .card(let card) = kind { !card.isAgentChat } else { false } }
    var card: MirrorCard? { if case .card(let card) = kind { card } else { nil } }
}

extension HomeSession {
    init(local item: LocalChatListItem) {
        self.init(computerId: LocalChatListItem.computerId, kind: .local(item), title: item.title,
                  detail: item.preview, project: item.modelId,
                  state: item.isGenerating ? .running : (item.hasError ? .failed : .idle), updatedAt: item.updatedAt)
    }
}

/// 一个 leader 和它派出去的 worker。
struct HomeTeam: Identifiable, Equatable, Sendable {
    /// nil = leader 已经结束，只剩 worker。
    var leader: HomeSession?
    var group: OrchestrationGroup
    /// 在跑的 worker 的标题（会话 id → 首页其他栏用的同一个标题）。
    var titles: [String: String] = [:]

    var id: String { group.listId }
    func title(of worker: OrchestrationWorker) -> String {
        worker.card.flatMap { titles[$0.sessionId] } ?? worker.title
    }
    var title: String { leader?.title ?? group.title }
    var active: [OrchestrationWorker] { group.workers.filter { $0.state.isActive || $0.isOpen } }
    var finished: [OrchestrationWorker] { group.workers.filter { !($0.state.isActive || $0.isOpen) } }

    /// 「3 个 worker · 1 等你 · 2 在跑」；在跑的都没了就说「都结束了」。
    var summary: String {
        let counts = group.counts
        var parts = ["\(counts.total) 个 worker"]
        if counts.waiting > 0 { parts.append("\(counts.waiting) 等你") }
        if counts.running > 0 { parts.append("\(counts.running) 在跑") }
        if counts.idle > 0 { parts.append("\(counts.idle) 空闲") }
        if counts.done > 0, !active.isEmpty { parts.append("\(counts.done) 完成") }
        if counts.failed > 0 { parts.append("\(counts.failed) 失败") }
        if active.isEmpty { parts.append("都结束了") }
        return parts.joined(separator: " · ")
    }
}

/// 「最近」：已经结束、可以接着聊的对话。
enum HomeRecent: Identifiable, Equatable {
    case session(SessionRow)
    case chat(AcpHistoryEntry, computerId: String)

    var id: String {
        switch self {
        case .session(let row): row.id
        case .chat(let entry, let computerId): computerId + "|" + entry.acpSessionId
        }
    }

    var time: Int64 {
        switch self {
        case .session(let row): row.time
        case .chat(let entry, _): entry.updatedAt ?? 0
        }
    }
}

struct SessionHome: Equatable {
    var needsYou: [HomeSession] = []
    var teams: [HomeTeam] = []
    var unread: [HomeSession] = []
    var active: [HomeSession] = []
    /// 开着但此刻没在干活（含出错的、离线电脑上的）。
    var idle: [HomeSession] = []
    var recent: [HomeRecent] = []

    var isEmpty: Bool { needsYou.isEmpty && teams.isEmpty && unread.isEmpty && active.isEmpty && idle.isEmpty && recent.isEmpty }

    static let recentLimit = 15

    /// 一台电脑的原始数据。
    struct Source {
        var computerId: String
        var online = true
        var cards: [MirrorCard] = []
        var chats: [AcpChatSummary] = []
        var chatHistory: [AcpHistoryEntry] = []
        var rows: [SessionRow] = []
        var orchestration = OrchestrationIndex.empty
    }

    /// `only` 非 nil = 只看这些会话（按桌面布局筛选），此时不列「最近」。
    static func build(_ sources: [Source], local: [LocalChatListItem] = [], book: SessionMarkBook,
                      only: Set<String>? = nil, now: Date = .now) -> SessionHome {
        var home = SessionHome()
        for source in sources { home.add(source, book: book, only: only, now: now) }
        if only == nil {
            for item in local {
                home.place(HomeSession(local: item))
            }
        }
        home.needsYou.sort(by: newerFirst)
        home.unread.sort(by: newerFirst)
        let byPin = { (a: HomeSession, b: HomeSession) in a.pinned != b.pinned ? a.pinned : newerFirst(a, b) }
        home.active.sort(by: byPin)
        home.idle.sort(by: byPin)
        home.teams.sort { a, b in
            if (a.leader == nil) != (b.leader == nil) { return a.leader != nil }
            let pinA = a.leader?.pinned == true, pinB = b.leader?.pinned == true
            if pinA != pinB { return pinA }
            let order = a.title.localizedStandardCompare(b.title)
            return order == .orderedSame ? a.id < b.id : order == .orderedAscending
        }
        home.recent = Array(home.recent.sorted { $0.time != $1.time ? $0.time > $1.time : $0.id < $1.id }
            .prefix(recentLimit))
        return home
    }

    private static func newerFirst(_ a: HomeSession, _ b: HomeSession) -> Bool {
        let x = a.updatedAt ?? .distantPast, y = b.updatedAt ?? .distantPast
        return x != y ? x > y : a.id < b.id
    }

    private mutating func place(_ session: HomeSession) {
        switch session.state {
        case .running: active.append(session)
        case .unread: unread.append(session)
        default: idle.append(session)
        }
    }

    private mutating func add(_ source: Source, book: SessionMarkBook, only: Set<String>?, now: Date) {
        let key = { (id: String) in SessionMarkBook.key(computerId: source.computerId, sessionId: id) }
        let masters = Set(source.orchestration.groups.compactMap { $0.master?.sessionId })
        let sessions = Self.sessions(source, book: book, masters: masters)
            .filter { only?.contains($0.sessionId) ?? true }
        let byId = Dictionary(sessions.map { ($0.sessionId, $0) }, uniquingKeysWith: { a, _ in a })

        // 「直接派发」没有 leader，按普通会话列；leader 已结束的组只在还有 worker 活着时保留
        let groups = source.orchestration.groups.filter { group in
            switch group.kind {
            case .live: group.master.map { byId[$0.sessionId] != nil } ?? false
            case .ended: group.workers.contains { $0.card.map { byId[$0.sessionId] != nil } ?? false }
            case .direct: false
            }
        }
        var leaderOf: [String: String] = [:]
        var leaders = Set<String>()
        for group in groups {
            let leader = group.master.flatMap { byId[$0.sessionId] }
            if let leader { leaders.insert(leader.sessionId) }
            for worker in group.workers {
                if let id = worker.card?.sessionId { leaderOf[id] = leader?.title ?? group.title }
            }
            if let leader, book.isHidden(key(leader.sessionId), at: now) { continue }
            let titles = group.workers.compactMap { worker in
                worker.card.flatMap { byId[$0.sessionId] }.map { ($0.sessionId, $0.title) }
            }
            teams.append(HomeTeam(leader: leader, group: group,
                                  titles: Dictionary(titles, uniquingKeysWith: { a, _ in a })))
        }

        for session in sessions {
            var session = session
            session.leaderTitle = leaderOf[session.sessionId]
            if session.state.needsYou {
                // 稍后提醒 / 归档的不打扰
                if !book.isHidden(key(session.sessionId), at: now) { needsYou.append(session) }
                continue
            }
            if session.leaderTitle != nil || leaders.contains(session.sessionId) { continue }
            if book.isHidden(key(session.sessionId), at: now) { continue }
            place(session)
        }

        guard only == nil else { return }
        var taken = Set(source.chats.compactMap(\.acpSessionId))
        for entry in source.chatHistory where taken.insert(entry.acpSessionId).inserted {
            recent.append(.chat(entry, computerId: source.computerId))
        }
        for row in source.rows where row.live == nil && taken.insert(row.entry.sessionId).inserted {
            recent.append(.session(row))
        }
    }

    /// 一台电脑上在跑的全部会话；桌面标签里的对话和对话列表里的同一个对话只留一行。
    static func sessions(_ source: Source, book: SessionMarkBook, masters: Set<String> = []) -> [HomeSession] {
        let rowByLive = Dictionary(source.rows.compactMap { row in row.live.map { ($0.sessionId, row) } },
                                   uniquingKeysWith: { a, _ in a })
        let chatById = Dictionary(source.chats.map { ($0.chatId, $0) }, uniquingKeysWith: { a, _ in a })
        var seen = Set<String>()
        var out: [HomeSession] = []

        func state(_ base: HomeSessionState, _ id: String) -> HomeSessionState {
            guard source.online else { return .offline }
            let unread = book.isUnread(SessionMarkBook.key(computerId: source.computerId, sessionId: id))
            return base == .idle && unread ? .unread : base
        }

        for card in source.cards where card.phase != .exited && seen.insert(card.sessionId).inserted {
            let row = rowByLive[card.sessionId]
            let chat = chatById[card.sessionId]
            let base: HomeSessionState = chat.map(chatState) ?? {
                switch card.phase {
                case .waiting: card.isAgentChat ? .approval : .waiting
                case .running: .running
                case .failed: .failed
                case .idle, .exited: .idle
                }
            }()
            let title = title(card, row: row)
            out.append(HomeSession(
                computerId: source.computerId, kind: .card(card), title: title, detail: row?.summary ?? "",
                lastPrompt: LastPrompt.line(card.info.lastPrompt ?? chat?.lastPrompt, title: title), project: card.projectName, tool: card.cliTool,
                environment: row?.environment, state: state(base, card.sessionId),
                updatedAt: dateFromMillis(card.info.lastOutputAt ?? chat?.updatedAt ?? card.info.updatedAt),
                pinned: book.isPinned(SessionMarkBook.key(computerId: source.computerId, sessionId: card.sessionId))))
        }
        for chat in source.chats where seen.insert(chat.chatId).inserted {
            // Bot 平时在通讯录里；等你处理、或带着 worker 时才来首页
            if chat.isBot, chat.pendingTotal == 0, !masters.contains(chat.chatId) { continue }
            if AcpChatPhase(chat.status) == .exited { continue }
            out.append(HomeSession(
                computerId: source.computerId, kind: .chat(chat), title: chat.displayTitle,
                lastPrompt: chat.lastPromptLine, project: chat.cwd.map(pathBasename), tool: chat.engineId, state: state(chatState(chat), chat.chatId),
                updatedAt: dateFromMillis(chat.updatedAt),
                pinned: book.isPinned(SessionMarkBook.key(computerId: source.computerId, sessionId: chat.chatId))))
        }
        return out
    }

    static func chatState(_ chat: AcpChatSummary) -> HomeSessionState {
        if (chat.pendingPermissions ?? 0) > 0 { return .approval }
        if (chat.pendingQuestions ?? 0) > 0 { return .waiting }
        switch AcpChatPhase(chat.status) {
        case .generating, .starting: return .running
        case .failed: return .failed
        default: return .idle
        }
    }

    /// 自己起过名的用那个名字；标签名只是目录名时，换成这个对话在做的事。
    static func title(_ card: MirrorCard, row: SessionRow?) -> String {
        let name = card.displayTitle
        guard card.tab?.titleRenamed != true, let task = row.flatMap({ nonEmpty($0.title) }) else { return name }
        let generic = [card.projectName, card.projectPath.map(pathBasename)].compactMap { $0 }
        return generic.contains(name) ? task : name
    }
}
