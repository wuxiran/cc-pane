import Foundation
import Observation

/// 订阅额度的一个窗口（5 小时 / 每周），CLI 报多少就是多少。
struct QuotaWindow: Decodable, Equatable, Sendable, Identifiable {
    var slot: String
    /// 0–100。
    var usedPercent: Double
    var windowMinutes: Int?
    /// 毫秒。
    var resetsAt: Int64?

    var id: String { slot }
    var resetDate: Date? { dateFromMillis(resetsAt) }

    var name: String {
        switch windowMinutes {
        case 300: "5 小时"
        case 10_080: "每周"
        case let minutes? where minutes > 0 && minutes % 1440 == 0: "\(minutes / 1440) 天"
        case let minutes? where minutes > 0 && minutes % 60 == 0: "\(minutes / 60) 小时"
        case let minutes? where minutes > 0: "\(minutes) 分钟"
        default: slot == "secondary" ? "长周期" : "短周期"
        }
    }
}

struct QuotaSnapshot: Decodable, Equatable, Sendable {
    var windows: [QuotaWindow]
    var planType: String?
    var observedAt: Int64?

    /// 已过重置时间的百分比属于上个周期，不显示（与桌面状态栏同口径）。
    func active(at now: Date) -> [QuotaWindow] {
        windows.filter { $0.resetDate.map { $0 > now } ?? true }
    }

    func worst(at now: Date) -> QuotaWindow? { active(at: now).max { $0.usedPercent < $1.usedPercent } }
}

/// GET /api/session-cost/{ptySessionId}：只取额度。
private struct SessionCost: Decodable { var rateLimits: QuotaSnapshot? }

extension APIClient {
    /// 这个会话所在账号的最新额度；没有（API key、还没发过请求）为 nil。
    func sessionQuota(_ sessionId: String) async throws -> QuotaSnapshot? {
        let cost: SessionCost = try await get("/api/session-cost/\(sessionId)")
        return cost.rateLimits
    }
}

/// 一份运行配置（= 一套凭证）的额度。
struct ProfileQuota: Identifiable, Equatable, Sendable {
    var computerId: String
    /// nil = 会话没记下用的哪份配置。
    var profileId: String?
    var cli: String
    var name: String
    var snapshot: QuotaSnapshot

    var id: String { [computerId, cli, profileId ?? "-"].joined(separator: "|") }

    /// 每份配置取最新的一条；没有有效窗口的不列。
    static func collect(computerId: String, records: [LaunchRecord], profiles: [LaunchProfileOption],
                        snapshots: [String: QuotaSnapshot], now: Date) -> [ProfileQuota] {
        var best: [String: ProfileQuota] = [:]
        for record in records {
            guard let session = record.ptySessionId, let cli = nonEmpty(record.cliTool),
                  let snapshot = snapshots[session], !snapshot.active(at: now).isEmpty else { continue }
            let profileId = nonEmpty(record.launchProfileId)
            let item = ProfileQuota(computerId: computerId, profileId: profileId, cli: cli,
                                    name: profiles.first { $0.id == profileId }?.name ?? cliDisplayName(cli),
                                    snapshot: snapshot)
            if let old = best[item.id], (old.snapshot.observedAt ?? 0) >= (snapshot.observedAt ?? 0) { continue }
            best[item.id] = item
        }
        return best.values.sorted { $0.name == $1.name ? $0.id < $1.id : $0.name < $1.name }
    }
}

/// 各台电脑的额度：首页、「额度」页和切换配置共用一份。
@MainActor
@Observable
final class QuotaStore {
    static let shared = QuotaStore()
    static let interval: TimeInterval = 60
    /// 同时问电脑的会话数：第一次读长对话要扫记录，别一下子全压上去。
    private static let parallel = 4

    private(set) var items: [String: [ProfileQuota]] = [:]
    private(set) var loading = false
    @ObservationIgnored private var fetchedAt: [String: Date] = [:]

    func all(_ computerIds: [String]) -> [ProfileQuota] { computerIds.flatMap { items[$0] ?? [] } }

    func quota(computerId: String, profileId: String?) -> ProfileQuota? {
        items[computerId]?.first { $0.profileId == profileId }
    }

    func refresh(_ links: [ComputerLink], force: Bool = false) async {
        guard !loading else { return }
        loading = true
        defer { loading = false }
        for link in links {
            guard link.status.isOnline, let api = link.api else { continue }
            if !force, let last = fetchedAt[link.id], Date.now.timeIntervalSince(last) < Self.interval - 1 { continue }
            guard let found = await APIClient.$isBulk.withValue(true, operation: { await Self.load(api, computerId: link.id) }) else { continue }
            fetchedAt[link.id] = .now
            if items[link.id] != found { items[link.id] = found }
        }
    }

    func poll(_ links: @MainActor () -> [ComputerLink]) async {
        while !Task.isCancelled {
            let current = links()
            await refresh(current)
            let pending = current.contains { fetchedAt[$0.id] == nil }
            try? await Task.sleep(for: .seconds(pending ? 3 : Self.interval))
        }
    }

    /// nil = 没拿到（网络 / 旧版电脑端），保留上次的。
    private static func load(_ api: APIClient, computerId: String) async -> [ProfileQuota]? {
        guard let sessions = try? await api.sessions(), let history = try? await api.launchHistory(limit: 500) else { return nil }
        let live = Set(sessions.map(\.sessionId))
        let records = history.filter { record in
            guard let id = record.ptySessionId, live.contains(id) else { return false }
            return record.cliTool == "claude" || record.cliTool == "codex"
        }
        let profiles = (try? await api.launchProfiles()) ?? []
        var snapshots: [String: QuotaSnapshot] = [:]
        let ids = Array(Set(records.compactMap(\.ptySessionId)))
        await withTaskGroup(of: (String, QuotaSnapshot?).self) { group in
            var next = 0
            func add() {
                guard next < ids.count else { return }
                let id = ids[next]
                next += 1
                group.addTask { (id, (try? await api.sessionQuota(id)) ?? nil) }
            }
            for _ in 0..<parallel { add() }
            while let (id, snapshot) = await group.next() {
                if let snapshot { snapshots[id] = snapshot }
                add()
            }
        }
        return ProfileQuota.collect(computerId: computerId, records: records, profiles: profiles,
                                    snapshots: snapshots, now: .now)
    }
}
