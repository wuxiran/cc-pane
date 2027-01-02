import Foundation

// 「编排」视图的数据与纯解析逻辑：电脑上的 TaskBinding（dispatch_task / launch_task 派出的 worker）
// → 归到派发它的 master（终端 tab 里的活卡片，或 Agent 对话卡）。
//
// worker → master 的解析顺序（越靠前越稳定）：
// 1. 派发信封的 `parentChatId`：派发方是 Agent 对话（对话没有 PTY）→ 同 chatId 的对话卡；
// 2. `parentTabId`：桌面标签 id（CCP ID），master 重启 / 恢复后不变 → 同 tabId 的活卡（或同 id 的对话卡）；
// 3. `parentId`（父 TaskBinding）→ 父绑定当前的 sessionId / tabId → 活卡；
// 4. 信封的 `parentSessionId`（派发时 master 的 PTY 会话）→ 同会话的活卡（master 重启过就对不上）。
// 有父信息却都对不上的 → 「master 已结束」组（同一 master 一组，标题用派发时记下的 parentTitle）；
// 派发出来但没有任何父信息的 → 「直接派发」组。
// 每条 worker 只在「会话还开着」「还没结束」或「24h 内有更新」时展示。
//
// 绑定 → 活会话：先按 sessionId；电脑端重启后会话换了新 id、绑定还记着旧的，
// 就按 tabId、再按「标题 + 项目目录」都相同且唯一的标签页对上。

/// `/api/task-bindings/query` 的一条（只取编排视图要用的字段；metadata 里只读派发信封的父字段）。
struct TaskBindingSummary: Decodable, Sendable, Equatable, Identifiable {
    var id: String
    var title: String
    var role: String?
    var parentId: String?
    var sessionId: String?
    var tabId: String?
    var projectPath: String?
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
    /// 信封：派发方是 Agent 对话 / Bot 时的 chatId（新版桌面端才有）。
    var parentChatId: String?
    /// 信封：派发时 master 的显示名（master 结束后仍可用来命名分组）。
    var parentTitle: String?
    /// 信封：派发来源（terminal / agentChat / bot / workflow / restore / external …）。
    var origin: String?
    /// 是派发出来的任务（有派发信封或父绑定）；手工建的 / plan 登记的绑定不算 worker。
    var isDispatched: Bool
    /// 最近一次更新（没有就用创建时间）。排序、筛选要反复比，建好时解析一次。
    let updatedDate: Date?

    init(id: String, title: String, role: String? = "task", parentId: String? = nil, sessionId: String? = nil,
         tabId: String? = nil, status: String, progress: Int? = nil, createdAt: String? = nil,
         updatedAt: String? = nil, parentTabId: String? = nil, parentSessionId: String? = nil,
         parentBindingId: String? = nil, parentChatId: String? = nil, parentTitle: String? = nil,
         origin: String? = nil, isDispatched: Bool = true, projectPath: String? = nil) {
        self.projectPath = projectPath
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
        updatedDate = parseServerTimestamp(updatedAt) ?? parseServerTimestamp(createdAt)
        self.parentTabId = parentTabId
        self.parentSessionId = parentSessionId
        self.parentBindingId = parentBindingId
        self.parentChatId = parentChatId
        self.parentTitle = parentTitle
        self.origin = origin
        self.isDispatched = isDispatched
    }

    private enum CodingKeys: String, CodingKey {
        case id, title, role, parentId, sessionId, tabId, projectPath, status, progress, createdAt, updatedAt, metadata
    }

    private struct Metadata: Decodable {
        struct Envelope: Decodable {
            var parentTabId: String?
            var parentSessionId: String?
            var parentBindingId: String?
            var parentChatId: String?
            var parentTitle: String?
            var origin: String?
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
        projectPath = try? c.decodeIfPresent(String.self, forKey: .projectPath)
        status = (try? c.decodeIfPresent(String.self, forKey: .status)) ?? "pending"
        progress = try? c.decodeIfPresent(Int.self, forKey: .progress)
        createdAt = try? c.decodeIfPresent(String.self, forKey: .createdAt)
        updatedAt = try? c.decodeIfPresent(String.self, forKey: .updatedAt)
        updatedDate = parseServerTimestamp(updatedAt) ?? parseServerTimestamp(createdAt)
        // metadata 是任意 JSON：形状不对就当没有，不让一条坏数据拖垮整页
        let envelope = (try? c.decodeIfPresent(Metadata.self, forKey: .metadata))?.dispatchEnvelope
        parentTabId = envelope?.parentTabId
        parentSessionId = envelope?.parentSessionId
        parentBindingId = envelope?.parentBindingId
        parentChatId = envelope?.parentChatId
        parentTitle = envelope?.parentTitle
        origin = envelope?.origin
        isDispatched = envelope != nil || nonEmpty(parentId) != nil
    }

    /// 父 TaskBinding id（列字段优先，其次信封）。
    var parentBinding: String? { nonEmpty(parentId) ?? nonEmpty(parentBindingId) }
    /// 有没有任何「谁派的」线索。
    var hasParentHint: Bool {
        parentKey != nil
    }
    /// 同一个 master 的稳定键（master 已结束时用来归组）。
    var parentKey: String? {
        nonEmpty(parentChatId) ?? nonEmpty(parentTabId) ?? nonEmpty(parentSessionId) ?? parentBinding
    }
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

/// 建一个很贵；配置好后只读，`ISO8601DateFormatter` 本身可跨线程用。
private nonisolated(unsafe) let serverTimestampFormatter: ISO8601DateFormatter = {
    let formatter = ISO8601DateFormatter()
    formatter.formatOptions = [.withInternetDateTime]
    return formatter
}()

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
    return serverTimestampFormatter.date(from: text)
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
    /// 会话还开着（任务可能已完成，但还能点进去接着用）。
    var isOpen: Bool { card.map { $0.phase != .exited } ?? false }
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

/// 编排分组的种类。
enum OrchestrationGroupKind: Equatable, Sendable {
    /// master 是电脑上的活卡（终端或 Agent 对话）。
    case live
    /// 有父信息，但 master 已不在（会话结束 / 对话关了）。
    case ended
    /// 派发出来但没有任何父信息（ctl / 外部派发、旧数据）。
    case direct
}

/// 一个 master（或「master 已结束」/「直接派发」）及其 worker。
struct OrchestrationGroup: Identifiable, Equatable, Sendable {
    /// live = master 卡的 sessionId（对话卡是 chatId）；ended = `ended:<父键>`；direct = `directId`。
    var id: String
    var computerId: String
    var kind: OrchestrationGroupKind = .live
    /// nil = master 不在。
    var master: MirrorCard?
    /// 派发时记下的 master 名（ended 组用）。
    var recordedTitle: String? = nil
    var workers: [OrchestrationWorker]

    static let directId = "__direct__"
    /// 跨电脑唯一（多电脑聚合列表的 id）。
    var listId: String { computerId + "|" + id }
    var title: String {
        if let master { return master.displayTitle }
        switch kind {
        case .direct: return "直接派发"
        case .live, .ended: return nonEmpty(recordedTitle).map(cleanSessionTitle) ?? "master 已结束"
        }
    }
    /// ended 组有记下的标题时，标题后面再标一句「master 已结束」。
    var statusNote: String? {
        kind == .ended && nonEmpty(recordedTitle) != nil ? "master 已结束" : nil
    }
    var counts: WorkerCounts { WorkerCounts(workers) }
    var latestUpdate: Date? { workers.compactMap(\.binding.updatedDate).max() }
}

struct OrchestrationIndex: Equatable, Sendable {
    var groups: [OrchestrationGroup] = []
    /// 活 worker 卡的 sessionId → master 卡（终端卡上的「↑ master」小标）。
    var masterOfWorker: [String: MirrorCard] = [:]

    static let empty = OrchestrationIndex()

    /// 某一页（布局）里的分组：master 或任一 worker 的卡在该页。
    func groups(touching sessionIds: Set<String>) -> [OrchestrationGroup] {
        groups.filter { group in
            if let master = group.master, sessionIds.contains(master.sessionId) { return true }
            return group.workers.contains { worker in
                worker.card.map { sessionIds.contains($0.sessionId) } ?? false
            }
        }
    }
}

enum OrchestrationResolver {
    /// 「最近」窗口：已结束的 worker 最近这么久有更新仍展示；还没结束的一直展示。
    static let recentWindow: TimeInterval = 24 * 3600

    /// - bindings：服务端顺序（新→旧）；同一会话多条绑定只取最新。
    /// - cards：这台电脑当前全部活卡（布局 / 手机远程 / 未归入布局；含 Agent 对话卡）。
    static func resolve(bindings: [TaskBindingSummary], cards: [MirrorCard], computerId: String = "",
                        now: Date) -> OrchestrationIndex {
        let terminals = cards.filter { !$0.isAgentChat }
        let chatById = Dictionary(cards.filter(\.isAgentChat).map { ($0.sessionId, $0) }, uniquingKeysWith: { a, _ in a })
        let cardBySession = Dictionary(terminals.map { ($0.sessionId, $0) }, uniquingKeysWith: { a, _ in a })
        var cardsByTab: [String: [MirrorCard]] = [:]
        for card in terminals {
            if let tab = card.tab?.tabId, !tab.isEmpty { cardsByTab[tab, default: []].append(card) }
        }
        let bindingById = Dictionary(bindings.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })

        func card(inTab tab: String?, preferring session: String?) -> MirrorCard? {
            guard let tab = nonEmpty(tab) else { return nil }
            // 桌面 Agent 对话：chatId 就是它的标签 id
            guard let candidates = cardsByTab[tab], !candidates.isEmpty else { return chatById[tab] }
            if let session, let exact = candidates.first(where: { $0.sessionId == session }) { return exact }
            return candidates.first(where: \.isActiveLeaf) ?? candidates.first
        }

        let cardsByName = Dictionary(grouping: terminals.filter { $0.phase != .exited }) {
            [$0.projectPath ?? "", $0.displayTitle]
        }

        func workerCard(of binding: TaskBindingSummary) -> MirrorCard? {
            if let session = nonEmpty(binding.sessionId), let live = cardBySession[session] { return live }
            if let byTab = card(inTab: binding.tabId, preferring: nil) { return byTab }
            let title = cleanSessionTitle(binding.title)
            // 标题只是目录名时说明不了是谁
            guard let project = nonEmpty(binding.projectPath), !title.isEmpty, title != pathBasename(project),
                  let same = cardsByName[[project, title]], same.count == 1 else { return nil }
            return same[0]
        }

        func master(of binding: TaskBindingSummary) -> MirrorCard? {
            if let chat = nonEmpty(binding.parentChatId).flatMap({ chatById[$0] }) { return chat }
            if let byTab = card(inTab: binding.parentTabId, preferring: binding.parentSessionId) { return byTab }
            if let parentId = binding.parentBinding, let parent = bindingById[parentId] {
                if let session = nonEmpty(parent.sessionId), let live = cardBySession[session] { return live }
                if let byTab = card(inTab: parent.tabId, preferring: parent.sessionId) { return byTab }
            }
            if let session = nonEmpty(binding.parentSessionId), let live = cardBySession[session] { return live }
            return nil
        }

        func recordedTitle(of binding: TaskBindingSummary) -> String? {
            nonEmpty(binding.parentTitle) ?? binding.parentBinding.flatMap { bindingById[$0]?.title }
        }

        var seenSessions = Set<String>()
        var grouped: [String: [OrchestrationWorker]] = [:]
        var meta: [String: (kind: OrchestrationGroupKind, master: MirrorCard?, title: String?)] = [:]
        var order: [String] = []
        var index = OrchestrationIndex()

        for binding in bindings where binding.isDispatched {
            if let session = nonEmpty(binding.sessionId) {
                guard seenSessions.insert(session).inserted else { continue } // 同会话的旧绑定（重派 / 续接）
            }
            let workerCard = workerCard(of: binding)
            if let live = workerCard?.sessionId, live != binding.sessionId {
                guard seenSessions.insert(live).inserted else { continue }
            }
            let worker = OrchestrationWorker(binding: binding, card: workerCard,
                                             state: state(of: binding, card: workerCard))
            guard isRecent(worker, now: now) else { continue }
            let key: String
            if let resolved = master(of: binding) {
                if resolved.sessionId == workerCard?.sessionId { continue } // 自己派给自己：不成组
                key = resolved.sessionId
                meta[key] = (.live, resolved, nil)
                if let workerCard { index.masterOfWorker[workerCard.sessionId] = resolved }
            } else if let parentKey = binding.parentKey {
                key = "ended:" + parentKey
                let title = meta[key]?.title ?? recordedTitle(of: binding)
                meta[key] = (.ended, nil, title)
            } else {
                key = OrchestrationGroup.directId
                meta[key] = (.direct, nil, nil)
            }
            if grouped[key] == nil { order.append(key) }
            grouped[key, default: []].append(worker)
        }

        // 活 master 自己的绑定不再出现在「直接派发 / master 已结束」里（它已经是一张 master 卡）
        let liveMasters = Set(order.filter { meta[$0]?.kind == .live })
        index.groups = order.compactMap { key -> OrchestrationGroup? in
            guard let info = meta[key] else { return nil }
            var workers = grouped[key] ?? []
            if info.kind != .live {
                workers.removeAll { worker in worker.card.map { liveMasters.contains($0.sessionId) } ?? false }
            }
            guard !workers.isEmpty else { return nil }
            return OrchestrationGroup(id: key, computerId: computerId, kind: info.kind, master: info.master,
                                      recordedTitle: info.title, workers: workers.sorted(by: workerOrder))
        }
        .sorted(by: groupOrder)
        return index
    }

    /// 会话还开着、还没结束，或最近 24h 内有更新。
    static func isRecent(_ worker: OrchestrationWorker, now: Date) -> Bool {
        if worker.isOpen || worker.state.isActive { return true }
        guard let updated = worker.binding.updatedDate else { return false }
        return now.timeIntervalSince(updated) <= recentWindow
    }

    static func state(of binding: TaskBindingSummary, card: MirrorCard?) -> WorkerState {
        // 交过活的 worker 又被叫起来干活：以会话此刻的情况为准
        if card?.phase == .waiting { return .waiting }
        if card?.phase == .running { return .running }
        // 会话这一轮以 API 错误收尾：绑定还标着在跑也算失败，要人处理
        if card?.phase == .failed { return .failed }
        switch binding.status {
        case "completed": return .done
        case "failed": return .failed
        default: break
        }
        guard let card else { return .gone }
        switch card.phase {
        case .waiting: return .waiting
        case .running: return .running
        case .failed: return .failed
        case .idle: return binding.status == "waiting" ? .waiting : .idle
        case .exited: return .gone
        }
    }

    private static func workerOrder(_ a: OrchestrationWorker, _ b: OrchestrationWorker) -> Bool {
        if a.state != b.state { return a.state > b.state }
        return (a.binding.updatedDate ?? .distantPast) > (b.binding.updatedDate ?? .distantPast)
    }

    private static func kindRank(_ kind: OrchestrationGroupKind) -> Int {
        switch kind {
        case .live: 0
        case .ended: 1
        case .direct: 2
        }
    }

    /// 活 master 在前，其次「master 已结束」，「直接派发」垫底；同类里等你的在前，其次在跑多的，再按最近更新。
    private static func groupOrder(_ a: OrchestrationGroup, _ b: OrchestrationGroup) -> Bool {
        if a.kind != b.kind { return kindRank(a.kind) < kindRank(b.kind) }
        let ca = a.counts, cb = b.counts
        if (ca.waiting > 0) != (cb.waiting > 0) { return ca.waiting > 0 }
        let activeA = ca.running + ca.waiting + ca.idle, activeB = cb.running + cb.waiting + cb.idle
        if activeA != activeB { return activeA > activeB }
        return (a.latestUpdate ?? .distantPast) > (b.latestUpdate ?? .distantPast)
    }
}
