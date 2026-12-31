import Foundation
import Observation

/// 手机本地给一个会话做的标记：做完未读 / 置顶 / 归档 / 稍后提醒。
/// 电脑端没有这些概念，只存在本机（UserDefaults），按「电脑 id + 会话 id」区分。
struct SessionMark: Codable, Equatable, Sendable {
    /// 上一次看到的相位（`SessionPhase.rawValue`）；nil = 还没观察过。
    var lastPhase: Int?
    var unread = false
    var pinned = false
    var archived = false
    var snoozedUntil: Date?
    /// 最近一次在镜像里看到它（粗粒度更新，剪枝用）。
    var lastSeen: Date

    func isSnoozed(at now: Date) -> Bool { snoozedUntil.map { $0 > now } ?? false }
    /// 不在主列表里显示：已归档，或稍后提醒还没到点。
    func isHidden(at now: Date) -> Bool { archived || isSnoozed(at: now) }
}

/// 「稍后提醒」的预设时长。
enum SnoozeOption: String, CaseIterable, Identifiable, Sendable {
    case oneHour, threeHours, tomorrowMorning
    var id: String { rawValue }

    var label: String {
        switch self {
        case .oneHour: "1 小时后"
        case .threeHours: "3 小时后"
        case .tomorrowMorning: "明天上午 9 点"
        }
    }

    func date(from now: Date, calendar: Calendar = .current) -> Date {
        switch self {
        case .oneHour: return now.addingTimeInterval(3600)
        case .threeHours: return now.addingTimeInterval(3 * 3600)
        case .tomorrowMorning:
            let today = calendar.startOfDay(for: now)
            let tomorrow = calendar.date(byAdding: .day, value: 1, to: today) ?? today.addingTimeInterval(86_400)
            return calendar.date(bySettingHour: 9, minute: 0, second: 0, of: tomorrow) ?? tomorrow.addingTimeInterval(9 * 3600)
        }
    }
}

/// 全部会话标记 + 状态转移（纯值，便于测试）。
///
/// 做完未读：观察到某终端会话上一轮还在「运行」、这一轮变成空闲 / 等待输入 / 已退出，且用户此刻没在看它 → 未读；
/// 打开它的终端（或手动标记）→ 已读。稍后提醒到点后重新出现并标为未读。
/// Agent 对话按对话活列表里的状态判断（含没有桌面标签的）；活列表没拉到时只留着标记，不判断。Bot 在通讯录里，不算。
struct SessionMarkBook: Codable, Equatable, Sendable {
    /// 会话从镜像里消失多久后删掉它的标记（一次拉取失败不至于把置顶 / 归档都清掉）。
    static let pruneGrace: TimeInterval = 3600
    /// `lastSeen` 的刷新粒度：避免每 5 秒一轮都写盘。
    static let seenGranularity: TimeInterval = 300

    var marks: [String: SessionMark] = [:]

    static func key(computerId: String, sessionId: String) -> String { computerId + "|" + sessionId }

    func mark(_ key: String) -> SessionMark? { marks[key] }
    func isUnread(_ key: String) -> Bool { marks[key]?.unread == true }
    func isPinned(_ key: String) -> Bool { marks[key]?.pinned == true }
    func isHidden(_ key: String, at now: Date) -> Bool { marks[key]?.isHidden(at: now) == true }

    // MARK: 观察

    /// 一台电脑的一轮镜像结果。`viewing` = 用户正在看的会话 id（终端页在前台）。
    mutating func observe(computerId: String, cards: [MirrorCard], chats: [AcpChatSummary] = [],
                          viewing: Set<String>, now: Date) {
        let chatPhase = Dictionary(chats.filter { !$0.isBot }.map { ($0.chatId, Self.phase($0)) },
                                   uniquingKeysWith: { a, _ in a })
        /// phase nil = 状态不知道（活列表里没有的对话卡）。
        var seen: [(id: String, phase: SessionPhase?)] = cards.map { card in
            (card.sessionId, card.isAgentChat ? chatPhase[card.sessionId] : card.phase)
        }
        seen += chats.compactMap { chat in chatPhase[chat.chatId].map { (chat.chatId, $0) } }
        var present = Set<String>()
        for (sessionId, phase) in seen {
            let key = Self.key(computerId: computerId, sessionId: sessionId)
            guard present.insert(key).inserted else { continue }
            var mark = marks[key] ?? SessionMark(lastSeen: now)
            let tracksUnread = phase != nil
            if let phase {
                if viewing.contains(sessionId) {
                    mark.unread = false
                } else if mark.lastPhase.flatMap(SessionPhase.init(rawValue:)) == .running, phase != .running {
                    mark.unread = true
                }
                mark.lastPhase = phase.rawValue
            }
            if let until = mark.snoozedUntil, until <= now {
                mark.snoozedUntil = nil
                if tracksUnread && !viewing.contains(sessionId) { mark.unread = true }
            }
            if now.timeIntervalSince(mark.lastSeen) > Self.seenGranularity { mark.lastSeen = now }
            marks[key] = mark
        }
        prune(computerId: computerId, keeping: present, now: now)
    }

    static func phase(_ chat: AcpChatSummary) -> SessionPhase {
        switch AcpChatPhase(chat.status) {
        case .exited, .failed: .exited
        case _ where chat.pendingTotal > 0: .waiting
        case .starting, .generating: .running
        case .ready, .other: .idle
        }
    }

    /// iPhone「会话」角标里做完未看的 Agent 对话数（等你处理的另算，收起来的不算）。
    func unreadChats(computerId: String, chats: [AcpChatSummary], now: Date) -> Int {
        chats.filter { chat in
            let key = Self.key(computerId: computerId, sessionId: chat.chatId)
            return !chat.isBot && Self.phase(chat) == .idle && isUnread(key) && !isHidden(key, at: now)
        }.count
    }

    /// 删掉这台电脑上已经消失超过宽限期的会话标记。
    mutating func prune(computerId: String, keeping present: Set<String>, now: Date) {
        let prefix = computerId + "|"
        for (key, mark) in marks where key.hasPrefix(prefix) && !present.contains(key)
            && now.timeIntervalSince(mark.lastSeen) > Self.pruneGrace {
            marks[key] = nil
        }
    }

    // MARK: 手动操作

    private mutating func edit(_ key: String, now: Date, _ body: (inout SessionMark) -> Void) {
        var mark = marks[key] ?? SessionMark(lastSeen: now)
        body(&mark)
        marks[key] = mark
    }

    mutating func setUnread(_ key: String, _ unread: Bool, now: Date) {
        guard unread || marks[key]?.unread == true else { return }
        edit(key, now: now) { $0.unread = unread }
    }

    /// 打开了终端 / 对话：所有电脑上同 id 的会话都算已读（页面只知道会话 id）。
    mutating func markRead(sessionId: String) {
        let suffix = "|" + sessionId
        for (key, mark) in marks where mark.unread && key.hasSuffix(suffix) { marks[key]?.unread = false }
    }

    mutating func setPinned(_ key: String, _ pinned: Bool, now: Date) {
        edit(key, now: now) { $0.pinned = pinned }
    }

    /// 归档只是在手机上收起来，不关会话。
    mutating func setArchived(_ key: String, _ archived: Bool, now: Date) {
        edit(key, now: now) {
            $0.archived = archived
            if archived { $0.snoozedUntil = nil }
        }
    }

    mutating func snooze(_ key: String, until: Date?, now: Date) {
        edit(key, now: now) { $0.snoozedUntil = until }
    }

    // MARK: 排列

    /// 主列表里的卡：去掉已归档 / 稍后提醒中的，置顶的提到最前（其余保持原顺序）。
    func arrange(_ cards: [MirrorCard], computerId: String, now: Date) -> [MirrorCard] {
        let shown = cards.filter { !isHidden(Self.key(computerId: computerId, sessionId: $0.sessionId), at: now) }
        let pinned = shown.filter { isPinned(Self.key(computerId: computerId, sessionId: $0.sessionId)) }
        return pinned + shown.filter { !isPinned(Self.key(computerId: computerId, sessionId: $0.sessionId)) }
    }

    func arrange(_ group: MirrorGroup, now: Date) -> MirrorGroup {
        var out = group
        out.cards = arrange(group.cards, computerId: group.computerId, now: now)
        return out
    }

    /// 一张卡 + 所在电脑 + 它的标记（未读 / 收起入口的列表项）。
    struct Marked: Equatable, Identifiable {
        var computerId: String
        var card: MirrorCard
        var mark: SessionMark
        var id: String { SessionMarkBook.key(computerId: computerId, sessionId: card.sessionId) }
    }

    /// 这些组里被收起来的卡（「已归档」/「稍后提醒」入口）。
    func hidden(in groups: [MirrorGroup], now: Date) -> (archived: [Marked], snoozed: [Marked]) {
        var archived: [Marked] = [], snoozed: [Marked] = []
        for group in groups {
            for card in group.cards {
                let key = Self.key(computerId: group.computerId, sessionId: card.sessionId)
                guard let mark = marks[key] else { continue }
                if mark.archived {
                    archived.append(Marked(computerId: group.computerId, card: card, mark: mark))
                } else if mark.isSnoozed(at: now) {
                    snoozed.append(Marked(computerId: group.computerId, card: card, mark: mark))
                }
            }
        }
        snoozed.sort { ($0.mark.snoozedUntil ?? .distantFuture) < ($1.mark.snoozedUntil ?? .distantFuture) }
        return (archived, snoozed)
    }

    /// 主列表里可见的未读卡（带所在电脑）。
    func unread(in groups: [MirrorGroup], now: Date) -> [Marked] {
        groups.flatMap { group in
            group.cards.compactMap { card in
                let key = Self.key(computerId: group.computerId, sessionId: card.sessionId)
                guard let mark = marks[key], mark.unread, !mark.isHidden(at: now), !card.isAgentChat else { return nil }
                return Marked(computerId: group.computerId, card: card, mark: mark)
            }
        }
    }

    /// 「终端」tab 角标：等待输入或做完未读的终端会话数（同一个会话只算一次；收起来的不算）。
    func badgeCount(computerId: String, cards: [MirrorCard], now: Date) -> Int {
        cards.filter { card in
            guard !card.isAgentChat else { return false }
            let key = Self.key(computerId: computerId, sessionId: card.sessionId)
            return !isHidden(key, at: now) && (card.phase == .waiting || isUnread(key))
        }.count
    }
}

/// 会话标记的存储（本机 UserDefaults）+ 正在看哪些会话。ConnectionHub 每轮镜像拉取后喂给它。
@MainActor
@Observable
final class SessionMarks {
    static let storageKey = "ccpanes.sessionMarks.v1"

    private(set) var book: SessionMarkBook
    /// 正在前台显示的终端 / 对话（会话 id → 打开的页面数；iPad 可能同一会话开两格）。
    @ObservationIgnored private var viewing: [String: Int] = [:]
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private var seeded = false

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        if let data = defaults.data(forKey: Self.storageKey),
           let book = try? JSONDecoder().decode(SessionMarkBook.self, from: data) {
            self.book = book
        } else {
            book = SessionMarkBook()
        }
    }

    func key(_ computerId: String, _ sessionId: String) -> String {
        SessionMarkBook.key(computerId: computerId, sessionId: sessionId)
    }

    func isUnread(_ computerId: String, _ sessionId: String) -> Bool { book.isUnread(key(computerId, sessionId)) }
    func isPinned(_ computerId: String, _ sessionId: String) -> Bool { book.isPinned(key(computerId, sessionId)) }

    func observe(computerId: String, cards: [MirrorCard], chats: [AcpChatSummary] = [], now: Date = .now) {
        update { $0.observe(computerId: computerId, cards: cards, chats: chats, viewing: Set(viewing.keys), now: now) }
    }

    func beginViewing(_ sessionId: String) {
        viewing[sessionId, default: 0] += 1
        update { $0.markRead(sessionId: sessionId) }
    }

    func endViewing(_ sessionId: String) {
        let left = (viewing[sessionId] ?? 1) - 1
        viewing[sessionId] = left > 0 ? left : nil
        update { $0.markRead(sessionId: sessionId) }
    }

    func setUnread(_ computerId: String, _ sessionId: String, _ unread: Bool) {
        let key = key(computerId, sessionId)
        update { $0.setUnread(key, unread, now: .now) }
    }

    func markAllRead(_ items: [SessionMarkBook.Marked]) {
        let keys = items.map(\.id)
        update { book in for key in keys { book.setUnread(key, false, now: .now) } }
    }

    func setPinned(_ computerId: String, _ sessionId: String, _ pinned: Bool) {
        let key = key(computerId, sessionId)
        update { $0.setPinned(key, pinned, now: .now) }
    }

    func setArchived(_ computerId: String, _ sessionId: String, _ archived: Bool) {
        let key = key(computerId, sessionId)
        update { $0.setArchived(key, archived, now: .now) }
    }

    func snooze(_ computerId: String, _ sessionId: String, until: Date?) {
        let key = key(computerId, sessionId)
        update { $0.snooze(key, until: until, now: .now) }
    }

    #if DEBUG
    /// 调试：`-mockUnread YES` 在样例布局上造几条标记（截图验证未读 / 置顶 / 收起入口）。
    func seedForDebug(computerId: String, cards: [MirrorCard]) {
        guard !seeded, UserDefaults.standard.bool(forKey: "mockUnread") else { return }
        seeded = true
        let terminals = cards.filter { !$0.isAgentChat && $0.phase != .running }
        update { book in
            for card in terminals.prefix(3) { book.setUnread(SessionMarkBook.key(computerId: computerId, sessionId: card.sessionId), true, now: .now) }
            if let card = terminals.dropFirst(3).first {
                book.setPinned(SessionMarkBook.key(computerId: computerId, sessionId: card.sessionId), true, now: .now)
            }
            if let card = terminals.dropFirst(4).first {
                book.setArchived(SessionMarkBook.key(computerId: computerId, sessionId: card.sessionId), true, now: .now)
            }
            if let card = terminals.dropFirst(5).first {
                book.snooze(SessionMarkBook.key(computerId: computerId, sessionId: card.sessionId),
                            until: .now.addingTimeInterval(3600), now: .now)
            }
        }
    }
    #endif

    private func update(_ body: (inout SessionMarkBook) -> Void) {
        var next = book
        body(&next)
        guard next != book else { return }
        book = next
        if let data = try? JSONEncoder().encode(next) { defaults.set(data, forKey: Self.storageKey) }
    }
}
