import Foundation

/// 会话提醒的范围：只提醒「关注的会话」还是全部会话（设置 ▸ 通知 ▸ 提醒范围）。
enum SessionAlertScope: String, CaseIterable, Codable, Identifiable, Sendable {
    case watched, all

    var id: String { rawValue }

    var label: String {
        switch self {
        case .watched: "关注的会话"
        case .all: "全部会话"
        }
    }
}

/// 关注列表（纯数据，存 UserDefaults）：
/// - 最近 `openedWindow` 内在手机上打开 / 启动过的会话自动关注；
/// - 单个会话的「提醒我」开关（终端 ⋯ 菜单）覆盖自动规则：开 = 一直提醒，关 = 永不提醒；
/// - 收藏的对话（按 resume id）、编排 master 也算关注；编排 worker 不单独提醒，冒泡到 master。
///
/// 电脑端的远程推送按同一份列表筛选（`POST /api/push/watch`，见 `PushWatchPayload`）。
struct SessionWatchBook: Codable, Equatable, Sendable {
    static let openedWindow: TimeInterval = 24 * 3600

    var scope: SessionAlertScope = .watched
    /// `电脑id|会话id` → 最近一次在手机上打开的时间。
    var opened: [String: Date] = [:]
    /// `电脑id|会话id` → 手动「提醒我」开 / 关。
    var overrides: [String: Bool] = [:]

    static func key(_ computerId: String, _ sessionId: String) -> String { computerId + "|" + sessionId }

    mutating func recordOpened(computerId: String, sessionId: String, now: Date = .now) {
        opened[Self.key(computerId, sessionId)] = now
        prune(now: now)
    }

    mutating func setReminder(computerId: String, sessionId: String, _ on: Bool?) {
        overrides[Self.key(computerId, sessionId)] = on
    }

    /// 24 小时前打开的不再自动关注（手动开关不过期）。
    mutating func prune(now: Date = .now) {
        opened = opened.filter { now.timeIntervalSince($0.value) < Self.openedWindow }
    }

    /// 这个会话此刻是否提醒（不含 worker 冒泡：那由 `LocalAlertPolicy` 处理）。
    func isWatched(computerId: String, sessionId: String, resumeId: String?, isMaster: Bool,
                   favorites: Set<String>, now: Date = .now) -> Bool {
        let key = Self.key(computerId, sessionId)
        if let override = overrides[key] { return override }
        if scope == .all || isMaster { return true }
        if let at = opened[key], now.timeIntervalSince(at) < Self.openedWindow { return true }
        if let resumeId, favorites.contains(resumeId) { return true }
        return false
    }

    /// 上报给某台电脑的关注列表。
    func payload(for computerId: String, favorites: Set<String>, now: Date = .now) -> PushWatchPayload {
        let prefix = computerId + "|"
        func ids(_ keys: some Sequence<String>) -> [String] {
            keys.filter { $0.hasPrefix(prefix) }.map { String($0.dropFirst(prefix.count)) }.sorted()
        }
        let recent = opened.filter { now.timeIntervalSince($0.value) < Self.openedWindow }.keys
        let on = overrides.filter(\.value).keys
        let off = overrides.filter { !$0.value }.keys
        return PushWatchPayload(scope: scope.rawValue, sessionIds: Array(Set(ids(recent) + ids(on))).sorted(),
                                resumeIds: favorites.sorted(), mutedSessionIds: ids(off))
    }
}

/// `POST /api/push/watch` 的请求体（与电脑端 `push::policy::PushWatch` 同形）。
struct PushWatchPayload: Codable, Equatable, Sendable {
    var scope: String
    var sessionIds: [String]
    var resumeIds: [String]
    var mutedSessionIds: [String]
}

/// 一台电脑上会话之间的关系（编排 worker → master、resume id），由镜像 + 最近任务绑定得出。
struct SessionAlertContext: Equatable, Sendable {
    /// 活 worker 卡 → 它的 master 卡。
    var masterOfWorker: [String: String] = [:]
    /// 已知的 worker（含 master 已不在的）。
    var workers: Set<String> = []
    var resumeOf: [String: String] = [:]
    /// 会话 → 通知标题（worker 冒泡时用 master 的）。
    var titles: [String: String] = [:]
    /// 会话 id → 任务名。
    var tasks: [String: String] = [:]

    var masters: Set<String> { Set(masterOfWorker.values) }
}

/// 手机端本地提醒的筛选 + 限流合并（口径同电脑端 `push/policy.rs`）：
/// worker 冒泡到 master、只提醒关注的会话、`cooldown` 内最多一条、多条合成「N 个会话有更新」。
/// 例外：Agent 对话停下来等你时 agent 一直卡着，只隔 `blockedCooldown`。攒着的对话提醒发之前再看一眼还在不在等。
struct LocalAlertPolicy: Sendable {
    static let cooldown: TimeInterval = 120
    static let blockedCooldown: TimeInterval = 15
    /// 攒了这么久还没发出去（App 在后台被挂起过）就不发了：几小时前的事不补报。
    static let pendingTTL: TimeInterval = 180

    private struct Pending: Sendable {
        var alert: SessionAlert
        var at: Date
        var blockedChat: Bool { alert.chat != nil && alert.kind == .waiting }
    }

    private var lastPosted: Date?
    private var lastBlocked: Date?
    private var pending: [Pending] = []

    /// 一轮观测得出的提醒 → 这一轮该发的（最多一条）。
    /// `waitingChats` = 电脑 id → 此刻还在等你的对话 id；没有这台电脑 = 对话列表没拉到，不复核。
    /// 只复核对话：待处理数是准的；终端的「等输入」会和空闲来回抖，复核会把还在等的提醒丢掉。
    mutating func process(_ alerts: [SessionAlert], context: [String: SessionAlertContext], book: SessionWatchBook,
                          favorites: Set<String>, viewing: Set<String>, waitingChats: [String: Set<String>] = [:],
                          now: Date) -> [SessionAlert] {
        pending.removeAll { item in
            if now.timeIntervalSince(item.at) > Self.pendingTTL { return true }
            guard item.blockedChat, let waiting = waitingChats[item.alert.computerId] else { return false }
            return !waiting.contains(item.alert.sessionId)
        }
        for alert in alerts {
            guard let routed = Self.route(alert, context: context[alert.computerId] ?? SessionAlertContext()) else {
                continue
            }
            let ctx = context[routed.computerId] ?? SessionAlertContext()
            if viewing.contains(routed.sessionId) { continue }
            let bubbled = routed.workerCount != nil
            let key = SessionWatchBook.key(routed.computerId, routed.sessionId)
            if book.overrides[key] == false { continue }
            // Agent 对话停下来等你：不处理就一直卡着，不看关注范围（单独关掉「提醒我」的除外，上面已拦）
            let blockedChat = routed.chat != nil && routed.kind == .waiting
            if !bubbled, !blockedChat, !book.isWatched(computerId: routed.computerId, sessionId: routed.sessionId,
                                         resumeId: ctx.resumeOf[routed.sessionId],
                                         isMaster: ctx.masters.contains(routed.sessionId),
                                         favorites: favorites, now: now) {
                continue
            }
            pending.append(Pending(alert: routed, at: now))
        }
        guard !pending.isEmpty else { return [] }
        if let lastPosted, now.timeIntervalSince(lastPosted) < Self.cooldown {
            // 整体还在冷却：只放行等着你的对话，其余继续攒
            let blocked = pending.filter(\.blockedChat)
            guard !blocked.isEmpty, now.timeIntervalSince(lastBlocked ?? lastPosted) >= Self.blockedCooldown else { return [] }
            lastBlocked = now
            pending.removeAll(where: \.blockedChat)
            return [Self.merge(blocked.map(\.alert))]
        }
        lastPosted = now
        lastBlocked = now
        let merged = Self.merge(pending.map(\.alert))
        pending = []
        return [merged]
    }

    /// worker 的事件：等输入 / 出错 → 冒泡到 master；做完 / 正常退出 → 丢弃。
    static func route(_ alert: SessionAlert, context: SessionAlertContext) -> SessionAlert? {
        guard context.workers.contains(alert.sessionId) || context.masterOfWorker[alert.sessionId] != nil else {
            return alert
        }
        let failed: Bool
        switch alert.kind {
        case .waiting: failed = false
        case .exited where (alert.exitCode ?? 0) != 0: failed = true
        default: return nil
        }
        var bubbled = alert
        if let master = context.masterOfWorker[alert.sessionId] {
            bubbled.sessionId = master
            bubbled.title = context.titles[master] ?? alert.title
            bubbled.task = context.tasks[master]
        }
        bubbled.kind = failed ? .exited : .waiting
        bubbled.exitCode = nil
        bubbled.workerCount = 1
        bubbled.workersFailed = failed
        return bubbled
    }

    private static func urgency(_ alert: SessionAlert) -> Int {
        switch alert.kind {
        case .waiting: 0
        case .exited: alert.workersFailed || alert.exitCode.map { $0 != 0 } == true ? 1 : 2
        case .finished: 3
        }
    }

    /// 同一会话合一条（worker 冒泡累加个数），多个会话 → 汇总（点开去最急的那个）。
    static func merge(_ pending: [SessionAlert]) -> SessionAlert {
        var bySession: [SessionAlert] = []
        for alert in pending {
            guard let i = bySession.firstIndex(where: { $0.computerId == alert.computerId && $0.sessionId == alert.sessionId }) else {
                bySession.append(alert)
                continue
            }
            if let count = bySession[i].workerCount, let more = alert.workerCount {
                bySession[i].workerCount = count + more
                bySession[i].workersFailed = bySession[i].workersFailed && alert.workersFailed
                if !bySession[i].workersFailed { bySession[i].kind = .waiting }
            } else if urgency(alert) <= urgency(bySession[i]) {
                bySession[i] = alert
            }
        }
        var lead = bySession.min { urgency($0) < urgency($1) } ?? pending[0]
        if bySession.count > 1 { lead.summaryCount = bySession.count }
        return lead
    }
}
