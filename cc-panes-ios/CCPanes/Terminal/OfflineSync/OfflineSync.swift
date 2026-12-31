import Foundation
import Observation
import UIKit
import os

private let log = Logger(subsystem: "com.ccpanes.ios", category: "offline-sync")

/// 「离线同步」：把正在聊的终端会话预先下载到手机并持续跟上，点开即显示；电脑离线 / 没网时照样能看。
///
/// - 范围：设置开关（默认开）；默认同步最近 24 小时有输出的会话，单个会话可「保持同步」/「不同步」。
/// - 节奏：App 在前台时每 15 秒按会话一个一个走一遍；卡片 `lastOutputAt` 没变的跳过（不发请求）；
///   有变化的从已存位置要增量（新版电脑端回显 `sinceSeq` 只回增量），接不上 / 旧版电脑端回整份就替换基准。
///   增量累计超过 2MB 或 epoch 变了换一份新的完整快照。打开着的会话画面靠实时流，落盘节流到 60 秒一次。
/// - 内存与磁盘一致：没打开的会话，内存里的画面（`ReflowCache`）正好停在磁盘位置时把同一段增量也喂给它；
///   打开会话时内存里没有画面就先从磁盘建好，再只向电脑要增量。
/// - 容量：默认上限 1GB（可选 500MB / 1GB / 2GB / 不限），超出按最近查看 / 同步 LRU 淘汰；设置里可看占用、清除。
/// - 关掉开关：回到原来的「内存预加载」（`TerminalPreloader`），不写磁盘。
@MainActor
@Observable
final class OfflineSync {
    static let shared = OfflineSync()

    nonisolated static let enabledKey = "offlineSync.enabled"
    nonisolated static let capKey = "offlineSync.capMB"
    nonisolated static let overridesKey = "offlineSync.overrides"
    /// 前台一轮的间隔。
    static let interval: Duration = .seconds(15)

    var enabled: Bool {
        didSet { defaults.set(enabled, forKey: Self.enabledKey) }
    }
    /// 存储上限（MB）；`unlimitedCap` = 不限。
    var capMB: Int {
        didSet {
            defaults.set(capMB, forKey: Self.capKey)
            Task { await enforceCap() }
        }
    }
    /// sessionId → 元数据（列表「已同步 · N 分钟前」、离线可否打开）。
    private(set) var metas: [String: OfflineSessionMeta] = [:]
    /// sessionId → 偏好。
    private(set) var overrides: [String: OfflineSyncOverride]
    private(set) var mirrorBytes = 0
    /// 正在同步的会话（界面可显示转圈；目前只用于测试 / 调试）。
    private(set) var syncing: String?

    @ObservationIgnored let disk: OfflineSyncDisk
    @ObservationIgnored private let defaults: UserDefaults
    /// sessionId → 打开的页面数（iPad 可能同一会话开在两个分屏）。
    @ObservationIgnored private var openCounts: [String: Int] = [:]
    /// 刚关掉的会话：下一轮不受「打开着 60 秒一次」节流，立即落盘。
    @ObservationIgnored private var forced = Set<String>()
    /// 不认 sinceSeq 的旧版电脑端（每次回整份）：同一会话 5 分钟一次。
    @ObservationIgnored private var legacyComputers = Set<String>()
    @ObservationIgnored private var mirrors: [String: OfflineMirrorSnapshot] = [:]
    @ObservationIgnored private var mirrorsLoaded = Set<String>()
    @ObservationIgnored private var running = false
    @ObservationIgnored private var tick = 0
    /// 最近一次点开会话的时间；这之后一小段时间不开始新的下载。
    @ObservationIgnored private var openedAt: Date?
    static let yieldAfterOpen: TimeInterval = 10

    init(disk: OfflineSyncDisk = OfflineSyncDisk(), defaults: UserDefaults = .standard) {
        self.disk = disk
        self.defaults = defaults
        enabled = defaults.object(forKey: Self.enabledKey) as? Bool ?? true
        let cap = defaults.integer(forKey: Self.capKey)
        capMB = cap > 0 || cap == Self.unlimitedCap ? cap : OfflineSyncPolicy.defaultCapBytes / 1024 / 1024
        if let data = defaults.data(forKey: Self.overridesKey),
           let decoded = try? JSONDecoder().decode([String: OfflineSyncOverride].self, from: data) {
            overrides = decoded
        } else {
            overrides = [:]
        }
        // 元数据很小（每个会话一个几百字节的文件）：启动时同步读进来，离线打开 / 列表标记立即可用
        for meta in disk.allMetas() { metas[meta.sessionId] = meta }
        mirrorBytes = disk.mirrorBytes
    }

    nonisolated static let unlimitedCap = -1
    var capBytes: Int { capMB == Self.unlimitedCap ? Int.max : capMB * 1024 * 1024 }
    var usedBytes: Int { metas.values.reduce(mirrorBytes) { $0 + $1.bytes } }

    func meta(_ sessionId: String) -> OfflineSessionMeta? { metas[sessionId] }
    func hasRecord(_ sessionId: String) -> Bool { metas[sessionId] != nil }
    func syncedAt(_ sessionId: String) -> Date? { metas[sessionId]?.syncedAt }
    func override(_ sessionId: String) -> OfflineSyncOverride? { overrides[sessionId] }

    /// 单个会话的偏好。选中当前已生效的那项 = 回到自动。「不同步」同时删掉已存的副本。
    func setOverride(_ sessionId: String, _ value: OfflineSyncOverride?) {
        let next = overrides[sessionId] == value ? nil : value
        overrides[sessionId] = next
        if let data = try? JSONEncoder().encode(overrides) { defaults.set(data, forKey: Self.overridesKey) }
        if next == .never, let meta = metas.removeValue(forKey: sessionId) {
            let disk = disk
            Task.detached(priority: .utility) { disk.remove(meta.key) }
        }
        if next == .keep { forced.insert(sessionId) }
    }

    // MARK: - 打开 / 关闭

    func noteOpened(_ sessionId: String) {
        openCounts[sessionId, default: 0] += 1
        openedAt = .now
        touchViewed(sessionId)
    }

    func noteClosed(_ sessionId: String) {
        let left = (openCounts[sessionId] ?? 1) - 1
        openCounts[sessionId] = left > 0 ? left : nil
        if left <= 0 { forced.insert(sessionId) }
        touchViewed(sessionId)
    }

    func isOpen(_ sessionId: String) -> Bool { (openCounts[sessionId] ?? 0) > 0 }

    private func touchViewed(_ sessionId: String) {
        guard var meta = metas[sessionId] else { return }
        meta.viewedAt = .now
        metas[sessionId] = meta
        let disk = disk
        Task.detached(priority: .utility) { try? disk.writeMeta(meta) }
    }

    // MARK: - 从磁盘建画面

    /// 打开会话前：内存里没有画面而磁盘上有，就先在后台从磁盘建好（之后 attach 只要增量）。
    func prepare(_ sessionId: String, buffer: ReflowBuffer) async {
        guard buffer.resumePoint == nil else { return }
        // 本轮同步可能正在给它建画面：等一会儿
        var waited = 0
        while buffer.isRebasing, waited < 60 {
            try? await Task.sleep(for: .milliseconds(50))
            waited += 1
        }
        guard buffer.resumePoint == nil, buffer.lines.isEmpty, !buffer.isRebasing else { return }
        await hydrate(sessionId, into: buffer)
    }

    /// 离线查看用的画面：内存里有就用（可能比磁盘更新），否则从磁盘建。
    func offlineBuffer(_ sessionId: String) async -> ReflowBuffer? {
        if let cached = ReflowCache.shared.cached(sessionId), cached.resumePoint != nil || !cached.lines.isEmpty {
            return cached
        }
        guard metas[sessionId] != nil else { return nil }
        let buffer = ReflowCache.shared.buffer(for: sessionId)
        guard !buffer.isRebasing else { return buffer }
        return await hydrate(sessionId, into: buffer) ? buffer : nil
    }

    @discardableResult
    private func hydrate(_ sessionId: String, into buffer: ReflowBuffer) async -> Bool {
        guard let meta = metas[sessionId] else { return false }
        let disk = disk
        let key = meta.key
        guard let record = await Task.detached(priority: .userInitiated, operation: { disk.load(key) }).value else {
            return false
        }
        await buffer.preload(record.replayInput(), at: record.resumePoint)
        return true
    }

    // MARK: - 常驻循环

    /// 前台每 15 秒一轮。关掉开关时退回原来的内存预加载（60 秒一次）。
    func run(hub: ConnectionHub) async {
        while !Task.isCancelled {
            tick += 1
            if UIApplication.shared.applicationState != .background {
                await APIClient.$isBulk.withValue(true) {
                    if enabled {
                        await syncRound(hub: hub)
                    } else if tick % 4 == 1 {
                        await TerminalPreloader.shared.preloadOnce(hub: hub)
                    }
                }
            }
            try? await Task.sleep(for: Self.interval)
        }
    }

    /// 一轮：记下各在线电脑的卡片（离线列出用）→ 选会话 → 一个一个同步 → 内存预建前几个 → 超额淘汰。
    /// `limit` / `deadline`：后台刷新时只做最新的几个、在时限内收手。
    func syncRound(hub: ConnectionHub, limit: Int? = nil, deadline: Date? = nil) async {
        guard enabled, !running else { return }
        running = true
        defer { running = false }
        let now = Date()
        var cards: [(computerId: String, card: MirrorCard)] = []
        var apis: [String: APIClient] = [:]
        for link in hub.links where link.status.isOnline {
            guard let api = link.api, let mirror = link.mirror, mirror.loaded else { continue }
            apis[link.id] = api
            saveMirror(link.id, state: mirror.state, at: now)
            cards += mirror.state.groups.flatMap { group in group.cards.map { (link.id, $0) } }
        }
        var candidates = OfflineSyncPolicy.select(cards, overrides: overrides, now: now)
        if let limit { candidates = Array(candidates.prefix(limit)) }
        // 一个一个来：不和用户正在打开的会话抢带宽 / CPU
        for candidate in candidates {
            guard !Task.isCancelled, enabled else { break }
            if let deadline, Date() > deadline { break }
            guard let api = apis[candidate.key.computerId] else { continue }
            // 刚点开一个会话：带宽先让给它，剩下的下一轮再同步
            if limit == nil, let openedAt, Date().timeIntervalSince(openedAt) < Self.yieldAfterOpen { break }
            let id = candidate.sessionId
            let due = OfflineSyncPolicy.isDue(candidate, meta: metas[id], now: .now, isOpen: isOpen(id),
                                              legacyServer: legacyComputers.contains(candidate.key.computerId),
                                              forced: forced.contains(id))
            guard due else { continue }
            forced.remove(id)
            await sync(candidate, api: api)
        }
        if limit == nil { await warmCache(candidates) }
        await enforceCap()
    }

    /// 同步一个会话：有存过就要增量，否则（或该压缩了）要整份。
    func sync(_ candidate: OfflineSyncCandidate, api: APIClient) async {
        let id = candidate.sessionId
        let previous = metas[id]
        let since = OfflineSyncPolicy.shouldCompact(previous) ? nil : previous?.resumePoint
        syncing = id
        defer { syncing = nil }
        let snapshot: RecoverySnapshot
        do {
            guard let fetched = try await api.recoverySnapshot(id, since: since) else { return }
            snapshot = fetched
        } catch {
            log.info("offline sync fetch failed")
            return
        }
        // 没有 epoch（很旧的 daemon）：续不上位置，不存
        guard let epoch = snapshot.checkpointEpoch, overrides[id] != .never, enabled else { return }
        if since != nil {
            if snapshot.sinceSeq == nil { legacyComputers.insert(candidate.key.computerId) }
            else { legacyComputers.remove(candidate.key.computerId) }
        }
        let input = TerminalReplayPlan.Input(photo: snapshot.checkpoint?.snapshotAnsi, photoGeometry: snapshot.photoGeometry,
                                             delta: snapshot.delta, deltaGeometry: snapshot.geometry,
                                             deltaResizes: snapshot.deltaResizes ?? [])
        let action = OfflineSyncPolicy.classify(requested: since, sinceSeq: snapshot.sinceSeq, epoch: epoch,
                                                endSeq: snapshot.endSeq)
        var meta = previous ?? OfflineSessionMeta(computerId: candidate.key.computerId, sessionId: id, epoch: epoch,
                                                  endSeq: snapshot.endSeq, syncedAt: .now)
        meta.computerId = candidate.key.computerId
        meta.title = candidate.title
        meta.cliTool = candidate.cliTool
        meta.lastOutputAt = candidate.lastOutputAt
        meta.syncedAt = .now
        let disk = disk
        let point = TerminalResumePoint(seq: snapshot.endSeq, epoch: epoch)
        switch action {
        case .unchanged:
            let written = meta
            metas[id] = (try? await Task.detached(priority: .utility) { try disk.writeMeta(written) }.value) ?? meta
        case .append:
            guard let since else { return }
            let chunk = OfflineChunk(from: since.seq, to: snapshot.endSeq, delta: snapshot.delta,
                                     geometry: snapshot.geometry, resizes: snapshot.deltaResizes ?? [])
            meta.epoch = epoch
            meta.endSeq = snapshot.endSeq
            let written = meta
            guard let saved = try? await Task.detached(priority: .utility, operation: {
                try disk.append(chunk, meta: written)
            }).value else { return }
            metas[id] = saved
            feedIncrement(id, input: input, from: since, to: point)
        case .replaceBase:
            meta.epoch = epoch
            meta.endSeq = snapshot.endSeq
            let base = OfflineBase(epoch: epoch, endSeq: snapshot.endSeq, input: input)
            let written = meta
            guard let saved = try? await Task.detached(priority: .utility, operation: {
                try disk.writeBase(base, meta: written)
            }).value else { return }
            metas[id] = saved
            await rebaseCached(id, input: input, at: point)
        }
    }

    /// 内存里的画面正好停在增量起点、且没打开：把同一段增量喂给它，内存与磁盘保持一致。
    /// 打开着的会话由实时流更新，不能重复写。
    private func feedIncrement(_ id: String, input: TerminalReplayPlan.Input, from: TerminalResumePoint,
                               to: TerminalResumePoint) {
        guard !isOpen(id), let buffer = ReflowCache.shared.cached(id), !buffer.isRebasing,
              buffer.resumePoint == from else { return }
        if let start = TerminalReplayPlan.initialGeometry(input) { buffer.resize(geometry: start) }
        for step in TerminalReplayPlan.steps(input) {
            switch step {
            case .resize(let geometry): buffer.resize(geometry: geometry)
            case .write(let text): buffer.write(text)
            }
        }
        buffer.noteSynced(to)
    }

    /// 换了基准：内存里已有的（没打开的）画面也按新快照重建。
    private func rebaseCached(_ id: String, input: TerminalReplayPlan.Input, at point: TerminalResumePoint) async {
        guard !isOpen(id), let buffer = ReflowCache.shared.cached(id), !buffer.isRebasing else { return }
        await buffer.preload(input, at: point)
    }

    /// 阅读排版：最新的几个会话在内存里预先建好画面（点开直接显示）。
    private func warmCache(_ candidates: [OfflineSyncCandidate]) async {
        guard TerminalDisplayMode.current == .reflow else { return }
        for candidate in candidates.prefix(TerminalPreloader.limit) {
            guard !Task.isCancelled, enabled else { return }
            let id = candidate.sessionId
            guard metas[id] != nil, !isOpen(id), ReflowCache.shared.cached(id) == nil else { continue }
            let buffer = ReflowCache.shared.buffer(for: id)
            await hydrate(id, into: buffer)
        }
    }

    // MARK: - 容量

    func enforceCap() async {
        let evict = OfflineSyncPolicy.evictions(Array(metas.values), extraBytes: mirrorBytes, cap: capBytes,
                                                protected: Set(openCounts.keys))
        guard !evict.isEmpty else { return }
        for key in evict { metas[key.sessionId] = nil }
        let disk = disk
        await Task.detached(priority: .utility) { for key in evict { disk.remove(key) } }.value
    }

    /// 设置 →「清除离线数据」。
    func clearAll() async {
        metas.removeAll()
        mirrors.removeAll()
        mirrorsLoaded.removeAll()
        let disk = disk
        await Task.detached(priority: .utility) { disk.removeAll() }.value
        mirrorBytes = 0
    }

    // MARK: - 离线卡片

    /// 该电脑最近一次的卡片（离线时「终端」tab 照样列出）。
    func mirror(for computerId: String) -> OfflineMirrorSnapshot? {
        guard enabled else { return nil }
        if !mirrorsLoaded.contains(computerId) {
            mirrorsLoaded.insert(computerId)
            mirrors[computerId] = disk.loadMirror(computerId)
        }
        return mirrors[computerId]
    }

    private func saveMirror(_ computerId: String, state: MirrorState, at now: Date) {
        guard !state.isEmpty else { return }
        let snapshot = OfflineMirrorSnapshot(state: state, savedAt: now)
        let previous = mirrorsLoaded.contains(computerId) ? mirrors[computerId] : disk.loadMirror(computerId)
        mirrorsLoaded.insert(computerId)
        mirrors[computerId] = snapshot
        // 卡片没变（只差保存时间）就不重写，但 5 分钟刷新一次时间戳
        if let previous, previous.groups == snapshot.groups, now.timeIntervalSince(previous.savedAt) < 300 {
            mirrors[computerId] = previous
            return
        }
        let disk = disk
        Task.detached(priority: .utility) { [weak self] in
            try? disk.saveMirror(snapshot, computerId: computerId)
            let bytes = disk.mirrorBytes
            await self?.mirrorBytesChanged(bytes)
        }
    }

    private func mirrorBytesChanged(_ bytes: Int) { mirrorBytes = bytes }
}
