import Foundation

/// 按「最后活动时间」从新到旧，在后台一个一个预先建好终端画面（阅读排版缓存），
/// 点进会话时直接显示，只向电脑要之后的增量。
@MainActor
final class TerminalPreloader {
    static let shared = TerminalPreloader()
    /// 一轮最多预加载几个会话（缓存容量 10，留几个位置给用户手动打开的）。
    nonisolated static let limit = 8
    /// 两轮之间的间隔。
    static let interval: Duration = .seconds(60)

    private var running = false

    struct Candidate: Equatable {
        var sessionId: String
        var lastActive: Int64
    }

    /// 镜像卡片 → 候选：只要终端会话（不含 Agent 对话、已退出的），按最后输出时间倒序，去重，取前 `limit` 个。
    nonisolated static func candidates(_ cards: [MirrorCard], limit: Int = limit) -> [Candidate] {
        var seen = Set<String>()
        return cards
            .filter { !$0.isAgentChat && $0.phase != .exited }
            .map { Candidate(sessionId: $0.sessionId, lastActive: $0.info.lastOutputAt ?? $0.info.updatedAt ?? 0) }
            .sorted { $0.lastActive > $1.lastActive }
            .filter { seen.insert($0.sessionId).inserted }
            .prefix(limit)
            .map { $0 }
    }

    /// 常驻循环：阅读排版下，每隔一段时间按在线电脑的会话列表补一轮。
    func run(hub: ConnectionHub) async {
        while !Task.isCancelled {
            await preloadOnce(hub: hub)
            try? await Task.sleep(for: Self.interval)
        }
    }

    func preloadOnce(hub: ConnectionHub) async {
        guard !running, TerminalDisplayMode.current == .reflow else { return }
        running = true
        defer { running = false }
        var jobs: [(APIClient, Candidate)] = []
        for link in hub.links where link.status.isOnline {
            guard let api = link.api, let mirror = link.mirror else { continue }
            let cards = mirror.state.groups.flatMap(\.cards)
            jobs += Self.candidates(cards).map { (api, $0) }
        }
        jobs.sort { $0.1.lastActive > $1.1.lastActive }
        // 一个一个来：不和用户正在打开的会话抢带宽 / CPU
        for (api, candidate) in jobs.prefix(Self.limit) {
            guard !Task.isCancelled else { return }
            // 已经有画面的（预加载过 / 用户打开过）跳过：打开时会自己补增量
            if ReflowCache.shared.cached(candidate.sessionId)?.resumePoint != nil { continue }
            guard let snapshot = try? await api.recoverySnapshot(candidate.sessionId,
                                                                 maxDelta: TerminalReplayPlan.mobileMaxDelta),
                  let epoch = snapshot.checkpointEpoch else { continue }
            let plan = TerminalReplayPlan.trimmed(
                TerminalReplayPlan.Input(photo: snapshot.checkpoint?.snapshotAnsi, photoGeometry: snapshot.photoGeometry,
                                         delta: snapshot.delta, deltaGeometry: snapshot.geometry,
                                         deltaResizes: snapshot.deltaResizes ?? []),
                maxDelta: TerminalReplayPlan.mobileMaxDelta)
            let buffer = ReflowCache.shared.buffer(for: candidate.sessionId)
            // 下载期间用户可能已经点开了它：那边会自己加载，这里不覆盖
            guard buffer.resumePoint == nil, !buffer.isRebasing, buffer.lines.isEmpty else { continue }
            await buffer.preload(plan, at: TerminalResumePoint(seq: snapshot.endSeq, epoch: epoch))
        }
    }
}
