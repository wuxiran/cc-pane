import Foundation

/// 对话记录的本地缓存：按会话（CLI + 续接 id）存到手机磁盘，App 重启也在。
/// 加载过的就留着，再打开先直接显示缓存，只向电脑要新增的部分；往前翻也从缓存的最早一条接着取。
struct TranscriptCache: Codable, Equatable {
    /// 时间正序。
    var messages: [TranscriptMessage]
    /// 再往前取的游标（nil = 已到对话开头，或还没取过更早的）。
    var before: String?
    /// 电脑上是否还有更早的。
    var hasEarlier: Bool

    /// 这一段和缓存有没有接上（缓存还空着也算）。
    func touches(_ page: [TranscriptMessage]) -> Bool {
        guard !messages.isEmpty else { return true }
        let known = Set(messages.map(\.id))
        return page.contains { known.contains($0.id) }
    }

    /// 合并最新一页（时间正序）：与缓存末尾有重叠就只接上新的；没有重叠（离开太久 / 会话换了）就以最新一页重来。
    /// 返回是否有变化。
    mutating func mergeLatest(_ page: [TranscriptMessage], pageHasEarlier: Bool, pageBefore: String?) -> Bool {
        guard !messages.isEmpty else {
            messages = page
            hasEarlier = pageHasEarlier
            before = pageBefore
            return !page.isEmpty
        }
        let known = Dictionary(messages.enumerated().map { ($1.id, $0) }, uniquingKeysWith: { a, _ in a })
        guard let overlap = page.lastIndex(where: { known[$0.id] != nil }) else {
            messages = page
            hasEarlier = pageHasEarlier
            before = pageBefore
            return true
        }
        // 重叠部分以电脑为准（消息可能被改写，如流式回复补全）
        var changed = false
        for message in page[...overlap] {
            if let index = known[message.id], messages[index] != message {
                messages[index] = message
                changed = true
            }
        }
        let fresh = page[(overlap + 1)...]
        if !fresh.isEmpty {
            messages.append(contentsOf: fresh)
            changed = true
        }
        return changed
    }

    /// 接上更早的一页（时间正序），去掉与缓存重复的。
    mutating func prependEarlier(_ page: [TranscriptMessage], hasEarlier: Bool, before: String?) -> [TranscriptMessage] {
        let known = Set(messages.map(\.id))
        let older = page.filter { !known.contains($0.id) }
        messages = older + messages
        self.hasEarlier = hasEarlier
        self.before = before
        return older
    }
}

@MainActor
final class TranscriptStore {
    static let shared = TranscriptStore()
    /// 每个会话最多留这么多条（更早的丢掉，需要时再从电脑取）。
    nonisolated static let maxMessages = 5000
    /// 最多缓存几个会话的文件（按最近使用淘汰）。
    nonisolated static let maxSessions = 40

    private var memory: [String: TranscriptCache] = [:]
    private let directory: URL

    init(directory: URL? = nil) {
        let base = directory ?? FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appending(path: "transcripts", directoryHint: .isDirectory)
        self.directory = base
        try? FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
    }

    static func key(cli: String, resumeId: String) -> String { "\(cli)-\(resumeId)" }

    func load(_ key: String) -> TranscriptCache? {
        if let hit = memory[key] { return hit }
        guard let data = try? Data(contentsOf: file(key)),
              let cache = try? JSONDecoder().decode(TranscriptCache.self, from: data) else { return nil }
        memory[key] = cache
        return cache
    }

    func save(_ key: String, _ cache: TranscriptCache) {
        var trimmed = cache
        if trimmed.messages.count > Self.maxMessages {
            trimmed.messages.removeFirst(trimmed.messages.count - Self.maxMessages)
            // 丢掉的那段之前还有：游标指向现在最早的一条
            trimmed.hasEarlier = true
            trimmed.before = trimmed.messages.first?.id
        }
        memory[key] = trimmed
        let url = file(key)
        if let data = try? JSONEncoder().encode(trimmed) {
            Task.detached(priority: .utility) {
                try? data.write(to: url, options: .atomic)
                TranscriptStore.prune(url.deletingLastPathComponent(), keep: TranscriptStore.maxSessions)
            }
        }
    }

    private func file(_ key: String) -> URL {
        let safe = key.map { $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" ? $0 : "_" }
        return directory.appending(path: String(safe) + ".json")
    }

    nonisolated private static func prune(_ directory: URL, keep: Int) {
        let fm = FileManager.default
        guard let files = try? fm.contentsOfDirectory(at: directory, includingPropertiesForKeys: [.contentModificationDateKey]),
              files.count > keep else { return }
        let sorted = files.sorted {
            let a = (try? $0.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
            let b = (try? $1.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
            return a > b
        }
        for old in sorted.dropFirst(keep) { try? fm.removeItem(at: old) }
    }
}
