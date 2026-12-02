import Foundation

// 「离线同步」的数据模型与纯规则（选哪些会话、要不要同步、增量还是整份、何时压缩、超额淘汰谁）。
// 不碰网络 / 磁盘 / 主线程，`OfflineSyncTests` 直接覆盖。

/// 一个已同步会话在磁盘上的位置：按电脑 id + 会话 id 分目录。
struct OfflineSessionKey: Hashable, Codable, Sendable {
    var computerId: String
    var sessionId: String
}

/// 最近一次完整快照（照片 + 其后全部输出 + 网格），之后的增量接在它后面。
struct OfflineBase: Codable, Equatable, Sendable {
    var epoch: String
    var endSeq: UInt64
    var photo: String?
    var photoGeometry: TerminalGeometry?
    var delta: String
    var deltaGeometry: TerminalGeometry?
    var deltaResizes: [TerminalDeltaResize]

    init(epoch: String, endSeq: UInt64, input: TerminalReplayPlan.Input) {
        self.epoch = epoch
        self.endSeq = endSeq
        photo = input.photo
        photoGeometry = input.photoGeometry
        delta = input.delta
        deltaGeometry = input.deltaGeometry
        deltaResizes = input.deltaResizes
    }

    var input: TerminalReplayPlan.Input {
        TerminalReplayPlan.Input(photo: photo, photoGeometry: photoGeometry, delta: delta,
                                 deltaGeometry: deltaGeometry, deltaResizes: deltaResizes)
    }
}

/// 一段增量：输出流 `(from, to]`（UTF-8 字节序号）的原始文本 + 起点网格 + 段内 resize。
struct OfflineChunk: Codable, Equatable, Sendable {
    var from: UInt64
    var to: UInt64
    var delta: String
    var geometry: TerminalGeometry?
    var resizes: [TerminalDeltaResize]

    /// 估算的磁盘占用（压缩判断用，按 UTF-16 码元 ×2 估，宁大勿小）。
    var approxBytes: Int { delta.utf16.count * 2 + 64 }
}

/// 列表 / 淘汰用的元数据（小文件，启动时全部读进内存）。
struct OfflineSessionMeta: Codable, Equatable, Sendable {
    var computerId: String
    var sessionId: String
    var title: String?
    var cliTool: String?
    var epoch: String
    /// 已同步到的位置（含增量）。
    var endSeq: UInt64
    /// 上次同步时镜像卡上的 `lastOutputAt`：没变就跳过（不发请求）。
    var lastOutputAt: Int64?
    var syncedAt: Date
    var viewedAt: Date?
    /// 当前基准快照之后累计的增量大小（超过阈值就换一份新的完整快照）。
    var incrementBytes: Int = 0
    /// 该会话在磁盘上的总大小。
    var bytes: Int = 0

    var key: OfflineSessionKey { OfflineSessionKey(computerId: computerId, sessionId: sessionId) }
    var resumePoint: TerminalResumePoint { TerminalResumePoint(seq: endSeq, epoch: epoch) }
    /// LRU：最近一次查看或同步。
    var lastUsed: Date { max(syncedAt, viewedAt ?? .distantPast) }
}

/// 磁盘上读回的完整记录。
struct OfflineRecord: Equatable, Sendable {
    var meta: OfflineSessionMeta
    var base: OfflineBase
    /// 只含与基准首尾相接的增量（断链之后的丢弃）。
    var chunks: [OfflineChunk]

    var resumePoint: TerminalResumePoint {
        TerminalResumePoint(seq: chunks.last?.to ?? base.endSeq, epoch: base.epoch)
    }

    /// 基准 + 增量拼成一份回放输入（delta 首尾相接，resize 偏移平移），交给 `ReflowBuffer.preload`。
    func replayInput() -> TerminalReplayPlan.Input {
        OfflineSyncPolicy.combine(base.input, chunks)
    }
}

/// 单个会话的同步偏好（终端卡长按 / 终端页 ⋯ 菜单）。没有记录 = 自动（24 小时内有输出就同步）。
enum OfflineSyncOverride: String, Codable, Sendable {
    case keep
    case never
}

/// 这一轮要同步的会话。
struct OfflineSyncCandidate: Equatable, Sendable {
    var key: OfflineSessionKey
    var title: String
    var cliTool: String?
    var lastOutputAt: Int64?
    var sessionId: String { key.sessionId }
}

/// 拿到一份恢复快照后怎么落盘。
enum OfflineSyncAction: Equatable, Sendable {
    /// 没有新输出（旧版电脑端回整份但末尾序号没动也算）。
    case unchanged
    /// 服务端只回了增量：接在后面。
    case append
    /// 整份快照（首次 / epoch 变了 / 接不上 / 旧版电脑端不认 sinceSeq / 主动压缩）：替换基准。
    case replaceBase
}

enum OfflineSyncPolicy {
    /// 默认范围：最近 24 小时有输出的会话。
    static let recentWindow: TimeInterval = 24 * 3600
    /// 自动范围最多几个（「保持同步」的不受限）。
    static let maxAutoSessions = 30
    /// 增量累计超过这么多就换一份新的完整快照（不让回放越拖越长）。
    static let compactThreshold = 2 * 1024 * 1024
    /// 打开着的会话：画面靠实时流更新，落盘节流到这么久一次。
    static let openInterval: TimeInterval = 60
    /// 旧版电脑端（不认 sinceSeq，每次回整份）：同一会话最快这么久拉一次，省流量。
    static let legacyInterval: TimeInterval = 300
    /// 卡片没给 lastOutputAt 时：这么久没同步就再拉一次。
    static let unknownInterval: TimeInterval = 300
    /// 默认存储上限（1GB）。
    static let defaultCapBytes = 1024 * 1024 * 1024

    /// 是否同步：「保持同步」一定同步、「不同步」一定不同步，其余看是否 24 小时内有输出。
    static func isSelected(lastOutputAt: Int64?, override: OfflineSyncOverride?, now: Date) -> Bool {
        switch override {
        case .keep: return true
        case .never: return false
        case nil:
            guard let ms = lastOutputAt else { return false }
            return now.timeIntervalSince1970 - Double(ms) / 1000 <= recentWindow
        }
    }

    /// 镜像卡 → 本轮候选：只要活着的终端会话（不含 Agent 对话 / 已退出），按最后输出从新到旧，去重；
    /// 自动范围最多 `maxAutoSessions` 个，「保持同步」的全要。
    static func select(_ cards: [(computerId: String, card: MirrorCard)], overrides: [String: OfflineSyncOverride],
                       now: Date) -> [OfflineSyncCandidate] {
        var seen = Set<String>()
        var auto = 0
        var out: [OfflineSyncCandidate] = []
        let sorted = cards
            .filter { !$0.card.isAgentChat && $0.card.phase != .exited }
            .sorted { ($0.card.info.lastOutputAt ?? 0) > ($1.card.info.lastOutputAt ?? 0) }
        for (computerId, card) in sorted where seen.insert(card.sessionId).inserted {
            let override = overrides[card.sessionId]
            guard isSelected(lastOutputAt: card.info.lastOutputAt, override: override, now: now) else { continue }
            if override == nil {
                guard auto < maxAutoSessions else { continue }
                auto += 1
            }
            out.append(OfflineSyncCandidate(key: OfflineSessionKey(computerId: computerId, sessionId: card.sessionId),
                                            title: card.displayTitle, cliTool: card.cliTool,
                                            lastOutputAt: card.info.lastOutputAt))
        }
        return out
    }

    /// 这一轮要不要真的去拉：没存过 → 要；卡片 lastOutputAt 没变 → 跳过；打开着 / 旧版电脑端按各自节流。
    static func isDue(_ candidate: OfflineSyncCandidate, meta: OfflineSessionMeta?, now: Date,
                      isOpen: Bool = false, legacyServer: Bool = false, forced: Bool = false) -> Bool {
        guard let meta else { return true }
        let age = now.timeIntervalSince(meta.syncedAt)
        if let output = candidate.lastOutputAt {
            if output == meta.lastOutputAt { return false }
        } else if age < unknownInterval {
            return false
        }
        if forced { return true }
        if isOpen, age < openInterval { return false }
        if legacyServer, age < legacyInterval { return false }
        return true
    }

    /// 要不要放弃增量、直接要一份新的完整快照（压缩）。
    static func shouldCompact(_ meta: OfflineSessionMeta?) -> Bool {
        guard let meta else { return true }
        return meta.incrementBytes > compactThreshold
    }

    /// 按请求与回包判断落盘方式。
    /// - `requested`：本次带的 `since`（nil = 本来就要整份）。
    /// - `sinceSeq`：服务端回显（只有增量真的生效才有）。
    static func classify(requested: TerminalResumePoint?, sinceSeq: UInt64?, epoch: String, endSeq: UInt64) -> OfflineSyncAction {
        guard let requested else { return .replaceBase }
        if sinceSeq == requested.seq, epoch == requested.epoch {
            return endSeq == requested.seq ? .unchanged : .append
        }
        // 整份快照：旧版电脑端恒回整份；末尾没动就不用重写
        if epoch == requested.epoch, endSeq == requested.seq { return .unchanged }
        return .replaceBase
    }

    /// 基准 + 增量拼成一份回放输入：delta 依次相接，各段起点网格与上一段末尾不同就在接缝处插一个 resize，
    /// 段内 resize 偏移按前面累计的 UTF-16 长度平移。
    static func combine(_ base: TerminalReplayPlan.Input, _ chunks: [OfflineChunk]) -> TerminalReplayPlan.Input {
        guard !chunks.isEmpty else { return base }
        var delta = base.delta
        var offset = base.delta.utf16.count
        var resizes = base.deltaResizes
        var current = TerminalReplayPlan.finalGeometry(base)
        for chunk in chunks {
            if let start = chunk.geometry, start != current {
                resizes.append(TerminalDeltaResize(offset: offset, cols: start.cols, rows: start.rows))
                current = start
            }
            for mark in chunk.resizes {
                resizes.append(TerminalDeltaResize(offset: offset + mark.offset, cols: mark.cols, rows: mark.rows))
                current = TerminalGeometry(cols: mark.cols, rows: mark.rows)
            }
            delta += chunk.delta
            offset += chunk.delta.utf16.count
        }
        return TerminalReplayPlan.Input(photo: base.photo, photoGeometry: base.photoGeometry, delta: delta,
                                        deltaGeometry: base.deltaGeometry, deltaResizes: resizes)
    }

    /// 超出上限时按 LRU（最近查看 / 同步）淘汰：返回要删的会话，`protected`（正在看的）不删。
    static func evictions(_ metas: [OfflineSessionMeta], extraBytes: Int = 0, cap: Int,
                          protected: Set<String> = []) -> [OfflineSessionKey] {
        var total = metas.reduce(extraBytes) { $0 + $1.bytes }
        guard total > cap else { return [] }
        var out: [OfflineSessionKey] = []
        for meta in metas.sorted(by: { $0.lastUsed < $1.lastUsed }) where !protected.contains(meta.sessionId) {
            guard total > cap else { break }
            out.append(meta.key)
            total -= meta.bytes
        }
        return out
    }
}

/// 「已同步 · N 分钟前」。
func offlineSyncedText(_ date: Date, now: Date = .now) -> String {
    let seconds = max(0, Int(now.timeIntervalSince(date)))
    switch seconds {
    case ..<60: return "已同步 · 刚刚"
    case ..<3600: return "已同步 · \(seconds / 60) 分钟前"
    case ..<86_400: return "已同步 · \(seconds / 3600) 小时前"
    default: return "已同步 · \(seconds / 86_400) 天前"
    }
}
