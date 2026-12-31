import Foundation
import Observation

/// 每台电脑最近的 TaskBinding（编排视图用）。不跟镜像 5s 轮询：终端 tab 可见时 30s 一次 + 下拉刷新。
@MainActor
@Observable
final class OrchestrationStore {
    static let interval: TimeInterval = 30

    private(set) var bindings: [String: [TaskBindingSummary]] = [:]
    @ObservationIgnored private var fetchedAt: [String: Date] = [:]
    @ObservationIgnored private var inFlight = Set<String>()
    /// 每台电脑上次的解析结果：首页每次重绘都要用，绑定和卡片没变就不重算。
    @ObservationIgnored private var resolved: [String: Resolved] = [:]
    /// 实际解析的次数（测试用）。
    @ObservationIgnored private(set) var resolveCount = 0

    private struct Resolved {
        var bindings: [TaskBindingSummary]
        var cards: [MirrorCard]
        /// 「24 小时内」按分钟粒度重算。
        var minute: Int
        var index: OrchestrationIndex
    }

    /// `force` = 下拉刷新；否则距上次不足 `interval` 的电脑跳过（回到页面不重复拉）。
    func refresh(_ links: [ComputerLink], force: Bool = false, now: Date = .now) async {
        await withTaskGroup(of: Void.self) { group in
            for link in links {
                guard link.status.isOnline, let api = link.api else { continue }
                let id = link.id
                if !force, let last = fetchedAt[id], now.timeIntervalSince(last) < Self.interval - 1 { continue }
                guard inFlight.insert(id).inserted else { continue }
                group.addTask { [weak self] in
                    let items = try? await api.recentTaskBindings(limit: 200)
                    await self?.store(items, for: id)
                }
            }
        }
    }

    func store(_ items: [TaskBindingSummary]?, for id: String) {
        inFlight.remove(id)
        fetchedAt[id] = .now
        // 失败（旧版电脑端 404 / 网络）保留上次结果；从未成功过则为空
        if let items, bindings[id] != items { bindings[id] = items }
    }

    /// 定时刷新循环；随调用方的 `.task` 取消（终端 tab 不可见即停）。
    func poll(_ links: @MainActor () -> [ComputerLink]) async {
        while !Task.isCancelled {
            let current = links()
            await refresh(current)
            // 还有电脑没拉到过（刚启动时还在连接中）：2s 后再试，不干等一个完整周期
            let pending = current.contains { fetchedAt[$0.id] == nil }
            try? await Task.sleep(for: .seconds(pending ? 2 : Self.interval))
        }
    }

    func index(for computerId: String, cards: [MirrorCard], now: Date = .now) -> OrchestrationIndex {
        guard let items = bindings[computerId], !items.isEmpty else { return .empty }
        let minute = Int(now.timeIntervalSince1970 / 60)
        if let last = resolved[computerId], last.minute == minute, last.cards == cards, last.bindings == items {
            return last.index
        }
        let index = OrchestrationResolver.resolve(bindings: items, cards: cards, computerId: computerId, now: now)
        resolveCount += 1
        resolved[computerId] = Resolved(bindings: items, cards: cards, minute: minute, index: index)
        return index
    }
}
