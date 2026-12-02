import Foundation

// 「编排」视图的数据与纯解析逻辑：电脑上的 TaskBinding（dispatch_task / launch_task 派出的 worker）
// → 归到派发它的 master 会话（终端 tab 里的活卡片）。
//
// worker → master 的解析顺序（越靠前越稳定）：
// 1. 派发信封的 `parentTabId`：桌面标签 id（CCP ID），master 重启 / 恢复后不变 → 同 tabId 的活卡；
// 2. `parentId`（父 TaskBinding）→ 父绑定当前的 sessionId / tabId → 活卡；
// 3. 信封的 `parentSessionId`（派发时 master 的 PTY 会话）→ 同会话的活卡（master 重启过就对不上）。
// 有父信息却都对不上的、仍在跑的 worker 归「来源未知」；完全没有父信息的（手机 / 桌面直接启动）不出现。

/// `/api/task-bindings/query` 的一条（只取编排视图要用的字段；metadata 里只读派发信封的父字段）。
struct TaskBindingSummary: Decodable, Sendable, Equatable, Identifiable {
    var id: String
    var title: String
    var role: String?
    var parentId: String?
    var sessionId: String?
    var tabId: String?
    /// pending / running / waiting / completed / failed
    var status: String
    var progress: Int?
    var createdAt: String?
    var updatedAt: String?
    /// 信封：派发方的稳定 tabId（新版桌面端才有）。
    var parentTabId: String?
    /// 信封：派发方当时的 PTY 会话 id。
    var parentSessionId: String?
    /// 信封：父 TaskBinding id（与 parentId 同义，旧数据可能只有其一）。
    var parentBindingId: String?

    init(id: String, title: String, role: String? = "task", parentId: String? = nil, sessionId: String? = nil,
         tabId: String? = nil, status: String, progress: Int? = nil, createdAt: String? = nil,
         updatedAt: String? = nil, parentTabId: String? = nil, parentSessionId: String? = nil,
         parentBindingId: String? = nil) {
        self.id = id
        self.title = title
        self.role = role
        self.parentId = parentId
        self.sessionId = sessionId
        self.tabId = tabId
        self.status = status
        self.progress = progress
        self.createdAt = createdAt
        self.updatedAt = updatedAt
        self.parentTabId = parentTabId
        self.parentSessionId = parentSessionId
        self.parentBindingId = parentBindingId
    }

    private enum CodingKeys: String, CodingKey {
        case id, title, role, parentId, sessionId, tabId, status, progress, createdAt, updatedAt, metadata
    }

    private struct Metadata: Decodable {
        struct Envelope: Decodable {
            var parentTabId: String?
            var parentSessionId: String?
            var parentBindingId: String?
        }
        var dispatchEnvelope: Envelope?
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        title = (try? c.decodeIfPresent(String.self, forKey: .title)) ?? ""
        role = try? c.decodeIfPresent(String.self, forKey: .role)
        parentId = try? c.decodeIfPresent(String.self, forKey: .parentId)
        sessionId = try? c.decodeIfPresent(String.self, forKey: .sessionId)
        tabId = try? c.decodeIfPresent(String.self, forKey: .tabId)
        status = (try? c.decodeIfPresent(String.self, forKey: .status)) ?? "pending"
        progress = try? c.decodeIfPresent(Int.self, forKey: .progress)
        createdAt = try? c.decodeIfPresent(String.self, forKey: .createdAt)
        updatedAt = try? c.decodeIfPresent(String.self, forKey: .updatedAt)
        // metadata 是任意 JSON：形状不对就当没有，不让一条坏数据拖垮整页
        let envelope = (try? c.decodeIfPresent(Metadata.self, forKey: .metadata))?.dispatchEnvelope
        parentTabId = envelope?.parentTabId
        parentSessionId = envelope?.parentSessionId
        parentBindingId = envelope?.parentBindingId
    }

    /// 父 TaskBinding id（列字段优先，其次信封）。
    var parentBinding: String? { nonEmpty(parentId) ?? nonEmpty(parentBindingId) }
    /// 有没有任何「谁派的」线索。
    var hasParentHint: Bool {
        nonEmpty(parentTabId) != nil || parentBinding != nil || nonEmpty(parentSessionId) != nil
    }
    var updatedDate: Date? { parseServerTimestamp(updatedAt) ?? parseServerTimestamp(createdAt) }
}

struct TaskBindingPage: Decodable, Sendable {
    var items: [TaskBindingSummary]
}

extension APIClient {
    /// 最近的 TaskBinding（按创建时间新→旧，服务端上限 200）。旧版电脑端没有该接口 → 抛 http 404。
    func recentTaskBindings(limit: Int = 200) async throws -> [TaskBindingSummary] {
        struct Body: Encodable { var limit: Int }
        let page: TaskBindingPage = try await send("POST", "/api/task-bindings/query", body: Body(limit: limit))
        return page.items
    }
}

/// 后端时间戳（RFC3339，小数秒位数不定，如 `2026-11-30T17:42:33.171570+00:00`）。
func parseServerTimestamp(_ raw: String?) -> Date? {
    guard let raw, !raw.isEmpty else { return nil }
    // ISO8601DateFormatter 的小数秒只认 3 位：先去掉小数部分再解析
    var text = raw
    if let dot = text.firstIndex(of: "."),
       let end = text[dot...].firstIndex(where: { !$0.isNumber && $0 != "." }) {
        text.removeSubrange(dot..<end)
    } else if let dot = text.firstIndex(of: ".") {
        text.removeSubrange(dot..<text.endIndex)
    }
    let formatter = ISO8601DateFormatter()
    formatter.formatOptions = [.withInternetDateTime]
    return formatter.date(from: text)
}

// MARK: - 解析

/// 一个 worker 在编排视图里的状态。
enum WorkerState: Int, Comparable, Sendable {
    /// 会话已不在 / 绑定显示还在跑但电脑上找不到活会话。
    case gone = 0
    case failed
    case done
    case idle
    case running
    case waiting

    /// 还没结束（有活会话且绑定未完成）。
    var isActive: Bool { self == .idle || self == .running || self == .waiting }

    var label: String {
        switch self {
        case .waiting: "等你"
        case .running: "在跑"
        case .idle: "空闲"
        case .done: "完成"
        case .failed: "失败"
        case .gone: "已结束"
        }
    }

    static func < (a: WorkerState, b: WorkerState) -> Bool { a.rawValue < b.rawValue }
}

struct OrchestrationWorker: Identifiable, Equatable, Sendable {
    var binding: TaskBindingSummary
    /// 活会话卡（nil = 会话已不在）。
    var card: MirrorCard?
    var state: WorkerState

    var id: String { binding.id }
    var title: String { card?.displayTitle ?? cleanSessionTitle(binding.title) }
}

struct WorkerCounts: Equatable, Sendable {
    var running = 0, waiting = 0, idle = 0, done = 0, failed = 0, gone = 0
    var total: Int { running + waiting + idle + done + failed + gone }

    init(_ workers: [OrchestrationWorker] = []) {
        for worker in workers {
            switch worker.state {
            case .running: running += 1
            case .waiting: waiting += 1
            case .idle: idle += 1
            case .done: done += 1
            case .failed: failed += 1
            case .gone: gone += 1
            }
        }
    }

    /// 「5 个 worker（2 在跑 · 1 等你 · 2 完成）」；0 项省略（三项全 0 时只给总数）。
    var summary: String {
        var parts: [String] = []
        if running > 0 { parts.append("\(running) 在跑") }
        if waiting > 0 { parts.append("\(waiting) 等你") }
        if idle > 0 { parts.append("\(idle) 空闲") }
        if done > 0 { parts.append("\(done) 完成") }
        if failed > 0 { parts.append("\(failed) 失败") }
        if gone > 0 { parts.append("\(gone) 已结束") }
        let head = "\(total) 个 worker"
        return parts.isEmpty ? head : head + "（" + parts.joined(separator: " · ") + "）"
    }
}

/// 一个 master（或「来源未知」）及其 worker。
struct OrchestrationGroup: Identifiable, Equatable, Sendable {
    /// master 卡的 sessionId；来源未知 = `OrchestrationGroup.unknownId`。
    var id: String
    var computerId: String
    /// nil = 来源未知。
    var master: MirrorCard?
    var workers: [OrchestrationWorker]

    static let unknownId = "__unknown__"
    /// 跨电脑唯一（多电脑聚合列表的 id）。
    var listId: String { computerId + "|" + id }
    var title: String { master?.displayTitle ?? "来源未知" }
    var counts: WorkerCounts { WorkerCounts(workers) }
    var latestUpdate: Date? { workers.compactMap(\.binding.updatedDate).max() }
}

struct OrchestrationIndex: Equatable, Sendable {
    var groups: [OrchestrationGroup] = []
    /// 活 worker 卡的 sessionId → master 卡（终端卡上的「↑ master」小标）。
    var masterOfWorker: [String: MirrorCard] = [:]

    static let empty = OrchestrationIndex()
}

enum OrchestrationResolver {
    /// 「最近」窗口：master 名下 worker 都已结束时，最近这么久有更新仍展示。
    static let recentWindow: TimeInterval = 24 * 3600

    /// - bindings：服务端顺序（新→旧）；同一会话多条绑定只取最新。
    /// - cards：这台电脑当前全部活卡（布局 / 手机远程 / 未归入布局）。
    static func resolve(bindings: [TaskBindingSummary], cards: [MirrorCard], computerId: String = "",
                        now: Date) -> OrchestrationIndex {
        let terminals = cards.filter { !$0.isAgentChat }
        let cardBySession = Dictionary(terminals.map { ($0.sessionId, $0) }, uniquingKeysWith: { a, _ in a })
        var cardsByTab: [String: [MirrorCard]] = [:]
        for card in terminals {
            if let tab = card.tab?.tabId, !tab.isEmpty { cardsByTab[tab, default: []].append(card) }
        }
        let bindingById = Dictionary(bindings.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })

        func card(inTab tab: String?, preferring session: String?) -> MirrorCard? {
            guard let tab = nonEmpty(tab), let candidates = cardsByTab[tab], !candidates.isEmpty else { return nil }
            if let session, let exact = candidates.first(where: { $0.sessionId == session }) { return exact }
            return candidates.first(where: \.isActiveLeaf) ?? candidates.first
        }

        func master(of binding: TaskBindingSummary) -> MirrorCard? {
            if let byTab = card(inTab: binding.parentTabId, preferring: binding.parentSessionId) { return byTab }
            if let parentId = binding.parentBinding, let parent = bindingById[parentId] {
                if let session = nonEmpty(parent.sessionId), let live = cardBySession[session] { return live }
                if let byTab = card(inTab: parent.tabId, preferring: parent.sessionId) { return byTab }
            }
            if let session = nonEmpty(binding.parentSessionId), let live = cardBySession[session] { return live }
            return nil
        }

        var seenSessions = Set<String>()
        var grouped: [String: [OrchestrationWorker]] = [:]
        var masters: [String: MirrorCard] = [:]
        var order: [String] = []
        var index = OrchestrationIndex()

        for binding in bindings where binding.hasParentHint {
            if let session = nonEmpty(binding.sessionId) {
                guard seenSessions.insert(session).inserted else { continue } // 同会话的旧绑定（重派 / 续接）
            }
            let workerCard = nonEmpty(binding.sessionId).flatMap { cardBySession[$0] }
            let worker = OrchestrationWorker(binding: binding, card: workerCard,
                                             state: state(of: binding, card: workerCard))
            let resolved = master(of: binding)
            if let resolved, resolved.sessionId == workerCard?.sessionId { continue } // 自己派给自己：不成组
            let key = resolved?.sessionId ?? OrchestrationGroup.unknownId
            if let resolved {
                masters[key] = resolved
                if let workerCard { index.masterOfWorker[workerCard.sessionId] = resolved }
            } else if !worker.state.isActive {
                continue // 来源未知里只放还在跑的，已结束的旧数据不占位
            }
            if grouped[key] == nil { order.append(key) }
            grouped[key, default: []].append(worker)
        }

        index.groups = order.compactMap { key -> OrchestrationGroup? in
            let workers = (grouped[key] ?? []).sorted(by: workerOrder)
            let group = OrchestrationGroup(id: key, computerId: computerId, master: masters[key], workers: workers)
            return isVisible(group, now: now) ? group : nil
        }
        .sorted(by: groupOrder)
        return index
    }

    /// 有未结束的 worker，或最近 24h 内有 worker 更新。
    static func isVisible(_ group: OrchestrationGroup, now: Date) -> Bool {
        if group.workers.contains(where: { $0.state.isActive }) { return true }
        return group.workers.contains { worker in
            guard let updated = worker.binding.updatedDate else { return false }
            return now.timeIntervalSince(updated) <= recentWindow
        }
    }

    static func state(of binding: TaskBindingSummary, card: MirrorCard?) -> WorkerState {
        switch binding.status {
        case "completed": return .done
        case "failed": return .failed
        default: break
        }
        guard let card else { return .gone }
        switch card.phase {
        case .waiting: return .waiting
        case .running: return .running
        case .idle: return binding.status == "waiting" ? .waiting : .idle
        case .exited: return .gone
        }
    }

    private static func workerOrder(_ a: OrchestrationWorker, _ b: OrchestrationWorker) -> Bool {
        if a.state != b.state { return a.state > b.state }
        return (a.binding.updatedDate ?? .distantPast) > (b.binding.updatedDate ?? .distantPast)
    }

    /// 等你的在前，其次在跑多的，再按最近更新；来源未知垫底。
    private static func groupOrder(_ a: OrchestrationGroup, _ b: OrchestrationGroup) -> Bool {
        if (a.master == nil) != (b.master == nil) { return a.master != nil }
        let ca = a.counts, cb = b.counts
        if (ca.waiting > 0) != (cb.waiting > 0) { return ca.waiting > 0 }
        let activeA = ca.running + ca.waiting + ca.idle, activeB = cb.running + cb.waiting + cb.idle
        if activeA != activeB { return activeA > activeB }
        return (a.latestUpdate ?? .distantPast) > (b.latestUpdate ?? .distantPast)
    }
}
