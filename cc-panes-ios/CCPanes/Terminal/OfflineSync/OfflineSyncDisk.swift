import Foundation

/// 离线同步的磁盘层（无状态、线程安全：只按路径读写，调用方放在后台任务里跑）。
///
/// 位置：`Application Support/offline/`，并标记「不进 iCloud 备份」。
/// 不放 `Caches`：系统空间紧张时会清 Caches，而这份数据的意义恰恰是「电脑不在线时还能看」——
/// 被悄悄清掉用户就在最需要的时候看不到了；容量由我们自己按上限 LRU 管（默认 1GB，设置里可清除）。
/// 能从电脑重新下载，所以排除备份（与 `TranscriptStore` 同在 Application Support）。
///
/// ```
/// offline/
///   sessions/<电脑id>/<会话id>/
///     meta.json      元数据（原子写）
///     base.json      最近一次完整快照：照片 + delta + 网格 + resize（原子写）
///     chunks.jsonl   其后的增量，一行一段 JSON（追加；读时只认与基准首尾相接的段，写坏的尾行忽略）
///   mirror/<电脑id>.json   该电脑最近一次的终端 tab 卡片（离线时照样列出）
/// ```
struct OfflineSyncDisk: Sendable {
    let root: URL

    static var defaultRoot: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appending(path: "offline", directoryHint: .isDirectory)
    }

    init(root: URL = OfflineSyncDisk.defaultRoot) {
        self.root = root
        var url = root
        try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? url.setResourceValues(values)
    }

    var sessionsDir: URL { root.appending(path: "sessions", directoryHint: .isDirectory) }
    var mirrorDir: URL { root.appending(path: "mirror", directoryHint: .isDirectory) }

    static func safe(_ raw: String) -> String {
        let mapped = String(raw.map { $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" ? $0 : "_" })
        return mapped.isEmpty ? "_" : mapped
    }

    func dir(_ key: OfflineSessionKey) -> URL {
        sessionsDir.appending(path: Self.safe(key.computerId), directoryHint: .isDirectory)
            .appending(path: Self.safe(key.sessionId), directoryHint: .isDirectory)
    }

    // MARK: 会话

    func allMetas() -> [OfflineSessionMeta] {
        let fm = FileManager.default
        guard let computers = try? fm.contentsOfDirectory(at: sessionsDir, includingPropertiesForKeys: nil) else { return [] }
        var out: [OfflineSessionMeta] = []
        for computer in computers {
            guard let sessions = try? fm.contentsOfDirectory(at: computer, includingPropertiesForKeys: nil) else { continue }
            for session in sessions {
                if let data = try? Data(contentsOf: session.appending(path: "meta.json")),
                   let meta = try? JSONDecoder().decode(OfflineSessionMeta.self, from: data) {
                    out.append(meta)
                } else {
                    // 没有元数据的残留目录（写到一半被杀）：清掉
                    try? fm.removeItem(at: session)
                }
            }
        }
        return out
    }

    func load(_ key: OfflineSessionKey) -> OfflineRecord? {
        let dir = dir(key)
        guard let metaData = try? Data(contentsOf: dir.appending(path: "meta.json")),
              let meta = try? JSONDecoder().decode(OfflineSessionMeta.self, from: metaData),
              let baseData = try? Data(contentsOf: dir.appending(path: "base.json")),
              let base = try? JSONDecoder().decode(OfflineBase.self, from: baseData) else { return nil }
        return OfflineRecord(meta: meta, base: base, chunks: readChunks(dir, after: base.endSeq))
    }

    /// 只认与基准首尾相接的增量：断链 / 写坏的行之后一律丢弃。
    private func readChunks(_ dir: URL, after start: UInt64) -> [OfflineChunk] {
        guard let data = try? Data(contentsOf: dir.appending(path: "chunks.jsonl")) else { return [] }
        var cursor = start
        var out: [OfflineChunk] = []
        let decoder = JSONDecoder()
        for line in data.split(separator: UInt8(ascii: "\n")) {
            guard let chunk = try? decoder.decode(OfflineChunk.self, from: Data(line)), chunk.from == cursor else { break }
            out.append(chunk)
            cursor = chunk.to
        }
        return out
    }

    /// 整份快照替换基准：先写基准，再删旧增量，最后写元数据（每一步都是原子的；中途被杀读回时旧增量接不上基准会被丢弃）。
    @discardableResult
    func writeBase(_ base: OfflineBase, meta: OfflineSessionMeta) throws -> OfflineSessionMeta {
        let dir = dir(meta.key)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try JSONEncoder().encode(base).write(to: dir.appending(path: "base.json"), options: .atomic)
        try? FileManager.default.removeItem(at: dir.appending(path: "chunks.jsonl"))
        var next = meta
        next.incrementBytes = 0
        return try writeMeta(next)
    }

    /// 追加一段增量。
    @discardableResult
    func append(_ chunk: OfflineChunk, meta: OfflineSessionMeta) throws -> OfflineSessionMeta {
        let dir = dir(meta.key)
        let url = dir.appending(path: "chunks.jsonl")
        var line = try JSONEncoder().encode(chunk)
        line.append(UInt8(ascii: "\n"))
        if FileManager.default.fileExists(atPath: url.path) {
            let handle = try FileHandle(forWritingTo: url)
            defer { try? handle.close() }
            try handle.seekToEnd()
            try handle.write(contentsOf: line)
        } else {
            try line.write(to: url, options: .atomic)
        }
        var next = meta
        next.incrementBytes += line.count
        return try writeMeta(next)
    }

    /// 写元数据（顺带量一下目录大小）。
    @discardableResult
    func writeMeta(_ meta: OfflineSessionMeta) throws -> OfflineSessionMeta {
        let dir = dir(meta.key)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        var next = meta
        next.bytes = Self.size(of: dir, excluding: "meta.json") + 512
        try JSONEncoder().encode(next).write(to: dir.appending(path: "meta.json"), options: .atomic)
        return next
    }

    func remove(_ key: OfflineSessionKey) {
        try? FileManager.default.removeItem(at: dir(key))
    }

    func removeAll() {
        try? FileManager.default.removeItem(at: sessionsDir)
        try? FileManager.default.removeItem(at: mirrorDir)
    }

    // MARK: 镜像卡片

    func loadMirror(_ computerId: String) -> OfflineMirrorSnapshot? {
        guard let data = try? Data(contentsOf: mirrorDir.appending(path: Self.safe(computerId) + ".json")) else { return nil }
        return try? JSONDecoder().decode(OfflineMirrorSnapshot.self, from: data)
    }

    func saveMirror(_ snapshot: OfflineMirrorSnapshot, computerId: String) throws {
        try FileManager.default.createDirectory(at: mirrorDir, withIntermediateDirectories: true)
        try JSONEncoder().encode(snapshot).write(to: mirrorDir.appending(path: Self.safe(computerId) + ".json"),
                                                 options: .atomic)
    }

    var mirrorBytes: Int { Self.size(of: mirrorDir) }

    // MARK: 工具

    static func size(of dir: URL, excluding skip: String? = nil) -> Int {
        let fm = FileManager.default
        guard let walker = fm.enumerator(at: dir, includingPropertiesForKeys: [.fileSizeKey, .isRegularFileKey]) else { return 0 }
        var total = 0
        for case let url as URL in walker where url.lastPathComponent != skip {
            let values = try? url.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey])
            if values?.isRegularFile == true { total += values?.fileSize ?? 0 }
        }
        return total
    }
}

/// 一台电脑最近一次的「终端」tab 卡片（离线时照样列出）。只存列出 / 打开所需的字段，Agent 对话卡不存（离线打不开）。
struct OfflineMirrorSnapshot: Codable, Equatable, Sendable {
    struct Card: Codable, Equatable, Sendable {
        var sessionId: String
        var title: String
        var projectName: String?
        var cliTool: String?
        var paneOrdinal: Int?
        var isActiveLeaf: Bool
        var orphanReason: String?
        var projectPath: String?
        var status: String
        var lastOutputAt: Int64?
        var updatedAt: Int64?
    }

    struct Group: Codable, Equatable, Sendable {
        /// layout / mobileRemote / orphan
        var kind: String
        var title: String
        var layoutId: String?
        var isCurrentLayout: Bool
        var cards: [Card]
    }

    var savedAt: Date
    var groups: [Group]

    init(savedAt: Date, groups: [Group]) {
        self.savedAt = savedAt
        self.groups = groups
    }

    init(state: MirrorState, savedAt: Date) {
        self.savedAt = savedAt
        groups = state.groups.compactMap { group in
            let cards = group.cards.filter { !$0.isAgentChat }.map { card in
                Card(sessionId: card.sessionId, title: card.title, projectName: card.projectName, cliTool: card.cliTool,
                     paneOrdinal: card.paneOrdinal, isActiveLeaf: card.isActiveLeaf, orphanReason: card.orphanReason,
                     projectPath: card.projectPath, status: card.info.status, lastOutputAt: card.info.lastOutputAt,
                     updatedAt: card.info.updatedAt)
            }
            guard !cards.isEmpty else { return nil }
            let kind = switch group.kind {
            case .layout: "layout"
            case .mobileRemote: "mobileRemote"
            case .orphan: "orphan"
            }
            return Group(kind: kind, title: group.title, layoutId: group.layoutId,
                         isCurrentLayout: group.isCurrentLayout, cards: cards)
        }
    }

    /// 还原成镜像组（无分屏几何 / 标签元数据，够列出与打开）。
    var mirrorGroups: [MirrorGroup] {
        groups.map { group in
            let kind: MirrorGroupKind = switch group.kind {
            case "mobileRemote": .mobileRemote
            case "orphan": .orphan
            default: .layout
            }
            let cards = group.cards.map { card in
                MirrorCard(sessionId: card.sessionId, title: card.title,
                           info: SessionInfo(sessionId: card.sessionId, status: card.status,
                                             lastOutputAt: card.lastOutputAt, updatedAt: card.updatedAt),
                           projectName: card.projectName, cliTool: card.cliTool, paneOrdinal: card.paneOrdinal,
                           isActiveLeaf: card.isActiveLeaf, orphanReason: card.orphanReason, projectPath: card.projectPath)
            }
            return MirrorGroup(kind: kind, title: group.title, cards: cards, layoutId: group.layoutId,
                               isCurrentLayout: group.isCurrentLayout)
        }
    }
}
