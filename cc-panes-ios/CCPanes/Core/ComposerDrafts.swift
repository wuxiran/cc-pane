import CryptoKit
import Foundation
import UIKit

/// 一个会话没发出去的输入：文字 + 附件。
struct ComposerDraft: Codable, Equatable, Sendable {
    struct Item: Codable, Equatable, Sendable, Identifiable {
        var id: UUID
        /// 文件附件的原文件名（图片为 nil）。
        var fileName: String? = nil
        /// 已传到电脑上的路径（终端附件传完后有；对话图片没有）。
        var remotePath: String? = nil
        /// 本机另存了原始数据（文件名 = 附件 id）。
        var hasBlob = false
    }

    var text = ""
    var items: [Item] = []
    var updatedAt = Date()

    /// 只剩换行 / 空格也算有内容（用户可能正在排版），完全没字没附件才算空。
    var isEmpty: Bool { text.isEmpty && items.isEmpty }
    /// 放回终端输入框的文字。只有一个换行的草稿不放回：空输入框里多出一个换行会被认成按了回车，
    /// 等于替用户往终端发了一次确认。
    var restorableText: String { text == "\n" ? "" : text }
}

/// 输入草稿（按会话）：离开页面、切后台、App 被系统结束后都还在，发送成功才清掉。
/// 内存里立即生效；落盘合并到 0.4s 一次，退到后台前立刻写完。每个会话一个目录：`draft.json` + 附件原始数据。
@MainActor
final class ComposerDraftStore {
    static let shared = ComposerDraftStore()
    /// 超过这么久没动过的草稿不再保留。
    nonisolated static let ttl: TimeInterval = 14 * 86_400

    private let root: URL
    private var drafts: [String: ComposerDraft] = [:]
    private var dirty: Set<String> = []
    private var saveTask: Task<Void, Never>?
    private var observer: (any NSObjectProtocol)?

    init(root: URL? = nil, now: Date = Date()) {
        let base = root ?? URL.applicationSupportDirectory.appending(path: "ComposerDrafts", directoryHint: .isDirectory)
        self.root = base
        prune(now: now)
        observer = NotificationCenter.default.addObserver(forName: UIApplication.willResignActiveNotification,
                                                          object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.flush() }
        }
    }

    static func chatKey(computerId: String, chatId: String) -> String { "chat|\(computerId)|\(chatId)" }
    static func terminalKey(_ sessionId: String) -> String { "terminal|\(sessionId)" }
    static func localKey(_ chatId: String) -> String { "local|\(chatId)" }

    func draft(_ key: String) -> ComposerDraft {
        if let hit = drafts[key] { return hit }
        let saved = (try? Data(contentsOf: directory(key).appending(path: "draft.json")))
            .flatMap { try? JSONDecoder().decode(ComposerDraft.self, from: $0) } ?? ComposerDraft()
        drafts[key] = saved
        return saved
    }

    func setText(_ key: String, _ text: String) {
        change(key) { $0.text = text }
    }

    /// 附件清单整体替换；不在清单里的原始数据删掉。
    func setItems(_ key: String, _ items: [ComposerDraft.Item]) {
        let kept = Set(items.filter(\.hasBlob).map(\.id))
        for item in draft(key).items where item.hasBlob && !kept.contains(item.id) {
            try? FileManager.default.removeItem(at: blobURL(key, item.id))
        }
        change(key) { $0.items = items }
    }

    /// 存附件原始数据（后台写盘）。写完时附件已经发出 / 去掉了就不留。
    func saveBlob(_ key: String, id: UUID, _ make: @escaping @Sendable () -> Data?) {
        let url = blobURL(key, id)
        Task {
            await Task.detached(priority: .utility) {
                guard let data = make() else { return }
                try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
                try? data.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
            }.value
            if !draft(key).items.contains(where: { $0.id == id && $0.hasBlob }) {
                try? FileManager.default.removeItem(at: url)
            }
        }
    }

    func blob(_ key: String, _ id: UUID) -> Data? { try? Data(contentsOf: blobURL(key, id)) }

    /// 把还没落盘的草稿写下去。
    func flush() {
        saveTask?.cancel()
        saveTask = nil
        for key in dirty { write(key) }
        dirty = []
    }

    // MARK: - 落盘

    private func change(_ key: String, _ body: (inout ComposerDraft) -> Void) {
        let old = draft(key)
        var next = old
        body(&next)
        guard next != old else { return }
        next.updatedAt = Date()
        drafts[key] = next
        dirty.insert(key)
        guard saveTask == nil else { return }
        saveTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(400))
            guard !Task.isCancelled else { return }
            self?.flush()
        }
    }

    private func write(_ key: String) {
        guard let draft = drafts[key] else { return }
        let directory = directory(key)
        if draft.isEmpty {
            try? FileManager.default.removeItem(at: directory)
            return
        }
        guard let data = try? JSONEncoder().encode(draft) else { return }
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try? data.write(to: directory.appending(path: "draft.json"),
                        options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }

    /// 清理放太久的草稿（目录修改时间）；草稿不进 iCloud 备份。
    private func prune(now: Date) {
        let manager = FileManager.default
        try? manager.createDirectory(at: root, withIntermediateDirectories: true)
        var excluded = URLResourceValues()
        excluded.isExcludedFromBackup = true
        var folder = root
        try? folder.setResourceValues(excluded)
        let folders = (try? manager.contentsOfDirectory(at: root, includingPropertiesForKeys: nil)) ?? []
        for folder in folders {
            let saved = (try? Data(contentsOf: folder.appending(path: "draft.json")))
                .flatMap { try? JSONDecoder().decode(ComposerDraft.self, from: $0) }
            if saved.map({ now.timeIntervalSince($0.updatedAt) > Self.ttl }) ?? true {
                try? manager.removeItem(at: folder)
            }
        }
    }

    /// 会话 id 里可能有路径分隔符：目录名用摘要。
    private func directory(_ key: String) -> URL {
        let name = SHA256.hash(data: Data(key.utf8)).prefix(16).map { String(format: "%02x", $0) }.joined()
        return root.appending(path: name, directoryHint: .isDirectory)
    }

    private func blobURL(_ key: String, _ id: UUID) -> URL { directory(key).appending(path: id.uuidString) }
}
